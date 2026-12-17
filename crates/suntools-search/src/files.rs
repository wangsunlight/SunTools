use anyhow::Result;
use ignore::WalkBuilder;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::UNIX_EPOCH;
use suntools_core::Database;
use suntools_platform::FileEntry;
use suntools_plugin::{
    CmdMatcher, FeatureDef, FuzzyScorer, ItemKind, Permission, PluginManifest, SearchItem,
    ToolProvider, to_pinyin_text,
};

const IGNORED_DIRS: &[&str] = &[
    "node_modules",
    "target",
    ".git",
    ".hg",
    ".svn",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    ".nuxt",
    ".cache",
    "dist",
    "build",
    "$RECYCLE.BIN",
    "System Volume Information",
];

#[derive(Debug, Clone)]
pub struct ParsedFileQuery {
    pub text: String,
    pub ext: Option<String>,
}

/// Parses queries like `report *.pdf`, `ext:rs main`, or `*.md` into text + extension filter.
pub fn parse_file_query(raw: &str) -> ParsedFileQuery {
    let mut terms = Vec::new();
    let mut ext: Option<String> = None;

    for token in raw.split_whitespace() {
        if let Some(rest) = token.strip_prefix("ext:") {
            let clean = rest.trim_start_matches('.').to_ascii_lowercase();
            if !clean.is_empty() {
                ext = Some(clean);
                continue;
            }
        }
        if let Some(rest) = token.strip_prefix("*.") {
            let clean = rest.trim().to_ascii_lowercase();
            if !clean.is_empty() && clean.chars().all(|c| c.is_ascii_alphanumeric()) {
                ext = Some(clean);
                continue;
            }
        }
        terms.push(token);
    }

    ParsedFileQuery {
        text: terms.join(" "),
        ext,
    }
}

#[derive(Debug, Clone)]
pub struct FileSearchStatus {
    pub backend: String,
    pub indexed_count: usize,
    pub indexing: bool,
    pub everything_running: bool,
}

/// Cross-platform file search engine:
/// - macOS: Spotlight (`mdfind`)
/// - Windows: Optional Everything IPC when running + built-in unprivileged Rust/SQLite FTS5 indexer.
pub struct FileSearchEngine {
    db: Database,
    roots: RwLock<Vec<PathBuf>>,
    extra_ignored: Arc<RwLock<Vec<String>>>,
    use_everything: AtomicBool,
    max_results: AtomicUsize,
    indexing: Arc<AtomicBool>,
    indexed_count: Arc<AtomicUsize>,
    watcher: Mutex<Option<RecommendedWatcher>>,
    watcher_stop: Mutex<Option<std::sync::mpsc::Sender<()>>>,
}

impl FileSearchEngine {
    pub fn new(db: Database, roots: Vec<PathBuf>, use_everything: bool) -> Arc<Self> {
        Self::with_options(db, roots, Vec::new(), use_everything, 30)
    }

    pub fn with_options(
        db: Database,
        roots: Vec<PathBuf>,
        extra_ignored: Vec<String>,
        use_everything: bool,
        max_results: usize,
    ) -> Arc<Self> {
        let initial_count = db
            .lock()
            .query_row("SELECT COUNT(*) FROM file_index", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(0)
            .max(0) as usize;
        Arc::new(Self {
            db,
            roots: RwLock::new(roots),
            extra_ignored: Arc::new(RwLock::new(extra_ignored)),
            use_everything: AtomicBool::new(use_everything),
            max_results: AtomicUsize::new(max_results.clamp(5, 200)),
            indexing: Arc::new(AtomicBool::new(false)),
            indexed_count: Arc::new(AtomicUsize::new(initial_count)),
            watcher: Mutex::new(None),
            watcher_stop: Mutex::new(None),
        })
    }

    pub fn set_use_everything(&self, enabled: bool) {
        self.use_everything.store(enabled, Ordering::Relaxed);
    }

    pub fn set_max_results(&self, max_results: usize) {
        self.max_results
            .store(max_results.clamp(5, 200), Ordering::Relaxed);
    }

    pub fn max_results(&self) -> usize {
        self.max_results.load(Ordering::Relaxed)
    }

    pub fn set_extra_ignored(self: &Arc<Self>, ignored: Vec<String>) {
        *self.extra_ignored.write().unwrap() = ignored;
        self.start_background_index();
    }

    pub fn set_roots(self: &Arc<Self>, roots: Vec<PathBuf>) {
        *self.roots.write().unwrap() = roots;
        self.start_background_index();
    }

    pub fn status(&self) -> FileSearchStatus {
        let everything_running = suntools_platform::is_everything_available();
        let backend = if cfg!(target_os = "macos") {
            "macOS Spotlight (mdfind)".into()
        } else if self.use_everything.load(Ordering::Relaxed) && everything_running {
            "Everything IPC (全盘加速)".into()
        } else {
            "内置 SQLite FTS5 索引".into()
        };
        FileSearchStatus {
            backend,
            indexed_count: self.indexed_count.load(Ordering::Relaxed),
            indexing: self.indexing.load(Ordering::Relaxed),
            everything_running,
        }
    }

    /// Starts the incremental filesystem watcher immediately; only performs a full scan
    /// when the index is currently empty (first run), keeping restarts instant.
    pub fn start_watcher_or_initial_index(self: &Arc<Self>) {
        if cfg!(target_os = "macos") {
            return;
        }
        if self.indexed_count.load(Ordering::Relaxed) == 0 {
            self.start_background_index();
            return;
        }
        let engine = Arc::clone(self);
        std::thread::Builder::new()
            .name("suntools-file-watcher".into())
            .spawn(move || {
                let roots = engine.roots.read().unwrap().clone();
                if let Err(err) = engine.start_watcher(&roots) {
                    tracing::warn!("file watcher start failed: {err:#}");
                }
            })
            .ok();
    }

    /// Forces a full background scan + incremental filesystem watcher (mainly for Windows / fallback).
    pub fn start_background_index(self: &Arc<Self>) {
        if cfg!(target_os = "macos") {
            return;
        }
        if self.indexing.swap(true, Ordering::SeqCst) {
            return;
        }
        let engine = Arc::clone(self);
        std::thread::Builder::new()
            .name("suntools-file-indexer".into())
            .spawn(move || {
                let roots = engine.roots.read().unwrap().clone();
                if let Err(err) = engine.rebuild_index(&roots) {
                    tracing::warn!("file index rebuild failed: {err:#}");
                }
                engine.indexing.store(false, Ordering::SeqCst);
                if let Err(err) = engine.start_watcher(&roots) {
                    tracing::warn!("file watcher start failed: {err:#}");
                }
            })
            .ok();
    }

    pub fn rebuild_index(&self, roots: &[PathBuf]) -> Result<usize> {
        if roots.is_empty() {
            let _ = self.db.lock().execute("DELETE FROM file_index", []);
            self.indexed_count.store(0, Ordering::Relaxed);
            return Ok(0);
        }
        let scan_gen = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(1)
            .max(1);
        let extra_ignored = Arc::clone(&self.extra_ignored);
        let mut batch: Vec<FileEntry> = Vec::with_capacity(512);
        let mut total = 0usize;
        const MAX_INDEX_FILES: usize = 150_000;

        for root in roots {
            if !root.exists() {
                continue;
            }
            let extra_ref = Arc::clone(&extra_ignored);
            let walker = WalkBuilder::new(root)
                .hidden(true)
                .git_ignore(true)
                .git_global(false)
                .git_exclude(false)
                .max_depth(Some(8))
                .filter_entry(move |e| {
                    if e.file_type().is_some_and(|ft| ft.is_dir())
                        && let Some(name) = e.file_name().to_str()
                    {
                        if IGNORED_DIRS.iter().any(|ig| ig.eq_ignore_ascii_case(name)) {
                            return false;
                        }
                        if let Ok(guard) = extra_ref.read()
                            && guard
                                .iter()
                                .any(|ig| !ig.is_empty() && ig.eq_ignore_ascii_case(name))
                        {
                            return false;
                        }
                    }
                    true
                })
                .build();

            for entry in walker.flatten() {
                if total >= MAX_INDEX_FILES {
                    break;
                }
                if entry.depth() == 0 {
                    continue;
                }
                if let Some(fe) = file_entry_from_path(entry.path()) {
                    batch.push(fe);
                    total += 1;
                    if batch.len() >= 128 {
                        self.upsert_batch(&batch, scan_gen)?;
                        batch.clear();
                        self.indexed_count.store(total, Ordering::Relaxed);
                        std::thread::yield_now();
                    }
                }
            }
        }
        if !batch.is_empty() {
            self.upsert_batch(&batch, scan_gen)?;
        }

        // Prune stale entries not seen during this full scan (V02-05).
        let count = {
            let conn = self.db.lock();
            let _ = conn.execute("DELETE FROM file_index WHERE scan_gen < ?1", [scan_gen]);
            conn.query_row("SELECT COUNT(*) FROM file_index", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(total as i64)
            .max(0) as usize
        };
        self.indexed_count.store(count, Ordering::Relaxed);
        tracing::info!("file index ready with {count} entries (gen {scan_gen})");
        Ok(count)
    }

    fn upsert_batch(&self, entries: &[FileEntry], scan_gen: i64) -> Result<()> {
        let mut conn = self.db.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO file_index(path, name, name_pinyin, name_initials, ext, size, modified_at, is_dir, scan_gen)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(path) DO UPDATE SET
                    name = excluded.name,
                    name_pinyin = excluded.name_pinyin,
                    name_initials = excluded.name_initials,
                    ext = excluded.ext,
                    size = excluded.size,
                    modified_at = excluded.modified_at,
                    is_dir = excluded.is_dir,
                    scan_gen = excluded.scan_gen",
            )?;
            for e in entries {
                let py = to_pinyin_text(&e.name);
                stmt.execute(rusqlite::params![
                    e.path.to_string_lossy().as_ref(),
                    &e.name,
                    &py.full_pinyin,
                    &py.initials,
                    &e.ext,
                    e.size as i64,
                    e.modified_at,
                    if e.is_dir { 1 } else { 0 },
                    scan_gen,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    fn remove_path(&self, path: &Path) {
        let conn = self.db.lock();
        if let Ok(deleted) = conn.execute(
            "DELETE FROM file_index WHERE path = ?1",
            [path.to_string_lossy().as_ref()],
        ) && deleted > 0
        {
            let cur = self.indexed_count.load(Ordering::Relaxed);
            self.indexed_count
                .store(cur.saturating_sub(deleted), Ordering::Relaxed);
        }
    }

    fn start_watcher(&self, roots: &[PathBuf]) -> Result<()> {
        if let Some(prev_stop) = self.watcher_stop.lock().unwrap().take() {
            let _ = prev_stop.send(());
        }
        let (ev_tx, ev_rx) = std::sync::mpsc::channel::<(PathBuf, bool)>();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let extra_for_cb = Arc::clone(&self.extra_ignored);

        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Ok(event) = res else {
                return;
            };
            let is_remove = match event.kind {
                EventKind::Create(_) | EventKind::Modify(_) => false,
                EventKind::Remove(_) => true,
                _ => return,
            };
            for path in event.paths {
                if should_skip_path(&path, &extra_for_cb) {
                    continue;
                }
                let _ = ev_tx.send((path, is_remove));
            }
        })?;

        for root in roots {
            if root.exists() {
                let _ = watcher.watch(root, RecursiveMode::Recursive);
            }
        }

        // 300ms debounced batch worker so massive file bursts never contend on SQLite writes.
        let db = self.db.clone();
        let indexed_count = Arc::clone(&self.indexed_count);
        std::thread::Builder::new()
            .name("suntools-file-debounce".into())
            .spawn(move || {
                use std::collections::HashMap;
                use std::time::Duration;
                let mut pending: HashMap<PathBuf, bool> = HashMap::new();
                loop {
                    if stop_rx.try_recv().is_ok() {
                        break;
                    }
                    let timeout = if pending.is_empty() {
                        Duration::from_millis(500)
                    } else {
                        Duration::from_millis(300)
                    };
                    match ev_rx.recv_timeout(timeout) {
                        Ok((p, rem)) => {
                            pending.insert(p, rem);
                            while let Ok((p2, rem2)) = ev_rx.try_recv() {
                                pending.insert(p2, rem2);
                                if pending.len() >= 1024 {
                                    break;
                                }
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            if !pending.is_empty() {
                                flush_watcher_batch(&db, &indexed_count, &mut pending);
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .ok();

        *self.watcher.lock().unwrap() = Some(watcher);
        *self.watcher_stop.lock().unwrap() = Some(stop_tx);
        Ok(())
    }

    /// Searches files using the best available platform backend.
    pub fn search(&self, raw: &str, max_results: usize, cancel: &AtomicBool) -> Vec<FileEntry> {
        let parsed = parse_file_query(raw);
        if parsed.text.is_empty() && parsed.ext.is_none() {
            return Vec::new();
        }
        if cancel.load(Ordering::Relaxed) {
            return Vec::new();
        }

        // 1. macOS Spotlight (`mdfind`).
        if cfg!(target_os = "macos") {
            let needle = if parsed.text.is_empty() {
                "*"
            } else {
                &parsed.text
            };
            if let Some(mut hits) = suntools_platform::query_spotlight(
                needle,
                parsed.ext.as_deref(),
                max_results,
                cancel,
            ) {
                rank_entries(&parsed.text, &mut hits);
                hits.truncate(max_results);
                return hits;
            }
        }

        // 2. Windows Everything IPC if enabled & running.
        if cfg!(target_os = "windows") && self.use_everything.load(Ordering::Relaxed) {
            let ev_query = match (&parsed.text.is_empty(), &parsed.ext) {
                (false, Some(ext)) => format!("{} *.{}", parsed.text, ext),
                (true, Some(ext)) => format!("*.{ext}"),
                (false, None) => parsed.text.clone(),
                (true, None) => String::new(),
            };
            if !ev_query.is_empty()
                && let Some(mut hits) = suntools_platform::query_everything(&ev_query, max_results)
            {
                rank_entries(&parsed.text, &mut hits);
                hits.truncate(max_results);
                return hits;
            }
        }

        // 3. Built-in SQLite FTS5 / LIKE index.
        let mut hits = self.query_sqlite(&parsed, max_results * 2);
        // Prune vanished entries opportunistically.
        hits.retain(|e| {
            let exists = e.path.exists();
            if !exists {
                self.remove_path(&e.path);
            }
            exists
        });
        rank_entries(&parsed.text, &mut hits);
        hits.truncate(max_results);
        hits
    }

    fn query_sqlite(&self, parsed: &ParsedFileQuery, limit: usize) -> Vec<FileEntry> {
        let reader_owned = self.db.open_reader();
        let locked;
        let conn: &rusqlite::Connection = if let Some(ref r) = reader_owned {
            r
        } else {
            locked = self.db.lock();
            &locked
        };
        let lim = limit.clamp(1, 200) as i64;

        let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<FileEntry> {
            Ok(FileEntry {
                path: PathBuf::from(r.get::<_, String>(0)?),
                name: r.get(1)?,
                ext: r.get(2)?,
                size: r.get::<_, i64>(3)?.max(0) as u64,
                modified_at: r.get(4)?,
                is_dir: r.get::<_, i64>(5)? != 0,
            })
        };

        if parsed.text.is_empty() {
            if let Some(ext) = &parsed.ext
                && let Ok(mut stmt) = conn.prepare(
                    "SELECT path, name, ext, size, modified_at, is_dir
                     FROM file_index WHERE ext = ?1
                     ORDER BY modified_at DESC LIMIT ?2",
                )
                && let Ok(rows) = stmt.query_map(rusqlite::params![ext, lim], map_row)
            {
                return rows.flatten().collect();
            }
            return Vec::new();
        }

        // Split on punctuation (`.`, `-`, `/`, etc.) so dotted/hyphenated names like `Cargo.toml`
        // or `foo-bar` match FTS5's unicode61 tokenizer instead of fusing into one missing token.
        let fts_tokens: Vec<String> = parsed
            .text
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|t| !t.is_empty())
            .map(|t| format!("\"{t}\"*"))
            .collect();

        let mut results = Vec::new();
        if !fts_tokens.is_empty() {
            let fts_query = fts_tokens.join(" AND ");
            let sql = if parsed.ext.is_some() {
                "SELECT f.path, f.name, f.ext, f.size, f.modified_at, f.is_dir
                 FROM file_index_fts fts
                 JOIN file_index f ON f.id = fts.rowid
                 WHERE file_index_fts MATCH ?1 AND f.ext = ?2
                 LIMIT ?3"
            } else {
                "SELECT f.path, f.name, f.ext, f.size, f.modified_at, f.is_dir
                 FROM file_index_fts fts
                 JOIN file_index f ON f.id = fts.rowid
                 WHERE file_index_fts MATCH ?1
                 LIMIT ?2"
            };
            if let Ok(mut stmt) = conn.prepare(sql) {
                let iter = if let Some(ext) = &parsed.ext {
                    stmt.query_map(rusqlite::params![fts_query, ext, lim], map_row)
                } else {
                    stmt.query_map(rusqlite::params![fts_query, lim], map_row)
                };
                if let Ok(rows) = iter {
                    results.extend(rows.flatten());
                }
            }
        }

        if results.len() < limit / 2 {
            let escaped = parsed
                .text
                .to_lowercase()
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            let like = format!("%{escaped}%");
            let sql = if parsed.ext.is_some() {
                "SELECT path, name, ext, size, modified_at, is_dir
                 FROM file_index
                 WHERE (lower(name) LIKE ?1 ESCAPE '\\' OR name_pinyin LIKE ?1 ESCAPE '\\' OR name_initials LIKE ?1 ESCAPE '\\')
                   AND ext = ?2
                 LIMIT ?3"
            } else {
                "SELECT path, name, ext, size, modified_at, is_dir
                 FROM file_index
                 WHERE (lower(name) LIKE ?1 ESCAPE '\\' OR name_pinyin LIKE ?1 ESCAPE '\\' OR name_initials LIKE ?1 ESCAPE '\\')
                 LIMIT ?2"
            };
            if let Ok(mut stmt) = conn.prepare(sql) {
                let iter = if let Some(ext) = &parsed.ext {
                    stmt.query_map(rusqlite::params![like, ext, lim], map_row)
                } else {
                    stmt.query_map(rusqlite::params![like, lim], map_row)
                };
                if let Ok(rows) = iter {
                    for item in rows.flatten() {
                        if !results.iter().any(|r| r.path == item.path) {
                            results.push(item);
                        }
                    }
                }
            }
        }

        results
    }
}

fn flush_watcher_batch(
    db: &Database,
    indexed_count: &AtomicUsize,
    pending: &mut std::collections::HashMap<PathBuf, bool>,
) {
    let mut delta: isize = 0;
    let scan_gen = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(1)
        .max(1);
    let mut conn = db.lock();
    let Ok(tx) = conn.transaction() else {
        pending.clear();
        return;
    };
    {
        let Ok(mut exists_stmt) = tx.prepare_cached("SELECT 1 FROM file_index WHERE path = ?1")
        else {
            pending.clear();
            return;
        };
        let Ok(mut upsert_stmt) = tx.prepare_cached(
            "INSERT INTO file_index(path, name, name_pinyin, name_initials, ext, size, modified_at, is_dir, scan_gen)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(path) DO UPDATE SET
                name = excluded.name,
                name_pinyin = excluded.name_pinyin,
                name_initials = excluded.name_initials,
                ext = excluded.ext,
                size = excluded.size,
                modified_at = excluded.modified_at,
                is_dir = excluded.is_dir,
                scan_gen = excluded.scan_gen",
        ) else {
            pending.clear();
            return;
        };
        let Ok(mut del_stmt) = tx.prepare_cached("DELETE FROM file_index WHERE path = ?1") else {
            pending.clear();
            return;
        };
        for (path, is_remove) in pending.drain() {
            let path_str = path.to_string_lossy();
            if is_remove || !path.exists() {
                if let Ok(n) = del_stmt.execute([path_str.as_ref()]) {
                    delta -= n as isize;
                }
            } else if let Some(fe) = file_entry_from_path(&path) {
                let existed = exists_stmt.exists([path_str.as_ref()]).unwrap_or(false);
                let py = to_pinyin_text(&fe.name);
                if upsert_stmt
                    .execute(rusqlite::params![
                        path_str.as_ref(),
                        &fe.name,
                        &py.full_pinyin,
                        &py.initials,
                        &fe.ext,
                        fe.size as i64,
                        fe.modified_at,
                        if fe.is_dir { 1 } else { 0 },
                        scan_gen,
                    ])
                    .is_ok()
                    && !existed
                {
                    delta += 1;
                }
            }
        }
    }
    if tx.commit().is_ok() && delta != 0 {
        let cur = indexed_count.load(Ordering::Relaxed) as isize;
        indexed_count.store(cur.saturating_add(delta).max(0) as usize, Ordering::Relaxed);
    }
}

fn should_skip_path(path: &Path, extra_ignored: &RwLock<Vec<String>>) -> bool {
    let extra = extra_ignored.read().ok();
    path.components().any(|c| {
        c.as_os_str().to_str().is_some_and(|s| {
            IGNORED_DIRS.iter().any(|ig| ig.eq_ignore_ascii_case(s))
                || extra.as_ref().is_some_and(|list| {
                    list.iter()
                        .any(|ig| !ig.is_empty() && ig.eq_ignore_ascii_case(s))
                })
        })
    })
}

fn file_entry_from_path(path: &Path) -> Option<FileEntry> {
    let meta = std::fs::metadata(path).ok()?;
    let name = path.file_name()?.to_str()?.to_string();
    let is_dir = meta.is_dir();
    let ext = if is_dir {
        String::new()
    } else {
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default()
    };
    let modified_at = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Some(FileEntry {
        path: path.to_path_buf(),
        name,
        ext,
        size: meta.len(),
        modified_at,
        is_dir,
    })
}

fn rank_entries(text: &str, entries: &mut [FileEntry]) {
    if text.is_empty() {
        entries.sort_by_key(|a| std::cmp::Reverse(a.modified_at));
        return;
    }
    let mut scorer = FuzzyScorer::new();
    entries.sort_by(|a, b| {
        let sa = scorer.score_plain(text, &a.name).unwrap_or(0.0);
        let sb = scorer.score_plain(text, &b.name).unwrap_or(0.0);
        sb.partial_cmp(&sa)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.modified_at.cmp(&a.modified_at))
    });
}

/// Exposes file search both as a standalone tool entry and as async-IO inline launcher hits.
pub struct FileSearchProvider {
    manifest: PluginManifest,
    engine: Arc<FileSearchEngine>,
}

impl FileSearchProvider {
    pub fn new(engine: Arc<FileSearchEngine>) -> Self {
        Self {
            manifest: PluginManifest {
                id: "builtin.files".into(),
                name: "文件搜索".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "极速检索本地文件（支持 *.ext 过滤与预览）".into(),
                icon: "folder-search".into(),
                permissions: vec![Permission::FsRead, Permission::ShellOpen],
                features: vec![FeatureDef {
                    code: "files.search".into(),
                    title: "极速文件搜索".into(),
                    explain: "模糊搜索文件名、拼音与扩展名，支持预览与定位".into(),
                    cmds: vec![
                        CmdMatcher::Keyword {
                            value: "file".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "files".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "find".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "search".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "文件".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "搜索".into(),
                        },
                    ],
                }],
            },
            engine,
        }
    }
}

impl ToolProvider for FileSearchProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn is_async_io(&self) -> bool {
        true
    }

    fn query(&self, input: &str, cancel: &AtomicBool) -> Vec<SearchItem> {
        let hits = self.engine.search(input, self.engine.max_results(), cancel);
        hits.into_iter()
            .enumerate()
            .map(|(idx, f)| {
                let path_str = f.path.to_string_lossy().to_string();
                let parent = f
                    .path
                    .parent()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|| path_str.clone());
                SearchItem {
                    id: format!("file:{path_str}"),
                    plugin_id: "builtin.files".into(),
                    feature_code: "files.open".into(),
                    kind: ItemKind::File,
                    title: f.name,
                    subtitle: Some(parent),
                    icon: Some(if f.is_dir { "folder" } else { "file" }.into()),
                    icon_path: None,
                    // Keep file hits below direct tool & exact app hits unless query is specific.
                    score: 520.0 - (idx as f64) * 5.0,
                    inline_result: None,
                    payload: json!({
                        "open": path_str,
                        "path": path_str,
                        "is_dir": f.is_dir,
                    }),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_extension_and_wildcard_filters() {
        let q1 = parse_file_query("report *.pdf");
        assert_eq!(q1.text, "report");
        assert_eq!(q1.ext.as_deref(), Some("pdf"));

        let q2 = parse_file_query("ext:RS main");
        assert_eq!(q2.text, "main");
        assert_eq!(q2.ext.as_deref(), Some("rs"));

        let q3 = parse_file_query("*.md");
        assert_eq!(q3.text, "");
        assert_eq!(q3.ext.as_deref(), Some("md"));
    }

    #[test]
    fn sqlite_index_finds_chinese_and_pinyin() {
        let db = Database::open_in_memory().unwrap();
        let engine = FileSearchEngine::new(db, vec![], false);
        let dir = std::env::temp_dir().join(format!("suntools_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("需求文档.md");
        std::fs::write(&file, "# hello").unwrap();

        engine.rebuild_index(std::slice::from_ref(&dir)).unwrap();
        let hits = engine.query_sqlite(&parse_file_query("xqwd *.md"), 10);
        assert!(hits.iter().any(|h| h.name == "需求文档.md"));

        std::fs::write(dir.join("Cargo.toml"), "[package]").unwrap();
        std::fs::write(dir.join("foo-bar.rs"), "fn main() {}").unwrap();
        std::fs::write(dir.join("100%_report.txt"), "ok").unwrap();
        engine.rebuild_index(std::slice::from_ref(&dir)).unwrap();
        assert!(
            engine
                .query_sqlite(&parse_file_query("Cargo.toml"), 10)
                .iter()
                .any(|h| h.name == "Cargo.toml")
        );
        assert!(
            engine
                .query_sqlite(&parse_file_query("foo-bar"), 10)
                .iter()
                .any(|h| h.name == "foo-bar.rs")
        );
        assert!(
            engine
                .query_sqlite(&parse_file_query("100%"), 10)
                .iter()
                .any(|h| h.name == "100%_report.txt")
        );

        let _ = std::fs::remove_file(dir.join("foo-bar.rs"));
        engine.rebuild_index(std::slice::from_ref(&dir)).unwrap();
        assert!(
            !engine
                .query_sqlite(&parse_file_query("foo-bar"), 10)
                .iter()
                .any(|h| h.name == "foo-bar.rs")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
