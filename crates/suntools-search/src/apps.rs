use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard, mpsc};
use suntools_platform::AppEntry;
use suntools_plugin::{
    FuzzyScorer, ItemKind, PinyinText, PluginManifest, SearchItem, ToolProvider, to_pinyin_text,
};
use suntools_plugin::{RESULT_LIMIT, SearchQuery, compare_rank};

struct IndexedApp {
    entry: AppEntry,
    name_py: PinyinText,
    localized_py: Option<PinyinText>,
}

fn read_lock<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|e| e.into_inner())
}

fn write_lock<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|e| e.into_inner())
}

/// Discovers and fuzzy-searches installed local applications (with Chinese pinyin support).
pub struct AppSearchProvider {
    manifest: PluginManifest,
    icons_dir: PathBuf,
    extra_dirs: RwLock<Vec<PathBuf>>,
    apps: RwLock<HashMap<String, IndexedApp>>,
}

impl AppSearchProvider {
    pub fn new(icons_dir: PathBuf) -> Self {
        Self::with_extra_dirs(icons_dir, Vec::new())
    }

    pub fn with_extra_dirs(icons_dir: PathBuf, extra_dirs: Vec<PathBuf>) -> Self {
        Self {
            manifest: PluginManifest {
                id: "builtin.apps".into(),
                icon: "app-window".into(),
                features: vec![],
            },
            icons_dir,
            extra_dirs: RwLock::new(extra_dirs),
            apps: RwLock::new(HashMap::new()),
        }
    }

    pub fn set_extra_dirs(&self, dirs: Vec<PathBuf>) {
        *write_lock(&self.extra_dirs) = dirs;
    }

    /// Dropping all senders stops the worker.
    pub fn start_scanner(
        self: &Arc<Self>,
        notify: impl Fn() + Send + 'static,
    ) -> std::io::Result<mpsc::SyncSender<()>> {
        // One pending request is enough. Always read the latest directories at scan time.
        let (tx, rx) = mpsc::sync_channel(1);
        let apps = Arc::clone(self);
        std::thread::Builder::new()
            .name("suntools-app-scanner".into())
            .spawn(move || {
                apps.scan_loop(&rx, suntools_platform::scan_applications_with_dirs, notify);
            })?;
        let _ = tx.try_send(());
        Ok(tx)
    }

    fn scan_loop(
        &self,
        requests: &mpsc::Receiver<()>,
        mut scan: impl FnMut(&Path, &[PathBuf]) -> Vec<AppEntry>,
        mut notify: impl FnMut(),
    ) {
        while requests.recv().is_ok() {
            let dirs = read_lock(&self.extra_dirs).clone();
            let entries = scan(&self.icons_dir, &dirs);
            let mut indexed = HashMap::with_capacity(entries.len());
            for entry in entries {
                // Preserve the platform's scan-root precedence.
                indexed
                    .entry(entry.id.clone())
                    .or_insert_with(|| IndexedApp::new(entry));
            }
            let count = indexed.len();
            {
                // A directory change queues a scan. Never publish an obsolete snapshot.
                let current = read_lock(&self.extra_dirs);
                if *current != dirs {
                    continue;
                }
                *write_lock(&self.apps) = indexed;
            }
            tracing::info!("indexed {count} local applications");
            notify();
        }
    }

    pub fn count(&self) -> usize {
        read_lock(&self.apps).len()
    }

    pub fn contains_id(&self, id: &str) -> bool {
        read_lock(&self.apps).contains_key(id)
    }

    pub fn item_by_id(&self, id: &str) -> Option<SearchItem> {
        read_lock(&self.apps)
            .get(id)
            .map(|app| app_entry_to_item(&app.entry, 0.0))
    }
}

impl IndexedApp {
    fn new(entry: AppEntry) -> Self {
        let name_py = to_pinyin_text(&entry.name);
        let localized_py = entry.localized_name.as_deref().map(to_pinyin_text);
        Self {
            entry,
            name_py,
            localized_py,
        }
    }
}

fn app_title(entry: &AppEntry) -> &str {
    entry.localized_name.as_deref().unwrap_or(&entry.name)
}

fn app_entry_to_item(entry: &AppEntry, score: f64) -> SearchItem {
    SearchItem {
        id: entry.id.clone(),
        plugin_id: "builtin.apps".into(),
        feature_code: "apps.launch".into(),
        kind: ItemKind::App,
        title: app_title(entry).to_owned(),
        subtitle: entry
            .is_virtual
            .then(|| "Microsoft Store / 系统应用".into()),
        icon: Some("app-window".into()),
        icon_path: entry
            .icon_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string()),
        score,
        payload: json!({
            "open": entry.launch_path.to_string_lossy(),
            "is_virtual": entry.is_virtual,
        }),
    }
}

impl ToolProvider for AppSearchProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn query(&self, query: &SearchQuery<'_>) -> Vec<SearchItem> {
        let trimmed = query.text;
        if trimmed.is_empty() || trimmed.len() > 80 {
            return Vec::new();
        }
        let guard = read_lock(&self.apps);
        let mut scorer = FuzzyScorer::new();
        let mut out = Vec::new();

        for app in guard.values() {
            let mut best = scorer.score_pinyin(trimmed, &app.name_py);
            if let Some(loc) = &app.localized_py
                && let Some(s) = scorer.score_pinyin(trimmed, loc)
            {
                best = Some(best.map_or(s + 10.0, |b| b.max(s + 10.0)));
            }
            if let Some(score) = best {
                // Slight offset below exact tool names so typing "json" prefers the JSON tool first.
                let base = score - 15.;
                out.push((&app.entry, base, base + (query.bonus)(&app.entry.id)));
            }
        }
        // IDs are unique in the index. Only the best RESULT_LIMIT apps can survive
        // the final merge. Keep base scores for the engine to weight exactly once.
        if out.len() > RESULT_LIMIT {
            out.select_nth_unstable_by(RESULT_LIMIT, |(a, _, sa), (b, _, sb)| {
                compare_rank((*sa, app_title(a), &a.id), (*sb, app_title(b), &b.id))
            });
            out.truncate(RESULT_LIMIT);
        }
        out.iter()
            .map(|(entry, base, _)| app_entry_to_item(entry, *base))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str) -> AppEntry {
        AppEntry {
            id: format!("app:{name}"),
            name: name.into(),
            localized_name: None,
            launch_path: PathBuf::from(format!("/apps/{name}")),
            icon_path: None,
            is_virtual: false,
        }
    }

    #[test]
    fn query_prunes_only_after_frecency_and_uses_stable_ties() {
        let provider = AppSearchProvider::new(PathBuf::new());
        assert!(!provider.match_manifest_in_search());
        *write_lock(&provider.apps) = (0..60)
            .map(|i| {
                let app = entry(&format!("CodeApp{i:02}"));
                (app.id.clone(), IndexedApp::new(app))
            })
            .collect();

        let mut query = SearchQuery::new("Code");
        query.bonus = &|id| if id == "app:CodeApp59" { 200. } else { 0. };
        let hits = provider.query(&query);
        assert_eq!(hits.len(), RESULT_LIMIT);
        assert!(hits[0].open_target().unwrap().starts_with("/apps/CodeApp"));
        assert_eq!(hits[0].display_subtitle(), hits[0].open_target());
        assert!(hits.iter().any(|row| row.id == "app:CodeApp59"));
        assert!(hits.iter().any(|row| row.id == "app:CodeApp38"));
        assert!(!hits.iter().any(|row| row.id == "app:CodeApp39"));
        assert!(provider.contains_id("app:CodeApp00"));
        assert_eq!(
            provider.item_by_id("app:CodeApp59").unwrap().title,
            "CodeApp59"
        );
        assert!(provider.item_by_id("app:missing").is_none());
    }

    #[test]
    fn first_root_wins_duplicate_app_ids() {
        let provider = AppSearchProvider::new(PathBuf::new());
        let (tx, rx) = mpsc::sync_channel(1);
        tx.try_send(()).unwrap();
        drop(tx);
        provider.scan_loop(
            &rx,
            |_, _| {
                let mut other = entry("A second root");
                other.id = "app:preferred".into();
                vec![entry("preferred"), other]
            },
            || {},
        );
        assert_eq!(provider.count(), 1);
        assert_eq!(
            provider.item_by_id("app:preferred").unwrap().title,
            "preferred"
        );
    }

    #[test]
    fn repeated_requests_use_latest_directories_and_only_publish_current_results() {
        let provider = AppSearchProvider::new(PathBuf::new());
        let (tx, rx) = mpsc::sync_channel(1);
        tx.try_send(()).unwrap();
        let mut tx = Some(tx);
        let mut scans = 0;
        let mut notifications = 0;
        provider.scan_loop(
            &rx,
            |_, dirs| {
                scans += 1;
                if scans == 1 {
                    assert!(dirs.is_empty());
                    let tx = tx.take().unwrap();
                    for i in 1..=20 {
                        provider.set_extra_dirs(vec![PathBuf::from(i.to_string())]);
                        assert_eq!(tx.try_send(()).is_ok(), i == 1);
                    }
                    vec![entry("stale")]
                } else {
                    assert_eq!(dirs, [PathBuf::from("20")]);
                    assert_eq!(provider.count(), 0);
                    vec![entry("latest")]
                }
            },
            || notifications += 1,
        );
        assert_eq!((scans, notifications), (2, 1));
        assert!(provider.contains_id("app:latest"));
        assert!(!provider.contains_id("app:stale"));
    }
}
