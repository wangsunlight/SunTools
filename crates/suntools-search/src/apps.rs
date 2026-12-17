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
    extra_dirs: RwLock<Vec<PathBuf>>,
    apps: RwLock<Vec<IndexedApp>>,
}

impl AppSearchProvider {
    pub fn new(icons_dir: PathBuf) -> Self {
        Self::with_extra_dirs(icons_dir, Vec::new())
    }

    pub fn with_extra_dirs(icons_dir: PathBuf, extra_dirs: Vec<PathBuf>) -> Self {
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
            extra_dirs: RwLock::new(extra_dirs),
            apps: RwLock::new(Vec::new()),
        }
    }

    pub fn set_extra_dirs(&self, dirs: Vec<PathBuf>) {
        *self.extra_dirs.write().unwrap() = dirs;
    }

    /// Re-scans installed applications synchronously; intended to be called on a background thread.
    pub fn refresh(&self) -> usize {
        let extra = self.extra_dirs.read().unwrap().clone();
        let discovered = suntools_platform::scan_applications_with_dirs(&self.icons_dir, &extra);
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

    pub fn entry_by_id(&self, id: &str) -> Option<AppEntry> {
        self.apps
            .read()
            .unwrap()
            .iter()
            .find(|a| a.entry.id == id)
            .map(|a| a.entry.clone())
    }

    pub fn item_by_id(&self, id: &str) -> Option<SearchItem> {
        self.entry_by_id(id).map(|e| app_entry_to_item(&e, 0.0))
    }
}

fn app_entry_to_item(entry: &AppEntry, score: f64) -> SearchItem {
    let title = entry
        .localized_name
        .clone()
        .unwrap_or_else(|| entry.name.clone());
    let launch_str = entry.launch_path.to_string_lossy().to_string();
    let subtitle = if entry.is_virtual {
        "Microsoft Store / 系统应用".to_string()
    } else {
        launch_str.clone()
    };
    SearchItem {
        id: entry.id.clone(),
        plugin_id: "builtin.apps".into(),
        feature_code: "apps.launch".into(),
        kind: ItemKind::App,
        title,
        subtitle: Some(subtitle),
        icon: Some("app-window".into()),
        icon_path: entry
            .icon_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string()),
        score,
        inline_result: None,
        payload: json!({
            "open": launch_str,
            "path": if entry.is_virtual { serde_json::Value::Null } else { json!(launch_str) },
            "is_virtual": entry.is_virtual,
        }),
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
                out.push(app_entry_to_item(&app.entry, score - 15.0));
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
