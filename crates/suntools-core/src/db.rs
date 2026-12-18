use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

const SCHEMA: &str = r#"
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
    is_dir INTEGER NOT NULL DEFAULT 0,
    scan_gen INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_file_index_ext ON file_index(ext);
CREATE INDEX IF NOT EXISTS idx_file_index_name ON file_index(name);
CREATE INDEX IF NOT EXISTS idx_file_index_scan_gen ON file_index(scan_gen);

CREATE VIRTUAL TABLE IF NOT EXISTS file_index_fts USING fts5(
    name,
    name_pinyin,
    name_initials,
    path,
    content='file_index',
    content_rowid='id',
    tokenize='unicode61 remove_diacritics 1'
);

CREATE VIRTUAL TABLE IF NOT EXISTS file_substrings USING fts5(
    name,
    name_pinyin,
    name_initials,
    content='file_index',
    content_rowid='id',
    tokenize='trigram'
);

CREATE TRIGGER IF NOT EXISTS file_index_ai AFTER INSERT ON file_index BEGIN
    INSERT INTO file_index_fts(rowid, name, name_pinyin, name_initials, path)
    VALUES (new.id, new.name, new.name_pinyin, new.name_initials, new.path);
    INSERT INTO file_substrings(rowid, name, name_pinyin, name_initials)
    VALUES (new.id, new.name, new.name_pinyin, new.name_initials);
END;

CREATE TRIGGER IF NOT EXISTS file_index_ad AFTER DELETE ON file_index BEGIN
    INSERT INTO file_index_fts(file_index_fts, rowid, name, name_pinyin, name_initials, path)
    VALUES ('delete', old.id, old.name, old.name_pinyin, old.name_initials, old.path);
    INSERT INTO file_substrings(file_substrings, rowid, name, name_pinyin, name_initials)
    VALUES ('delete', old.id, old.name, old.name_pinyin, old.name_initials);
END;

-- Updating only a file's scan generation or metadata leaves both indexes intact.
CREATE TRIGGER IF NOT EXISTS file_index_au AFTER UPDATE ON file_index
WHEN old.name != new.name OR old.name_pinyin != new.name_pinyin
  OR old.name_initials != new.name_initials OR old.path != new.path BEGIN
    INSERT INTO file_index_fts(file_index_fts, rowid, name, name_pinyin, name_initials, path)
    VALUES ('delete', old.id, old.name, old.name_pinyin, old.name_initials, old.path);
    INSERT INTO file_substrings(file_substrings, rowid, name, name_pinyin, name_initials)
    VALUES ('delete', old.id, old.name, old.name_pinyin, old.name_initials);
    INSERT INTO file_index_fts(rowid, name, name_pinyin, name_initials, path)
    VALUES (new.id, new.name, new.name_pinyin, new.name_initials, new.path);
    INSERT INTO file_substrings(rowid, name, name_pinyin, name_initials)
    VALUES (new.id, new.name, new.name_pinyin, new.name_initials);
END;
"#;

/// Thread-safe handle around the local SQLite database (WAL mode).
#[derive(Clone)]
pub struct Database {
    path: Option<PathBuf>,
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("failed to open sqlite db at {}", path.display()))?;
        Self::initialize(conn, Some(path.to_path_buf()))
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::initialize(Connection::open_in_memory()?, None)
    }

    fn initialize(mut conn: Connection, path: Option<PathBuf>) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA busy_timeout = 3000;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;",
        )?;
        let tx = conn.transaction()?;
        tx.execute_batch(SCHEMA)?;
        tx.commit()?;
        Ok(Self {
            path,
            conn: Arc::new(Mutex::new(conn)),
        })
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
    fn initializing_again_keeps_settings_and_usage_unchanged() {
        let db = Database::open_in_memory().unwrap();
        db.set_setting("k", "v1").unwrap();
        {
            let conn = db.lock();
            conn.execute("INSERT INTO frecency VALUES ('app:editor', 3, 100)", [])
                .unwrap();
            let before = conn.total_changes();
            conn.execute_batch(SCHEMA).unwrap();
            assert_eq!(conn.total_changes(), before);
        }
        assert_eq!(db.get_setting("k").unwrap().as_deref(), Some("v1"));
        db.set_setting("k", "v2").unwrap();
        assert_eq!(db.get_setting("k").unwrap().as_deref(), Some("v2"));
    }

    #[test]
    fn fresh_database_keeps_both_search_indexes_in_sync() {
        let db = Database::open_in_memory().unwrap();
        let conn = db.lock();
        let hits = |word: &str| {
            conn.query_row(
                "SELECT (SELECT count(*) FROM file_index_fts WHERE file_index_fts MATCH ?1),
                        (SELECT count(*) FROM file_substrings WHERE file_substrings MATCH ?1)",
                [word],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
            )
            .unwrap()
        };
        conn.execute(
            "INSERT INTO file_index(path, name) VALUES ('one.txt', 'alpha')",
            [],
        )
        .unwrap();
        assert_eq!(hits("alpha"), (1, 1));
        assert_eq!(hits("lph"), (0, 1));
        conn.execute("UPDATE file_index SET scan_gen = 1 WHERE scan_gen = 0", [])
            .unwrap();
        assert_eq!(hits("alpha"), (1, 1));
        conn.execute(
            "UPDATE file_index SET name = 'bravo' WHERE scan_gen = 1",
            [],
        )
        .unwrap();
        assert_eq!(hits("alpha"), (0, 0));
        assert_eq!(hits("bravo"), (1, 1));
        conn.execute("DELETE FROM file_index WHERE scan_gen = 1", [])
            .unwrap();
        assert_eq!(hits("bravo"), (0, 0));
    }
}
