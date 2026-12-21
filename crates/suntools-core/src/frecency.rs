use crate::storage::{JsonStore, USAGE};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const FLUSH_INTERVAL: Duration = Duration::from_secs(2);
const SCHEMA_VERSION: u32 = 1;

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Entry {
    count: u64,
    last_used_at: i64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Usage {
    schema_version: u32,
    entries: BTreeMap<String, Entry>,
}

impl Default for Usage {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            entries: BTreeMap::new(),
        }
    }
}

impl Usage {
    fn record(&mut self, item_id: &str, last_used_at: i64) {
        let key = usage_key(item_id).into_owned();
        self.entries
            .entry(key)
            .and_modify(|entry| {
                entry.count = entry.count.saturating_add(1);
                entry.last_used_at = entry.last_used_at.max(last_used_at);
            })
            .or_insert(Entry {
                count: 1,
                last_used_at,
            });
    }

    fn load(store: &JsonStore) -> Result<Self> {
        if let Some(raw) = store.load(USAGE)? {
            let saved: Self = serde_json::from_slice(&raw)?;
            anyhow::ensure!(saved.schema_version == SCHEMA_VERSION, "使用记录版本不兼容");
            return Ok(saved);
        }
        let usage = Self::default();
        store.save(USAGE, &usage)?;
        Ok(usage)
    }
}

struct Shared {
    store: JsonStore,
    cache: RwLock<Arc<Usage>>,
    /// O(1) hash mirror of `cache.entries` for zero-tree-walk frecency lookup on every keystroke.
    fast_index: RwLock<Arc<HashMap<String, Entry>>>,
    dirty: AtomicBool,
    writing: Mutex<()>,
}

impl Shared {
    fn flush(&self) -> Result<()> {
        let _guard = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let snapshot = self.cache.read().unwrap_or_else(|e| e.into_inner()).clone();
        let result = self.store.save(USAGE, snapshot.as_ref());
        if result.is_err() {
            self.dirty.store(true, Ordering::Release);
        }
        result
    }

    fn writer(&self, rx: &mpsc::Receiver<()>, interval: Duration) {
        while rx.recv().is_ok() {
            // One deadline per burst. Repeated clicks never postpone the flush.
            loop {
                let deadline = Instant::now() + interval;
                while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                    match rx.recv_timeout(left) {
                        Ok(()) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                    }
                }
                match self.flush() {
                    Ok(()) => break,
                    Err(err) => tracing::warn!("usage save failed, retrying: {err:#}"),
                }
            }
        }
    }
}

pub struct FrecencyStore {
    shared: Arc<Shared>,
    wake: Option<mpsc::SyncSender<()>>,
    writer: Option<JoinHandle<()>>,
}

/// Normalizes dynamic, smart-match, and tool-pin IDs onto stable frecency keys.
fn usage_key(id: &str) -> Cow<'_, str> {
    match id {
        "smart:builtin.json" => return Cow::Borrowed("feat:builtin.json:json.format"),
        "smart:builtin.crypto.jwt" => return Cow::Borrowed("feat:builtin.crypto:crypto.jwt"),
        _ => {}
    }
    if id.starts_with("tool:")
        && let Some(spec) = suntools_plugin::builtin::pinned(id)
    {
        return Cow::Owned(spec.feature_id());
    }
    if let Some((plugin_id, feature_code)) = suntools_plugin::parse_plugin_pin(id) {
        return Cow::Owned(format!("feat:{plugin_id}:{feature_code}"));
    }
    const AGGREGATED_KEYS: [&str; 5] =
        ["smart:url", "qr:url", "qr:text", "inline:calc", "inline:ts"];
    if let Some(key) = AGGREGATED_KEYS.into_iter().find(|key| {
        id.strip_prefix(key)
            .is_some_and(|suffix| suffix.starts_with(':'))
    }) {
        return Cow::Borrowed(key);
    }
    Cow::Borrowed(id)
}

fn decay_score(entry: Entry, now_ts: i64) -> f64 {
    let age_hours = ((now_ts.saturating_sub(entry.last_used_at)).max(0) as f64) / 3600.0;
    // Exponential half-life of ~72 hours.
    let recency = (-age_hours / 72.0 * std::f64::consts::LN_2).exp();
    let freq = ((entry.count as f64) + 1.0).ln();
    ((recency * 120.0) + (freq * 35.0)).min(260.0)
}

impl FrecencyStore {
    pub(crate) fn load(store: JsonStore) -> Result<Self> {
        Self::with_interval(store, FLUSH_INTERVAL)
    }

    fn with_interval(store: JsonStore, interval: Duration) -> Result<Self> {
        let loaded = Usage::load(&store);
        let writable = loaded.is_ok();
        let usage = loaded.unwrap_or_else(|err| {
            tracing::warn!("keeping usage in memory to protect original file: {err:#}");
            Usage::default()
        });
        let fast_map: HashMap<String, Entry> =
            usage.entries.iter().map(|(k, &v)| (k.clone(), v)).collect();
        let shared = Arc::new(Shared {
            store,
            cache: RwLock::new(Arc::new(usage)),
            fast_index: RwLock::new(Arc::new(fast_map)),
            dirty: AtomicBool::new(false),
            writing: Mutex::new(()),
        });
        let (wake, writer) = if writable {
            let (tx, rx) = mpsc::sync_channel(1);
            let state = Arc::clone(&shared);
            let writer = std::thread::Builder::new()
                .name("suntools-usage".into())
                .spawn(move || state.writer(&rx, interval))?;
            (Some(tx), Some(writer))
        } else {
            (None, None)
        };
        Ok(Self {
            shared,
            wake,
            writer,
        })
    }

    pub fn flush(&self) -> Result<()> {
        self.shared.flush()
    }

    pub fn record_use(&self, item_id: &str) {
        self.record_use_at(item_id, now_unix_secs());
    }

    pub fn record_use_at(&self, item_id: &str, now_ts: i64) {
        if item_id.starts_with("file:") {
            return;
        }
        let key = usage_key(item_id).into_owned();
        let updated_entry = {
            let mut cache = self.shared.cache.write().unwrap_or_else(|e| e.into_inner());
            let usage = Arc::make_mut(&mut cache);
            usage.record(item_id, now_ts);
            usage.entries.get(&key).copied()
        };
        if let Some(entry) = updated_entry {
            let mut fast = self
                .shared
                .fast_index
                .write()
                .unwrap_or_else(|e| e.into_inner());
            Arc::make_mut(&mut fast).insert(key, entry);
        }
        if let Some(wake) = &self.wake {
            self.shared.dirty.store(true, Ordering::Release);
            let _ = wake.try_send(());
        }
    }

    /// Clone only the O(1) hash map handle. Providers never run while the usage lock is held.
    pub(crate) fn bonuses(&self) -> impl Fn(&str) -> f64 + use<> {
        let now = now_unix_secs();
        let snapshot = Arc::clone(
            &self
                .shared
                .fast_index
                .read()
                .unwrap_or_else(|e| e.into_inner()),
        );
        move |id| {
            if snapshot.is_empty() {
                return 0.;
            }
            snapshot
                .get(usage_key(id).as_ref())
                .map_or(0., |&entry| decay_score(entry, now))
        }
    }

    #[cfg(test)]
    pub fn bonus_at(&self, item_id: &str, now_ts: i64) -> f64 {
        let guard = self.shared.cache.read().unwrap_or_else(|e| e.into_inner());
        let key = usage_key(item_id);
        let Some(&entry) = guard.entries.get(key.as_ref()) else {
            return 0.0;
        };
        decay_score(entry, now_ts)
    }
}

impl Drop for FrecencyStore {
    fn drop(&mut self) {
        self.wake.take();
        if let Some(handle) = self.writer.take() {
            let _ = handle.join();
        }
        if let Err(err) = self.flush() {
            tracing::warn!("could not flush usage on exit: {err:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduled_flush_saves_a_burst_to_one_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = FrecencyStore::with_interval(
            JsonStore::open(dir.path()).unwrap(),
            Duration::from_millis(20),
        )
        .unwrap();
        for _ in 0..5 {
            store.record_use_at("app:editor", 23);
        }
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let usage: Usage =
                serde_json::from_slice(&std::fs::read(dir.path().join(USAGE)).unwrap()).unwrap();
            if usage
                .entries
                .get("app:editor")
                .is_some_and(|e| e.count == 5)
            {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(store);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn unreadable_or_incompatible_usage_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(USAGE);
        for raw in [r#"{"schema_version":42,"entries":{}}"#, "{broken"] {
            std::fs::write(&path, raw).unwrap();
            let store = FrecencyStore::load(JsonStore::open(dir.path()).unwrap()).unwrap();
            store.record_use("demo");
            drop(store);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn dynamic_payloads_do_not_enter_usage_keys() {
        let dir = tempfile::tempdir().unwrap();
        let store = FrecencyStore::load(JsonStore::open(dir.path()).unwrap()).unwrap();
        store.record_use_at("app:editor", 1);
        for id in [
            "smart:url:secret",
            "qr:url:secret",
            "qr:text:secret",
            "inline:calc:secret",
            "inline:ts:secret",
        ] {
            store.record_use(id);
            assert!(store.bonus_at(id, now_unix_secs()) > 0.);
        }
        store.flush().unwrap();
        let raw = std::fs::read_to_string(dir.path().join(USAGE)).unwrap();
        assert!(!raw.contains("secret"));
        assert!(raw.contains("app:editor"));
    }

    #[test]
    fn frecency_favors_recent_and_frequent_items() {
        let dir = tempfile::tempdir().unwrap();
        let storage = JsonStore::open(dir.path()).unwrap();
        let store = FrecencyStore::load(storage).unwrap();
        let now = 1_700_000_000;

        store.record_use_at("old", now - 30 * 86400);
        store.record_use_at("recent", now - 60);
        for _ in 0..5 {
            store.record_use_at("frequent", now - 30);
        }

        let b_old = store.bonus_at("old", now);
        let b_recent = store.bonus_at("recent", now);
        let b_freq = store.bonus_at("frequent", now);

        assert!(b_recent > b_old);
        assert!(b_freq > b_recent);
        assert_eq!(store.bonus_at("unknown", now), 0.0);
    }

    #[test]
    fn drop_flushes_pending_writes_without_file_history() {
        let dir = tempfile::tempdir().unwrap();
        let storage = JsonStore::open(dir.path()).unwrap();
        {
            let store = FrecencyStore::load(storage.clone()).unwrap();
            store.record_use_at("file:/tmp/private.txt", 1_700_000_000);
            store.record_use_at("smart:builtin.json", 1_700_001_000);
            store.record_use_at("smart:builtin.crypto.jwt", 1_700_001_001);
            store.record_use_at("tool:json", 1_700_001_002);
        }

        let reloaded = FrecencyStore::load(storage).unwrap();
        let raw = std::fs::read_to_string(dir.path().join(USAGE)).unwrap();
        assert!(!raw.contains("private.txt"));
        assert!(reloaded.bonus_at("feat:builtin.json:json.format", 1_700_001_010) > 0.0);
        assert!(reloaded.bonus_at("feat:builtin.crypto:crypto.jwt", 1_700_001_010) > 0.0);
        assert!(reloaded.bonus_at("smart:builtin.json", 1_700_001_010) > 0.0);
    }
}
