//! The core's goals (ADR-0189) in `<plugins.state>/aims.sqlite`: each goal, a revision for its
//! creation, every edit and every change of state, a bounded journal whose every entry names its
//! source, and the garden's entity ids of its people. Only the process holding `host.lock` opens
//! it.

use std::fmt;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Params, ToSql, Transaction, params};
use serde_json::{Value, json};

use super::layer::{corrupt, is_date};
use super::registry::PRAGMAS;

/// The schema version this store writes into `PRAGMA user_version`; a file of version 1 is
/// upgraded at open, one of a later version refused.
pub const SCHEMA_VERSION: i64 = 2;

/// The most entries a journal keeps in the host's store.
pub const JOURNAL_LIMIT: usize = 50;

/// The highest journal limit [`Aims::open`] takes.
pub const MAX_JOURNAL_LIMIT: usize = 1000;

/// The most characters of a gist, a closing condition, a step, a reason or a journal entry.
pub const MAX_TEXT: usize = 1000;

/// The most links of one goal.
pub const MAX_LINKS: usize = 20;

/// The most bytes of one source.
pub const MAX_SOURCE: usize = 512;

/// The most people of one goal.
pub const MAX_PEOPLE: usize = 20;

/// The most bytes of one entity id, the garden's own bound.
pub const MAX_ENTITY: usize = 200;

/// The tables of version 1.
const SCHEMA: &str = "
CREATE TABLE aim (
  id INTEGER PRIMARY KEY,
  gist TEXT NOT NULL,
  done_when TEXT NOT NULL,
  step TEXT,
  step_owner TEXT CHECK (step_owner IN ('owner', 'agent', 'third_party')),
  due TEXT,
  links TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('open', 'draft', 'looks_done', 'done', 'rejected')),
  revision INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  CHECK ((step IS NULL) = (step_owner IS NULL))
);
CREATE TABLE entry (
  id INTEGER PRIMARY KEY,
  aim_id INTEGER NOT NULL REFERENCES aim(id),
  at INTEGER NOT NULL,
  text TEXT NOT NULL,
  source TEXT NOT NULL CHECK (source != '')
);
CREATE INDEX entry_aim ON entry (aim_id, id);
CREATE TABLE revision (
  aim_id INTEGER NOT NULL REFERENCES aim(id),
  revision INTEGER NOT NULL,
  at INTEGER NOT NULL,
  change TEXT NOT NULL,
  previous TEXT NOT NULL,
  reason TEXT NOT NULL,
  source TEXT,
  actor TEXT CHECK (actor IN ('owner', 'agent')),
  CHECK ((source IS NULL) != (actor IS NULL)),
  PRIMARY KEY (aim_id, revision)
);
";

/// What version 2 adds to [`SCHEMA`], run on a new file and on one of version 1.
const PEOPLE_SCHEMA: &str = "
ALTER TABLE aim ADD COLUMN people_looked INTEGER NOT NULL DEFAULT 0
  CHECK (people_looked IN (0, 1));
CREATE TABLE person (
  aim_id INTEGER NOT NULL REFERENCES aim(id),
  entity TEXT NOT NULL CHECK (entity != ''),
  PRIMARY KEY (aim_id, entity)
) WITHOUT ROWID;
CREATE INDEX person_entity ON person (entity);
";

const AIM_SELECT: &str = "SELECT id, gist, done_when, step, step_owner, due, links, state, \
                          revision, created_at, people_looked FROM aim";
const ENTRY_SELECT: &str = "SELECT id, aim_id, at, text, source FROM entry";

/// Why the store refused or failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A journal entry names no source.
    NoSource,
    /// A source is empty or white space.
    EmptySource,
    /// A source is not `<writer>:<what>:<native id>`.
    MalformedSource,
    /// A field is malformed or a change leaves it as it is; the text names the field, never its
    /// value.
    Invalid(String),
    /// No goal with that id.
    NotFound(i64),
    /// The store failed.
    Store(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSource => f.write_str("a journal entry has no source"),
            Self::EmptySource => f.write_str("a source is empty"),
            Self::MalformedSource => f.write_str("a source is not <writer>:<what>:<native id>"),
            Self::Invalid(m) | Self::Store(m) => f.write_str(m),
            Self::NotFound(id) => write!(f, "no goal {id}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Store(format!("aims.sqlite: {e}"))
    }
}

/// A goal's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Live, confirmed or set by the user.
    Open,
    /// Live, created automatically and waiting for the user's check.
    Draft,
    /// An indirect fact suggests it is reached.
    LooksDone,
    /// Reached.
    Done,
    /// The user said it is not needed.
    Rejected,
}

impl State {
    const ALL: [Self; 5] = [
        Self::Open,
        Self::Draft,
        Self::LooksDone,
        Self::Done,
        Self::Rejected,
    ];

    /// The state as the store keeps it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Draft => "draft",
            Self::LooksDone => "looks_done",
            Self::Done => "done",
            Self::Rejected => "rejected",
        }
    }

    /// The state the store keeps as `text`, none for another text.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == text)
    }
}

/// Who owns a goal's next step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    /// The user.
    Owner,
    /// The agent.
    Agent,
    /// Someone else the goal waits on.
    ThirdParty,
}

impl Who {
    const ALL: [Self; 3] = [Self::Owner, Self::Agent, Self::ThirdParty];

    /// The owner as the store keeps it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Agent => "agent",
            Self::ThirdParty => "third_party",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|w| w.as_str() == text)
    }
}

/// Who changed a goal when no source did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Actor {
    /// The user.
    Owner,
    /// The agent.
    Agent,
}

impl Actor {
    /// The actor as the store keeps it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Agent => "agent",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [Self::Owner, Self::Agent]
            .into_iter()
            .find(|a| a.as_str() == text)
    }
}

/// What a revision changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// The goal was created.
    Created,
    /// Its gist.
    Gist,
    /// Its closing condition.
    DoneWhen,
    /// Its next step.
    NextStep,
    /// Its due day.
    Due,
    /// Its links.
    Links,
    /// Its state.
    State,
}

impl Change {
    const ALL: [Self; 7] = [
        Self::Created,
        Self::Gist,
        Self::DoneWhen,
        Self::NextStep,
        Self::Due,
        Self::Links,
        Self::State,
    ];

    /// The change as the store keeps it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Gist => "gist",
            Self::DoneWhen => "done_when",
            Self::NextStep => "next_step",
            Self::Due => "due",
            Self::Links => "links",
            Self::State => "state",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == text)
    }
}

/// A goal's next step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// What to do.
    pub text: String,
    /// Who owns it.
    pub who: Who,
}

/// Who caused a change: a source, or an actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By<'a> {
    /// A source `<writer>:<what>:<native id>`.
    Source(&'a str),
    /// The user or the agent.
    Actor(Actor),
}

/// The cause of a creation, an edit or a change of state.
#[derive(Debug, Clone, Copy)]
pub struct Cause<'a> {
    /// Who caused it.
    pub by: By<'a>,
    /// Why, in words.
    pub reason: &'a str,
    /// When, Unix seconds.
    pub at: i64,
}

/// A goal to create.
#[derive(Debug, Clone, Copy)]
pub struct NewAim<'a> {
    /// The state of the world to reach.
    pub gist: &'a str,
    /// The closing condition.
    pub done_when: &'a str,
    /// The next step, if known.
    pub next_step: Option<&'a Step>,
    /// The due day `YYYY-MM-DD`, if any.
    pub due: Option<&'a str>,
    /// The primary sources.
    pub links: &'a [String],
    /// [`State::Open`] or [`State::Draft`].
    pub state: State,
}

/// One edit of one field.
#[derive(Debug, Clone, Copy)]
pub enum Edit<'a> {
    /// A new gist.
    Gist(&'a str),
    /// A new closing condition.
    DoneWhen(&'a str),
    /// A new next step, or none.
    NextStep(Option<&'a Step>),
    /// A new due day, or none.
    Due(Option<&'a str>),
    /// New links.
    Links(&'a [String]),
}

/// A journal entry to append.
#[derive(Debug, Clone, Copy)]
pub struct NewEntry<'a> {
    /// What happened.
    pub text: &'a str,
    /// Its source; an entry without one is refused.
    pub source: Option<&'a str>,
    /// When, Unix seconds.
    pub at: i64,
}

/// One journal entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its id, growing with each append.
    pub id: i64,
    /// Its goal.
    pub aim: i64,
    /// When, Unix seconds.
    pub at: i64,
    /// What happened.
    pub text: String,
    /// Its source.
    pub source: String,
}

/// What an append wrote and what it removed from a full journal, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Appended {
    /// The new entry.
    pub entry: Entry,
    /// The entries removed to keep the limit.
    pub removed: Vec<Entry>,
}

/// One goal as a read answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Aim {
    /// Its id.
    pub id: i64,
    /// The state of the world to reach.
    pub gist: String,
    /// The closing condition.
    pub done_when: String,
    /// The next step.
    pub next_step: Option<Step>,
    /// The due day `YYYY-MM-DD`.
    pub due: Option<String>,
    /// The primary sources.
    pub links: Vec<String>,
    /// Its state.
    pub state: State,
    /// The current revision, 1 for a goal never changed.
    pub revision: i64,
    /// When it was created, Unix seconds.
    pub created_at: i64,
    /// The garden's entity ids of its people as they were set, in byte order: empty when nobody
    /// was found, none when they were never looked for.
    pub people: Option<Vec<String>>,
    /// Its journal, oldest first.
    pub journal: Vec<Entry>,
}

/// One revision of a goal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    /// The revision the change made.
    pub revision: i64,
    /// When, Unix seconds.
    pub at: i64,
    /// What changed.
    pub change: Change,
    /// The previous value as JSON, null for [`Change::Created`].
    pub previous: Value,
    /// Why, in words.
    pub reason: String,
    /// The source that caused it, when a source did.
    pub source: Option<String>,
    /// The actor that caused it, when no source did.
    pub actor: Option<Actor>,
}

/// `source` when it has the form `<writer>:<what>:<native id>` of ADR-0189 section 6.
///
/// # Errors
/// [`Error::NoSource`], [`Error::EmptySource`] or [`Error::MalformedSource`].
pub fn checked_source(source: Option<&str>) -> Result<&str, Error> {
    let source = source.ok_or(Error::NoSource)?;
    if source.trim().is_empty() {
        return Err(Error::EmptySource);
    }
    let name = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
            })
    };
    let mut parts = source.splitn(3, ':');
    let (Some(writer), Some(what), Some(id)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(Error::MalformedSource);
    };
    let plain = !source.chars().any(|c| c.is_whitespace() || c.is_control());
    if name(writer) && name(what) && !id.is_empty() && plain && source.len() <= MAX_SOURCE {
        Ok(source)
    } else {
        Err(Error::MalformedSource)
    }
}

/// Checks that `text` of `field` holds `1` to [`MAX_TEXT`] characters, not all white space.
///
/// # Errors
/// [`Error::Invalid`] naming `field`.
pub fn check_text(field: &str, text: &str) -> Result<(), Error> {
    if text.trim().is_empty() || text.chars().count() > MAX_TEXT {
        return Err(Error::Invalid(format!(
            "{field} is 1 to {MAX_TEXT} characters"
        )));
    }
    Ok(())
}

/// Checks that `id` can be an entity id of the garden: 1 to [`MAX_ENTITY`] bytes, not all white
/// space, no control character.
///
/// # Errors
/// [`Error::Invalid`], without the id.
pub fn check_entity(id: &str) -> Result<(), Error> {
    if id.trim().is_empty() || id.len() > MAX_ENTITY || id.chars().any(char::is_control) {
        return Err(Error::Invalid(format!(
            "people are entity ids of 1 to {MAX_ENTITY} bytes, not blank and without control \
             characters"
        )));
    }
    Ok(())
}

fn check_people(people: &[String]) -> Result<(), Error> {
    if people.len() > MAX_PEOPLE {
        return Err(Error::Invalid(format!("people are at most {MAX_PEOPLE}")));
    }
    for (i, id) in people.iter().enumerate() {
        check_entity(id)?;
        if people[..i].contains(id) {
            return Err(Error::Invalid("people repeat an id".to_owned()));
        }
    }
    Ok(())
}

fn check_step(step: &Step) -> Result<(), Error> {
    check_text("next_step", &step.text)
}

fn check_due(due: &str) -> Result<(), Error> {
    if is_date(due) {
        Ok(())
    } else {
        Err(Error::Invalid("due is a day YYYY-MM-DD".to_owned()))
    }
}

fn check_links(links: &[String]) -> Result<(), Error> {
    if links.len() > MAX_LINKS {
        return Err(Error::Invalid(format!("links are at most {MAX_LINKS}")));
    }
    for (i, link) in links.iter().enumerate() {
        checked_source(Some(link.as_str()))?;
        if links[..i].contains(link) {
            return Err(Error::Invalid("links repeat a source".to_owned()));
        }
    }
    Ok(())
}

fn check_edit(edit: Edit<'_>) -> Result<(), Error> {
    match edit {
        Edit::Gist(text) => check_text("gist", text),
        Edit::DoneWhen(text) => check_text("done_when", text),
        Edit::NextStep(step) => step.map_or(Ok(()), check_step),
        Edit::Due(due) => due.map_or(Ok(()), check_due),
        Edit::Links(links) => check_links(links),
    }
}

/// The columns `step` and `step_owner` of `step`.
fn step_columns(step: Option<&Step>) -> (Option<&str>, Option<&'static str>) {
    match step {
        Some(s) => (Some(s.text.as_str()), Some(s.who.as_str())),
        None => (None, None),
    }
}

/// The value `change` names on `aim`, as a revision keeps it.
fn value_of(aim: &Aim, change: Change) -> Value {
    match change {
        Change::Created => Value::Null,
        Change::Gist => Value::from(aim.gist.clone()),
        Change::DoneWhen => Value::from(aim.done_when.clone()),
        Change::NextStep => aim.next_step.as_ref().map_or(
            Value::Null,
            |s| json!({"text": s.text, "who": s.who.as_str()}),
        ),
        Change::Due => Value::from(aim.due.clone()),
        Change::Links => Value::from(aim.links.clone()),
        Change::State => Value::from(aim.state.as_str()),
    }
}

/// The goal of a row of [`AIM_SELECT`], without its journal and the ids of its people.
fn aim_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Aim> {
    let step: Option<String> = r.get(3)?;
    let who: Option<String> = r.get(4)?;
    let next_step = match (step, who) {
        (Some(text), Some(who)) => Some(Step {
            text,
            who: Who::parse(&who).ok_or_else(|| corrupt("an unknown step owner"))?,
        }),
        (None, None) => None,
        _ => return Err(corrupt("a step without its owner")),
    };
    let links: String = r.get(6)?;
    let state: String = r.get(7)?;
    Ok(Aim {
        id: r.get(0)?,
        gist: r.get(1)?,
        done_when: r.get(2)?,
        next_step,
        due: r.get(5)?,
        links: serde_json::from_slice(links.as_bytes())
            .map_err(|_| corrupt("links are not a JSON list"))?,
        state: State::parse(&state).ok_or_else(|| corrupt("an unknown state"))?,
        revision: r.get(8)?,
        created_at: r.get(9)?,
        people: r.get::<_, bool>(10)?.then(Vec::new),
        journal: Vec::new(),
    })
}

fn entry_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: r.get(0)?,
        aim: r.get(1)?,
        at: r.get(2)?,
        text: r.get(3)?,
        source: r.get(4)?,
    })
}

fn revision_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Revision> {
    let change: String = r.get(2)?;
    let previous: String = r.get(3)?;
    let actor: Option<String> = r.get(6)?;
    Ok(Revision {
        revision: r.get(0)?,
        at: r.get(1)?,
        change: Change::parse(&change).ok_or_else(|| corrupt("an unknown change"))?,
        previous: serde_json::from_slice(previous.as_bytes())
            .map_err(|_| corrupt("previous is not JSON"))?,
        reason: r.get(4)?,
        source: r.get(5)?,
        actor: actor
            .map(|a| Actor::parse(&a).ok_or_else(|| corrupt("an unknown actor")))
            .transpose()?,
    })
}

/// The goals that `rest`, the end of [`AIM_SELECT`], takes with `values`, each with its people and
/// an empty journal, which is not read.
fn select(conn: &Connection, rest: &str, values: impl Params) -> Result<Vec<Aim>, Error> {
    let mut stmt = conn.prepare(&format!("{AIM_SELECT} {rest}"))?;
    let rows = stmt.query_map(values, aim_row)?;
    let mut found: Vec<Aim> = rows.collect::<Result<_, _>>()?;
    let mut linked = conn.prepare("SELECT entity FROM person WHERE aim_id = ?1 ORDER BY entity")?;
    for goal in &mut found {
        if let Some(people) = &mut goal.people {
            let ids = linked.query_map(params![goal.id], |r| r.get::<_, String>(0))?;
            *people = ids.collect::<Result<Vec<String>, _>>()?;
        }
    }
    Ok(found)
}

fn journal(conn: &Connection, aim: i64) -> Result<Vec<Entry>, Error> {
    let mut stmt = conn.prepare(&format!("{ENTRY_SELECT} WHERE aim_id = ?1 ORDER BY id"))?;
    let rows = stmt.query_map(params![aim], entry_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Refuses an `id` no goal has.
fn check_known(conn: &Connection, id: i64) -> Result<(), Error> {
    conn.query_row("SELECT id FROM aim WHERE id = ?1", params![id], |r| {
        r.get::<_, i64>(0)
    })
    .optional()?
    .map(|_| ())
    .ok_or(Error::NotFound(id))
}

/// Goal `id` with its journal.
fn read(conn: &Connection, id: i64) -> Result<Aim, Error> {
    let mut aim = select(conn, "WHERE id = ?1", params![id])?
        .pop()
        .ok_or(Error::NotFound(id))?;
    aim.journal = journal(conn, id)?;
    Ok(aim)
}

/// Writes every field of `aim` but its people, which no revision covers, over its row.
fn write(tx: &Transaction<'_>, aim: &Aim) -> Result<(), Error> {
    let (step, who) = step_columns(aim.next_step.as_ref());
    tx.execute(
        "UPDATE aim SET gist = ?1, done_when = ?2, step = ?3, step_owner = ?4, due = ?5,
                links = ?6, state = ?7, revision = ?8
         WHERE id = ?9",
        params![
            aim.gist,
            aim.done_when,
            step,
            who,
            aim.due,
            Value::from(aim.links.clone()).to_string(),
            aim.state.as_str(),
            aim.revision,
            aim.id
        ],
    )?;
    Ok(())
}

/// Keeps the revision `aim.revision` that `change` from `previous` made, with its cause.
fn revise(
    tx: &Transaction<'_>,
    aim: &Aim,
    change: Change,
    previous: &Value,
    cause: &Cause<'_>,
) -> Result<(), Error> {
    check_text("reason", cause.reason)?;
    let (source, actor) = match cause.by {
        By::Source(source) => (Some(checked_source(Some(source))?), None),
        By::Actor(actor) => (None, Some(actor.as_str())),
    };
    tx.execute(
        "INSERT INTO revision (aim_id, revision, at, change, previous, reason, source, actor)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            aim.id,
            aim.revision,
            cause.at,
            change.as_str(),
            previous.to_string(),
            cause.reason,
            source,
            actor
        ],
    )?;
    Ok(())
}

/// Removes the oldest entries past `limit` of goal `aim`, or of every goal when none; answers
/// them oldest first.
fn trim(tx: &Transaction<'_>, limit: i64, aim: Option<i64>) -> Result<Vec<Entry>, Error> {
    let removed: Vec<Entry> = {
        let mut stmt = tx.prepare(&format!(
            "{ENTRY_SELECT} WHERE id IN (
               SELECT id FROM (
                 SELECT id, row_number() OVER (PARTITION BY aim_id ORDER BY id DESC) AS newer
                 FROM entry WHERE ?2 IS NULL OR aim_id = ?2
               ) WHERE newer > ?1
             ) ORDER BY id"
        ))?;
        let rows = stmt.query_map(params![limit, aim], entry_row)?;
        rows.collect::<Result<_, _>>()?
    };
    for entry in &removed {
        tx.execute("DELETE FROM entry WHERE id = ?1", params![entry.id])?;
    }
    Ok(removed)
}

/// `limit` as an SQL `LIMIT`, where a negative one is no limit.
fn sql_limit(limit: Option<usize>) -> i64 {
    limit.and_then(|n| i64::try_from(n).ok()).unwrap_or(-1)
}

/// The open store.
#[derive(Debug)]
pub struct Aims {
    conn: Connection,
    limit: i64,
}

impl Aims {
    /// Opens the store at `path`, creating a new file with [`SCHEMA_VERSION`] and upgrading one
    /// of version 1 in one transaction; each journal keeps at most `journal_limit` entries.
    ///
    /// # Errors
    /// A limit outside 1 to [`MAX_JOURNAL_LIMIT`], a file that cannot be opened, created or
    /// upgraded, or one of a later schema version, which is refused; a file that was there is
    /// left as it is.
    pub fn open(path: &Path, journal_limit: usize) -> Result<Self, Error> {
        if !(1..=MAX_JOURNAL_LIMIT).contains(&journal_limit) {
            return Err(Error::Invalid(format!(
                "the journal limit is 1 to {MAX_JOURNAL_LIMIT}"
            )));
        }
        let limit = i64::try_from(journal_limit).map_err(|e| Error::Invalid(e.to_string()))?;
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(PRAGMAS)?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if !(0..=SCHEMA_VERSION).contains(&version) {
            return Err(Error::Store(format!(
                "{}: schema version {version}, this host's is {SCHEMA_VERSION}: a file of a \
                 later release is refused",
                path.display()
            )));
        }
        if version < SCHEMA_VERSION {
            let tx = conn.transaction()?;
            if version == 0 {
                tx.execute_batch(SCHEMA)?;
            }
            tx.execute_batch(PEOPLE_SCHEMA)?;
            tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
            tx.commit()?;
        }
        Ok(Self { conn, limit })
    }

    /// Creates a goal at revision 1, keeping the revision [`Change::Created`] with `cause`, and
    /// its first journal entry `first` in the same transaction.
    ///
    /// # Errors
    /// A malformed field, source or entry, a state other than [`State::Open`] or
    /// [`State::Draft`], a store error; each writes nothing.
    pub fn create(
        &mut self,
        new: &NewAim<'_>,
        cause: &Cause<'_>,
        first: Option<&NewEntry<'_>>,
    ) -> Result<Aim, Error> {
        let first = match first {
            Some(entry) => {
                let source = checked_source(entry.source)?;
                check_text("entry", entry.text)?;
                Some((entry, source))
            }
            None => None,
        };
        check_text("gist", new.gist)?;
        check_text("done_when", new.done_when)?;
        if let Some(step) = new.next_step {
            check_step(step)?;
        }
        if let Some(due) = new.due {
            check_due(due)?;
        }
        check_links(new.links)?;
        if !matches!(new.state, State::Open | State::Draft) {
            return Err(Error::Invalid("a goal is created open or draft".to_owned()));
        }
        let tx = self.conn.transaction()?;
        let (step, who) = step_columns(new.next_step);
        tx.execute(
            "INSERT INTO aim (gist, done_when, step, step_owner, due, links, state, revision,
                              created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8)",
            params![
                new.gist,
                new.done_when,
                step,
                who,
                new.due,
                Value::from(new.links.to_vec()).to_string(),
                new.state.as_str(),
                cause.at
            ],
        )?;
        let id = tx.last_insert_rowid();
        revise(&tx, &read(&tx, id)?, Change::Created, &Value::Null, cause)?;
        if let Some((entry, source)) = first {
            tx.execute(
                "INSERT INTO entry (aim_id, at, text, source) VALUES (?1, ?2, ?3, ?4)",
                params![id, entry.at, entry.text, source],
            )?;
        }
        let aim = read(&tx, id)?;
        tx.commit()?;
        Ok(aim)
    }

    /// Edits one field of goal `id`, keeping its previous value as a revision with `cause`.
    ///
    /// # Errors
    /// A malformed field or source, no such goal, an edit that leaves the field as it is, a
    /// store error.
    pub fn edit(&mut self, id: i64, edit: Edit<'_>, cause: &Cause<'_>) -> Result<Aim, Error> {
        check_edit(edit)?;
        self.change(id, cause, |aim| match edit {
            Edit::Gist(text) => {
                text.clone_into(&mut aim.gist);
                Change::Gist
            }
            Edit::DoneWhen(text) => {
                text.clone_into(&mut aim.done_when);
                Change::DoneWhen
            }
            Edit::NextStep(step) => {
                aim.next_step = step.cloned();
                Change::NextStep
            }
            Edit::Due(due) => {
                aim.due = due.map(str::to_owned);
                Change::Due
            }
            Edit::Links(links) => {
                aim.links = links.to_vec();
                Change::Links
            }
        })
    }

    /// Sets the state of goal `id`, keeping the previous one as a revision with `cause`.
    ///
    /// # Errors
    /// A malformed source, no such goal, the state it already has, a store error.
    pub fn set_state(&mut self, id: i64, state: State, cause: &Cause<'_>) -> Result<Aim, Error> {
        self.change(id, cause, |aim| {
            aim.state = state;
            Change::State
        })
    }

    /// Sets the people of goal `id`, in any state, to the entity ids `people`, kept as given; an
    /// empty list says nobody was found. It makes no revision and no journal entry, and the set
    /// the goal already has writes nothing.
    ///
    /// # Errors
    /// More than [`MAX_PEOPLE`] ids, a malformed or repeated one, no such goal, a store error;
    /// each writes nothing.
    pub fn set_people(&mut self, id: i64, people: &[String]) -> Result<Aim, Error> {
        check_people(people)?;
        let mut sorted = people.to_vec();
        sorted.sort();
        let tx = self.conn.transaction()?;
        let mut aim = read(&tx, id)?;
        if aim.people.as_ref() == Some(&sorted) {
            return Ok(aim);
        }
        tx.execute("DELETE FROM person WHERE aim_id = ?1", params![id])?;
        for entity in &sorted {
            tx.execute(
                "INSERT INTO person (aim_id, entity) VALUES (?1, ?2)",
                params![id, entity],
            )?;
        }
        tx.execute(
            "UPDATE aim SET people_looked = 1 WHERE id = ?1",
            params![id],
        )?;
        tx.commit()?;
        aim.people = Some(sorted);
        Ok(aim)
    }

    /// Applies `set` to goal `id` and keeps the previous value of what it changed, in one
    /// transaction.
    fn change(
        &mut self,
        id: i64,
        cause: &Cause<'_>,
        set: impl FnOnce(&mut Aim) -> Change,
    ) -> Result<Aim, Error> {
        let tx = self.conn.transaction()?;
        let before = read(&tx, id)?;
        let mut after = before.clone();
        let change = set(&mut after);
        let previous = value_of(&before, change);
        if value_of(&after, change) == previous {
            return Err(Error::Invalid(format!(
                "{} is already that",
                change.as_str()
            )));
        }
        after.revision += 1;
        write(&tx, &after)?;
        revise(&tx, &after, change, &previous, cause)?;
        tx.commit()?;
        Ok(after)
    }

    /// Goal `id` with its journal.
    ///
    /// # Errors
    /// No such goal, a store error.
    pub fn get(&self, id: i64) -> Result<Aim, Error> {
        read(&self.conn, id)
    }

    /// Every goal in `state`, or every goal when none, with its journal, in id order.
    ///
    /// # Errors
    /// A store error.
    pub fn list(&self, state: Option<State>) -> Result<Vec<Aim>, Error> {
        let mut found = select(
            &self.conn,
            "WHERE ?1 IS NULL OR state = ?1 ORDER BY id",
            params![state.map(State::as_str)],
        )?;
        for goal in &mut found {
            goal.journal = journal(&self.conn, goal.id)?;
        }
        Ok(found)
    }

    /// The newest `limit` goals, or all when none, in `state`, or in every state when none, and
    /// linked to at least one of the entity ids `people` when given; newest first, each journal
    /// with its newest entry only.
    ///
    /// # Errors
    /// A store error.
    pub fn heads(
        &self,
        state: Option<State>,
        people: Option<&[String]>,
        limit: Option<usize>,
    ) -> Result<Vec<Aim>, Error> {
        let state = state.map(State::as_str);
        let limit = sql_limit(limit);
        let mut filter = "WHERE (?1 IS NULL OR state = ?1)".to_owned();
        let mut values: Vec<&dyn ToSql> = vec![&state];
        if let Some(ids) = people {
            // The bundled SQLite has no JSON functions, so each id is a parameter of its own.
            let marks = vec!["?"; ids.len()].join(", ");
            filter += " AND id IN (SELECT aim_id FROM person WHERE entity IN (";
            filter += &marks;
            filter += "))";
            values.extend(ids.iter().map(|id| id as &dyn ToSql));
        }
        filter += " ORDER BY id DESC LIMIT ?";
        values.push(&limit);
        self.select_heads(&filter, values.as_slice())
    }

    /// The newest `limit` goals whose people were never looked for, only those older than goal
    /// `before` when given; newest first, each journal with its newest entry only.
    ///
    /// # Errors
    /// A store error.
    pub fn people_pending(&self, before: Option<i64>, limit: usize) -> Result<Vec<Aim>, Error> {
        self.select_heads(
            "WHERE people_looked = 0 AND (?1 IS NULL OR id < ?1) ORDER BY id DESC LIMIT ?2",
            params![before, sql_limit(Some(limit))],
        )
    }

    /// The goals of [`select`], each journal with its newest entry only.
    fn select_heads(&self, rest: &str, values: impl Params) -> Result<Vec<Aim>, Error> {
        let mut found = select(&self.conn, rest, values)?;
        let mut newest = self.conn.prepare(&format!(
            "{ENTRY_SELECT} WHERE aim_id = ?1 ORDER BY id DESC LIMIT 1"
        ))?;
        for goal in &mut found {
            let entry = newest.query_row(params![goal.id], entry_row).optional()?;
            goal.journal.extend(entry);
        }
        Ok(found)
    }

    /// The `done` goals due on the days `from` to `to` (`YYYY-MM-DD`, both included) in id
    /// order, each with an empty journal, which is not read.
    ///
    /// # Errors
    /// A store error.
    pub fn done_due(&self, from: &str, to: &str) -> Result<Vec<Aim>, Error> {
        select(
            &self.conn,
            "WHERE state = ?1 AND due BETWEEN ?2 AND ?3 ORDER BY id",
            params![State::Done.as_str(), from, to],
        )
    }

    /// The revisions of goal `id`, oldest first.
    ///
    /// # Errors
    /// No such goal, a store error.
    pub fn history(&self, id: i64) -> Result<Vec<Revision>, Error> {
        check_known(&self.conn, id)?;
        let mut stmt = self.conn.prepare(
            "SELECT revision, at, change, previous, reason, source, actor FROM revision
             WHERE aim_id = ?1 ORDER BY revision",
        )?;
        let rows = stmt.query_map(params![id], revision_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Appends `entry` to the journal of goal `aim`; a full journal loses its oldest entries in
    /// the same transaction.
    ///
    /// # Errors
    /// No source ([`Error::NoSource`]), an empty one ([`Error::EmptySource`]), one of another
    /// form ([`Error::MalformedSource`]), a malformed text, no such goal, a store error; each
    /// writes nothing.
    pub fn append(&mut self, aim: i64, entry: &NewEntry<'_>) -> Result<Appended, Error> {
        let source = checked_source(entry.source)?;
        check_text("entry", entry.text)?;
        let tx = self.conn.transaction()?;
        check_known(&tx, aim)?;
        tx.execute(
            "INSERT INTO entry (aim_id, at, text, source) VALUES (?1, ?2, ?3, ?4)",
            params![aim, entry.at, entry.text, source],
        )?;
        let id = tx.last_insert_rowid();
        let removed = trim(&tx, self.limit, Some(aim))?;
        tx.commit()?;
        Ok(Appended {
            entry: Entry {
                id,
                aim,
                at: entry.at,
                text: entry.text.to_owned(),
                source: source.to_owned(),
            },
            removed,
        })
    }

    /// Trims every journal to the store's limit, oldest entries first; answers the removed
    /// entries in id order.
    ///
    /// # Errors
    /// A store error, which removes nothing.
    pub fn cleanup(&mut self) -> Result<Vec<Entry>, Error> {
        let tx = self.conn.transaction()?;
        let removed = trim(&tx, self.limit, None)?;
        tx.commit()?;
        Ok(removed)
    }
}
