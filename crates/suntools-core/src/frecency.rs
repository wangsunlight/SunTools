use crate::Database;
use anyhow::Result;
use chrono::Utc;
use std::collections::HashMap;
use std::sync::RwLock;

#[derive(Debug, Clone, Copy)]
struct Entry {
    count: u64,
    last_used_at: i64,
}

/// Computes time-decayed frecency boosts and persists usage counts in SQLite
/// via a non-blocking background writer so clicks never stall the UI thread.
pub struct FrecencyStore {
    cache: RwLock<HashMap<String, Entry>>,
    writer_tx: std::sync::mpsc::Sender<(String, i64)>,
}

/// Dynamic results share a counter so their contents stay out of usage history.
fn usage_key(id: &str) -> &str {
    const AGGREGATED_KEYS: [&str; 5] =
        ["smart:url", "qr:url", "qr:text", "inline:calc", "inline:ts"];
    AGGREGATED_KEYS
        .into_iter()
        .find(|key| {
            id.strip_prefix(key)
                .is_some_and(|suffix| suffix.starts_with(':'))
        })
        .unwrap_or(id)
}

impl FrecencyStore {
    pub fn load(db: Database) -> Result<Self> {
        let mut map = HashMap::new();
        {
            let conn = db.lock();
            let mut stmt = conn.prepare("SELECT item_id, count, last_used_at FROM frecency")?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?.max(0) as u64,
                    r.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows.flatten() {
                map.insert(
                    row.0,
                    Entry {
                        count: row.1,
                        last_used_at: row.2,
                    },
                );
            }
        }
        let (tx, rx) = std::sync::mpsc::channel::<(String, i64)>();
        std::thread::Builder::new()
            .name("suntools-frecency-writer".into())
            .spawn(move || {
                while let Ok((item_id, now_ts)) = rx.recv() {
                    let conn = db.lock();
                    let _ = conn.execute(
                        "INSERT INTO frecency(item_id, count, last_used_at) VALUES (?1, 1, ?2)
                         ON CONFLICT(item_id) DO UPDATE SET count = count + 1, last_used_at = excluded.last_used_at",
                        rusqlite::params![item_id, now_ts],
                    );
                }
            })
            .ok();
        Ok(Self {
            cache: RwLock::new(map),
            writer_tx: tx,
        })
    }

    pub fn record_use(&self, item_id: &str) {
        self.record_use_at(item_id, Utc::now().timestamp());
    }

    pub fn record_use_at(&self, item_id: &str, now_ts: i64) {
        let item_id = usage_key(item_id);
        if let Ok(mut guard) = self.cache.write() {
            let entry = guard.entry(item_id.to_string()).or_insert(Entry {
                count: 0,
                last_used_at: now_ts,
            });
            entry.count = entry.count.saturating_add(1);
            entry.last_used_at = now_ts;
        }
        let _ = self.writer_tx.send((item_id.to_string(), now_ts));
    }

    /// Returns a bounded additive score bonus in `[0.0, 260.0]`.
    pub fn bonus(&self, item_id: &str) -> f64 {
        self.bonus_at(item_id, Utc::now().timestamp())
    }

    pub fn bonus_at(&self, item_id: &str, now_ts: i64) -> f64 {
        let Ok(guard) = self.cache.read() else {
            return 0.0;
        };
        let Some(entry) = guard.get(usage_key(item_id)) else {
            return 0.0;
        };
        let age_hours = ((now_ts - entry.last_used_at).max(0) as f64) / 3600.0;
        // Exponential half-life of ~72 hours.
        let recency = (-age_hours / 72.0 * std::f64::consts::LN_2).exp();
        let freq = ((entry.count as f64) + 1.0).ln();
        ((recency * 120.0) + (freq * 35.0)).min(260.0)
    }

    /// Returns up to `limit` item IDs ranked highest by current time-decayed frecency score.
    pub fn top_ids(&self, limit: usize) -> Vec<String> {
        self.top_filtered(limit, |_| true)
    }

    pub fn top_home_ids(&self, limit: usize) -> Vec<String> {
        self.top_filtered(limit, |id| {
            id.starts_with("app:") || id.starts_with("feat:")
        })
    }

    fn top_filtered(&self, limit: usize, include: impl Fn(&str) -> bool) -> Vec<String> {
        if limit == 0 {
            return Vec::new();
        }
        let now_ts = Utc::now().timestamp();
        let Ok(guard) = self.cache.read() else {
            return Vec::new();
        };
        let mut scored: Vec<(&String, f64, i64)> = guard
            .iter()
            .filter(|(id, e)| e.count > 0 && include(id))
            .map(|(id, e)| {
                let age_hours = ((now_ts - e.last_used_at).max(0) as f64) / 3600.0;
                let recency = (-age_hours / 72.0 * std::f64::consts::LN_2).exp();
                let freq = ((e.count as f64) + 1.0).ln();
                (
                    id,
                    ((recency * 120.0) + (freq * 35.0)).min(260.0),
                    e.last_used_at,
                )
            })
            .collect();
        scored.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.0.cmp(b.0))
        });
        scored
            .into_iter()
            .take(limit)
            .map(|(id, _, _)| id.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_payloads_do_not_enter_usage_keys_or_crowd_out_home() {
        let store = FrecencyStore::load(Database::open_in_memory().unwrap()).unwrap();
        store.record_use_at("app:editor", 1);
        for id in [
            "smart:url:secret",
            "qr:url:secret",
            "qr:text:secret",
            "inline:calc:secret",
            "inline:ts:secret",
        ] {
            store.record_use(id);
            assert!(store.bonus(id) > 0.);
        }
        assert!(store.top_ids(10).iter().all(|id| !id.contains("secret")));
        assert_eq!(store.top_home_ids(1), ["app:editor"]);
    }
    #[test]
    fn frecency_favors_recent_and_frequent_items() {
        let db = Database::open_in_memory().unwrap();
        let store = FrecencyStore::load(db).unwrap();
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
}
