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
const MAX_USAGE_ENTRIES: usize = 2000;
const MAX_FLUSH_RETRIES: u32 = 5;
const MAX_BACKOFF: Duration = Duration::from_secs(60);

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct UsageEntry {
    count: u64,
    last_used_at: i64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Usage {
    schema_version: u32,
    entries: BTreeMap<String, UsageEntry>,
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

fn prune_entries(
    map: &mut HashMap<String, UsageEntry>,
    now_ts: i64,
    max_entries: usize,
    keep_key: Option<&str>,
) {
    if map.len() <= max_entries {
        return;
    }
    if map.len() == max_entries + 1 {
        let victim = map
            .iter()
            .filter(|(k, _)| keep_key.is_none_or(|keep| k.as_str() != keep))
            .min_by(|(ka, ea), (kb, eb)| {
                decay_score(**ea, now_ts)
                    .total_cmp(&decay_score(**eb, now_ts))
                    .then_with(|| ea.last_used_at.cmp(&eb.last_used_at))
                    .then_with(|| ka.cmp(kb))
            })
            .map(|(k, _)| k.clone());
        if let Some(victim) = victim {
            map.remove(&victim);
        }
        return;
    }

    let excess = map.len() - max_entries;
    let mut ranked: Vec<(String, f64, i64)> = map
        .iter()
        .filter(|(k, _)| keep_key.is_none_or(|keep| k.as_str() != keep))
        .map(|(k, &e)| (k.clone(), decay_score(e, now_ts), e.last_used_at))
        .collect();
    ranked.sort_by(|a, b| {
        a.1.total_cmp(&b.1)
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.0.cmp(&b.0))
    });
    for (key, _, _) in ranked.into_iter().take(excess) {
        map.remove(&key);
    }
}

struct Shared {
    store: JsonStore,
    /// Single source of truth for O(1) frecency reads and atomic writes; serialized as a
    /// `BTreeMap` on disk to keep deterministic key ordering without dual-lock drift.
    entries: RwLock<Arc<HashMap<String, UsageEntry>>>,
    dirty: AtomicBool,
    writing: Mutex<()>,
}

impl Shared {
    fn flush(&self) -> Result<()> {
        let _guard = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let snapshot = Arc::clone(&self.entries.read().unwrap_or_else(|e| e.into_inner()));
        let ordered: BTreeMap<String, UsageEntry> =
            snapshot.iter().map(|(k, &v)| (k.clone(), v)).collect();
        let disk = Usage {
            schema_version: SCHEMA_VERSION,
            entries: ordered,
        };
        let result = self.store.save(USAGE, &disk);
        if result.is_err() {
            self.dirty.store(true, Ordering::Release);
        }
        result
    }

    fn writer(&self, rx: &mpsc::Receiver<()>, interval: Duration) {
        while rx.recv().is_ok() {
            // One deadline per burst. Repeated clicks never postpone the flush.
            let mut delay = interval;
            let mut failures = 0u32;
            loop {
                let deadline = Instant::now() + delay;
                while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                    match rx.recv_timeout(left) {
                        Ok(()) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                    }
                }
                match self.flush() {
                    Ok(()) => break,
                    Err(err) => {
                        failures += 1;
                        if failures >= MAX_FLUSH_RETRIES {
                            tracing::warn!(
                                "usage save failed {failures} times, pausing retries until next update: {err:#}"
                            );
                            break;
                        }
                        delay = delay.saturating_mul(2).min(MAX_BACKOFF);
                        tracing::warn!(
                            "usage save failed (attempt {failures}/{MAX_FLUSH_RETRIES}), retrying in {delay:?}: {err:#}"
                        );
                    }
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
        "smart:builtin.cron" => return Cow::Borrowed("feat:builtin.cron:cron.main"),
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
    const AGGREGATED_KEYS: [&str; 6] = [
        "smart:url",
        "qr:url",
        "qr:text",
        "inline:calc",
        "inline:ts",
        "inline:cron",
    ];
    if let Some(key) = AGGREGATED_KEYS.into_iter().find(|key| {
        id.strip_prefix(key)
            .is_some_and(|suffix| suffix.starts_with(':'))
    }) {
        return Cow::Borrowed(key);
    }
    Cow::Borrowed(id)
}

fn decay_score(entry: UsageEntry, now_ts: i64) -> f64 {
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
        let mut entries: HashMap<String, UsageEntry> = usage.entries.into_iter().collect();
        if entries.len() > MAX_USAGE_ENTRIES {
            prune_entries(&mut entries, now_unix_secs(), MAX_USAGE_ENTRIES, None);
        }
        let shared = Arc::new(Shared {
            store,
            entries: RwLock::new(Arc::new(entries)),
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
        {
            let mut guard = self
                .shared
                .entries
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let map = Arc::make_mut(&mut guard);
            map.entry(key.clone())
                .and_modify(|entry| {
                    entry.count = entry.count.saturating_add(1);
                    entry.last_used_at = entry.last_used_at.max(now_ts);
                })
                .or_insert(UsageEntry {
                    count: 1,
                    last_used_at: now_ts,
                });
            if map.len() > MAX_USAGE_ENTRIES {
                prune_entries(map, now_ts, MAX_USAGE_ENTRIES, Some(&key));
            }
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
                .entries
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
        let guard = self
            .shared
            .entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let key = usage_key(item_id);
        let Some(&entry) = guard.get(key.as_ref()) else {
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

    #[test]
    fn concurrent_updates_never_regress_and_capacity_evicts_oldest_lowest_score() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(FrecencyStore::load(JsonStore::open(dir.path()).unwrap()).unwrap());
        std::thread::scope(|s| {
            for _ in 0..8 {
                let st = Arc::clone(&store);
                s.spawn(move || {
                    for i in 0..50 {
                        st.record_use_at("app:hot", 1_700_000_000 + i);
                    }
                });
            }
        });
        let guard = store.shared.entries.read().unwrap();
        assert_eq!(guard.get("app:hot").unwrap().count, 400);
        drop(guard);

        // Exceed MAX_USAGE_ENTRIES and verify oldest entries are evicted while hot/recent remain.
        let now = 1_700_100_000;
        store.record_use_at("app:ancient", now - 365 * 86400);
        for i in 0..MAX_USAGE_ENTRIES {
            store.record_use_at(&format!("app:item:{i:04}"), now);
        }
        let guard = store.shared.entries.read().unwrap();
        assert_eq!(guard.len(), MAX_USAGE_ENTRIES);
        assert!(!guard.contains_key("app:ancient"));
        assert!(guard.contains_key("app:hot"));
    }

    #[test]
    fn writer_backs_off_and_stops_retrying_after_limit_on_persistent_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = FrecencyStore::with_interval(
            JsonStore::open(dir.path()).unwrap(),
            Duration::from_millis(2),
        )
        .unwrap();
        // Replace usage.json with a directory so persist always fails.
        let path = dir.path().join(USAGE);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();

        store.record_use_at("app:fail", 100);
        // After bounded retries (2 + 4 + 8 + 16 + 32 ms), writer should pause cleanly and drop promptly.
        std::thread::sleep(Duration::from_millis(120));
        drop(store);
    }
}
