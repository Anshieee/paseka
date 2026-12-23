// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! The session journal (C8, ADR-0014): sessions with their system prompts, their live and
//! archived messages and the steps of their turns, the history index of their turn messages and
//! the forget marks on messages (ADR-0051), the record of each inbox event the C6 server
//! accepted, the background jobs of owner turns (ADR-0102) and the records of detached turns
//! (ADR-0140), in one `SQLite` file. A turn sends the live set and numbers its request ids from
//! journal state, so a turn after a restart sends the bytes an engine that never stopped would
//! send, but for the random tag of its request ids. A running turn writes through its [`Home`],
//! which a detach moves to a background child session (ADR-0149).

pub mod detached;
pub mod history;
pub mod jobs;
pub mod marks;
pub mod raw;
pub mod search;

use std::collections::HashMap;
use std::fmt;
use std::fs::{DirBuilder, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use paseka_contracts::generated::c4g::{Message, Usage};
use paseka_contracts::generated::c8::{
    self, InboxDelivery, InboxDeliveryDelivery, MessageOrigin, Session, Step,
};
use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, Row, Statement, TransactionBehavior,
    params,
};
use serde_json::{Map, Value};

use crate::agent::Outcome;
use crate::compress;
use crate::tools::random_hex;

/// Schema version of the file, kept in `PRAGMA user_version`; a file of any other version is
/// refused.
pub const SCHEMA_VERSION: i64 = 12;
/// Longest session key, as the C4G `session_key`.
pub const MAX_KEY_CHARS: usize = 128;

const BUSY_TIMEOUT: Duration = Duration::from_secs(10);
/// Settings of the read-write connection after `journal_mode=WAL` (ADR-0108).
const PRAGMAS: &str = "PRAGMA synchronous=FULL; PRAGMA cache_size=-512; PRAGMA foreign_keys=ON;";
const SCHEMA: &str = "CREATE TABLE sessions (
  id INTEGER PRIMARY KEY, key TEXT NOT NULL, system_prompt TEXT, route TEXT, parent INTEGER,
  detached_turn TEXT);
CREATE INDEX sessions_key ON sessions (key, id);
CREATE TABLE steps (
  session INTEGER NOT NULL REFERENCES sessions (id), turn INTEGER NOT NULL,
  step INTEGER NOT NULL, request_id TEXT NOT NULL UNIQUE, route TEXT, usage TEXT,
  PRIMARY KEY (session, turn, step)) WITHOUT ROWID;
CREATE TABLE deliveries (
  event_id TEXT PRIMARY KEY, attempt INTEGER NOT NULL, turn TEXT NOT NULL,
  delivery TEXT) WITHOUT ROWID;";
const MESSAGES: &str = "CREATE TABLE messages (
  session INTEGER NOT NULL REFERENCES sessions (id), seq INTEGER NOT NULL,
  turn INTEGER NOT NULL, message TEXT NOT NULL, active INTEGER NOT NULL DEFAULT 1,
  compacted INTEGER NOT NULL DEFAULT 0, n INTEGER NOT NULL UNIQUE, at INTEGER,
  origin TEXT NOT NULL CHECK (origin IN ('turn', 'compaction')),
  PRIMARY KEY (session, seq)) WITHOUT ROWID;
CREATE INDEX messages_live ON messages (session, active, seq);";
/// The history index: its own copy of the text of each `turn` message, rowid the message's `n`.
const FTS: &str =
    "CREATE VIRTUAL TABLE messages_fts USING fts5(content, tool_name, tool_calls, role UNINDEXED);";
/// Forget marks; a mark is live while `lifted_at` is NULL and is never deleted.
const MARKS: &str = "CREATE TABLE marks (
  id INTEGER PRIMARY KEY, n INTEGER NOT NULL REFERENCES messages (n), at INTEGER NOT NULL,
  reason TEXT NOT NULL, provenance TEXT NOT NULL, lifted_at INTEGER, lifted_provenance TEXT);
CREATE INDEX marks_live ON marks (n) WHERE lifted_at IS NULL;";
/// Engine settings the journal keeps across restarts, one row per name; `route` is the default
/// route alias a global C6 `set_route` stored (C8 `DefaultRoute`, ADR-0094) and
/// `prune_rearm.<session>` the wait of a session's next proactive prune (C8 `PruneRearm`,
/// ADR-0098).
const SETTINGS: &str =
    "CREATE TABLE settings (name TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;";
/// The name of the default route alias in `settings`.
const DEFAULT_ROUTE: &str = "route";
/// The prefix of the name of a session's proactive prune wait in `settings`, before its id.
const PRUNE_REARM: &str = "prune_rearm.";
const INDEX: &str = "INSERT INTO messages_fts (rowid, content, tool_name, tool_calls, role) VALUES (?1, ?2, ?3, ?4, ?5)";
/// The columns of a [`Session`], as [`session_row`] reads them.
const SESSION: &str = "SELECT id, key, system_prompt, route, parent, detached_turn FROM sessions";

/// Failure of a journal operation.
#[derive(Debug)]
pub enum Error {
    /// The file carries another schema version than [`SCHEMA_VERSION`], such as one an earlier
    /// release wrote; it is never converted.
    SchemaVersion(PathBuf, i64),
    /// The session key is empty or longer than [`MAX_KEY_CHARS`].
    InvalidKey,
    /// No session has this id.
    UnknownSession(u64),
    /// No message has this `n`.
    UnknownMessage(u64),
    /// The session has no stored turn, so it has nothing to compact.
    NoTurn(u64),
    /// The compacted set is empty; a live set without messages would lose the session.
    EmptyCompaction(u64),
    /// The turn is not the next one of its session: another append came first.
    StaleTurn {
        /// The turn the append named.
        turn: u64,
        /// The session's next turn.
        next: u64,
    },
    /// Creating the journal's directory or file failed.
    Io(io::Error),
    /// A record does not serialize, or a stored record is not its C4G or C8 shape.
    Json(serde_json::Error),
    /// `SQLite` failure.
    Sqlite(rusqlite::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SchemaVersion(path, found) => write!(
                f,
                "journal {} has schema version {found}, this engine reads only {SCHEMA_VERSION}: \
                 remove the file or reinstall",
                path.display()
            ),
            Self::InvalidKey => write!(f, "session key must have 1 to {MAX_KEY_CHARS} chars"),
            Self::UnknownSession(id) => write!(f, "no session {id} in the journal"),
            Self::UnknownMessage(n) => write!(f, "no message {n} in the journal"),
            Self::NoTurn(id) => write!(f, "session {id} has no turn to compact"),
            Self::EmptyCompaction(id) => write!(f, "session {id} cannot be compacted to nothing"),
            Self::StaleTurn { turn, next } => {
                write!(f, "turn {turn} is stale, the next turn is {next}")
            }
            Self::Io(e) => write!(f, "journal file: {e}"),
            Self::Json(e) => write!(f, "journal record: {e}"),
            Self::Sqlite(e) => write!(f, "journal SQLite: {e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Json(e) => Some(e),
            Self::Sqlite(e) => Some(e),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}

/// The next turn of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Turn {
    /// `id` of the session.
    pub session: u64,
    /// Turn number, from 1.
    pub number: u64,
}

impl Turn {
    /// The request ids of one run of this turn, under a tag drawn from the kernel's random
    /// source.
    ///
    /// # Errors
    /// The failure of the random source.
    pub fn request_ids(&self) -> io::Result<RequestIds> {
        Ok(RequestIds {
            turn: *self,
            tag: random_hex(TAG_BYTES)?,
        })
    }
}

/// Random bytes of the tag that sets the request ids of one run of a turn apart from those of
/// every other run, in this process or another, with this journal or another.
const TAG_BYTES: usize = 6;

/// The C4G request ids of one run of a turn.
#[derive(Debug, Clone)]
pub struct RequestIds {
    turn: Turn,
    tag: String,
}

impl RequestIds {
    /// The `request_id` of step `step`: `s<session>-t<turn>-<step>-<12 hex tag>`. Session and
    /// turn are `SQLite` integers of at most 19 digits, so the id stays within 64 bytes for any
    /// step below 10^9.
    pub fn step(&self, step: usize) -> String {
        format!(
            "s{}-t{}-{step}-{}",
            self.turn.session, self.turn.number, self.tag
        )
    }
}

/// An open journal file.
#[derive(Debug)]
pub struct Journal {
    conn: Connection,
    /// How long a statement waits for a lock another connection holds, unless the caller
    /// gives its own wait.
    busy: Duration,
}

/// The one read-write connection of this process to each journal file (ADR-0108), by path.
static WRITERS: Mutex<Vec<(PathBuf, Weak<Mutex<Journal>>)>> = Mutex::new(Vec::new());

/// The one read-write connection of this process to a journal file (ADR-0108): every write of
/// the engine goes through it, one operation at a time, and nothing else writes the file in this
/// process. Readers use [`Journal::open_read_only`]; in WAL mode neither blocks the other.
#[derive(Debug, Clone)]
pub struct Writer(Arc<Mutex<Journal>>);

impl Writer {
    /// The writer of the journal at `path`: the one this process holds already, else a new one
    /// from [`Journal::open`], which creates the file and switches it to WAL once.
    /// A writer lives while a clone of it does; the C6 server holds one for its life.
    ///
    /// # Errors
    /// Those of [`Journal::open`].
    pub fn open(path: &Path) -> Result<Self, Error> {
        let mut writers = WRITERS.lock().unwrap_or_else(PoisonError::into_inner);
        writers.retain(|(_, journal)| journal.strong_count() > 0);
        let held = writers
            .iter()
            .find(|(held, _)| held == path)
            .and_then(|(_, journal)| journal.upgrade());
        if let Some(journal) = held {
            return Ok(Self(journal));
        }
        let journal = Arc::new(Mutex::new(Journal::open(path)?));
        writers.push((path.to_owned(), Arc::downgrade(&journal)));
        Ok(Self(journal))
    }

    /// Runs the write `op` on the writer, holding it while `op` runs and `what` is formatted. A
    /// failure on a lock another process holds (`SQLITE_BUSY`) writes one stderr line naming
    /// `what` and the wait; it is not retried.
    ///
    /// # Errors
    /// Those of `op`.
    pub fn write<T>(
        &self,
        what: fmt::Arguments<'_>,
        op: impl FnOnce(&mut Journal) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let start = Instant::now();
        let mut journal = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let out = op(&mut journal);
        if let Err(e) = &out {
            busy_line(e, what, start);
        }
        drop(journal);
        out
    }
}

/// Writes one stderr line naming the operation `what` and its wait since `start` when `e` is
/// `SQLITE_BUSY`, so a lock that outlasted the wait is diagnosable (ADR-0108).
pub fn busy_line(e: &Error, what: fmt::Arguments<'_>, start: Instant) {
    if let Error::Sqlite(e) = e
        && e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
    {
        eprintln!(
            "paseka-engine: journal busy: {what} waited={}ms",
            start.elapsed().as_millis()
        );
    }
}

impl Journal {
    /// Opens the journal at `path` read-write, creating a missing directory 0700, a missing file
    /// 0600 and its schema at [`SCHEMA_VERSION`] and switching it to WAL; the conversation history
    /// is readable by the owner only. The engine opens it once per process, through
    /// [`Writer::open`].
    ///
    /// # Errors
    /// [`Error::Io`], [`Error::SchemaVersion`] when the file has another version, which is never
    /// converted, or [`Error::Sqlite`].
    pub fn open(path: &Path) -> Result<Self, Error> {
        Self::open_waiting(path, BUSY_TIMEOUT)
    }

    /// Opens the journal at `path` read-only, for reads beside the writer: no schema check
    /// beyond its version, no write lock. The file must exist at [`SCHEMA_VERSION`]; the writer's
    /// [`Journal::open`] made it so.
    ///
    /// # Errors
    /// [`Error::SchemaVersion`] for a file at another version, or [`Error::Sqlite`], as for a
    /// missing file.
    pub fn open_read_only(path: &Path) -> Result<Self, Error> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let conn = Connection::open_with_flags(path, flags)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.execute_batch("PRAGMA cache_size=-512;")?;
        match conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? {
            SCHEMA_VERSION => Ok(Self {
                conn,
                busy: BUSY_TIMEOUT,
            }),
            found => Err(Error::SchemaVersion(path.to_owned(), found)),
        }
    }

    /// [`Journal::open`] whose statements wait at most `busy` for a lock another connection
    /// holds.
    ///
    /// # Errors
    /// Those of [`Journal::open`].
    pub fn open_waiting(path: &Path, busy: Duration) -> Result<Self, Error> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(Error::Io)?;
        }
        // `create_new` never follows a symlink; an existing file is left to the NOFOLLOW open.
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
        {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(Error::Io(e)),
            _ => {}
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let mut conn = Connection::open_with_flags(path, flags)?;
        conn.busy_timeout(busy)?;
        // Persistent in the file once set; a file of the rollback journal converts here.
        let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(Error::Io(io::Error::other(format!(
                "journal mode {mode}, not wal"
            ))));
        }
        conn.execute_batch(PRAGMAS)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? {
            0 => {
                tx.execute_batch(SCHEMA)?;
                tx.execute_batch(MESSAGES)?;
                tx.execute_batch(FTS)?;
                tx.execute_batch(MARKS)?;
                tx.execute_batch(SETTINGS)?;
                tx.execute_batch(jobs::SCHEMA)?;
                tx.execute_batch(detached::SCHEMA)?;
                // Only a new file gets its version: writing it on a current one would dirty
                // page 1 and cost a WAL commit on every open.
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            SCHEMA_VERSION => {}
            found => return Err(Error::SchemaVersion(path.to_owned(), found)),
        }
        detached::add_unanswered_rerun(&tx)?;
        tx.commit()?;
        Ok(Self { conn, busy })
    }

    /// The current session of `key` with its stored system prompt and route, created empty
    /// when the key has none.
    ///
    /// # Errors
    /// [`Error::InvalidKey`] or [`Error::Sqlite`].
    pub fn session(&mut self, key: &str) -> Result<Session, Error> {
        check_key(key)?;
        if let Some(session) = self.current(key)? {
            return Ok(session);
        }
        // The read and the insert share one write lock, so two openers of a key with no session
        // cannot each create one.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let session = match current_of(&tx, key)? {
            Some(session) => session,
            None => insert_session(&tx, key)?,
        };
        tx.commit()?;
        Ok(session)
    }

    /// The route alias stored with the current session of `key`; `None` when it stores none or
    /// the key has no session. Waits at most `within` for a lock another connection holds.
    ///
    /// # Errors
    /// [`Error::InvalidKey`] or [`Error::Sqlite`], `SQLITE_BUSY` when the lock outlasts
    /// `within`.
    pub fn route(&self, key: &str, within: Duration) -> Result<Option<String>, Error> {
        Ok(self
            .current_within(key, within)?
            .and_then(|session| session.route))
    }

    /// Whether `key` has a session. Waits at most `within` for a lock another connection holds.
    ///
    /// # Errors
    /// [`Error::InvalidKey`] or [`Error::Sqlite`], `SQLITE_BUSY` when the lock outlasts
    /// `within`.
    pub fn has_session(&self, key: &str, within: Duration) -> Result<bool, Error> {
        Ok(self.current_within(key, within)?.is_some())
    }

    /// The current session of `key`, waiting at most `within` for a lock.
    fn current_within(&self, key: &str, within: Duration) -> Result<Option<Session>, Error> {
        check_key(key)?;
        self.conn.busy_timeout(within)?;
        let current = self.current(key);
        self.conn.busy_timeout(self.busy)?;
        current
    }

    /// Stores `route` with the current session of `key`, created empty when the key has none.
    /// Waits at most `within` for a lock another connection holds.
    ///
    /// # Errors
    /// [`Error::InvalidKey`] or [`Error::Sqlite`], `SQLITE_BUSY` when the lock outlasts
    /// `within`.
    pub fn store_route(&mut self, key: &str, route: &str, within: Duration) -> Result<(), Error> {
        self.conn.busy_timeout(within)?;
        let stored = self.session(key).and_then(|session| {
            self.conn.execute(
                "UPDATE sessions SET route=?2 WHERE id=?1",
                params![session.id.cast_signed(), route],
            )?;
            Ok(())
        });
        self.conn.busy_timeout(self.busy)?;
        stored
    }

    /// The default route alias a global C6 `set_route` stored (C8 `DefaultRoute`); `None` when
    /// none is stored and the configured one holds. Waits at most `within` for a lock another
    /// connection holds.
    ///
    /// # Errors
    /// [`Error::Sqlite`], `SQLITE_BUSY` when the lock outlasts `within`.
    pub fn default_route(&self, within: Duration) -> Result<Option<String>, Error> {
        self.conn.busy_timeout(within)?;
        let route = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE name=?1",
                [DEFAULT_ROUTE],
                |r| r.get(0),
            )
            .optional();
        self.conn.busy_timeout(self.busy)?;
        Ok(route?)
    }

    /// Stores `route` as the default route alias, or with `None` removes the stored one so the
    /// configured default holds again. Waits at most `within` for a lock another connection
    /// holds.
    ///
    /// # Errors
    /// [`Error::Sqlite`], `SQLITE_BUSY` when the lock outlasts `within`.
    pub fn store_default_route(
        &mut self,
        route: Option<&str>,
        within: Duration,
    ) -> Result<(), Error> {
        self.conn.busy_timeout(within)?;
        let stored = match route {
            Some(route) => self.conn.execute(
                "INSERT INTO settings (name, value) VALUES (?1, ?2)
                 ON CONFLICT (name) DO UPDATE SET value=excluded.value",
                params![DEFAULT_ROUTE, route],
            ),
            None => self
                .conn
                .execute("DELETE FROM settings WHERE name=?1", [DEFAULT_ROUTE]),
        };
        self.conn.busy_timeout(self.busy)?;
        stored.map(drop).map_err(Error::from)
    }

    /// The session of `key` with the highest id that is not a background session, if any.
    fn current(&self, key: &str) -> Result<Option<Session>, Error> {
        current_of(&self.conn, key)
    }

    /// The session `id`, a background one included.
    ///
    /// # Errors
    /// [`Error::UnknownSession`] or [`Error::Sqlite`].
    pub fn session_by_id(&self, id: u64) -> Result<Session, Error> {
        self.conn
            .query_row(
                &format!("{SESSION} WHERE id=?1"),
                [id.cast_signed()],
                session_row,
            )
            .optional()?
            .ok_or(Error::UnknownSession(id))
    }

    /// Starts an empty session that becomes the current one of `key`; older sessions of the
    /// key stay readable by their id.
    ///
    /// # Errors
    /// [`Error::InvalidKey`] or [`Error::Sqlite`].
    pub fn new_session(&mut self, key: &str) -> Result<Session, Error> {
        check_key(key)?;
        insert_session(&self.conn, key)
    }

    /// Starts the background session of `turn`, the detached turn `detached`, in one
    /// transaction: a child of the turn's session with its key, system prompt and route, never the
    /// key's current session, whose turn 1 is a copy of the parent's live set with origin
    /// `compaction`.
    ///
    /// # Errors
    /// [`Error::UnknownSession`], [`Error::StaleTurn`] when `turn` is no longer its session's
    /// next turn, or [`Error::Sqlite`].
    pub fn background_session(&mut self, turn: Turn, detached: &str) -> Result<Session, Error> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let child = background(&tx, turn, detached)?;
        tx.commit()?;
        self.session_by_id(child)
    }

    /// [`Journal::background_session`] of `turn` for `detached` and, in the same transaction,
    /// `turn` itself appended to its session as `input` and the assistant message `hand_off` at
    /// Unix time `at`, with no step, and the record of `detached` (C8 `Detached`); the marks made
    /// under `turn` stay unsigned for the background turn's append.
    ///
    /// # Errors
    /// Those of [`Journal::background_session`], [`Error::Json`] or [`Error::Sqlite`].
    pub fn detach(
        &mut self,
        turn: Turn,
        detached: detached::Start<'_>,
        (input, hand_off): (&[Message], &Message),
        at: i64,
    ) -> Result<Session, Error> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let child = background(&tx, turn, detached.turn)?;
        let messages = || input.iter().chain([hand_off]);
        let names = compress::tool_names(messages());
        insert_messages(&tx, turn, at, true, MessageOrigin::Turn, messages(), &names)?;
        detached::insert(&tx, detached, child, turn.number)?;
        tx.commit()?;
        self.session_by_id(child)
    }

    /// Stores `prompt` as the system prompt of session `session`.
    ///
    /// # Errors
    /// [`Error::UnknownSession`] or [`Error::Sqlite`].
    pub fn store_system_prompt(&mut self, session: u64, prompt: &str) -> Result<(), Error> {
        let updated = self.conn.execute(
            "UPDATE sessions SET system_prompt=?2 WHERE id=?1",
            params![session.cast_signed(), prompt],
        )?;
        if updated == 0 {
            return Err(Error::UnknownSession(session));
        }
        Ok(())
    }

    /// The live set of session `session`, the messages a turn sends, in order.
    ///
    /// # Errors
    /// [`Error::UnknownSession`], [`Error::Json`] for a stored message that is not a C4G
    /// `Message`, or [`Error::Sqlite`].
    pub fn messages(&self, session: u64) -> Result<Vec<Message>, Error> {
        self.known(session)?;
        let mut stmt = self
            .conn
            .prepare("SELECT message FROM messages WHERE session=?1 AND active=1 ORDER BY seq")?;
        let rows = stmt.query_map([session.cast_signed()], |r| r.get::<_, String>(0))?;
        rows.map(|text| Ok(serde_json::from_slice(text?.as_bytes())?))
            .collect()
    }

    /// Every message record of session `session`, live and archived, in `seq` order.
    ///
    /// # Errors
    /// [`Error::UnknownSession`], [`Error::Json`] for a stored message that is not an object
    /// or a stored origin that is not a C8 one, or [`Error::Sqlite`].
    pub fn records(&self, session: u64) -> Result<Vec<c8::Message>, Error> {
        self.known(session)?;
        let mut stmt = self.conn.prepare(
            "SELECT seq, turn, message, active, compacted, n, at, origin FROM messages WHERE session=?1 ORDER BY seq",
        )?;
        let rows = stmt.query_map([session.cast_signed()], |r| {
            Ok((
                (
                    r.get::<_, i64>(0)?.cast_unsigned(),
                    r.get::<_, i64>(1)?.cast_unsigned(),
                    r.get::<_, String>(2)?,
                ),
                (r.get::<_, bool>(3)?, r.get::<_, bool>(4)?),
                (
                    r.get::<_, i64>(5)?.cast_unsigned(),
                    r.get::<_, Option<i64>>(6)?.map(i64::cast_unsigned),
                    r.get::<_, String>(7)?,
                ),
            ))
        })?;
        rows.map(|row| {
            let ((seq, turn, message), (active, compacted), (n, at, origin)) = row?;
            Ok(c8::Message {
                session,
                seq,
                turn,
                message: object(&message)?,
                active: Some(active),
                compacted: Some(compacted),
                n: Some(n),
                at,
                origin: Some(serde_json::from_value(Value::String(origin))?),
            })
        })
        .collect()
    }

    /// The steps of session `session`, in turn and step order.
    ///
    /// # Errors
    /// [`Error::UnknownSession`], [`Error::Json`] for a stored route or usage that is not an
    /// object, or [`Error::Sqlite`].
    pub fn steps(&self, session: u64) -> Result<Vec<Step>, Error> {
        self.known(session)?;
        let mut stmt = self.conn.prepare(
            "SELECT turn, step, request_id, route, usage FROM steps WHERE session=?1 ORDER BY turn, step",
        )?;
        let rows = stmt.query_map([session.cast_signed()], |r| {
            Ok((
                r.get::<_, i64>(0)?.cast_unsigned(),
                r.get::<_, i64>(1)?.cast_unsigned(),
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })?;
        rows.map(|row| {
            let (turn, step, request_id, route, usage) = row?;
            Ok(Step {
                session,
                turn,
                step,
                request_id,
                route: route.as_deref().map(object).transpose()?,
                usage: usage.as_deref().map(object).transpose()?,
            })
        })
        .collect()
    }

    /// The usage the last step of session `session` reported; `None` without one, or when the
    /// live set ends in a compaction row, which a compaction after that step wrote.
    ///
    /// # Errors
    /// [`Error::UnknownSession`], [`Error::Json`] for a stored usage that is not a C4G `Usage`,
    /// or [`Error::Sqlite`].
    pub fn last_usage(&self, session: u64) -> Result<Option<Usage>, Error> {
        self.known(session)?;
        let compacted_last = self
            .conn
            .query_row(
                "SELECT origin FROM messages WHERE session=?1 AND active=1 ORDER BY seq DESC LIMIT 1",
                [session.cast_signed()],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .is_some_and(|origin| origin == MessageOrigin::Compaction.as_str());
        if compacted_last {
            return Ok(None);
        }
        let usage = self
            .conn
            .query_row(
                "SELECT usage FROM steps WHERE session=?1 ORDER BY turn DESC, step DESC LIMIT 1",
                [session.cast_signed()],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        Ok(usage
            .as_deref()
            .map(|text| serde_json::from_slice(text.as_bytes()))
            .transpose()?)
    }

    /// The rough tokens the live set of session `session` must reach before its next proactive
    /// prune (C8 `PruneRearm`); 0 when none is stored or the stored value is not a count.
    ///
    /// # Errors
    /// [`Error::UnknownSession`] or [`Error::Sqlite`].
    pub fn prune_rearm(&self, session: u64) -> Result<u64, Error> {
        self.known(session)?;
        let value = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE name=?1",
                [format!("{PRUNE_REARM}{session}")],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(value.and_then(|v| v.parse().ok()).unwrap_or(0))
    }

    /// The next turn of session `session`.
    ///
    /// # Errors
    /// [`Error::UnknownSession`] or [`Error::Sqlite`].
    pub fn next_turn(&self, session: u64) -> Result<Turn, Error> {
        self.known(session)?;
        Ok(Turn {
            session,
            number: next_turn(&self.conn, session)?,
        })
    }

    /// The last stored turn of `key`: the highest turn of its newest session that has one and is
    /// not a background session; `None` when no such session has a stored turn. Waits at most
    /// `within` for a lock another connection holds.
    ///
    /// # Errors
    /// [`Error::Sqlite`], `SQLITE_BUSY` when the lock outlasts `within`.
    pub fn last_turn(&self, key: &str, within: Duration) -> Result<Option<Turn>, Error> {
        self.conn.busy_timeout(within)?;
        let last = self
            .conn
            .query_row(
                "SELECT s.id, max(t.turn) FROM sessions s JOIN (SELECT session, turn FROM messages UNION ALL SELECT session, turn FROM steps) t ON t.session=s.id WHERE s.key=?1 AND s.parent IS NULL GROUP BY s.id ORDER BY s.id DESC LIMIT 1",
                [key],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional();
        self.conn.busy_timeout(self.busy)?;
        Ok(last?.map(|(session, number)| Turn {
            session: session.cast_unsigned(),
            number: number.cast_unsigned(),
        }))
    }

    /// Appends one turn in one transaction at Unix time `at`: `input`, the messages the turn
    /// started with, then the messages and steps of `outcome`. After a compaction inside the
    /// turn the live set, `input` and the messages before the compaction are archived, and the
    /// compacted set and the later messages follow them as the new live set, and the session's
    /// proactive prune wait becomes the compacted set's
    /// [`Compacted::prune_rearm`](crate::agent::Compacted::prune_rearm). Every row
    /// carries the turn's number; the compacted set has origin `compaction`, every other message
    /// `turn` and its history index row. The marks and lifts the turn made gain the `n` of the
    /// first message of `input`, its prompt, in their provenance. A turn of a detached turn's
    /// background session also ends its record with `outcome` (C8 `Detached`), so no start finds
    /// it running after its answer. On any failure the journal is left as it was.
    ///
    /// # Errors
    /// [`Error::UnknownSession`], [`Error::StaleTurn`] when `turn` is not the session's next
    /// turn, [`Error::EmptyCompaction`] for an empty compacted set, [`Error::Json`] or
    /// [`Error::Sqlite`].
    pub fn append(
        &mut self,
        turn: Turn,
        input: &[Message],
        outcome: &Outcome,
        at: i64,
    ) -> Result<(), Error> {
        self.append_as(turn, turn, input, outcome, at)
    }

    /// [`Journal::append`] of the turn that started as `start` under `turn`, signing the marks
    /// it made under `start` with `turn`.
    fn append_as(
        &mut self,
        turn: Turn,
        start: Turn,
        input: &[Message],
        outcome: &Outcome,
        at: i64,
    ) -> Result<(), Error> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !exists(&tx, turn.session)? {
            return Err(Error::UnknownSession(turn.session));
        }
        let next = next_turn(&tx, turn.session)?;
        if turn.number != next {
            return Err(Error::StaleTurn {
                turn: turn.number,
                next,
            });
        }
        let names = compress::tool_names(input.iter().chain(&outcome.messages));
        let prompt = next_n(&tx)?;
        match &outcome.compacted {
            None => insert_messages(
                &tx,
                turn,
                at,
                true,
                MessageOrigin::Turn,
                input.iter().chain(&outcome.messages),
                &names,
            )?,
            Some(compacted) => {
                if compacted.live.is_empty() {
                    return Err(Error::EmptyCompaction(turn.session));
                }
                let (before, after) = outcome.messages.split_at(compacted.after);
                archive_live(&tx, turn.session)?;
                insert_messages(
                    &tx,
                    turn,
                    at,
                    false,
                    MessageOrigin::Turn,
                    input.iter().chain(before),
                    &names,
                )?;
                insert_messages(
                    &tx,
                    turn,
                    at,
                    true,
                    MessageOrigin::Compaction,
                    &compacted.live,
                    &names,
                )?;
                insert_messages(&tx, turn, at, true, MessageOrigin::Turn, after, &names)?;
                store_prune_rearm(&tx, turn.session, compacted.prune_rearm)?;
            }
        }
        {
            let mut insert = tx.prepare(
                "INSERT INTO steps (session, turn, step, request_id, route, usage) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (n, step) in (0i64..).zip(&outcome.steps) {
                insert.execute(params![
                    turn.session.cast_signed(),
                    turn.number.cast_signed(),
                    n,
                    step.request_id,
                    step.route.as_ref().map(serde_json::to_string).transpose()?,
                    step.usage.as_ref().map(serde_json::to_string).transpose()?,
                ])?;
            }
        }
        if !input.is_empty() {
            marks::sign(&tx, start, turn, prompt)?;
        }
        detached::end_run(&tx, turn.session, outcome, at)?;
        tx.commit()?;
        Ok(())
    }

    /// Replaces the live set of session `session` with `compacted` in one transaction at Unix
    /// time `at`: the live messages stay stored as archived (`active` false, `compacted` true)
    /// and `compacted` follows them as the new live set with origin `compaction`, carrying the
    /// session's last turn; the session's proactive prune wait is removed. On any failure the
    /// journal is left as it was.
    ///
    /// # Errors
    /// [`Error::EmptyCompaction`] for an empty `compacted`, [`Error::UnknownSession`],
    /// [`Error::NoTurn`] for a session without a stored turn, [`Error::Json`] or
    /// [`Error::Sqlite`].
    pub fn compact(&mut self, session: u64, compacted: &[Message], at: i64) -> Result<(), Error> {
        if compacted.is_empty() {
            return Err(Error::EmptyCompaction(session));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !exists(&tx, session)? {
            return Err(Error::UnknownSession(session));
        }
        let last = next_turn(&tx, session)? - 1;
        if last == 0 {
            return Err(Error::NoTurn(session));
        }
        archive_live(&tx, session)?;
        let turn = Turn {
            session,
            number: last,
        };
        insert_messages(
            &tx,
            turn,
            at,
            true,
            MessageOrigin::Compaction,
            compacted,
            &HashMap::new(),
        )?;
        store_prune_rearm(&tx, session, 0)?;
        tx.commit()?;
        Ok(())
    }

    /// The record of inbox event `event_id`, if any. Waits at most `within` for a lock another
    /// connection holds.
    ///
    /// # Errors
    /// [`Error::Json`] for a stored delivery that is not a C8 one, or [`Error::Sqlite`],
    /// `SQLITE_BUSY` when the lock outlasts `within`.
    pub fn delivery(
        &self,
        event_id: &str,
        within: Duration,
    ) -> Result<Option<InboxDelivery>, Error> {
        let row = self.waiting(within, |conn| {
            Ok(conn
                .query_row(
                    "SELECT attempt, turn, delivery FROM deliveries WHERE event_id=?1",
                    [event_id],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?.cast_unsigned(),
                            r.get::<_, String>(1)?,
                            r.get::<_, Option<String>>(2)?,
                        ))
                    },
                )
                .optional()?)
        })?;
        row.map(|(attempt, turn, delivery)| {
            Ok(InboxDelivery {
                event_id: event_id.to_owned(),
                attempt,
                turn,
                delivery: delivery
                    .map(|text| serde_json::from_value(Value::String(text)))
                    .transpose()?,
            })
        })
        .transpose()
    }

    /// Commits `record` as the one of its event, replacing the event's earlier record. Waits at
    /// most `within` for a lock another connection holds.
    ///
    /// # Errors
    /// [`Error::Sqlite`], `SQLITE_BUSY` when the lock outlasts `within`.
    pub fn record_delivery(
        &mut self,
        record: &InboxDelivery,
        within: Duration,
    ) -> Result<(), Error> {
        self.waiting(within, |conn| {
            conn.execute(
                "INSERT OR REPLACE INTO deliveries (event_id, attempt, turn, delivery) VALUES (?1, ?2, ?3, ?4)",
                params![
                    record.event_id,
                    record.attempt.cast_signed(),
                    record.turn,
                    record.delivery.map(InboxDeliveryDelivery::as_str),
                ],
            )?;
            Ok(())
        })
    }

    /// Deletes the record of `event_id` when it names `turn`. Waits at most `within` for a lock
    /// another connection holds.
    ///
    /// # Errors
    /// [`Error::Sqlite`], `SQLITE_BUSY` when the lock outlasts `within`.
    pub fn forget_delivery(
        &mut self,
        event_id: &str,
        turn: &str,
        within: Duration,
    ) -> Result<(), Error> {
        self.waiting(within, |conn| {
            conn.execute(
                "DELETE FROM deliveries WHERE event_id=?1 AND turn=?2",
                [event_id, turn],
            )?;
            Ok(())
        })
    }

    /// Commits `delivery` into the record of `event_id` when it names `turn` and has no
    /// delivery yet; false when there is no such record. Waits at most `within` for a lock
    /// another connection holds.
    ///
    /// # Errors
    /// [`Error::Sqlite`], `SQLITE_BUSY` when the lock outlasts `within`.
    pub fn settle_delivery(
        &mut self,
        event_id: &str,
        turn: &str,
        delivery: InboxDeliveryDelivery,
        within: Duration,
    ) -> Result<bool, Error> {
        self.waiting(within, |conn| {
            let updated = conn.execute(
                "UPDATE deliveries SET delivery=?3 WHERE event_id=?1 AND turn=?2 AND delivery IS NULL",
                [event_id, turn, delivery.as_str()],
            )?;
            Ok(updated == 1)
        })
    }

    /// Runs `op` on the connection waiting at most `within` for a lock another connection
    /// holds.
    fn waiting<T>(
        &self,
        within: Duration,
        op: impl FnOnce(&Connection) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.conn.busy_timeout(within)?;
        let out = op(&self.conn);
        self.conn.busy_timeout(self.busy)?;
        out
    }

    fn known(&self, session: u64) -> Result<(), Error> {
        if exists(&self.conn, session)? {
            Ok(())
        } else {
            Err(Error::UnknownSession(session))
        }
    }
}

/// The [`Session`] of a row of [`SESSION`].
fn session_row(r: &Row<'_>) -> rusqlite::Result<Session> {
    Ok(Session {
        id: r.get::<_, i64>(0)?.cast_unsigned(),
        key: r.get(1)?,
        system_prompt: r.get(2)?,
        route: r.get(3)?,
        parent: r.get::<_, Option<i64>>(4)?.map(i64::cast_unsigned),
        detached_turn: r.get(5)?,
    })
}

/// The session of `key` with the highest id that is not a background session, if any, read on
/// `conn`.
fn current_of(conn: &Connection, key: &str) -> Result<Option<Session>, Error> {
    Ok(conn
        .query_row(
            &format!("{SESSION} WHERE key=?1 AND parent IS NULL ORDER BY id DESC LIMIT 1"),
            [key],
            session_row,
        )
        .optional()?)
}

/// Inserts an empty session of `key` on `conn` and returns it.
fn insert_session(conn: &Connection, key: &str) -> Result<Session, Error> {
    conn.execute("INSERT INTO sessions (key) VALUES (?1)", [key])?;
    Ok(Session {
        id: conn.last_insert_rowid().cast_unsigned(),
        key: key.to_owned(),
        system_prompt: None,
        route: None,
        parent: None,
        detached_turn: None,
    })
}

/// Creates the background session of `turn`, the detached turn `detached`, inside `tx`: a child
/// of the turn's session with its key, system prompt and route, whose turn 1 is a copy of the
/// parent's live set with origin `compaction`; its id.
fn background(tx: &Connection, turn: Turn, detached: &str) -> Result<u64, Error> {
    if !exists(tx, turn.session)? {
        return Err(Error::UnknownSession(turn.session));
    }
    let next = next_turn(tx, turn.session)?;
    if turn.number != next {
        return Err(Error::StaleTurn {
            turn: turn.number,
            next,
        });
    }
    tx.execute(
        "INSERT INTO sessions (key, system_prompt, route, parent, detached_turn)
         SELECT key, system_prompt, route, id, ?2 FROM sessions WHERE id=?1",
        params![turn.session.cast_signed(), detached],
    )?;
    let child = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO messages (session, seq, turn, message, active, compacted, n, at, origin)
         SELECT ?2, row_number() OVER (ORDER BY seq) - 1, 1, message, 1, 0,
           ?3 + row_number() OVER (ORDER BY seq) - 1, at, 'compaction'
         FROM messages WHERE session=?1 AND active=1",
        params![turn.session.cast_signed(), child, next_n(tx)?],
    )?;
    Ok(child.cast_unsigned())
}

/// Where a running turn writes in the journal: the turn it took at its start, until
/// [`Home::rehome`] moves it to a background child session. A write and a re-home never
/// interleave; clones share the target.
#[derive(Debug, Clone)]
pub struct Home(Arc<Mutex<Homes>>);

#[derive(Debug)]
struct Homes {
    start: Turn,
    target: Turn,
}

impl Home {
    /// The home of the turn that started as `start`.
    pub fn new(start: Turn) -> Self {
        Self(Arc::new(Mutex::new(Homes {
            start,
            target: start,
        })))
    }

    /// The turn the next write goes under.
    pub fn turn(&self) -> Turn {
        self.lock().target
    }

    /// Moves every later write to a new background session of the target's session holding the
    /// detached turn `detached` ([`Journal::background_session`]), under that session's next
    /// turn; returns the new session.
    ///
    /// # Errors
    /// Those of [`Journal::background_session`] and [`Journal::next_turn`]; the target is then
    /// unchanged.
    pub fn rehome(&self, journal: &mut Journal, detached: &str) -> Result<Session, Error> {
        let mut homes = self.lock();
        let child = journal.background_session(homes.target, detached)?;
        homes.target = journal.next_turn(child.id)?;
        Ok(child)
    }

    /// [`Home::rehome`] that also appends the turn's start, in the same transaction, as `input`
    /// and the assistant message `hand_off` and records `detached` ([`Journal::detach`]): the
    /// session the turn started in gets the request and its hand-off as one completed turn.
    ///
    /// # Errors
    /// Those of [`Journal::detach`] and [`Journal::next_turn`]; the target is then unchanged.
    pub fn detach(
        &self,
        journal: &mut Journal,
        detached: detached::Start<'_>,
        turn: (&[Message], &Message),
        at: i64,
    ) -> Result<Session, Error> {
        let mut homes = self.lock();
        let child = journal.detach(homes.target, detached, turn, at)?;
        homes.target = journal.next_turn(child.id)?;
        Ok(child)
    }

    /// [`Journal::append`] of the turn under the target.
    ///
    /// # Errors
    /// Those of [`Journal::append`].
    pub fn append(
        &self,
        journal: &mut Journal,
        input: &[Message],
        outcome: &Outcome,
        at: i64,
    ) -> Result<(), Error> {
        let homes = self.lock();
        journal.append_as(homes.target, homes.start, input, outcome, at)
    }

    /// [`Journal::compact`] of the target's session.
    ///
    /// # Errors
    /// Those of [`Journal::compact`].
    pub fn compact(
        &self,
        journal: &mut Journal,
        compacted: &[Message],
        at: i64,
    ) -> Result<(), Error> {
        let homes = self.lock();
        journal.compact(homes.target.session, compacted, at)
    }

    fn lock(&self) -> MutexGuard<'_, Homes> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The target as `session=<id> turn=<n>`, read when formatted; inside [`Writer::write`] the
/// target a write went under, as the writer moves it only while it holds the journal.
impl fmt::Display for Home {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let target = self.turn();
        write!(f, "session={} turn={}", target.session, target.number)
    }
}

/// Seconds since the unix epoch, the time the journal writes; a clock set before it reads 0.
pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().cast_signed())
}

/// Replaces the file `name` in `dir`, created 0700 when missing, with `bytes`: a 0600 temporary
/// file written and synced, renamed over it, and the directory synced.
///
/// # Errors
/// Any I/O failure; the file is then the old one.
pub fn replace_file(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let temporary = dir.join(format!(".{name}.tmp"));
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, dir.join(name))?;
    std::fs::File::open(dir)?.sync_all()
}

/// Checks that `key` is a session key: 1 to [`MAX_KEY_CHARS`] chars.
///
/// # Errors
/// [`Error::InvalidKey`].
pub fn check_key(key: &str) -> Result<(), Error> {
    if key.is_empty() || key.chars().count() > MAX_KEY_CHARS {
        return Err(Error::InvalidKey);
    }
    Ok(())
}

fn exists(conn: &Connection, session: u64) -> Result<bool, Error> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM sessions WHERE id=?1",
            [session.cast_signed()],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Marks the live messages of `session` archived by a compaction.
fn archive_live(conn: &Connection, session: u64) -> Result<(), Error> {
    conn.execute(
        "UPDATE messages SET active=0, compacted=1 WHERE session=?1 AND active=1",
        [session.cast_signed()],
    )?;
    Ok(())
}

/// Stores `tokens` as the wait of the next proactive prune of session `session` (C8
/// `PruneRearm`), or with 0 removes it.
fn store_prune_rearm(conn: &Connection, session: u64, tokens: u64) -> Result<(), Error> {
    let name = format!("{PRUNE_REARM}{session}");
    if tokens == 0 {
        conn.execute("DELETE FROM settings WHERE name=?1", [name])?;
    } else {
        conn.execute(
            "INSERT INTO settings (name, value) VALUES (?1, ?2)
             ON CONFLICT (name) DO UPDATE SET value=excluded.value",
            params![name, tokens.to_string()],
        )?;
    }
    Ok(())
}

/// Inserts `messages` of `turn` written at Unix time `at` with `origin` after the highest `seq`
/// of its session and the highest `n` of the journal, live or archived by a compaction; a `turn`
/// message gets its history index row, its tool results named by the calls in `names`.
fn insert_messages<'a>(
    conn: &Connection,
    turn: Turn,
    at: i64,
    live: bool,
    origin: MessageOrigin,
    messages: impl IntoIterator<Item = &'a Message>,
    names: &HashMap<&str, &str>,
) -> Result<(), Error> {
    let first_seq: i64 = conn.query_row(
        "SELECT count(*) FROM messages WHERE session=?1",
        [turn.session.cast_signed()],
        |r| r.get(0),
    )?;
    let first_n = next_n(conn)?;
    let mut insert = conn.prepare(
        "INSERT INTO messages (session, seq, turn, message, active, compacted, n, at, origin) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    let mut indexed = (origin == MessageOrigin::Turn)
        .then(|| conn.prepare(INDEX))
        .transpose()?;
    for ((seq, n), message) in (first_seq..).zip(first_n..).zip(messages) {
        insert.execute(params![
            turn.session.cast_signed(),
            seq,
            turn.number.cast_signed(),
            serde_json::to_string(message)?,
            live,
            !live,
            n,
            at,
            origin.as_str(),
        ])?;
        if let Some(indexed) = &mut indexed {
            index(indexed, n, message, names)?;
        }
    }
    Ok(())
}

/// Writes the history index row of message `n` with `insert`, a prepared [`INDEX`].
fn index(
    insert: &mut Statement<'_>,
    n: i64,
    message: &Message,
    names: &HashMap<&str, &str>,
) -> Result<(), Error> {
    let text = compress::index_text(message, names)?;
    insert.execute(params![
        n,
        text.content,
        text.tool_name,
        text.tool_calls,
        text.role.as_str()
    ])?;
    Ok(())
}

/// The `n` the next inserted message gets: one past the highest of the journal.
fn next_n(conn: &Connection) -> Result<i64, Error> {
    Ok(
        conn.query_row("SELECT coalesce(max(n), 0) + 1 FROM messages", [], |r| {
            r.get(0)
        })?,
    )
}

/// One past the highest turn with a stored message or step; 1 for an empty session.
fn next_turn(conn: &Connection, session: u64) -> Result<u64, Error> {
    let last: Option<i64> = conn.query_row(
        "SELECT max(turn) FROM (SELECT turn FROM messages WHERE session=?1 UNION ALL SELECT turn FROM steps WHERE session=?1)",
        [session.cast_signed()],
        |r| r.get(0),
    )?;
    Ok(last.map_or(1, |t| t.cast_unsigned() + 1))
}

fn object(text: &str) -> Result<Map<String, Value>, Error> {
    Ok(serde_json::from_slice(text.as_bytes())?)
}
