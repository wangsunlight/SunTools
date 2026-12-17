use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

const SCHEMA_V1: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 3000;

CREATE TABLE IF NOT EXISTS schema_meta (
    version INTEGER PRIMARY KEY
);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS frecency (
    item_id TEXT PRIMARY KEY,
    count INTEGER NOT NULL DEFAULT 0,
    last_used_at INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS file_index (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    name_pinyin TEXT NOT NULL DEFAULT '',
    name_initials TEXT NOT NULL DEFAULT '',
    ext TEXT NOT NULL DEFAULT '',
    size INTEGER NOT NULL DEFAULT 0,
    modified_at INTEGER NOT NULL DEFAULT 0,
    is_dir INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_file_index_ext ON file_index(ext);
CREATE INDEX IF NOT EXISTS idx_file_index_name ON file_index(name);

CREATE VIRTUAL TABLE IF NOT EXISTS file_index_fts USING fts5(
    name,
    name_pinyin,
    name_initials,
    path,
    content='file_index',
    content_rowid='id',
    tokenize='unicode61 remove_diacritics 1'
);

CREATE TRIGGER IF NOT EXISTS file_index_ai AFTER INSERT ON file_index BEGIN
    INSERT INTO file_index_fts(rowid, name, name_pinyin, name_initials, path)
    VALUES (new.id, new.name, new.name_pinyin, new.name_initials, new.path);
END;

CREATE TRIGGER IF NOT EXISTS file_index_ad AFTER DELETE ON file_index BEGIN
    INSERT INTO file_index_fts(file_index_fts, rowid, name, name_pinyin, name_initials, path)
    VALUES ('delete', old.id, old.name, old.name_pinyin, old.name_initials, old.path);
END;

CREATE TRIGGER IF NOT EXISTS file_index_au AFTER UPDATE ON file_index BEGIN
    INSERT INTO file_index_fts(file_index_fts, rowid, name, name_pinyin, name_initials, path)
    VALUES ('delete', old.id, old.name, old.name_pinyin, old.name_initials, old.path);
    INSERT INTO file_index_fts(rowid, name, name_pinyin, name_initials, path)
    VALUES (new.id, new.name, new.name_pinyin, new.name_initials, new.path);
END;
"#;

/// Thread-safe handle around the local SQLite database (WAL mode).
#[derive(Clone)]
pub struct Database {
    path: Option<PathBuf>,
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    /// Opens or creates a SQLite database on disk and runs idempotent migrations.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("failed to open sqlite db at {}", path.display()))?;
        let db = Self {
            path: Some(path.to_path_buf()),
            conn: Arc::new(Mutex::new(conn)),
        };
        db.migrate()?;
        Ok(db)
    }

    /// Opens an in-memory SQLite database (useful for unit tests).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self {
            path: None,
            conn: Arc::new(Mutex::new(conn)),
        };
        db.migrate()?;
        Ok(db)
    }

    /// Opens a dedicated read-only WAL connection for concurrent background searches
    /// without contending on the writer mutex (returns `None` for in-memory test DBs).
    pub fn open_reader(&self) -> Option<Connection> {
        let path = self.path.as_ref()?;
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?;
        let _ = conn.busy_timeout(std::time::Duration::from_millis(1500));
        Some(conn)
    }

    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().expect("sqlite mutex poisoned")
    }

    fn migrate(&self) -> Result<()> {
        let conn = self.lock();
        conn.execute_batch(SCHEMA_V1)?;
        let current: i64 = conn
            .query_row("SELECT MAX(version) FROM schema_meta", [], |r| r.get(0))
            .optional()?
            .flatten()
            .unwrap_or(0);
        if current < 1 {
            conn.execute("INSERT OR IGNORE INTO schema_meta(version) VALUES (1)", [])?;
        }
        if current < 2 {
            // Track rebuild generation so stale entries deleted from disk are pruned after a full scan.
            let _ = conn.execute(
                "ALTER TABLE file_index ADD COLUMN scan_gen INTEGER NOT NULL DEFAULT 0",
                [],
            );
            conn.execute(
                "CREATE INDEX IF NOT EXISTS idx_file_index_scan_gen ON file_index(scan_gen)",
                [],
            )?;
            conn.execute("INSERT OR IGNORE INTO schema_meta(version) VALUES (2)", [])?;
        }
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.lock();
        let val = conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(val)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_are_idempotent() {
        let db = Database::open_in_memory().unwrap();
        db.migrate().unwrap();
        db.migrate().unwrap();
        db.set_setting("k", "v1").unwrap();
        assert_eq!(db.get_setting("k").unwrap().as_deref(), Some("v1"));
        db.set_setting("k", "v2").unwrap();
        assert_eq!(db.get_setting("k").unwrap().as_deref(), Some("v2"));
    }
}
