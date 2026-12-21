pub mod builtin;
pub mod json;
pub mod manifest;
pub mod matcher;

use serde_json::Value;
use std::path::Path;
use std::sync::Arc;

pub use manifest::{
    ExecuteResult, FeatureDef, FeatureMode, MANIFEST_SCHEMA_VERSION, PluginManifest, PluginOrigin,
    PluginPermission, PluginRuntime, is_valid_feature_code, is_valid_plugin_id,
    is_valid_plugin_pin, parse_plugin_pin, pin_key,
};
pub use matcher::{
    FuzzyScorer, PinyinText, SmartMatchKind, detect_smart_kind, to_pinyin_text, with_fuzzy_scorer,
};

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
    /// Optional shared path to a cached PNG/SVG icon on disk (e.g. extracted app or plugin icon).
    pub icon_path: Option<Arc<Path>>,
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

/// Core contract implemented by every built-in and future marketplace provider.
pub trait ToolProvider: Send + Sync {
    fn manifest(&self) -> &PluginManifest;

    /// A provider can expose features for lookup by ID while hiding them from search.
    fn match_manifest_in_search(&self) -> bool {
        !self.manifest().features.is_empty()
    }

    /// Returns dynamic/inline items for a query (e.g. calculator output, apps, plugin queries).
    fn query(&self, _query: &SearchQuery<'_>) -> Vec<SearchItem> {
        Vec::new()
    }

    /// Executes a feature action for non-builtin/command/detail plugins.
    /// May block on external runtimes; always invoke off the UI thread.
    fn execute(&self, _feature_code: &str, _payload: &Value) -> Result<ExecuteResult, String> {
        Ok(ExecuteResult::None)
    }

    /// Lifecycle hook invoked when a plugin is disabled, replaced, or uninstalled.
    fn on_unload(&self) {}
}

/// Registry holding all loaded tool providers and their manifests, backed by an immutable
/// copy-on-write slice snapshot so every keystroke avoids cloning a `Vec` of `Arc`s.
pub struct PluginRegistry {
    providers: Vec<Arc<dyn ToolProvider>>,
    snapshot: Arc<[Arc<dyn ToolProvider>]>,
}

impl Default for PluginRegistry {
    fn default() -> Self {
        Self {
            providers: Vec::new(),
            snapshot: Arc::from([]),
        }
    }
}

impl PluginRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn rebuild_snapshot(&mut self) {
        self.snapshot = Arc::from(self.providers.as_slice());
    }

    /// Registers or hot-replaces a provider with the same manifest ID, returning any previous
    /// instance so the caller can invoke `on_unload()` outside locks.
    pub fn register_arc(
        &mut self,
        provider: Arc<dyn ToolProvider>,
    ) -> Option<Arc<dyn ToolProvider>> {
        let replaced = if let Some(pos) = self
            .providers
            .iter()
            .position(|p| p.manifest().id == provider.manifest().id)
        {
            Some(std::mem::replace(&mut self.providers[pos], provider))
        } else {
            self.providers.push(provider);
            None
        };
        self.rebuild_snapshot();
        replaced
    }

    /// Unregisters a provider by plugin ID, returning it so `on_unload()` can run outside locks.
    pub fn unregister(&mut self, plugin_id: &str) -> Option<Arc<dyn ToolProvider>> {
        let pos = self
            .providers
            .iter()
            .position(|p| p.manifest().id == plugin_id)?;
        let removed = self.providers.remove(pos);
        self.rebuild_snapshot();
        Some(removed)
    }

    pub fn get(&self, plugin_id: &str) -> Option<&Arc<dyn ToolProvider>> {
        self.providers.iter().find(|p| p.manifest().id == plugin_id)
    }

    pub fn contains(&self, plugin_id: &str) -> bool {
        self.get(plugin_id).is_some()
    }

    pub fn providers(&self) -> &[Arc<dyn ToolProvider>] {
        &self.providers
    }

    /// Returns a cheap O(1) reference-counted snapshot of all registered providers.
    pub fn snapshot(&self) -> Arc<[Arc<dyn ToolProvider>]> {
        Arc::clone(&self.snapshot)
    }
}
