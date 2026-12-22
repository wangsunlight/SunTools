use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use suntools_platform::AppEntry;
use suntools_plugin::{
    ItemKind, PinyinText, PluginManifest, RESULT_LIMIT, SearchItem, SearchQuery, ToolProvider,
    compare_rank, to_pinyin_text, with_fuzzy_scorer,
};

const CACHE_SCHEMA_VERSION: u32 = 2;
static CACHE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize)]
struct CachedIndexedApp {
    entry: AppEntry,
    name_py: PinyinText,
    localized_py: Option<PinyinText>,
}

#[derive(Serialize, Deserialize)]
struct AppIndexCache {
    schema_version: u32,
    extra_dirs: Vec<PathBuf>,
    entries: Vec<CachedIndexedApp>,
}

struct IndexedApp {
    entry: AppEntry,
    icon_path: Option<Arc<Path>>,
    name_py: PinyinText,
    localized_py: Option<PinyinText>,
}

/// Contiguous L1-cache-friendly snapshot for linear scan during search plus O(1) lookup by ID.
#[derive(Default)]
struct AppSnapshot {
    items: Vec<IndexedApp>,
    by_id: HashMap<String, usize>,
}

impl AppSnapshot {
    fn from_indexed(items: Vec<IndexedApp>) -> Self {
        let mut by_id = HashMap::with_capacity(items.len());
        for (idx, app) in items.iter().enumerate() {
            by_id.insert(app.entry.id.clone(), idx);
        }
        Self { items, by_id }
    }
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
    cache_path: Option<PathBuf>,
    extra_dirs: RwLock<Vec<PathBuf>>,
    apps: RwLock<Arc<AppSnapshot>>,
    version: AtomicU64,
}

impl AppSearchProvider {
    pub fn new(icons_dir: PathBuf) -> Self {
        Self::with_extra_dirs(icons_dir, Vec::new())
    }

    pub fn with_extra_dirs(icons_dir: PathBuf, extra_dirs: Vec<PathBuf>) -> Self {
        Self::build(icons_dir, None, extra_dirs)
    }

    /// Creates a provider backed by a warm-start disk cache (`apps_cache.json`) so previously
    /// discovered apps are immediately searchable before the first background scan finishes.
    pub fn with_cache(icons_dir: PathBuf, cache_path: PathBuf, extra_dirs: Vec<PathBuf>) -> Self {
        Self::build(icons_dir, Some(cache_path), extra_dirs)
    }

    fn build(icons_dir: PathBuf, cache_path: Option<PathBuf>, extra_dirs: Vec<PathBuf>) -> Self {
        let initial = cache_path
            .as_deref()
            .and_then(|path| load_app_cache(path, &icons_dir, &extra_dirs))
            .unwrap_or_default();
        if !initial.items.is_empty() {
            tracing::info!("preloaded {} cached applications", initial.items.len());
        }
        Self {
            manifest: PluginManifest::builtin("builtin.apps", "app-window", vec![]),
            icons_dir,
            cache_path,
            extra_dirs: RwLock::new(extra_dirs),
            apps: RwLock::new(Arc::new(initial)),
            version: AtomicU64::new(1),
        }
    }

    /// Monotonically incremented whenever the published application snapshot changes.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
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
            let mut seen = std::collections::HashSet::with_capacity(entries.len());
            let mut items = Vec::with_capacity(entries.len());
            for entry in entries {
                // Preserve the platform's scan-root precedence.
                if seen.insert(entry.id.clone()) {
                    items.push(IndexedApp::new(entry));
                }
            }
            let count = items.len();
            let snapshot = Arc::new(AppSnapshot::from_indexed(items));
            let mut preserved_count = None;
            {
                // A directory change queues a scan. Never publish an obsolete snapshot.
                let current = read_lock(&self.extra_dirs);
                if *current != dirs {
                    continue;
                }
                let mut apps_guard = write_lock(&self.apps);
                // Protect non-empty warm/previous caches from transient empty scan failures.
                if count == 0 && !apps_guard.items.is_empty() {
                    preserved_count = Some(apps_guard.items.len());
                } else {
                    *apps_guard = Arc::clone(&snapshot);
                    self.version.fetch_add(1, Ordering::Release);
                }
            }
            if let Some(kept) = preserved_count {
                tracing::warn!(
                    "application scan returned 0 entries; preserving existing snapshot ({kept} apps)"
                );
                continue;
            }
            if let Some(cache_path) = &self.cache_path
                && let Err(err) = save_app_cache(cache_path, &dirs, &snapshot.items)
            {
                tracing::warn!("failed to write application index cache: {err}");
            }
            tracing::info!("indexed {count} local applications");
            notify();
        }
    }

    pub fn count(&self) -> usize {
        read_lock(&self.apps).items.len()
    }

    pub fn contains_id(&self, id: &str) -> bool {
        read_lock(&self.apps).by_id.contains_key(id)
    }

    pub fn item_by_id(&self, id: &str) -> Option<SearchItem> {
        let snap = read_lock(&self.apps);
        let &idx = snap.by_id.get(id)?;
        let app = snap.items.get(idx)?;
        Some(app_entry_to_item(&app.entry, app.icon_path.clone(), 0.0))
    }
}

fn normalize_icon_name(name: &std::ffi::OsStr) -> OsString {
    if cfg!(windows) {
        OsString::from(name.to_string_lossy().to_lowercase())
    } else {
        name.to_os_string()
    }
}

fn load_existing_icon_names(icons_dir: &Path) -> Option<HashSet<OsString>> {
    if icons_dir.as_os_str().is_empty() {
        return None;
    }
    let entries = std::fs::read_dir(icons_dir).ok()?;
    let mut existing = HashSet::new();
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|ft| ft.is_file()) {
            existing.insert(normalize_icon_name(&entry.file_name()));
        }
    }
    Some(existing)
}

fn load_app_cache(
    cache_path: &Path,
    icons_dir: &Path,
    expected_dirs: &[PathBuf],
) -> Option<AppSnapshot> {
    let raw = std::fs::read(cache_path).ok()?;
    let cache: AppIndexCache = serde_json::from_slice(&raw).ok()?;
    if cache.schema_version != CACHE_SCHEMA_VERSION || cache.extra_dirs != expected_dirs {
        return None;
    }
    // Single `read_dir` pass replaces N synchronous per-icon `stat` calls on startup.
    let existing_icons = load_existing_icon_names(icons_dir);
    let mut seen = HashSet::with_capacity(cache.entries.len());
    let mut items = Vec::with_capacity(cache.entries.len());
    for mut cached in cache.entries {
        if !seen.insert(cached.entry.id.clone()) {
            continue;
        }
        if let Some(icon) = &cached.entry.icon_path {
            let exists = match (&existing_icons, icon.parent(), icon.file_name()) {
                (Some(set), Some(parent), Some(name)) if parent == icons_dir => {
                    set.contains(&normalize_icon_name(name))
                }
                _ => icon.is_file(),
            };
            if !exists {
                cached.entry.icon_path = None;
            }
        }
        let icon_path = cached.entry.icon_path.as_deref().map(Arc::from);
        items.push(IndexedApp {
            entry: cached.entry,
            icon_path,
            name_py: cached.name_py,
            localized_py: cached.localized_py,
        });
    }
    Some(AppSnapshot::from_indexed(items))
}

struct StagedTempFile {
    path: PathBuf,
    file: Option<File>,
    persisted: bool,
}

impl StagedTempFile {
    fn create_in(dir: &Path, stem: &str) -> std::io::Result<Self> {
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        for _ in 0..64 {
            let seq = CACHE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate = dir.join(format!(".{stem}.{pid}.{nanos:x}.{seq}.tmp"));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => {
                    return Ok(Self {
                        path: candidate,
                        file: Some(file),
                        persisted: false,
                    });
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
        Err(std::io::Error::new(
            ErrorKind::AlreadyExists,
            "unable to allocate unique temporary cache file",
        ))
    }

    fn write_and_sync(&mut self, payload: &[u8]) -> std::io::Result<()> {
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| std::io::Error::other("temporary cache file already closed"))?;
        file.write_all(payload)?;
        file.sync_all()
    }

    fn persist(mut self, dest: &Path) -> std::io::Result<()> {
        // Close handle before atomic replace on Windows.
        self.file.take();
        const RETRY_DELAYS_MS: [u64; 4] = [5, 10, 15, 20];
        let mut attempt = 0;
        loop {
            match std::fs::rename(&self.path, dest) {
                Ok(()) => {
                    self.persisted = true;
                    return Ok(());
                }
                Err(err)
                    if cfg!(windows)
                        && attempt < RETRY_DELAYS_MS.len()
                        && (err.kind() == ErrorKind::PermissionDenied
                            || matches!(err.raw_os_error(), Some(5 | 32 | 33))) =>
                {
                    std::thread::sleep(Duration::from_millis(RETRY_DELAYS_MS[attempt]));
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }
}

impl Drop for StagedTempFile {
    fn drop(&mut self) {
        self.file.take();
        if !self.persisted {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn save_app_cache(
    cache_path: &Path,
    extra_dirs: &[PathBuf],
    items: &[IndexedApp],
) -> std::io::Result<()> {
    let parent = cache_path.parent().unwrap_or_else(|| Path::new("."));
    if !parent.as_os_str().is_empty() {
        std::fs::create_dir_all(parent)?;
    }
    let entries: Vec<CachedIndexedApp> = items
        .iter()
        .map(|app| CachedIndexedApp {
            entry: app.entry.clone(),
            name_py: app.name_py.clone(),
            localized_py: app.localized_py.clone(),
        })
        .collect();
    let payload = serde_json::to_vec(&AppIndexCache {
        schema_version: CACHE_SCHEMA_VERSION,
        extra_dirs: extra_dirs.to_vec(),
        entries,
    })
    .map_err(std::io::Error::other)?;
    let stem = cache_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("apps_cache");
    let mut staged = StagedTempFile::create_in(parent, stem)?;
    staged.write_and_sync(&payload)?;
    staged.persist(cache_path)
}

impl IndexedApp {
    fn new(entry: AppEntry) -> Self {
        let icon_path = entry.icon_path.as_deref().map(Arc::from);
        let name_py = to_pinyin_text(&entry.name);
        let localized_py = entry.localized_name.as_deref().map(to_pinyin_text);
        Self {
            entry,
            icon_path,
            name_py,
            localized_py,
        }
    }
}

fn app_title(entry: &AppEntry) -> &str {
    entry.localized_name.as_deref().unwrap_or(&entry.name)
}

fn app_entry_to_item(entry: &AppEntry, icon_path: Option<Arc<Path>>, score: f64) -> SearchItem {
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
        icon_path,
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
        let snap = Arc::clone(&read_lock(&self.apps));
        if snap.items.is_empty() {
            return Vec::new();
        }
        let mut out = with_fuzzy_scorer(|scorer| {
            let mut out = Vec::new();
            for app in &snap.items {
                let mut best = scorer.score_pinyin(trimmed, &app.name_py);
                if let Some(loc) = &app.localized_py
                    && let Some(s) = scorer.score_pinyin(trimmed, loc)
                {
                    best = Some(best.map_or(s + 10.0, |b| b.max(s + 10.0)));
                }
                if let Some(score) = best {
                    // Slight offset below exact tool names so typing "json" prefers the JSON tool first.
                    let base = score - 15.;
                    out.push((app, base, base + (query.bonus)(&app.entry.id)));
                }
            }
            out
        });
        // IDs are unique in the index. Only the best RESULT_LIMIT apps can survive
        // the final merge. Keep base scores for the engine to weight exactly once.
        if out.len() > RESULT_LIMIT {
            out.select_nth_unstable_by(RESULT_LIMIT, |(a, _, sa), (b, _, sb)| {
                compare_rank(
                    (*sa, app_title(&a.entry), &a.entry.id),
                    (*sb, app_title(&b.entry), &b.entry.id),
                )
            });
            out.truncate(RESULT_LIMIT);
        }
        out.iter()
            .map(|(app, base, _)| app_entry_to_item(&app.entry, app.icon_path.clone(), *base))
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
        *write_lock(&provider.apps) = Arc::new(AppSnapshot::from_indexed(
            (0..60)
                .map(|i| IndexedApp::new(entry(&format!("CodeApp{i:02}"))))
                .collect(),
        ));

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

    #[test]
    fn warm_start_cache_round_trips_and_invalidates_on_extra_dir_change() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("apps_cache.json");
        let extra = vec![PathBuf::from("custom")];
        let provider = AppSearchProvider::with_cache(PathBuf::new(), cache.clone(), extra.clone());
        assert_eq!(provider.count(), 0);

        let (tx, rx) = mpsc::sync_channel(1);
        tx.try_send(()).unwrap();
        drop(tx);
        provider.scan_loop(&rx, |_, _| vec![entry("CachedApp")], || {});
        assert!(cache.is_file());

        let reloaded = AppSearchProvider::with_cache(PathBuf::new(), cache.clone(), extra);
        assert_eq!(reloaded.count(), 1);
        assert!(reloaded.contains_id("app:CachedApp"));

        // Changing extra_dirs skips the stale cache cleanly.
        let mismatched =
            AppSearchProvider::with_cache(PathBuf::new(), cache, vec![PathBuf::from("other")]);
        assert_eq!(mismatched.count(), 0);
    }

    #[test]
    fn transient_empty_scan_preserves_cached_apps_and_batch_verifies_icons() {
        let dir = tempfile::tempdir().unwrap();
        let icons_dir = dir.path().join("icons");
        std::fs::create_dir_all(&icons_dir).unwrap();
        let existing_icon = icons_dir.join("present.png");
        let missing_icon = icons_dir.join("missing.png");
        std::fs::write(&existing_icon, b"png").unwrap();

        let cache = dir.path().join("apps_cache.json");
        let provider = AppSearchProvider::with_cache(icons_dir.clone(), cache.clone(), vec![]);

        let mut app_with_icon = entry("WithIcon");
        app_with_icon.icon_path = Some(existing_icon.clone());
        let mut app_stale_icon = entry("StaleIcon");
        app_stale_icon.icon_path = Some(missing_icon);

        let (tx, rx) = mpsc::sync_channel(1);
        tx.try_send(()).unwrap();
        drop(tx);
        provider.scan_loop(
            &rx,
            |_, _| vec![app_with_icon.clone(), app_stale_icon.clone()],
            || {},
        );
        assert_eq!(provider.count(), 2);

        // A transient empty scan must neither clear memory nor overwrite the valid disk cache.
        let (tx2, rx2) = mpsc::sync_channel(1);
        tx2.try_send(()).unwrap();
        drop(tx2);
        let mut notified = false;
        provider.scan_loop(&rx2, |_, _| Vec::new(), || notified = true);
        assert!(!notified);
        assert_eq!(provider.count(), 2);

        // Reloading via single-read_dir batch icon verification keeps existing_icon and drops missing_icon.
        let reloaded = AppSearchProvider::with_cache(icons_dir, cache, vec![]);
        assert_eq!(reloaded.count(), 2);
        assert_eq!(
            reloaded
                .item_by_id("app:WithIcon")
                .unwrap()
                .icon_path
                .as_deref(),
            Some(existing_icon.as_path())
        );
        assert!(
            reloaded
                .item_by_id("app:StaleIcon")
                .unwrap()
                .icon_path
                .is_none()
        );
    }
}
