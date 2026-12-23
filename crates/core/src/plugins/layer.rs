//! The core data layer (ADR-0167 sections 1 to 4, 7 and 10): typed records in
//! `<plugins.state>/data.sqlite`, each with every path it came by and the revisions of what it
//! shows. Only the process holding `host.lock` opens it; `rule` holds each type's merge rule.

mod rule;

use std::fmt;
use std::path::Path;

use rusqlite::types::Value as Sql;
use rusqlite::{Connection, OptionalExtension, Transaction, params, params_from_iter};
use serde_json::{Map, Value};

use rule::Shown;
pub use rule::{Field, FieldType, Form, HAND, Moment, Schema, Time, Type, UserType};
pub(super) use rule::{date_days, is_date};

const PRAGMAS: &str =
    "PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;";

/// The schema version this host writes into `PRAGMA user_version`, the one of v0.1.0-alpha.9; a
/// file of another version is refused (ADR-0175).
pub const SCHEMA_VERSION: i64 = 2;

/// The schema a new file is created with, the one v0.1.0-alpha.9 left after its migrations. A
/// `mark` of kind `import` is an import of v0.1.0-alpha.9 that this host no longer runs.
const SCHEMA: &str = "
CREATE TABLE record (
  id INTEGER PRIMARY KEY,
  type TEXT NOT NULL,
  at INTEGER, at_offset INTEGER, at_local TEXT,
  start INTEGER, start_offset INTEGER, start_local TEXT,
  \"end\" INTEGER, end_offset INTEGER, end_local TEXT,
  day TEXT NOT NULL,
  value TEXT NOT NULL,
  corrected INTEGER NOT NULL DEFAULT 0,
  revision INTEGER NOT NULL DEFAULT 1,
  deleted TEXT CHECK (deleted IN ('source', 'owner')),
  created_at INTEGER NOT NULL
);
CREATE INDEX record_day ON record (type, day);
CREATE INDEX record_at ON record (type, at);
CREATE INDEX record_start ON record (type, start);
CREATE TABLE source (
  type TEXT NOT NULL,
  source_ref TEXT NOT NULL,
  record_id INTEGER NOT NULL REFERENCES record(id),
  writer TEXT NOT NULL,
  source TEXT NOT NULL,
  delivered TEXT NOT NULL,
  at INTEGER, at_offset INTEGER, at_local TEXT,
  start INTEGER, start_offset INTEGER, start_local TEXT,
  \"end\" INTEGER, end_offset INTEGER, end_local TEXT,
  value TEXT NOT NULL,
  first_seen INTEGER NOT NULL,
  last_seen INTEGER NOT NULL,
  removed INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (type, source_ref)
);
CREATE INDEX source_record ON source (record_id);
CREATE TABLE revision (
  record_id INTEGER NOT NULL REFERENCES record(id),
  revision INTEGER NOT NULL,
  at INTEGER NOT NULL,
  cause TEXT NOT NULL,
  source_ref TEXT,
  reason TEXT,
  previous TEXT NOT NULL,
  PRIMARY KEY (record_id, revision)
);
CREATE TABLE mark (
  package TEXT NOT NULL,
  type TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('replay', 'import')),
  at INTEGER NOT NULL,
  PRIMARY KEY (package, type, kind)
);
";

/// The most records one query answers.
pub const MAX_LIMIT: usize = 500;

const TIME_COLUMNS: &str = "at, at_offset, at_local, start, start_offset, start_local, \"end\", \
                            end_offset, end_local";
const RECORD_SELECT: &str = "SELECT id, type, at, at_offset, at_local, start, start_offset, \
                             start_local, \"end\", end_offset, end_local, day, value, corrected, \
                             revision, deleted FROM record";

/// Why the layer refused or failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The request or a record is malformed; the text names a field, never a value.
    Invalid(String),
    /// No live record of the type with that id.
    NotFound(String),
    /// The owner saw a revision that is no longer current.
    Stale(String),
    /// The store failed.
    Store(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(m) | Self::NotFound(m) | Self::Stale(m) | Self::Store(m) => {
                f.write_str(m)
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Store(format!("data.sqlite: {e}"))
    }
}

/// Why a record's shown time or value changed, or why it was deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// A new path joined and changed what is shown.
    SourceAdded,
    /// A path was delivered again with other values, or a removed path came back.
    SourceChanged,
    /// A path's source sent `deleted`.
    SourceRemoved,
    /// The primary source changed.
    PrimaryChanged,
    /// The owner corrected it.
    OwnerCorrected,
    /// The owner deleted it.
    OwnerDeleted,
    /// The import of v0.1.0-alpha.9 moved it into the layer; read, never written now.
    Imported,
}

impl Cause {
    /// The cause as the store keeps it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SourceAdded => "source_added",
            Self::SourceChanged => "source_changed",
            Self::SourceRemoved => "source_removed",
            Self::PrimaryChanged => "primary_changed",
            Self::OwnerCorrected => "owner_corrected",
            Self::OwnerDeleted => "owner_deleted",
            Self::Imported => "imported",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [
            Self::SourceAdded,
            Self::SourceChanged,
            Self::SourceRemoved,
            Self::PrimaryChanged,
            Self::OwnerCorrected,
            Self::OwnerDeleted,
            Self::Imported,
        ]
        .into_iter()
        .find(|c| c.as_str() == text)
    }
}

/// One path of a record as a read answers it.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    /// The connector's name, or [`HAND`] for the owner's own entry.
    pub source: String,
    /// The package that wrote it.
    pub writer: String,
    /// Its `source_ref`.
    pub source_ref: String,
    /// The record exactly as last delivered.
    pub delivered: Value,
    /// When it was last delivered, Unix seconds.
    pub last_seen: i64,
    /// Its source sent `deleted`.
    pub removed: bool,
}

/// One record as a read answers it.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// Its id.
    pub id: i64,
    /// Its type's name.
    pub ty: String,
    /// The current revision, 1 for a record never changed.
    pub revision: i64,
    /// The shown time.
    pub time: Time,
    /// The record's own day.
    pub day: String,
    /// The shown value.
    pub value: Map<String, Value>,
    /// The owner corrected it.
    pub corrected: bool,
    /// It is deleted.
    pub deleted: bool,
    /// Every path it came by, in the order they were linked.
    pub sources: Vec<Source>,
}

/// One kept previous version of a record.
#[derive(Debug, Clone, PartialEq)]
pub struct Revision {
    /// The revision the previous version had.
    pub revision: i64,
    /// When it changed, Unix seconds.
    pub at: i64,
    /// Why.
    pub cause: Cause,
    /// The path that caused it, when a source did.
    pub source_ref: Option<String>,
    /// The owner's reason, when the owner did.
    pub reason: Option<String>,
    /// The previous version as JSON.
    pub previous: Value,
}

/// A batch of records of one stored type from one writer.
#[derive(Debug, Clone, Copy)]
pub struct Batch<'a> {
    /// The type.
    pub ty: Type<'a>,
    /// The writing package: the first part of every `source_ref`.
    pub writer: &'a str,
    /// The records as delivered: `source_ref`, the time in the type's form, the value and
    /// optional `deleted`.
    pub records: &'a [Value],
    /// The core setting `primary_source`, if set.
    pub primary: Option<&'a str>,
    /// Now, Unix seconds.
    pub now: i64,
}

/// What a batch changed: the ids of records created, revised, deleted, or with a path added,
/// changed or removed, each once in the order first changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filed {
    /// The changed records.
    pub changed: Vec<i64>,
}

/// The owner's change of a record.
#[derive(Debug, Clone, Copy)]
pub enum Change<'a> {
    /// Set these time or value fields.
    Set(&'a Map<String, Value>),
    /// Delete the record.
    Delete,
}

/// The owner's correction or deletion of one record.
#[derive(Debug, Clone, Copy)]
pub struct Correction<'a> {
    /// The type.
    pub ty: Type<'a>,
    /// The record.
    pub id: i64,
    /// The revision the owner saw; refused as stale when it is not current.
    pub revision: Option<i64>,
    /// What to change.
    pub change: Change<'a>,
    /// The owner's reason.
    pub reason: &'a str,
    /// Now, Unix seconds.
    pub now: i64,
}

/// Which records a query reads.
#[derive(Debug, Clone, Copy)]
pub enum Select<'a> {
    /// By the record's `day`, both ends included.
    Days {
        /// The first day `YYYY-MM-DD`.
        from: &'a str,
        /// The last day `YYYY-MM-DD`.
        to: &'a str,
    },
    /// By id.
    Ids(&'a [i64]),
}

/// A read of one type's records, in id order.
#[derive(Debug, Clone, Copy)]
pub struct Query<'a> {
    /// The type.
    pub ty: Type<'a>,
    /// Which records.
    pub select: Select<'a>,
    /// Deleted records too.
    pub deleted: bool,
    /// Only ids after this one: the `next` of the page before.
    pub after: Option<i64>,
    /// At most this many, 1 to [`MAX_LIMIT`].
    pub limit: usize,
}

/// One page of a query.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// The records.
    pub records: Vec<Record>,
    /// The `after` of the next page while more follow.
    pub next: Option<i64>,
}

/// How a record was deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deleted {
    Source,
    Owner,
}

impl Deleted {
    fn as_str(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Owner => "owner",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [Self::Source, Self::Owner]
            .into_iter()
            .find(|d| d.as_str() == text)
    }
}

/// A record row.
#[derive(Debug, Clone)]
struct Row {
    id: i64,
    ty: String,
    shown: Shown,
    day: String,
    corrected: bool,
    revision: i64,
    deleted: Option<Deleted>,
}

pub(super) fn corrupt(what: &str) -> rusqlite::Error {
    rusqlite::Error::InvalidColumnName(what.to_owned())
}

fn json_map(text: &str) -> rusqlite::Result<Map<String, Value>> {
    match serde_json::from_slice(text.as_bytes()) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(corrupt("value is not a JSON object")),
    }
}

/// The time of the nine time columns from `first`, or `day` for the form `day`, whose time
/// columns are empty.
fn time_at(r: &rusqlite::Row<'_>, first: usize, day: Option<String>) -> rusqlite::Result<Time> {
    let moment = |i: usize| -> rusqlite::Result<Option<Moment>> {
        let unix: Option<i64> = r.get(i)?;
        let Some(unix) = unix else { return Ok(None) };
        Ok(Some(Moment {
            unix,
            offset: r.get(i + 1)?,
            local: r.get(i + 2)?,
        }))
    };
    match (moment(first)?, moment(first + 3)?, moment(first + 6)?) {
        (Some(at), None, None) => Ok(Time::Instant(at)),
        (None, Some(start), Some(end)) => Ok(Time::Interval { start, end }),
        (None, None, None) => day
            .map(Time::Day)
            .ok_or_else(|| corrupt("a time is neither an instant, an interval nor a day")),
        _ => Err(corrupt(
            "a time is neither an instant, an interval nor a day",
        )),
    }
}

/// The nine time columns' values of `time`.
fn time_values(time: &Time) -> Vec<Sql> {
    let moment = |m: Option<&Moment>| match m {
        Some(m) => [
            Sql::Integer(m.unix),
            Sql::Integer(m.offset),
            Sql::Text(m.local.clone()),
        ],
        None => [Sql::Null, Sql::Null, Sql::Null],
    };
    let (at, start, end) = match time {
        Time::Instant(at) => (Some(at), None, None),
        Time::Interval { start, end } => (None, Some(start), Some(end)),
        Time::Day(_) => (None, None, None),
    };
    [moment(at), moment(start), moment(end)].concat()
}

/// The `day` of a record as delivered, none when it has none.
fn delivered_day(delivered: &str) -> Option<String> {
    let record: Value = serde_json::from_slice(delivered.as_bytes()).ok()?;
    record.get("day")?.as_str().map(str::to_owned)
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    let deleted: Option<String> = r.get(15)?;
    Ok(Row {
        id: r.get(0)?,
        ty: r.get(1)?,
        shown: Shown {
            time: time_at(r, 2, r.get(11)?)?,
            value: json_map(&r.get::<_, String>(12)?)?,
        },
        day: r.get(11)?,
        corrected: r.get(13)?,
        revision: r.get(14)?,
        deleted: deleted
            .map(|d| Deleted::parse(&d).ok_or_else(|| corrupt("an unknown deletion")))
            .transpose()?,
    })
}

/// The time fields of `time` as JSON: RFC 3339 and local.
fn time_json(time: &Time) -> Map<String, Value> {
    let mut out = Map::new();
    let mut put = |key: &str, m: &Moment| {
        out.insert(key.to_owned(), Value::from(m.rfc3339()));
        out.insert(format!("{key}_local"), Value::from(m.local.clone()));
    };
    match time {
        Time::Instant(at) => put("at", at),
        Time::Interval { start, end } => {
            put("start", start);
            put("end", end);
        }
        Time::Day(_) => {}
    }
    out
}

/// The version of `row` a revision keeps.
fn version(row: &Row) -> Value {
    let mut out = time_json(&row.shown.time);
    out.insert("day".to_owned(), Value::from(row.day.clone()));
    out.insert("value".to_owned(), Value::Object(row.shown.value.clone()));
    out.insert("corrected".to_owned(), Value::from(row.corrected));
    out.insert(
        "deleted".to_owned(),
        Value::from(row.deleted.map(Deleted::as_str)),
    );
    out.insert("revision".to_owned(), Value::from(row.revision));
    Value::Object(out)
}

/// A delivered record: its path's parts, and its time and value unless it says `deleted`.
struct Incoming<'a> {
    source_ref: &'a str,
    source: &'a str,
    delivered: &'a Value,
    shown: Option<Shown>,
}

fn incoming<'a>(ty: Type, writer: &'a str, delivered: &'a Value) -> Result<Incoming<'a>, Error> {
    let record = delivered
        .as_object()
        .ok_or_else(|| Error::Invalid(format!("a {} record is not an object", ty.as_str())))?;
    let source_ref = record
        .get("source_ref")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Invalid(format!("a {} record has no source_ref", ty.as_str())))?;
    let mut parts = source_ref.splitn(3, ':');
    let (Some(first), Some(what), Some(id)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(Error::Invalid(format!(
            "{source_ref}: source_ref is not <writer>:<what>:<id>"
        )));
    };
    if first != writer || what.is_empty() || id.is_empty() {
        return Err(Error::Invalid(format!(
            "{source_ref}: source_ref is not <writer>:<what>:<id> of writer {writer}"
        )));
    }
    let deleted = match record.get("deleted") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return Err(Error::Invalid(format!(
                "{source_ref}: deleted is not a bool"
            )));
        }
    };
    let shown = if deleted {
        None
    } else {
        Some(
            rule::parse(ty, record)
                .map_err(|why| Error::Invalid(format!("{source_ref}: {why}")))?,
        )
    };
    Ok(Incoming {
        source_ref,
        source: if what == HAND { HAND } else { writer },
        delivered,
        shown,
    })
}

/// Checks one delivered record of `ty` from `writer` as [`Layer::file`] reads it.
///
/// # Errors
/// The record would refuse its batch: why, naming a field and never a value.
pub fn check(ty: Type, writer: &str, record: &Value) -> Result<(), String> {
    incoming(ty, writer, record).map(|_| ()).map_err(|e| {
        let text = e.to_string();
        let source_ref = record.get("source_ref").and_then(Value::as_str);
        match source_ref.and_then(|r| text.strip_prefix(r)?.strip_prefix(": ")) {
            Some(why) => why.to_owned(),
            None => text,
        }
    })
}

/// The open layer.
#[derive(Debug)]
pub struct Layer {
    conn: Connection,
    day_start: i64,
}

/// One filing step's context.
struct Cx<'a> {
    tx: &'a Transaction<'a>,
    ty: Type<'a>,
    setting: Option<&'a str>,
    now: i64,
    day_start: i64,
}

impl Cx<'_> {
    fn record(&self, id: i64) -> Result<Row, Error> {
        Ok(self
            .tx
            .query_row(&format!("{RECORD_SELECT} WHERE id = ?1"), params![id], row)?)
    }

    /// The primary source: the setting, else the first connector a record of the type was filed
    /// from.
    fn primary(&self) -> Result<Option<String>, Error> {
        if let Some(p) = self.setting {
            return Ok(Some(p.to_owned()));
        }
        Ok(self
            .tx
            .query_row(
                "SELECT source FROM source WHERE type = ?1 AND source != ?2 ORDER BY rowid LIMIT 1",
                params![self.ty.as_str(), HAND],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The live paths of record `id` in link order.
    fn live_paths(&self, id: i64) -> Result<Vec<rule::Path>, Error> {
        let mut stmt = self.tx.prepare(&format!(
            "SELECT source, value, {TIME_COLUMNS}, delivered FROM source
             WHERE record_id = ?1 AND removed = 0 ORDER BY rowid"
        ))?;
        let rows = stmt.query_map(params![id], |r| {
            Ok(rule::Path {
                source: r.get(0)?,
                shown: Shown {
                    value: json_map(&r.get::<_, String>(1)?)?,
                    time: time_at(r, 2, delivered_day(&r.get::<_, String>(11)?))?,
                },
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Keeps the previous version of `row` with `cause` and counts a revision.
    fn revise(
        &self,
        row: &Row,
        cause: Cause,
        source_ref: Option<&str>,
        reason: Option<&str>,
    ) -> Result<(), Error> {
        self.tx.execute(
            "INSERT INTO revision (record_id, revision, at, cause, source_ref, reason, previous)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                row.id,
                row.revision,
                self.now,
                cause.as_str(),
                source_ref,
                reason,
                version(row).to_string()
            ],
        )?;
        self.tx.execute(
            "UPDATE record SET revision = revision + 1 WHERE id = ?1",
            params![row.id],
        )?;
        Ok(())
    }

    /// Writes `shown` on record `id` with its day; `corrected` marks the owner's correction.
    fn show(&self, id: i64, shown: &Shown, corrected: bool) -> Result<(), Error> {
        let day = rule::day(&shown.time, self.day_start).map_err(Error::Invalid)?;
        let mut values = time_values(&shown.time);
        values.extend([
            Sql::Text(day),
            Sql::Text(Value::Object(shown.value.clone()).to_string()),
            Sql::Integer(i64::from(corrected)),
            Sql::Integer(id),
        ]);
        self.tx.execute(
            "UPDATE record SET at = ?1, at_offset = ?2, at_local = ?3, start = ?4,
                    start_offset = ?5, start_local = ?6, \"end\" = ?7, end_offset = ?8,
                    end_local = ?9, day = ?10, value = ?11, corrected = ?12, deleted = NULL
             WHERE id = ?13",
            params_from_iter(values),
        )?;
        Ok(())
    }

    /// Shows on `row`, live or deleted by its sources, what its live paths give under the type's
    /// rule; a change, or a revival, keeps the previous version with `cause`. With no live path
    /// and no correction left the record is deleted. Answers whether anything changed.
    fn refresh(&self, row: &Row, cause: Cause, source_ref: Option<&str>) -> Result<bool, Error> {
        let paths = self.live_paths(row.id)?;
        let primary = self.primary()?;
        let owner = row.corrected.then_some(&row.shown);
        match rule::shown(self.ty, &paths, primary.as_deref(), owner) {
            None if row.deleted.is_some() => Ok(false),
            None => {
                self.revise(row, Cause::SourceRemoved, source_ref, None)?;
                self.tx.execute(
                    "UPDATE record SET deleted = 'source' WHERE id = ?1",
                    params![row.id],
                )?;
                Ok(true)
            }
            Some(next) if row.deleted.is_none() && next == row.shown => Ok(false),
            Some(next) => {
                self.revise(row, cause, source_ref, None)?;
                self.show(row.id, &next, row.corrected)?;
                Ok(true)
            }
        }
    }

    /// The live record a new path of `source` showing `shown` joins under the type's rule.
    fn target(&self, source: &str, shown: &Shown) -> Result<Option<i64>, Error> {
        let Some((lo, hi)) = rule::reach(self.ty, &shown.time) else {
            return Ok(None);
        };
        let candidates: Vec<Row> = {
            let mut stmt = self.tx.prepare(&format!(
                "{RECORD_SELECT} r WHERE type = ?1 AND deleted IS NULL
                   AND coalesce(at, \"end\") >= ?2 AND coalesce(at, start) <= ?3
                   AND NOT EXISTS (SELECT 1 FROM source s WHERE s.record_id = r.id
                                   AND s.source = ?4 AND s.removed = 0)
                 ORDER BY id"
            ))?;
            let rows = stmt.query_map(params![self.ty.as_str(), lo, hi, source], row)?;
            rows.collect::<Result<_, _>>()?
        };
        Ok(candidates
            .iter()
            .filter_map(|c| rule::fit(self.ty, shown, &c.shown).map(|score| (score, c.id)))
            .min()
            .map(|(_, id)| id))
    }

    /// Links the path `p` of `writer` showing `shown` to record `id`, first and last seen now.
    fn link(&self, id: i64, p: &Incoming<'_>, shown: &Shown, writer: &str) -> Result<(), Error> {
        let mut values = vec![
            Sql::Text(self.ty.as_str().to_owned()),
            Sql::Text(p.source_ref.to_owned()),
            Sql::Integer(id),
            Sql::Text(writer.to_owned()),
            Sql::Text(p.source.to_owned()),
            Sql::Text(p.delivered.to_string()),
        ];
        values.extend(time_values(&shown.time));
        values.extend([
            Sql::Text(Value::Object(shown.value.clone()).to_string()),
            Sql::Integer(self.now),
            Sql::Integer(self.now),
        ]);
        self.tx.execute(
            &format!(
                "INSERT INTO source (type, source_ref, record_id, writer, source, delivered,
                                     {TIME_COLUMNS}, value, first_seen, last_seen, removed)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                         ?17, ?18, 0)"
            ),
            params_from_iter(values),
        )?;
        Ok(())
    }

    /// Files one delivered record; answers the record it changed, if any.
    fn file(&self, writer: &str, p: &Incoming<'_>) -> Result<Option<i64>, Error> {
        let known: Option<(i64, String, bool)> = self
            .tx
            .query_row(
                "SELECT record_id, delivered, removed FROM source WHERE type = ?1 AND source_ref = ?2",
                params![self.ty.as_str(), p.source_ref],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let touch = || {
            self.tx.execute(
                "UPDATE source SET last_seen = ?3 WHERE type = ?1 AND source_ref = ?2",
                params![self.ty.as_str(), p.source_ref, self.now],
            )
        };
        let Some((id, delivered, removed)) = known else {
            return match &p.shown {
                None => Ok(None),
                Some(shown) => self.add(writer, p, shown).map(Some),
            };
        };
        let row = self.record(id)?;
        let Some(shown) = &p.shown else {
            touch()?;
            if removed {
                return Ok(None);
            }
            self.tx.execute(
                "UPDATE source SET removed = 1 WHERE type = ?1 AND source_ref = ?2",
                params![self.ty.as_str(), p.source_ref],
            )?;
            if row.deleted.is_none() {
                self.refresh(&row, Cause::SourceRemoved, Some(p.source_ref))?;
            }
            return Ok(Some(id));
        };
        let same =
            serde_json::from_slice::<Value>(delivered.as_bytes()).is_ok_and(|d| &d == p.delivered);
        if same && !removed {
            touch()?;
            return Ok(None);
        }
        let mut values = vec![
            Sql::Text(self.ty.as_str().to_owned()),
            Sql::Text(p.source_ref.to_owned()),
            Sql::Text(p.delivered.to_string()),
        ];
        values.extend(time_values(&shown.time));
        values.extend([
            Sql::Text(Value::Object(shown.value.clone()).to_string()),
            Sql::Integer(self.now),
        ]);
        self.tx.execute(
            "UPDATE source SET delivered = ?3, at = ?4, at_offset = ?5, at_local = ?6, start = ?7,
                    start_offset = ?8, start_local = ?9, \"end\" = ?10, end_offset = ?11,
                    end_local = ?12, value = ?13, last_seen = ?14, removed = 0
             WHERE type = ?1 AND source_ref = ?2",
            params_from_iter(values),
        )?;
        if row.deleted != Some(Deleted::Owner) {
            self.refresh(&row, Cause::SourceChanged, Some(p.source_ref))?;
        }
        Ok(Some(id))
    }

    /// A new path: it joins a record by the type's rule, or makes a record of its own.
    fn add(&self, writer: &str, p: &Incoming<'_>, shown: &Shown) -> Result<i64, Error> {
        if let Some(id) = self.target(p.source, shown)? {
            self.link(id, p, shown, writer)?;
            let row = self.record(id)?;
            self.refresh(&row, Cause::SourceAdded, Some(p.source_ref))?;
            return Ok(id);
        }
        let id = self.insert(shown)?;
        self.link(id, p, shown, writer)?;
        Ok(id)
    }

    /// A new record showing `shown`, never changed; answers its id.
    fn insert(&self, shown: &Shown) -> Result<i64, Error> {
        let day = rule::day(&shown.time, self.day_start).map_err(Error::Invalid)?;
        let mut values = vec![Sql::Text(self.ty.as_str().to_owned())];
        values.extend(time_values(&shown.time));
        values.extend([
            Sql::Text(day),
            Sql::Text(Value::Object(shown.value.clone()).to_string()),
            Sql::Integer(self.now),
        ]);
        self.tx.execute(
            &format!(
                "INSERT INTO record (type, {TIME_COLUMNS}, day, value, corrected, revision, deleted,
                                     created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0, 1, NULL, ?13)"
            ),
            params_from_iter(values),
        )?;
        Ok(self.tx.last_insert_rowid())
    }
}

impl Layer {
    /// Opens the layer's store at `path`, creating a new file with [`SCHEMA_VERSION`];
    /// `day_start` is `engine.day_start` in minutes after midnight.
    ///
    /// # Errors
    /// The file cannot be opened or created, or its schema version is another (a file of an
    /// earlier release is refused, never upgraded: ADR-0175).
    pub fn open(path: &Path, day_start: u32) -> Result<Self, Error> {
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(PRAGMAS)?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version == 0 {
            let tx = conn.transaction()?;
            tx.execute_batch(SCHEMA)?;
            tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
            tx.commit()?;
        } else if version != SCHEMA_VERSION {
            return Err(Error::Store(format!(
                "{}: schema version {version}, this host's is {SCHEMA_VERSION}: a file of \
                 another release is not upgraded; remove it (the plugins' data layer starts \
                 empty) or reinstall",
                path.display()
            )));
        }
        Ok(Self {
            conn,
            day_start: i64::from(day_start) * 60,
        })
    }

    /// Files `batch` in one transaction: each record by its `source_ref`, a new path joining a
    /// record by its type's rule or making one, each change of a shown time or value or a
    /// deletion kept as a revision. A redelivery with the same values only sets `last_seen`.
    ///
    /// # Errors
    /// A malformed record refuses the whole batch; a store error.
    pub fn file(&mut self, batch: &Batch<'_>) -> Result<Filed, Error> {
        let incoming = batch
            .records
            .iter()
            .map(|r| incoming(batch.ty, batch.writer, r))
            .collect::<Result<Vec<_>, _>>()?;
        let tx = self.conn.transaction()?;
        let cx = Cx {
            tx: &tx,
            ty: batch.ty,
            setting: batch.primary,
            now: batch.now,
            day_start: self.day_start,
        };
        let mut filed = Filed::default();
        for p in &incoming {
            if let Some(id) = cx.file(batch.writer, p)?
                && !filed.changed.contains(&id)
            {
                filed.changed.push(id);
            }
        }
        tx.commit()?;
        Ok(filed)
    }

    /// Shows every live record of `ty` again under the primary source `primary` (the core
    /// setting, none when unset), each change kept as `primary_changed`; answers the changed ids.
    ///
    /// # Errors
    /// A store error.
    pub fn primary_changed(
        &mut self,
        ty: Type,
        primary: Option<&str>,
        now: i64,
    ) -> Result<Vec<i64>, Error> {
        let tx = self.conn.transaction()?;
        let cx = Cx {
            tx: &tx,
            ty,
            setting: primary,
            now,
            day_start: self.day_start,
        };
        let rows: Vec<Row> = {
            let mut stmt = tx.prepare(&format!(
                "{RECORD_SELECT} r WHERE type = ?1 AND deleted IS NULL
                   AND (SELECT count(*) FROM source s WHERE s.record_id = r.id AND s.removed = 0) > 1
                 ORDER BY id"
            ))?;
            let rows = stmt.query_map(params![ty.as_str()], row)?;
            rows.collect::<Result<_, _>>()?
        };
        let mut changed = Vec::new();
        for r in &rows {
            if cx.refresh(r, Cause::PrimaryChanged, None)? {
                changed.push(r.id);
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// The owner's correction or deletion of a live record of a stored type other than `meal`;
    /// answers the record after it. A corrected record keeps what the owner set over every later
    /// delivery; a deleted one keeps its paths and is never revived by them.
    ///
    /// # Errors
    /// No reason, a meal, a malformed field, no such live record, a stale revision, a store
    /// error.
    pub fn correct(&mut self, c: &Correction<'_>) -> Result<Record, Error> {
        let reason = c.reason.trim();
        if reason.is_empty() {
            return Err(Error::Invalid("a correction gives its reason".to_owned()));
        }
        if c.ty == Type::Meal {
            return Err(Error::Invalid(
                "a meal is corrected by its writer".to_owned(),
            ));
        }
        let tx = self.conn.transaction()?;
        let cx = Cx {
            tx: &tx,
            ty: c.ty,
            setting: None,
            now: c.now,
            day_start: self.day_start,
        };
        let row = tx
            .query_row(
                &format!("{RECORD_SELECT} WHERE id = ?1 AND type = ?2 AND deleted IS NULL"),
                params![c.id, c.ty.as_str()],
                row,
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("no live {} record {}", c.ty.as_str(), c.id)))?;
        if let Some(seen) = c.revision
            && seen != row.revision
        {
            return Err(Error::Stale(format!(
                "record {} is at revision {}, not {seen}",
                row.id, row.revision
            )));
        }
        match c.change {
            Change::Delete => {
                cx.revise(&row, Cause::OwnerDeleted, None, Some(reason))?;
                tx.execute(
                    "UPDATE record SET deleted = 'owner' WHERE id = ?1",
                    params![row.id],
                )?;
            }
            Change::Set(fields) => {
                let next = rule::correct(c.ty, &row.shown, fields).map_err(Error::Invalid)?;
                cx.revise(&row, Cause::OwnerCorrected, None, Some(reason))?;
                cx.show(row.id, &next, true)?;
            }
        }
        let record = read(&tx, cx.record(row.id)?)?;
        tx.commit()?;
        Ok(record)
    }

    /// One page of `q`'s records with their paths, in id order.
    ///
    /// # Errors
    /// A limit outside 1 to [`MAX_LIMIT`], more ids than that, a malformed or reversed range of
    /// days, a store error.
    pub fn query(&self, q: &Query<'_>) -> Result<Page, Error> {
        if !(1..=MAX_LIMIT).contains(&q.limit) {
            return Err(Error::Invalid(format!("limit is 1 to {MAX_LIMIT}")));
        }
        let mut values = vec![
            Sql::Text(q.ty.as_str().to_owned()),
            Sql::Integer(q.after.unwrap_or(i64::MIN)),
            Sql::Integer(i64::from(q.deleted)),
        ];
        let select = match q.select {
            Select::Days { from, to } => {
                if !is_date(from) || !is_date(to) || from > to {
                    return Err(Error::Invalid(
                        "from and to are days YYYY-MM-DD, from not after to".to_owned(),
                    ));
                }
                values.extend([Sql::Text(from.to_owned()), Sql::Text(to.to_owned())]);
                "day >= ?4 AND day <= ?5".to_owned()
            }
            Select::Ids(ids) => {
                if ids.is_empty() || ids.len() > MAX_LIMIT {
                    return Err(Error::Invalid(format!("ids are 1 to {MAX_LIMIT}")));
                }
                values.extend(ids.iter().map(|id| Sql::Integer(*id)));
                let marks = (4..4 + ids.len())
                    .map(|i| format!("?{i}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("id IN ({marks})")
            }
        };
        let fetch = q.limit + 1;
        let rows: Vec<Row> = {
            let mut stmt = self.conn.prepare(&format!(
                "{RECORD_SELECT} WHERE type = ?1 AND id > ?2 AND (deleted IS NULL OR ?3)
                   AND {select} ORDER BY id LIMIT {fetch}"
            ))?;
            let rows = stmt.query_map(params_from_iter(values), row)?;
            rows.collect::<Result<_, _>>()?
        };
        let more = rows.len() > q.limit;
        let records = rows
            .into_iter()
            .take(q.limit)
            .map(|r| read(&self.conn, r))
            .collect::<Result<Vec<_>, _>>()?;
        let next = if more {
            records.last().map(|r| r.id)
        } else {
            None
        };
        Ok(Page { records, next })
    }

    /// Whether `package`'s one-time replay of `ty` (ADR-0167 section 8) is done.
    ///
    /// # Errors
    /// A store error.
    pub fn marked(&self, package: &str, ty: Type) -> Result<bool, Error> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM mark WHERE package = ?1 AND type = ?2 AND kind = 'replay'",
                params![package, ty.as_str()],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Whether the layer holds the path `source_ref` of `ty`, a removed one too.
    ///
    /// # Errors
    /// A store error.
    pub fn holds(&self, ty: Type, source_ref: &str) -> Result<bool, Error> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM source WHERE type = ?1 AND source_ref = ?2",
                params![ty.as_str(), source_ref],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Marks `package`'s one-time replay of `ty` done at `now`; marking it again keeps the
    /// first.
    ///
    /// # Errors
    /// A store error.
    pub fn mark(&mut self, package: &str, ty: Type, now: i64) -> Result<(), Error> {
        self.conn.execute(
            "INSERT OR IGNORE INTO mark (package, type, kind, at) VALUES (?1, ?2, 'replay', ?3)",
            params![package, ty.as_str(), now],
        )?;
        Ok(())
    }

    /// How many records of the type named `ty` the layer holds, deleted ones too, and the highest
    /// id among them (0 for none).
    ///
    /// # Errors
    /// A store error.
    pub fn census(&self, ty: &str) -> Result<(u64, i64), Error> {
        let (records, last): (i64, i64) = self.conn.query_row(
            "SELECT count(*), coalesce(max(id), 0) FROM record WHERE type = ?1",
            params![ty],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let records = u64::try_from(records).map_err(|e| Error::Store(e.to_string()))?;
        Ok((records, last))
    }

    /// Removes a package from the layer in one transaction: every record of each type named in
    /// `types` with its paths and revisions, whoever wrote it, and every mark of `package`.
    /// Answers the records removed per type, in the order of `types`.
    ///
    /// # Errors
    /// A store error; then nothing is removed.
    pub fn remove(&mut self, package: &str, types: &[&str]) -> Result<Vec<u64>, Error> {
        let tx = self.conn.transaction()?;
        let mut removed = Vec::with_capacity(types.len());
        for ty in types {
            let of_type = "record_id IN (SELECT id FROM record WHERE type = ?1)";
            tx.execute(
                &format!("DELETE FROM revision WHERE {of_type}"),
                params![ty],
            )?;
            tx.execute(&format!("DELETE FROM source WHERE {of_type}"), params![ty])?;
            let records = tx.execute("DELETE FROM record WHERE type = ?1", params![ty])?;
            removed.push(u64::try_from(records).map_err(|e| Error::Store(e.to_string()))?);
        }
        tx.execute("DELETE FROM mark WHERE package = ?1", params![package])?;
        tx.commit()?;
        Ok(removed)
    }

    /// The kept previous versions of record `id`, oldest first.
    ///
    /// # Errors
    /// A store error.
    pub fn revisions(&self, id: i64) -> Result<Vec<Revision>, Error> {
        let mut stmt = self.conn.prepare(
            "SELECT revision, at, cause, source_ref, reason, previous FROM revision
             WHERE record_id = ?1 ORDER BY revision",
        )?;
        let rows = stmt.query_map(params![id], |r| {
            let cause: String = r.get(2)?;
            let previous: String = r.get(5)?;
            Ok(Revision {
                revision: r.get(0)?,
                at: r.get(1)?,
                cause: Cause::parse(&cause).ok_or_else(|| corrupt("an unknown cause"))?,
                source_ref: r.get(3)?,
                reason: r.get(4)?,
                previous: serde_json::from_slice(previous.as_bytes())
                    .map_err(|_| corrupt("previous is not JSON"))?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

/// `row` as a read answers it, with every path.
fn read(conn: &Connection, row: Row) -> Result<Record, Error> {
    let mut stmt = conn.prepare(
        "SELECT source, writer, source_ref, delivered, last_seen, removed FROM source
         WHERE record_id = ?1 ORDER BY rowid",
    )?;
    let sources = stmt.query_map(params![row.id], |r| {
        let delivered: String = r.get(3)?;
        Ok(Source {
            source: r.get(0)?,
            writer: r.get(1)?,
            source_ref: r.get(2)?,
            delivered: serde_json::from_slice(delivered.as_bytes())
                .map_err(|_| corrupt("delivered is not JSON"))?,
            last_seen: r.get(4)?,
            removed: r.get(5)?,
        })
    })?;
    Ok(Record {
        id: row.id,
        ty: row.ty,
        revision: row.revision,
        time: row.shown.time,
        day: row.day,
        value: row.shown.value,
        corrected: row.corrected,
        deleted: row.deleted.is_some(),
        sources: sources.collect::<Result<_, _>>()?,
    })
}
