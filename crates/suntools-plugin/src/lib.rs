pub mod matcher;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub use matcher::{FuzzyScorer, PinyinText, SmartMatchKind, detect_smart_kind, to_pinyin_text};

/// Declared capability required by a built-in or external plugin.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    ClipboardRead,
    ClipboardWrite,
    FsRead,
    FsWrite,
    ScreenCapture,
    SystemCommand,
    ShellOpen,
}

/// How a feature can be triggered from the launcher input box.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CmdMatcher {
    /// Standard keyword / alias matched with fuzzy + Chinese pinyin scoring.
    Keyword { value: String },
    /// Linear-time Rust regex match against raw input (no ReDoS).
    Regex {
        label: String,
        pattern: String,
        #[serde(default)]
        min_len: Option<usize>,
    },
    /// Long/free-form text fallback trigger (e.g. arbitrary pasted JSON).
    Over {
        label: String,
        #[serde(default)]
        min_len: Option<usize>,
        #[serde(default)]
        max_len: Option<usize>,
    },
    /// File path / extension trigger.
    Files {
        label: String,
        #[serde(default)]
        extensions: Vec<String>,
    },
}

/// A single entry point exposed by a plugin.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeatureDef {
    pub code: String,
    pub title: String,
    pub explain: String,
    pub cmds: Vec<CmdMatcher>,
}

/// Unified metadata manifest shared by built-in tools and future external plugins.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub icon: String,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    pub features: Vec<FeatureDef>,
}

/// Category used to group or badge search results in the launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Inline,
    SmartTool,
    Tool,
    App,
    File,
    System,
}

/// An actionable result row returned to the launcher UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchItem {
    pub id: String,
    pub plugin_id: String,
    pub feature_code: String,
    pub kind: ItemKind,
    pub title: String,
    pub subtitle: Option<String>,
    pub icon: Option<String>,
    /// Optional path to a cached PNG/SVG icon on disk (e.g. extracted app icon).
    pub icon_path: Option<String>,
    pub score: f64,
    /// Inline computed answer (e.g. calculator or timestamp conversion) copyable on Enter.
    pub inline_result: Option<String>,
    /// Arbitrary feature-specific payload (e.g. initial input text or file path).
    #[serde(default)]
    pub payload: Value,
}

impl SearchItem {
    /// Returns true if this item represents a full tool view that should be opened inside the launcher.
    pub fn opens_tool_view(&self) -> bool {
        matches!(self.kind, ItemKind::Tool | ItemKind::SmartTool)
    }
}

/// Core contract implemented by every built-in provider (tools, apps, files, system commands).
pub trait ToolProvider: Send + Sync {
    fn manifest(&self) -> &PluginManifest;

    /// Returns dynamic/inline items for a query (e.g. calculator output, file hits, apps).
    fn query(&self, input: &str, cancel: &AtomicBool) -> Vec<SearchItem> {
        let _ = (input, cancel);
        Vec::new()
    }

    /// Cheap results for providers with a deferred substring pass.
    fn query_preview(&self, _input: &str, _cancel: &AtomicBool) -> Vec<SearchItem> {
        Vec::new()
    }

    /// Indicates whether this provider performs potentially slow I/O (e.g. file search)
    /// and should be dispatched on a debounced background search phase.
    fn is_async_io(&self) -> bool {
        false
    }
}

/// Registry holding all loaded tool providers and their manifests.
#[derive(Default)]
pub struct PluginRegistry {
    providers: Vec<Arc<dyn ToolProvider>>,
}

impl PluginRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<P: ToolProvider + 'static>(&mut self, provider: P) {
        self.providers.push(Arc::new(provider));
    }

    pub fn register_arc(&mut self, provider: Arc<dyn ToolProvider>) {
        self.providers.push(provider);
    }

    pub fn providers(&self) -> &[Arc<dyn ToolProvider>] {
        &self.providers
    }

    pub fn find_manifest(&self, plugin_id: &str) -> Option<&PluginManifest> {
        self.providers
            .iter()
            .map(|p| p.manifest())
            .find(|m| m.id == plugin_id)
    }
}
