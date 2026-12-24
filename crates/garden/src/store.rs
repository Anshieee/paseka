//! SQLite storage of the garden: domains, entities with aliases, fact versions on two time
//! axes, an FTS5 index and embedding vectors (ADR-0044), and the tables of the places bed that
//! [`crate::places`] writes (ADR-0080).
//!
//! Rows of `facts` are append-only; the only in-place change is closing a version
//! (`superseded_at`, `superseded_by`). A new version of a single-valued attribute supersedes the
//! overlapping current versions and writes closed copies of the parts of their validity it does
//! not cover; a backfilled one ends where a later current version starts. A copy already
//! history when written (`valid_to` at or before `recorded_at`) has no `expires_at`; a slice
//! still valid then keeps the original's. Secret facts never enter the FTS index or the vector
//! table; they are reached only through their entity ([`Store::find_entities`] then
//! [`Store::facts_of`]).
//!
//! The seedbed holds the day's unprocessed candidates as records (ADR-0055 section 1): rows of
//! `seedbed`, never deleted, whose only change is setting `processed_at` and `outcome` once. A
//! non-secret record is the row `-seq` of `fact_fts`, so one lexical query ranks records among
//! facts; a record never gets a vector. After its processing a record from a curated document
//! stays in that query as a passage (`document_record`). A record is forgotten while one of its
//! rows of `seed_marks` is not lifted, and the marks are never deleted; the facts a forgotten
//! ref reaches wait in `forget_queue` until the night closes them with no new version and marks
//! the row taken (ADR-0051 section 5).
//!
//! Each entity merge is a row of `merge_journal` that [`Store::unmerge`] reverses, and every
//! verdict on a pair of entities a row of `merge_verdicts`. Each split of an entity is a row of
//! `split_journal` that [`Store::unsplit`] reverses. The owner's marks of important
//! people are rows of `important_people` ([`crate::people`]), and the summaries of people the night
//! wrote rows of `person_summaries`. Each decision of the owner is also a row of the append-only
//! `decision_journal` ([`crate::decisions`]).

mod entities;
mod facts;
mod lexical;
mod merges;
mod rows;
mod schema;
mod seedbed;
mod splits;
mod unit;
mod vectors;
mod visibility;

use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rusqlite::{Connection, ErrorCode, OpenFlags};

use self::schema::{MEMORY_BOUND, create, user_version};
use self::unit::Depth;
use crate::model::{Attrs, Domain, Entity, EntityId, EntityKind, ModelError, TtlTable};

pub use self::entities::parse_domains;
pub(crate) use self::entities::{load_entity, norm};
pub(crate) use self::merges::merge_keys;
pub use self::merges::{MergeOrigin, MergeRecord, MergeVerdict, Merged, Sameness};
pub(crate) use self::rows::{HOLDS, JUDGED};
pub use self::schema::{ALPHA9_VERSION, SCHEMA_VERSION};
pub use self::seedbed::{
    Changed, Cleared, ForgetQueued, ForgetRef, HISTORY_REF_PREFIX, Indexed, SeedMark, SeedRecord,
};
pub use self::splits::{Split, SplitInto, SplitOrder, Unsplit};
pub use self::vectors::{ModelChecks, PASSAGE_TRIES, ResidentVector};
pub use self::visibility::{Link, LinkReason};
pub(crate) use self::visibility::{add_sources, link, unlink};

/// An error of the store.
#[derive(Debug)]
pub enum StoreError {
    /// SQLite failed.
    Sqlite(rusqlite::Error),
    /// The input breaks a rule of the garden; the text says which.
    Invalid(String),
    /// No such fact, entity or domain.
    NotFound(String),
    /// A stored row cannot be decoded.
    Corrupt(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "sqlite: {e}"),
            Self::Invalid(s) => write!(f, "invalid: {s}"),
            Self::NotFound(s) => write!(f, "not found: {s}"),
            Self::Corrupt(s) => write!(f, "corrupt row: {s}"),
        }
    }
}

impl StoreError {
    /// A short name of the kind of failure, free of any stored or proposed text.
    pub fn class(&self) -> &'static str {
        match self {
            Self::Sqlite(e) => sqlite_class(e),
            Self::Invalid(_) => "invalid",
            Self::NotFound(_) => "not_found",
            Self::Corrupt(_) => "corrupt_row",
        }
    }
}

/// [`StoreError::class`] of a SQLite failure.
pub fn sqlite_class(e: &rusqlite::Error) -> &'static str {
    match e.sqlite_error_code() {
        Some(ErrorCode::ConstraintViolation) => "sqlite_constraint",
        Some(ErrorCode::ReadOnly) => "sqlite_readonly",
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => "sqlite_busy",
        Some(ErrorCode::DiskFull) => "sqlite_full",
        Some(ErrorCode::SystemIoFailure) => "sqlite_io",
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => "sqlite_corrupt",
        _ => "sqlite",
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(e) => Some(e),
            _ => None,
        }
    }
}

impl From<ModelError> for StoreError {
    fn from(e: ModelError) -> Self {
        Self::Invalid(e.to_string())
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

fn invalid<T>(msg: impl Into<String>) -> Result<T, StoreError> {
    Err(StoreError::Invalid(msg.into()))
}

/// The garden's storage on one SQLite database.
pub struct Store {
    conn: Connection,
    ttl: TtlTable,
    owner: bool,
}

/// The fixed id of the owner's entity, which [`Store::keep_owner`] writes.
pub const OWNER: &str = "owner";

/// The one read-write connection of a process to a store file (ADR-0108): the daemon's server
/// and worker write through it, each holding it for one operation, and read through their own
/// [`Writer::reader`] connections.
#[derive(Clone, Debug)]
pub struct Writer(Arc<Mutex<Store>>);

impl Writer {
    /// The writer over `store`, opened by [`Store::open`].
    pub fn new(store: Store) -> Self {
        Self(Arc::new(Mutex::new(store)))
    }

    /// The store, held until the guard drops. A holder that panicked left its unit of work
    /// rolled back, so the store is handed on as it is.
    pub fn lock(&self) -> MutexGuard<'_, Store> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new read-only connection to the writer's file ([`Store::open_read_only`]), with the
    /// writer's TTL table and owner.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] for a store in memory, which has no file to read beside it, and
    /// those of [`Store::open_read_only`].
    pub fn reader(&self) -> Result<Store, StoreError> {
        let store = self.lock();
        let Some(file) = store.conn.path().filter(|p| !p.is_empty()) else {
            return invalid("a store in memory has no file to read beside its writer");
        };
        let mut reader = Store::open_read_only(Path::new(file))?;
        reader.ttl = store.ttl.clone();
        reader.owner = store.owner;
        Ok(reader)
    }
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store").finish_non_exhaustive()
    }
}

impl Store {
    /// Opens or creates the database at `path` in WAL mode with a bounded page cache.
    ///
    /// # Errors
    ///
    /// SQLite errors, or [`StoreError::Invalid`] for a journal mode SQLite did not set to WAL or
    /// a store of another schema version than [`SCHEMA_VERSION`].
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return invalid(format!("journal mode {mode}, not wal"));
        }
        conn.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000;")?;
        conn.execute_batch(MEMORY_BOUND)?;
        Self::init(conn)
    }

    /// Opens the existing store at `path` read-only, for reads beside its writer: no migration
    /// and no write lock, so in WAL it neither blocks a write nor waits for one. Every write
    /// through it fails.
    ///
    /// # Errors
    ///
    /// SQLite errors, as for a missing file, or [`StoreError::Invalid`] for a store of another
    /// schema version than [`SCHEMA_VERSION`].
    pub fn open_read_only(path: &Path) -> Result<Self, StoreError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let conn = Connection::open_with_flags(path, flags)?;
        conn.execute_batch("PRAGMA busy_timeout = 5000;")?;
        conn.execute_batch(MEMORY_BOUND)?;
        let have = user_version(&conn)?;
        if have != SCHEMA_VERSION {
            return invalid(format!(
                "schema version {have}, not {SCHEMA_VERSION}: the writer opens the store first"
            ));
        }
        Ok(Self {
            conn,
            ttl: TtlTable::default(),
            owner: false,
        })
    }

    /// Opens a fresh in-memory database.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self, StoreError> {
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        create(&mut conn)?;
        Ok(Self {
            conn,
            ttl: TtlTable::default(),
            owner: false,
        })
    }

    /// The connection; other modules of the crate may keep their own tables in it.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Schema version (`PRAGMA user_version`) of the open database.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn schema_version(&self) -> Result<i64, StoreError> {
        user_version(&self.conn)
    }

    /// Runs `f` as one unit of work: what it writes through the store commits when it returns
    /// `Ok` and is rolled back when it returns `Err`. Units nest; an inner unit that fails rolls
    /// back only its own writes. The outermost unit holds the write lock from its start.
    ///
    /// # Errors
    ///
    /// The error of `f`, or the SQLite failure that kept the unit from starting, committing or
    /// rolling back.
    pub fn atomically<T, E: From<StoreError>>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> Result<T, E> {
        let depth = Depth::begin(&self.conn)?;
        let out = match f(self) {
            Ok(v) => match depth.end(&self.conn) {
                Ok(()) => return Ok(v),
                Err(e) => Err(e.into()),
            },
            Err(e) => Err(e),
        };
        depth.undo(&self.conn)?;
        out
    }

    /// The TTL table used to fill missing expiries and reject never-cached facts.
    pub fn ttl_table(&self) -> &TtlTable {
        &self.ttl
    }

    /// Replaces the TTL table (a config override).
    pub fn set_ttl_table(&mut self, t: TtlTable) {
        self.ttl = t;
    }

    /// Writes the owner's entity: id [`OWNER`], kind person, `name`, its stored domain and every
    /// alias it had with `aliases` added, by the write that resolves no names. Afterwards
    /// [`Store::owner`] answers it.
    ///
    /// # Errors
    ///
    /// As [`Store::upsert_entity_unresolved`]: an empty name, or an [`OWNER`] merged away.
    pub fn keep_owner(&mut self, name: &str, aliases: &[String]) -> Result<(), StoreError> {
        let id = EntityId(OWNER.to_owned());
        let stored = self.entity(&id)?;
        let domain = stored.as_ref().and_then(|e| e.domain.clone());
        let mut kept = stored.map_or_else(Vec::new, |e| e.aliases);
        for alias in aliases {
            if !kept.iter().any(|k| norm(k) == norm(alias)) {
                kept.push(alias.clone());
            }
        }
        self.upsert_entity_unresolved(&Entity {
            id,
            kind: EntityKind::Person,
            name: name.to_owned(),
            aliases: kept,
            domain,
            attrs: Attrs::None,
        })?;
        self.owner = true;
        Ok(())
    }

    /// The owner's entity once [`Store::keep_owner`] wrote it, as its survivor; else `None`.
    ///
    /// # Errors
    ///
    /// SQLite errors, or [`StoreError::NotFound`] when the kept owner's entity is gone.
    pub fn owner(&self) -> Result<Option<Entity>, StoreError> {
        if !self.owner {
            return Ok(None);
        }
        self.survivor(&EntityId(OWNER.to_owned()))?
            .map(Some)
            .ok_or_else(|| StoreError::NotFound(format!("entity {OWNER}")))
    }
}

/// The starting domains of the garden, each bound to a Wikidata class, parents first.
///
/// # Errors
///
/// [`StoreError::Corrupt`] if the built-in data does not parse.
pub fn starting_domains() -> Result<Vec<Domain>, StoreError> {
    parse_domains(include_str!("starting_domains.json"))
}
