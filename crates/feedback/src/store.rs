//! The store `feedback.sqlite` (ADR-0131 section 2): WAL, mode 0600, one writer at a time under the
//! lock file `feedback.lock` (ADR-0108).

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension as _, params};

/// `PRAGMA user_version` of the schema this code writes.
pub const SCHEMA_VERSION: i64 = 2;

const SCHEMA: &str = "
CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE cursor(source TEXT PRIMARY KEY, inode INTEGER NOT NULL, offset INTEGER NOT NULL);
CREATE TABLE turn(
  id INTEGER PRIMARY KEY,
  session INTEGER NOT NULL,
  number INTEGER NOT NULL,
  c6_turn TEXT,
  at_ms INTEGER NOT NULL,
  date TEXT NOT NULL,
  ended_ms INTEGER,
  route TEXT,
  vendor TEXT,
  model TEXT,
  input_chars INTEGER,
  images INTEGER NOT NULL DEFAULT 0,
  steps INTEGER NOT NULL DEFAULT 0,
  requests INTEGER NOT NULL DEFAULT 0,
  tokens_in INTEGER NOT NULL DEFAULT 0,
  tokens_out INTEGER NOT NULL DEFAULT 0,
  compactions INTEGER NOT NULL DEFAULT 0,
  end_kind TEXT,
  error TEXT,
  tools TEXT NOT NULL DEFAULT '[]',
  request_errors TEXT NOT NULL DEFAULT '[]',
  queue_ms INTEGER,
  stt_ms INTEGER,
  first_visible_ms INTEGER,
  total_ms INTEGER,
  reply_chars INTEGER,
  positive INTEGER NOT NULL DEFAULT 0,
  UNIQUE(session, number)
);
CREATE INDEX turn_at ON turn(at_ms);
CREATE INDEX turn_date ON turn(date);
CREATE INDEX turn_c6 ON turn(c6_turn);
CREATE TABLE signal(turn INTEGER NOT NULL, name TEXT NOT NULL, at_ms INTEGER NOT NULL,
  PRIMARY KEY(turn, name));
CREATE TABLE mark(id TEXT PRIMARY KEY, at_ms INTEGER NOT NULL, kind TEXT NOT NULL,
  turn_ref TEXT, comment TEXT, turn INTEGER);
CREATE TABLE \"case\"(turn INTEGER PRIMARY KEY, created_ms INTEGER NOT NULL, comment TEXT,
  offered INTEGER, report TEXT);
CREATE TABLE day(date TEXT NOT NULL, route TEXT NOT NULL, data TEXT NOT NULL,
  PRIMARY KEY(date, route));
CREATE TABLE doc(id INTEGER PRIMARY KEY, kind TEXT NOT NULL, created_ms INTEGER NOT NULL,
  period_from TEXT, period_to TEXT, bytes BLOB NOT NULL, sha256 TEXT NOT NULL,
  state TEXT NOT NULL, turns TEXT NOT NULL DEFAULT '[]', decided_ms INTEGER);
CREATE TABLE sent(id INTEGER PRIMARY KEY, at_ms INTEGER NOT NULL, kind TEXT NOT NULL,
  doc_id TEXT NOT NULL, size INTEGER NOT NULL, sha256 TEXT NOT NULL, bytes BLOB NOT NULL,
  answer TEXT);
";

/// From schema 1 to 2: the offered unit failures, one per signature and paseka version.
const SCHEMA_2: &str = "
CREATE TABLE unit_offer(signature TEXT NOT NULL, paseka TEXT NOT NULL, doc INTEGER NOT NULL,
  at_ms INTEGER NOT NULL, PRIMARY KEY(signature, paseka));
";

/// The open store, its lock held for as long as it lives.
pub struct Store {
    /// The connection.
    pub conn: Connection,
    _lock: File,
}

/// Creates `dir` and its parents with mode 0700 when missing.
pub fn make_dir(dir: &Path) -> Result<(), String> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))
}

/// Creates `path` with mode 0600 when missing and sets that mode.
fn owner_file(path: &Path) -> Result<File, String> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    file.set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(file)
}

impl Store {
    /// Opens the store in `dir`, creating it, after taking the lock; waits for another writer.
    pub fn open(dir: &Path) -> Result<Self, String> {
        make_dir(dir)?;
        let lock_path = dir.join("feedback.lock");
        let lock = owner_file(&lock_path)?;
        lock.lock()
            .map_err(|e| format!("{}: {e}", lock_path.display()))?;
        let path = dir.join("feedback.sqlite");
        drop(owner_file(&path)?);
        let conn = Connection::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::init(conn, lock)
    }

    fn init(mut conn: Connection, lock: File) -> Result<Self, String> {
        let sql = |e: rusqlite::Error| format!("feedback.sqlite: {e}");
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000;",
        )
        .map_err(sql)?;
        let tx = conn.transaction().map_err(sql)?;
        match tx
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .map_err(sql)?
        {
            0 => {
                tx.execute_batch(SCHEMA).map_err(sql)?;
                tx.execute_batch(SCHEMA_2).map_err(sql)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(sql)?;
            }
            1 => {
                tx.execute_batch(SCHEMA_2).map_err(sql)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(sql)?;
            }
            SCHEMA_VERSION => {}
            found => {
                return Err(format!(
                    "feedback.sqlite: schema {found} is newer than this build's {SCHEMA_VERSION}"
                ));
            }
        }
        tx.commit().map_err(sql)?;
        Ok(Self { conn, _lock: lock })
    }

    /// A value of table `meta`.
    pub fn meta(&self, key: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()
            .map_err(|e| format!("feedback.sqlite: {e}"))
    }

    /// Sets a value of table `meta`.
    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO meta(key, value) VALUES(?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map(drop)
            .map_err(|e| format!("feedback.sqlite: {e}"))
    }
}

/// The one line of an SQLite error.
pub fn sql(e: rusqlite::Error) -> String {
    format!("feedback.sqlite: {e}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_store_is_owner_only_and_reopens() {
        let dir =
            std::env::temp_dir().join(format!("paseka-feedback-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        {
            let store = Store::open(&dir).unwrap();
            store.set_meta("k", "v").unwrap();
        }
        let store = Store::open(&dir).unwrap();
        assert_eq!(store.meta("k").unwrap().as_deref(), Some("v"));
        let mode = fs::metadata(dir.join("feedback.sqlite"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        drop(store);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_schema_1_store_gains_the_unit_offers_and_keeps_its_rows() {
        let dir =
            std::env::temp_dir().join(format!("paseka-feedback-schema1-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        make_dir(&dir).unwrap();
        {
            let conn = Connection::open(dir.join("feedback.sqlite")).unwrap();
            conn.execute_batch(SCHEMA).unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
            conn.execute("INSERT INTO meta(key, value) VALUES('k', 'v')", [])
                .unwrap();
        }
        let store = Store::open(&dir).unwrap();
        assert_eq!(store.meta("k").unwrap().as_deref(), Some("v"));
        let version: i64 = store
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let offers: i64 = store
            .conn
            .query_row("SELECT count(*) FROM unit_offer", [], |r| r.get(0))
            .unwrap();
        assert_eq!(offers, 0);
        drop(store);
        fs::remove_dir_all(&dir).unwrap();
    }
}
