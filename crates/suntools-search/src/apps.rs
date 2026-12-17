use serde_json::json;
use std::path::PathBuf;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use suntools_platform::AppEntry;
use suntools_plugin::{
    CmdMatcher, FeatureDef, FuzzyScorer, ItemKind, Permission, PinyinText, PluginManifest,
    SearchItem, ToolProvider, to_pinyin_text,
};

struct IndexedApp {
    entry: AppEntry,
    name_py: PinyinText,
    localized_py: Option<PinyinText>,
}

/// Discovers and fuzzy-searches installed local applications (with Chinese pinyin support).
pub struct AppSearchProvider {
    manifest: PluginManifest,
    icons_dir: PathBuf,
    apps: RwLock<Vec<IndexedApp>>,
}

impl AppSearchProvider {
    pub fn new(icons_dir: PathBuf) -> Self {
        Self {
            manifest: PluginManifest {
                id: "builtin.apps".into(),
                name: "应用启动".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "快速检索并启动本机已安装应用".into(),
                icon: "app-window".into(),
                permissions: vec![Permission::ShellOpen],
                features: vec![FeatureDef {
                    code: "apps.launch".into(),
                    title: "启动应用".into(),
                    explain: "通过名称或拼音搜索本机软件".into(),
                    cmds: vec![CmdMatcher::Keyword {
                        value: "app".into(),
                    }],
                }],
            },
            icons_dir,
            apps: RwLock::new(Vec::new()),
        }
    }

    /// Re-scans installed applications synchronously; intended to be called on a background thread.
    pub fn refresh(&self) -> usize {
        let discovered = suntools_platform::scan_applications(&self.icons_dir);
        let indexed: Vec<IndexedApp> = discovered
            .into_iter()
            .map(|entry| {
                let name_py = to_pinyin_text(&entry.name);
                let localized_py = entry.localized_name.as_deref().map(to_pinyin_text);
                IndexedApp {
                    entry,
                    name_py,
                    localized_py,
                }
            })
            .collect();
        let count = indexed.len();
        *self.apps.write().unwrap() = indexed;
        tracing::info!("indexed {count} local applications");
        count
    }

    pub fn count(&self) -> usize {
        self.apps.read().unwrap().len()
    }
}

impl ToolProvider for AppSearchProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn query(&self, input: &str, cancel: &AtomicBool) -> Vec<SearchItem> {
        let trimmed = input.trim();
        if trimmed.is_empty() || trimmed.len() > 80 {
            return Vec::new();
        }
        let guard = self.apps.read().unwrap();
        let mut scorer = FuzzyScorer::new();
        let mut out = Vec::new();

        for app in guard.iter() {
            if cancel.load(Ordering::Relaxed) {
                return Vec::new();
            }
            let mut best = scorer.score_pinyin(trimmed, &app.name_py);
            if let Some(loc) = &app.localized_py
                && let Some(s) = scorer.score_pinyin(trimmed, loc)
            {
                best = Some(best.map_or(s + 10.0, |b| b.max(s + 10.0)));
            }
            if let Some(score) = best {
                // Slight offset below exact tool names so typing "json" prefers the JSON tool first.
                let adjusted = score - 15.0;
                let title = app
                    .entry
                    .localized_name
                    .clone()
                    .unwrap_or_else(|| app.entry.name.clone());
                out.push(SearchItem {
                    id: app.entry.id.clone(),
                    plugin_id: "builtin.apps".into(),
                    feature_code: "apps.launch".into(),
                    kind: ItemKind::App,
                    title,
                    subtitle: Some(app.entry.launch_path.to_string_lossy().to_string()),
                    icon: Some("app-window".into()),
                    icon_path: app
                        .entry
                        .icon_path
                        .as_ref()
                        .map(|p| p.to_string_lossy().to_string()),
                    score: adjusted,
                    inline_result: None,
                    payload: json!({
                        "open": app.entry.launch_path.to_string_lossy().to_string(),
                    }),
                });
            }
        }
        out.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        out.truncate(12);
        out
    }
}
