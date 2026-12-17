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

/// Computes time-decayed frecency boosts and persists usage counts in SQLite.
pub struct FrecencyStore {
    db: Database,
    cache: RwLock<HashMap<String, Entry>>,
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
        Ok(Self {
            db,
            cache: RwLock::new(map),
        })
    }

    pub fn record_use(&self, item_id: &str) {
        self.record_use_at(item_id, Utc::now().timestamp());
    }

    pub fn record_use_at(&self, item_id: &str, now_ts: i64) {
        if let Ok(mut guard) = self.cache.write() {
            let entry = guard.entry(item_id.to_string()).or_insert(Entry {
                count: 0,
                last_used_at: now_ts,
            });
            entry.count = entry.count.saturating_add(1);
            entry.last_used_at = now_ts;
        }
        let conn = self.db.lock();
        let _ = conn.execute(
            "INSERT INTO frecency(item_id, count, last_used_at) VALUES (?1, 1, ?2)
             ON CONFLICT(item_id) DO UPDATE SET count = count + 1, last_used_at = excluded.last_used_at",
            rusqlite::params![item_id, now_ts],
        );
    }

    /// Returns a bounded additive score bonus in `[0.0, 260.0]`.
    pub fn bonus(&self, item_id: &str) -> f64 {
        self.bonus_at(item_id, Utc::now().timestamp())
    }

    pub fn bonus_at(&self, item_id: &str, now_ts: i64) -> f64 {
        let Ok(guard) = self.cache.read() else {
            return 0.0;
        };
        let Some(entry) = guard.get(item_id) else {
            return 0.0;
        };
        let age_hours = ((now_ts - entry.last_used_at).max(0) as f64) / 3600.0;
        // Exponential half-life of ~72 hours.
        let recency = (-age_hours / 72.0 * std::f64::consts::LN_2).exp();
        let freq = ((entry.count as f64) + 1.0).ln();
        ((recency * 120.0) + (freq * 35.0)).min(260.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
