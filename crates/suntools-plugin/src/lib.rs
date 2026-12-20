pub mod builtin;
pub mod json;
pub mod matcher;

use serde_json::Value;
use std::sync::Arc;

pub use matcher::{FuzzyScorer, PinyinText, SmartMatchKind, detect_smart_kind, to_pinyin_text};

/// A single entry point exposed by a plugin.
#[derive(Debug, Clone)]
pub struct FeatureDef {
    pub code: String,
    pub title: String,
    pub explain: String,
    pub cmds: Vec<String>,
}

/// Unified metadata manifest shared by built-in tools and future external plugins.
#[derive(Debug, Clone)]
pub struct PluginManifest {
    pub id: String,
    pub icon: String,
    pub features: Vec<FeatureDef>,
}

/// Category used to group or badge search results in the launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// Enter copies the title as text, or the rendered image for a QR result.
    Inline,
    SmartTool,
    Tool,
    App,
    System,
}

/// An actionable result row returned to the launcher UI.
#[derive(Debug, Clone)]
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
    /// Arbitrary feature-specific payload (e.g. initial input text or file path).
    pub payload: Value,
}

impl SearchItem {
    pub fn open_target(&self) -> Option<&str> {
        self.payload.get("open")?.as_str().filter(|s| !s.is_empty())
    }

    /// A path or URL doubles as its own caption unless a provider supplies a label.
    pub fn display_subtitle(&self) -> Option<&str> {
        self.subtitle.as_deref().or_else(|| self.open_target())
    }

    pub fn qr_text(&self) -> Option<&str> {
        self.payload.get("qr_text")?.as_str()
    }

    /// Returns true if this item represents a full tool view that should be opened inside the launcher.
    pub fn opens_tool_view(&self) -> bool {
        matches!(self.kind, ItemKind::Tool | ItemKind::SmartTool)
    }
}

pub const RESULT_LIMIT: usize = 40;

/// A single classification and a stable usage snapshot per search.
pub struct SearchQuery<'a> {
    pub text: &'a str,
    pub kind: Option<SmartMatchKind>,
    pub bonus: &'a dyn Fn(&str) -> f64,
}

impl<'a> SearchQuery<'a> {
    pub fn new(input: &'a str) -> Self {
        let text = input.trim();
        Self {
            text,
            kind: detect_smart_kind(text),
            bonus: &|_| 0.,
        }
    }

    pub fn is_url(&self) -> bool {
        matches!(self.kind, Some(SmartMatchKind::Url(_)))
    }
}

/// Use exactly the same tie breakers when pruning apps and merging all providers.
pub fn compare_rank(a: (f64, &str, &str), b: (f64, &str, &str)) -> std::cmp::Ordering {
    b.0.total_cmp(&a.0)
        .then_with(|| a.1.cmp(b.1))
        .then_with(|| a.2.cmp(b.2))
}

/// Core contract implemented by every built-in provider (tools, apps, system commands).
pub trait ToolProvider: Send + Sync {
    fn manifest(&self) -> &PluginManifest;

    /// A provider can expose features for lookup by ID while hiding them from search.
    fn match_manifest_in_search(&self) -> bool {
        !self.manifest().features.is_empty()
    }

    /// Returns dynamic/inline items for a query (e.g. calculator output, apps).
    fn query(&self, _query: &SearchQuery<'_>) -> Vec<SearchItem> {
        Vec::new()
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

    pub fn register_arc(&mut self, provider: Arc<dyn ToolProvider>) {
        if let Some(pos) = self
            .providers
            .iter()
            .position(|p| p.manifest().id == provider.manifest().id)
        {
            self.providers[pos] = provider;
        } else {
            self.providers.push(provider);
        }
    }

    pub fn providers(&self) -> &[Arc<dyn ToolProvider>] {
        &self.providers
    }
}
