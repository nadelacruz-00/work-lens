//! SQLite store with versioned migrations.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use rusqlite_migration::{M, Migrations};

/// Latest schema version this build understands.
pub const SCHEMA_VERSION: i64 = 3;

const BUSY_TIMEOUT_MS: u64 = 5000;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(
        "database schema {found} is newer than this WorkLens ({supported}); update WorkLens or restore a worklens.db.bak-* backup"
    )]
    SchemaTooNew { found: i64, supported: i64 },
    #[error("migration failed: {0}")]
    Migration(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("database is busy")]
    Busy,
    #[error("crypto error")]
    Crypto,
    #[error("sqlite error: {0}")]
    Sqlite(rusqlite::Error),
    #[error("corrupt stored data: {0}")]
    Corrupt(String),
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        if let rusqlite::Error::SqliteFailure(f, _) = &e
            && f.code == rusqlite::ErrorCode::DatabaseBusy
        {
            return Self::Busy;
        }
        Self::Sqlite(e)
    }
}

impl StoreError {
    /// The disk is full: SQLite `SQLITE_FULL`, or an I/O error for ENOSPC.
    pub fn is_disk_full(&self) -> bool {
        match self {
            Self::Sqlite(rusqlite::Error::SqliteFailure(f, _)) => {
                f.code == rusqlite::ErrorCode::DiskFull
            }
            Self::Io(e) => {
                e.raw_os_error() == Some(28) || e.kind() == std::io::ErrorKind::StorageFull
            }
            _ => false,
        }
    }
}

/// The ordered migration list; later waves append numbered files.
pub(crate) fn migrations_vec() -> Vec<M<'static>> {
    vec![
        M::up(include_str!("../migrations/0001_init.sql")),
        M::up(include_str!("../migrations/0002_afk_reason.sql")),
        M::up(include_str!("../migrations/0003_browser_profiles.sql")),
    ]
}

/// Handle to the WorkLens SQLite database.
pub struct Store {
    #[allow(dead_code)] // read via `conn()`, which later tasks call
    conn: Connection,
}

impl Store {
    /// Open (creating and migrating as needed) the database at `path`.
    pub fn open(path: &Path) -> Result<Store, StoreError> {
        Self::open_with(path, migrations_vec())
    }

    /// Open a fresh in-memory database, migrated to the latest schema.
    pub fn open_in_memory() -> Result<Store, StoreError> {
        let mut conn = Connection::open_in_memory()?;
        configure(&conn)?;
        Migrations::new(migrations_vec())
            .to_latest(&mut conn)
            .map_err(|e| StoreError::Migration(e.to_string()))?;
        Ok(Store { conn })
    }

    /// Open with an explicit migration list (tests supply failing migrations).
    pub(crate) fn open_with(path: &Path, list: Vec<M<'static>>) -> Result<Store, StoreError> {
        let supported = list.len() as i64;
        let existed = path.exists();
        let mut backup: Option<PathBuf> = None;

        if existed {
            // A plain read-only peek, not `read_user_version`: the store is
            // about to open the database writable anyway, so side files are
            // fine here, and an immutable open could race another writer.
            let found: i64 = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?
                .query_row("PRAGMA user_version", [], |r| r.get(0))?;
            if found > supported {
                return Err(StoreError::SchemaTooNew { found, supported });
            }
            if found < supported {
                checkpoint(path)?;
                let bak = backup_path(path, found);
                std::fs::copy(path, &bak)?;
                backup = Some(bak);
            }
        }

        let mut conn = Connection::open(path)?;
        configure(&conn)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        match Migrations::new(list).to_latest(&mut conn) {
            Ok(()) => Ok(Store { conn }),
            Err(e) => {
                drop(conn);
                if let Some(bak) = backup {
                    restore(path, &bak)?;
                }
                Err(StoreError::Migration(e.to_string()))
            }
        }
    }

    // Consumed by the store modules added in later S2 tasks.
    #[allow(dead_code)]
    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

    /// The raw connection, for other crates' tests that need rows no public
    /// API writes (an earlier day's events). Never in a release build.
    #[cfg(any(test, feature = "test-util"))]
    pub fn test_conn(&self) -> &Connection {
        &self.conn
    }
}

fn configure(conn: &Connection) -> Result<(), StoreError> {
    conn.busy_timeout(std::time::Duration::from_millis(BUSY_TIMEOUT_MS))?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(())
}

/// Opens the database at `path` read-only without creating side files. A
/// read-only open of a WAL database still creates `-wal`/`-shm`; with no
/// `-wal` there is no unmerged content, so it is opened immutable (no side
/// files), and with one the database is in use and its side files exist.
pub(crate) fn open_read_only(path: &Path) -> Result<Connection, rusqlite::Error> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    if Path::new(&wal).exists() {
        return Connection::open_with_flags(path, flags);
    }
    let mut uri = String::from("file:");
    for b in path.as_os_str().as_encoded_bytes() {
        match b {
            b'/' | b'-' | b'_' | b'.' | b'~' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => {
                uri.push(char::from(*b));
            }
            _ => uri.push_str(&format!("%{b:02X}")),
        }
    }
    uri.push_str("?immutable=1");
    Connection::open_with_flags(uri, flags)
}

/// The `user_version` of the database at `path`, opened read-only: nothing is
/// created, migrated or backed up (the doctor's schema check).
pub fn read_user_version(path: &Path) -> Result<i64, StoreError> {
    let conn = open_read_only(path)?;
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// Fold any WAL content into the main file so a plain file copy is complete.
fn checkpoint(path: &Path) -> Result<(), StoreError> {
    let conn = Connection::open(path)?;
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(()),
            other => Err(other),
        })?;
    Ok(())
}

fn backup_path(path: &Path, from_version: i64) -> PathBuf {
    let mut s: OsString = path.as_os_str().to_owned();
    s.push(format!(".bak-{from_version}"));
    PathBuf::from(s)
}

fn restore(path: &Path, backup: &Path) -> Result<(), StoreError> {
    for suffix in ["-wal", "-shm"] {
        let mut s: OsString = path.as_os_str().to_owned();
        s.push(suffix);
        match std::fs::remove_file(PathBuf::from(s)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    std::fs::copy(backup, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use rusqlite_migration::M;
    use std::path::{Path, PathBuf};

    const TABLES: [&str; 11] = [
        "sessions",
        "projects",
        "events",
        "batches",
        "frames",
        "tasks",
        "rules",
        "eod_drafts",
        "llm_calls",
        "settings",
        "browser_profiles",
    ];

    fn version(conn: &Connection) -> i64 {
        conn.query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap()
    }

    fn assert_all_tables(conn: &Connection) {
        for t in TABLES {
            let n: i64 = conn
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [t],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "table {t} missing");
        }
    }

    #[test]
    fn disk_full_is_detected_from_sqlite_and_io() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&db_path(&dir)).unwrap();
        let pages: i64 = store
            .conn()
            .query_row("PRAGMA page_count", [], |r| r.get(0))
            .unwrap();
        store
            .conn()
            .execute_batch("CREATE TABLE filler(b BLOB);")
            .unwrap();
        store
            .conn()
            .query_row(
                &format!("PRAGMA max_page_count = {}", pages + 1),
                [],
                |_| Ok(()),
            )
            .unwrap();
        let err: StoreError = store
            .conn()
            .execute("INSERT INTO filler VALUES (zeroblob(1000000))", [])
            .unwrap_err()
            .into();
        assert!(matches!(err, StoreError::Sqlite(_)), "{err:?}");
        assert!(err.is_disk_full(), "{err:?}");

        assert!(StoreError::Io(std::io::Error::from_raw_os_error(28)).is_disk_full());
        assert!(StoreError::Io(std::io::ErrorKind::StorageFull.into()).is_disk_full());
        assert!(!StoreError::Io(std::io::ErrorKind::NotFound.into()).is_disk_full());
        assert!(!StoreError::Busy.is_disk_full());
        assert!(!StoreError::Crypto.is_disk_full());
        assert!(!StoreError::Corrupt("full".into()).is_disk_full());

        // A SessionError wraps it however it got there.
        let full = || StoreError::Io(std::io::Error::from_raw_os_error(28));
        use crate::events::EventError;
        use crate::pairing::PairingError;
        use crate::session::SessionError;
        assert!(SessionError::Store(full()).is_disk_full());
        assert!(SessionError::Event(EventError::Store(full())).is_disk_full());
        assert!(SessionError::Pairing(PairingError::Store(full())).is_disk_full());
        assert!(!SessionError::Event(EventError::Validation("x")).is_disk_full());
        assert!(!SessionError::Store(StoreError::Busy).is_disk_full());
    }

    fn db_path(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("worklens.db")
    }

    fn bak(path: &Path, n: i64) -> PathBuf {
        let mut s = path.as_os_str().to_owned();
        s.push(format!(".bak-{n}"));
        PathBuf::from(s)
    }

    #[test]
    fn schema_version_matches_migration_list() {
        assert_eq!(SCHEMA_VERSION, 3);
        assert_eq!(migrations_vec().len() as i64, SCHEMA_VERSION);
    }

    #[test]
    fn fresh_in_memory_migrates() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(version(store.conn()), 3);
        assert_all_tables(store.conn());
        let fk: i64 = store
            .conn()
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1);
    }

    #[test]
    fn fresh_file_migrates_without_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = db_path(&dir);
        let store = Store::open(&path).unwrap();
        assert_eq!(version(store.conn()), 3);
        assert_all_tables(store.conn());
        assert!(!bak(&path, 0).exists());
    }

    #[test]
    fn file_db_has_wal_and_busy_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&db_path(&dir)).unwrap();
        let mode: String = store
            .conn()
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        let t: i64 = store
            .conn()
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        assert_eq!(t, 5000);
        let fk: i64 = store
            .conn()
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1);
    }

    #[test]
    fn existing_version_zero_file_is_backed_up_then_migrated() {
        let dir = tempfile::tempdir().unwrap();
        let path = db_path(&dir);
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch("CREATE TABLE legacy (x INTEGER); INSERT INTO legacy VALUES (7);")
                .unwrap();
        }
        let before = std::fs::read(&path).unwrap();
        let store = Store::open(&path).unwrap();
        assert_eq!(version(store.conn()), 3);
        assert_all_tables(store.conn());
        assert_eq!(std::fs::read(bak(&path, 0)).unwrap(), before);
    }

    #[test]
    fn v1_database_upgrades_keeping_rows_and_gaining_afk_reason() {
        let dir = tempfile::tempdir().unwrap();
        let path = db_path(&dir);
        {
            let mut c = Connection::open(&path).unwrap();
            Migrations::new(migrations_vec()[..1].to_vec())
                .to_latest(&mut c)
                .unwrap();
            c.execute(
                "INSERT INTO events (source, started_at, afk) VALUES ('shell', 5, 1)",
                [],
            )
            .unwrap();
            assert_eq!(version(&c), 1);
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(version(store.conn()), 3);
        assert!(bak(&path, 1).exists());
        let reason: Option<String> = store
            .conn()
            .query_row("SELECT afk_reason FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(reason, None);
        assert!(
            store
                .conn()
                .execute("UPDATE events SET afk_reason = 'bogus'", [])
                .is_err()
        );
        assert!(
            store
                .conn()
                .execute("UPDATE events SET afk_reason = 'sleep'", [])
                .is_ok()
        );
    }

    #[test]
    fn v2_database_upgrades_to_v3_with_a_backup_and_gains_browser_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let path = db_path(&dir);
        {
            let mut c = Connection::open(&path).unwrap();
            Migrations::new(migrations_vec()[..2].to_vec())
                .to_latest(&mut c)
                .unwrap();
            c.execute(
                "INSERT INTO events (source, started_at, afk, afk_reason) VALUES ('shell', 5, 1, 'idle')",
                [],
            )
            .unwrap();
            assert_eq!(version(&c), 2);
        }
        let before = std::fs::read(&path).unwrap();
        let store = Store::open(&path).unwrap();
        assert_eq!(version(store.conn()), 3);
        assert_eq!(std::fs::read(bak(&path, 2)).unwrap(), before);
        let reason: Option<String> = store
            .conn()
            .query_row("SELECT afk_reason FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(reason.as_deref(), Some("idle"), "rows are kept");
        let mut stmt = store
            .conn()
            .prepare("SELECT name, type, \"notnull\", pk FROM pragma_table_info('browser_profiles') ORDER BY cid")
            .unwrap();
        let cols: Vec<(String, String, i64, i64)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let want: Vec<(String, String, i64, i64)> = [
            ("id", "INTEGER", 0, 1),
            ("browser", "TEXT", 1, 0),
            ("name", "TEXT", 1, 0),
            ("token_sha256", "TEXT", 1, 0),
            ("first_seen", "INTEGER", 1, 0),
            ("approved_at", "INTEGER", 0, 0),
            ("ignored_at", "INTEGER", 0, 0),
            ("revoked_at", "INTEGER", 0, 0),
        ]
        .into_iter()
        .map(|(n, t, nn, pk)| (n.to_owned(), t.to_owned(), nn, pk))
        .collect();
        assert_eq!(cols, want);
        // S10: browser rows are keyed by (browser, profile).
        let browser_col: (String, i64) = store
            .conn()
            .query_row(
                "SELECT type, \"notnull\" FROM pragma_table_info('events') WHERE name = 'browser'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(browser_col, ("TEXT".to_owned(), 0));
        let browser: Option<String> = store
            .conn()
            .query_row("SELECT browser FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(browser, None, "existing rows have no browser");
        let hash = "a".repeat(64);
        let insert = "INSERT INTO browser_profiles (browser, name, token_sha256, first_seen)
                      VALUES ('chromium', 'Work', ?1, 1)";
        store.conn().execute(insert, [&hash]).unwrap();
        assert!(
            store.conn().execute(insert, [&hash]).is_err(),
            "token_sha256 is unique"
        );
    }

    #[test]
    fn existing_backup_is_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = db_path(&dir);
        Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE legacy (x INTEGER);")
            .unwrap();
        std::fs::write(bak(&path, 0), b"stale").unwrap();
        let before = std::fs::read(&path).unwrap();
        Store::open(&path).unwrap();
        assert_eq!(std::fs::read(bak(&path, 0)).unwrap(), before);
    }

    #[test]
    fn newer_schema_is_refused_and_file_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = db_path(&dir);
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch("CREATE TABLE t (x); PRAGMA user_version = 99;")
                .unwrap();
        }
        let before = std::fs::read(&path).unwrap();
        let err = Store::open(&path).err().unwrap();
        assert!(matches!(
            err,
            StoreError::SchemaTooNew {
                found: 99,
                supported: 3
            }
        ));
        assert_eq!(
            err.to_string(),
            "database schema 99 is newer than this WorkLens (3); update WorkLens or restore a worklens.db.bak-* backup"
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(!bak(&path, 99).exists());
    }

    #[test]
    fn failing_migration_restores_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = db_path(&dir);
        drop(Store::open(&path).unwrap());
        let mut list = migrations_vec();
        list.push(M::up("CREATE TABLE ok_first (x); THIS IS NOT SQL;"));
        let err = Store::open_with(&path, list).err().unwrap();
        assert!(matches!(err, StoreError::Migration(_)), "{err:?}");
        let backup = bak(&path, 3);
        assert!(backup.exists());
        assert_eq!(
            std::fs::read(&path).unwrap(),
            std::fs::read(&backup).unwrap()
        );
        // restored file is a valid v3 database again, and a stale WAL is gone
        let store = Store::open(&path).unwrap();
        assert_eq!(version(store.conn()), 3);
    }

    #[test]
    fn hidden_event_with_title_violates_check() {
        let store = Store::open_in_memory().unwrap();
        let r = store.conn().execute(
            "INSERT INTO events (source, title, started_at, hidden) VALUES ('shell','secret',1,1)",
            [],
        );
        assert!(r.is_err());
        let ok = store.conn().execute(
            "INSERT INTO events (source, started_at, hidden, hidden_reason) VALUES ('shell',1,1,'self')",
            [],
        );
        assert!(ok.is_ok());
    }

    #[test]
    fn unknown_hidden_reason_violates_check() {
        let store = Store::open_in_memory().unwrap();
        let r = store.conn().execute(
            "INSERT INTO events (source, started_at, hidden, hidden_reason) VALUES ('shell',1,1,'personal_profile')",
            [],
        );
        assert!(r.is_err());
    }

    #[test]
    fn busy_maps_to_busy_variant() {
        let e = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            None,
        );
        assert!(matches!(StoreError::from(e), StoreError::Busy));
    }
}
