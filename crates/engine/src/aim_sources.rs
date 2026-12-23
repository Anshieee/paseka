//! The sources of the goals' run (ADR-0189 section 10), an owner-designed addition, not a port:
//! each source is collected from the archive (C10) from its cursor up to the run's start, and its
//! cursor and status are kept in [`FILE`]; a failed collection is an error with the cursor left,
//! never an empty list, and a cursor moves only when the run commits it after its writes. A source
//! the run meets for the first time starts at the archive's end ([`Ledger::begin`]): no history
//! before that moment is read (the amendment of 2026-12-19 to ADR-0189).

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::day_summary::{DIALOGUE, owner_message};
use crate::journal::{self, Journal};
use crate::night::client::Archive;
use crate::night::inventory;
use crate::wire::c10::{ListRequest, Listed};
use crate::wire::c11::{RunOutcome, RunRecord};

/// The state file of the sources, in the directory of `engine.journal`.
pub const FILE: &str = "aim_sources.json";
/// The version of [`FILE`]'s shape.
const VERSION: u64 = 1;
/// The writer of the dialogue's items (ADR-0189 section 6).
pub const CHAT: &str = "chat";
/// The kind of a connector's item in its source.
pub const CONNECTOR_ITEM: &str = "item";
/// The runner's state file of a connector in `<connectors.state>/<name>`.
const RUNNER_STATE: &str = "runner.json";
/// The marker the plugin host's `connector_custom_add` writes into the directory of a custom
/// connector it registered (ADR-0193 section 2).
pub(crate) const CUSTOM: &str = "custom";
/// Seconds before the run's start that a source kept with no cursor time reads back: 14 days. Only a
/// state written before [`Ledger::begin`] existed has no cursor time; a new source starts at the
/// archive's end instead.
pub const FIRST_WINDOW: f64 = 14.0 * 86_400.0;

/// One new record of a source.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// The record as ADR-0189 section 6 cites it: `<writer>:<what>:<native id>`.
    pub source: String,
    /// Unix time of the record, else when the archive stored it.
    pub at: f64,
    /// The author as the source names it.
    pub who: Option<String>,
    /// Whether the record is the user's own word.
    pub owner: bool,
    /// The record's text: the archive's first 4,000 characters of it.
    pub text: String,
    /// The archive `seq` of its entry, where a cursor may stop after it.
    pub seq: u64,
}

/// Where a source's collection resumes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Cursor {
    /// The start time of the run that last moved it; `None` while its window holds.
    pub at: Option<f64>,
    /// The archive `seq` of the last entry read; 0 before the first.
    pub seq: u64,
}

/// What one successful collection read; its cursor moves only with [`Ledger::commit`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Collected {
    /// The new items, in the archive's order.
    pub items: Vec<Item>,
    /// The archive `seq` of the last entry read.
    pub seq: u64,
}

/// A source of the goals' run.
pub trait Source {
    /// The source's name: its archive source and its key in [`FILE`].
    fn name(&self) -> &str;

    /// The items stored after `cursor` and before the run's start `start`, Unix seconds.
    ///
    /// # Errors
    /// Why the source could not be collected.
    fn collect(&self, cursor: &Cursor, start: f64) -> Result<Collected, String>;

    /// The archive `seq` of the source's newest entry now, 0 when the archive has no such source
    /// yet: where a source met for the first time starts.
    ///
    /// # Errors
    /// The archive is unreachable or answered an error.
    fn end(&self) -> Result<u64, String>;
}

/// A source's last outcome.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// The last collection succeeded.
    Ok,
    /// The last collection failed, for this reason.
    Error(String),
}

/// The kept state of one source.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    /// The source's name.
    pub name: String,
    /// Where its next collection resumes.
    pub cursor: Cursor,
    /// Its last outcome.
    pub status: Status,
    /// Unix time its cursor last moved.
    pub succeeded_at: Option<f64>,
    /// The earliest item time it reads until its first full read is committed: [`FIRST_WINDOW`]
    /// before its first collection's run; only a state kept before [`Ledger::begin`] has one.
    pub window: Option<f64>,
    /// When the run met the source first ([`Ledger::begin`]); an item older than that is never
    /// read, so a connector's first import of its history is not taken for new items.
    pub since: Option<f64>,
}

/// What one collection of a source read, kept until the run commits.
#[derive(Debug)]
struct Read {
    name: String,
    seq: u64,
    window: Option<f64>,
}

/// The state of every source collected, stored in [`FILE`] of one directory.
#[derive(Debug)]
pub struct Ledger {
    dir: PathBuf,
    states: Vec<State>,
    reads: Vec<Read>,
}

impl Ledger {
    /// The ledger of [`FILE`] in `dir`; empty when the file is absent.
    ///
    /// # Errors
    /// The file cannot be read or is not the state of the sources; the text names it.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join(FILE);
        let states = match std::fs::read(&path) {
            Ok(bytes) => parse(&bytes).map_err(|e| format!("{}: {e}", path.display()))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        Ok(Self {
            dir: dir.to_owned(),
            states,
            reads: Vec::new(),
        })
    }

    /// Starts `source` at the archive's end, at `now`, when the ledger has no state of it yet, and
    /// stores that at once: a source met for the first time reads only what comes after, never
    /// its history. A source the ledger knows is left as it is.
    ///
    /// # Errors
    /// The archive could not answer the source's end, or [`FILE`] could not be written.
    pub fn begin(&mut self, source: &dyn Source, now: f64) -> Result<(), String> {
        let name = source.name();
        if self.states.iter().any(|s| s.name == name) {
            return Ok(());
        }
        let seq = source.end()?;
        self.store(vec![State {
            name: name.to_owned(),
            cursor: Cursor { at: Some(now), seq },
            status: Status::Ok,
            succeeded_at: None,
            window: None,
            since: Some(now),
        }])
    }

    /// Collects `source` for the run started at `start` and leaves its cursor; until a full read
    /// is committed a source answers only the items of its window, the [`FIRST_WINDOW`] before
    /// its first collection's start. A failure is stored as the source's status before it is
    /// answered.
    ///
    /// # Errors
    /// The source's failure, with the store's when [`FILE`] could not be written.
    pub fn collect(&mut self, source: &dyn Source, start: f64) -> Result<Collected, String> {
        let name = source.name();
        let old = self.states.iter().find(|s| s.name == name).cloned();
        let cursor = old.as_ref().map_or_else(Cursor::default, |s| s.cursor);
        let window = old.as_ref().and_then(|s| s.window);
        let since = old.as_ref().and_then(|s| s.since);
        match source.collect(&cursor, start) {
            Ok(mut collected) => {
                if let Some(since) = since {
                    collected.items.retain(|item| item.at >= since);
                }
                let window = if cursor.at.is_none() {
                    Some(window.unwrap_or(start - FIRST_WINDOW))
                } else {
                    None
                };
                if let Some(since) = window {
                    collected.items.retain(|item| item.at >= since);
                }
                self.reads.retain(|r| r.name != name);
                self.reads.push(Read {
                    name: name.to_owned(),
                    seq: collected.seq,
                    window,
                });
                Ok(collected)
            }
            Err(reason) => {
                let failed = State {
                    name: name.to_owned(),
                    cursor,
                    status: Status::Error(reason.clone()),
                    succeeded_at: old.and_then(|s| s.succeeded_at),
                    window,
                    since,
                };
                match self.store(vec![failed]) {
                    Ok(()) => Err(reason),
                    Err(stored) => Err(format!("{reason}; {stored}")),
                }
            }
        }
    }

    /// Moves the cursor of each source of `moved`, its name and the `seq` it moves to, with
    /// status `ok`, in one write of [`FILE`]: to the run's start `start` when that `seq` is all its
    /// collection read or its window is passed, else keeping its window.
    ///
    /// # Errors
    /// [`FILE`] could not be written; every cursor stays then.
    pub fn commit(&mut self, start: f64, moved: &[(&str, u64)]) -> Result<(), String> {
        let now = crate::trace::now();
        let states = moved
            .iter()
            .map(|&(name, seq)| {
                let window = self
                    .reads
                    .iter()
                    .find(|r| r.name == name && seq < r.seq)
                    .and_then(|r| r.window);
                let since = self
                    .states
                    .iter()
                    .find(|s| s.name == name)
                    .and_then(|s| s.since);
                State {
                    name: name.to_owned(),
                    cursor: Cursor {
                        at: window.is_none().then_some(start),
                        seq,
                    },
                    status: Status::Ok,
                    succeeded_at: Some(now),
                    window,
                    since,
                }
            })
            .collect();
        self.store(states)
    }

    /// Replaces the states of `changed` and writes [`FILE`]; the ledger changes only once it is
    /// stored.
    fn store(&mut self, changed: Vec<State>) -> Result<(), String> {
        let mut next = self.states.clone();
        for state in changed {
            match next.iter_mut().find(|s| s.name == state.name) {
                Some(slot) => *slot = state,
                None => next.push(state),
            }
        }
        journal::replace_file(&self.dir, FILE, &render(&next))
            .map_err(|e| format!("{}: {e}", self.dir.join(FILE).display()))?;
        self.states = next;
        Ok(())
    }

    /// The state of every source collected, in the order first collected.
    pub fn states(&self) -> &[State] {
        &self.states
    }
}

/// The engine's dialogue with the user: the archive source `dialogue`, its entries of the
/// owner's session that the journal does not mark forgotten.
#[derive(Debug, Clone)]
pub struct Chat {
    archive: Archive,
    owner: String,
    journal: PathBuf,
    pulled: Result<(), String>,
}

impl Chat {
    /// The chat of the owner's session key `owner` in `archive`, whose forget marks the journal
    /// `journal` (`engine.journal`) holds; it is collected only after [`Chat::sync`].
    pub fn new(archive: Archive, owner: String, journal: PathBuf) -> Self {
        Self {
            archive,
            owner,
            journal,
            pulled: Err("the dialogue was not pulled before the run's start".to_owned()),
        }
    }

    /// Pulls the dialogue into the archive (C10 `sync`), which a run does before it takes its
    /// start time; a failed pull is the error of the next collection.
    pub fn sync(&mut self) {
        self.pulled = match self.archive.sync() {
            Ok(pulled) if pulled.synced => Ok(()),
            Ok(_) => {
                Err("the archive could not pull the dialogue; its health names why".to_owned())
            }
            Err(e) => Err(e.to_string()),
        };
    }

    /// The item of `entry`: the user's or the assistant's message of the owner's session, none
    /// when `journal` marks it forgotten.
    fn item(&self, entry: Listed, journal: &Journal) -> Result<Option<Item>, String> {
        let Some((session, seq)) = owner_message(&entry.external_id, &self.owner) else {
            return Ok(None);
        };
        let who = entry.who.as_deref();
        let (what, owner) = if inventory::owner_role(who) {
            ("owner", true)
        } else if who.is_some_and(|w| w.eq_ignore_ascii_case("assistant")) {
            ("assistant", false)
        } else {
            return Ok(None);
        };
        let forgotten = journal
            .forgotten(&self.owner, session, seq)
            .map_err(|e| format!("{}: {e}", self.journal.display()))?;
        if forgotten {
            return Ok(None);
        }
        Ok(Some(Item {
            source: format!("{CHAT}:{what}:{session}/{seq}"),
            at: entry.at.unwrap_or(entry.put_at),
            who: entry.who,
            owner,
            text: entry.text,
            seq: entry.seq,
        }))
    }
}

impl Source for Chat {
    fn name(&self) -> &str {
        DIALOGUE
    }

    fn collect(&self, cursor: &Cursor, start: f64) -> Result<Collected, String> {
        self.pulled.clone()?;
        let journal = Journal::open_read_only(&self.journal)
            .map_err(|e| format!("{}: {e}", self.journal.display()))?;
        walk(&self.archive, DIALOGUE, cursor.seq, start, |e| {
            self.item(e, &journal)
        })
    }

    fn end(&self) -> Result<u64, String> {
        end(&self.archive, DIALOGUE)
    }
}

/// A C11 connector's items: the archive source of its name, collected only while its last run
/// ended `ok`.
#[derive(Debug, Clone)]
pub struct Connector {
    archive: Archive,
    name: String,
    log: PathBuf,
    state: PathBuf,
}

impl Connector {
    /// The connector `name` in `archive`, whose runs `log` (`connectors.log`) records and whose
    /// runner keeps its state under `state` (`connectors.state`).
    pub fn new(archive: Archive, name: String, log: PathBuf, state: PathBuf) -> Self {
        Self {
            archive,
            name,
            log,
            state,
        }
    }

    /// Whether the connector's last run ended `ok` and no later run is unrecorded.
    fn last_run(&self) -> Result<(), String> {
        let name = &self.name;
        let record = last_record(&self.log, name)?
            .ok_or_else(|| format!("{}: no run of {name} is recorded", self.log.display()))?;
        if record.outcome != RunOutcome::Ok {
            let code = record.code.map(|c| format!(" {c}")).unwrap_or_default();
            return Err(format!(
                "the last run of {name}, started at {}, ended {}{code}",
                record.at,
                record.outcome.as_str()
            ));
        }
        let runner = self.state.join(name).join(RUNNER_STATE);
        if let Some(started) = last_start(&runner)?
            && started > record.at
        {
            return Err(format!(
                "the run of {name} started at {started} has no record: it still runs or ended \
                 without one"
            ));
        }
        Ok(())
    }
}

impl Source for Connector {
    fn name(&self) -> &str {
        &self.name
    }

    fn collect(&self, cursor: &Cursor, start: f64) -> Result<Collected, String> {
        self.last_run()?;
        let writer = &self.name;
        walk(&self.archive, writer, cursor.seq, start, |e| {
            Ok(Some(Item {
                source: format!("{writer}:{CONNECTOR_ITEM}:{}", native_id(&e.external_id)),
                at: e.at.unwrap_or(e.put_at),
                who: e.who,
                owner: false,
                text: e.text,
                seq: e.seq,
            }))
        })
    }

    fn end(&self) -> Result<u64, String> {
        end(&self.archive, &self.name)
    }
}

/// The registered custom connectors of `dir` (`connectors.dir`), in name order; none when `dir`
/// does not exist.
///
/// # Errors
/// `dir` cannot be listed.
pub fn registered(dir: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry?;
        if let Ok(name) = entry.file_name().into_string()
            && entry.path().join(CUSTOM).is_file()
        {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

/// The archive `seq` of the newest entry of the archive source `source`, 0 when it has none yet.
fn end(archive: &Archive, source: &str) -> Result<u64, String> {
    let listing = archive.sources().map_err(|e| e.to_string())?;
    Ok(listing
        .sources
        .iter()
        .find(|s| s.source == source)
        .map_or(0, |s| s.last_seq))
}

/// The items `map` makes of the entries of the archive source `source` after `seq`, up to the
/// first one stored at or after `start`; a failure of `map` fails the walk.
fn walk(
    archive: &Archive,
    source: &str,
    seq: u64,
    start: f64,
    mut map: impl FnMut(Listed) -> Result<Option<Item>, String>,
) -> Result<Collected, String> {
    let listing = archive.sources().map_err(|e| e.to_string())?;
    let stats = listing
        .sources
        .iter()
        .find(|s| s.source == source)
        .ok_or_else(|| format!("{source} is not among the archive's sources"))?;
    let mut collected = Collected {
        items: Vec::new(),
        seq,
    };
    if stats.last_seq <= seq {
        return Ok(collected);
    }
    loop {
        let page = archive
            .list(&ListRequest {
                source: source.to_owned(),
                after: Some(collected.seq),
                limit: None,
                text_chars: None,
                lengths: None,
            })
            .map_err(|e| e.to_string())?;
        if page.more && page.entries.is_empty() {
            return Err(format!(
                "the archive answered an empty page of {source} with more"
            ));
        }
        for entry in page.entries {
            if entry.seq <= collected.seq {
                return Err(format!(
                    "the archive's list of {source} went back to seq {}",
                    entry.seq
                ));
            }
            if entry.put_at >= start {
                return Ok(collected);
            }
            collected.seq = entry.seq;
            collected.items.extend(map(entry)?);
        }
        if !page.more {
            return Ok(collected);
        }
    }
}

/// The last record of connector `name` in the log `log`; a line that is not JSON names no
/// connector and is passed over.
fn last_record(log: &Path, name: &str) -> Result<Option<RunRecord>, String> {
    let file = File::open(log).map_err(|e| format!("{}: {e}", log.display()))?;
    let mut last = None;
    for (n, line) in BufReader::new(file).lines().enumerate() {
        let line = line.map_err(|e| format!("{}: {e}", log.display()))?;
        let Ok(value) = serde_json::from_slice::<Value>(line.as_bytes()) else {
            continue;
        };
        if value.get("connector").and_then(Value::as_str) != Some(name) {
            continue;
        }
        let record = serde_json::from_value::<RunRecord>(value)
            .map_err(|e| format!("{} line {}: not a run record: {e}", log.display(), n + 1))?;
        last = Some(record);
    }
    Ok(last)
}

/// The `last_start` of the runner's state file `path`; `None` when the file or the field is
/// absent.
fn last_start(path: &Path) -> Result<Option<f64>, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let state: Value = serde_json::from_slice(&bytes)
        .map_err(|_| format!("{}: not the runner's state", path.display()))?;
    match state.get("last_start") {
        None | Some(Value::Null) => Ok(None),
        Some(at) => at
            .as_f64()
            .map(Some)
            .ok_or_else(|| format!("{}: last_start is not a number", path.display())),
    }
}

/// `id` with each white space or control character and `%` written as `%XX` per UTF-8 byte.
fn native_id(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for c in id.chars() {
        if c == '%' || c.is_whitespace() || c.is_control() {
            let mut buffer = [0; 4];
            for byte in c.encode_utf8(&mut buffer).bytes() {
                let _ = write!(out, "%{byte:02X}");
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// [`FILE`]'s bytes for `states`.
fn render(states: &[State]) -> Vec<u8> {
    let sources: Vec<Value> = states
        .iter()
        .map(|s| {
            let mut value = json!({"name": s.name, "cursor": s.cursor.at, "seq": s.cursor.seq});
            value["status"] = json!(match s.status {
                Status::Ok => "ok",
                Status::Error(_) => "error",
            });
            if let Status::Error(reason) = &s.status {
                value["error"] = json!(reason);
            }
            if let Some(at) = s.succeeded_at {
                value["succeeded_at"] = json!(at);
            }
            if let Some(since) = s.window {
                value["window"] = json!(since);
            }
            if let Some(since) = s.since {
                value["since"] = json!(since);
            }
            value
        })
        .collect();
    let mut bytes = json!({"version": VERSION, "sources": sources})
        .to_string()
        .into_bytes();
    bytes.push(b'\n');
    bytes
}

/// The states [`FILE`]'s `bytes` hold.
fn parse(bytes: &[u8]) -> Result<Vec<State>, String> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| "not JSON".to_owned())?;
    if value.get("version").and_then(Value::as_u64) != Some(VERSION) {
        return Err(format!("not version {VERSION}"));
    }
    let sources = value
        .get("sources")
        .and_then(Value::as_array)
        .ok_or("sources is not a list")?;
    sources.iter().map(state).collect()
}

/// The state one entry of [`FILE`]'s `sources` holds.
fn state(value: &Value) -> Result<State, String> {
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .ok_or("a source has no name")?;
    let fault = |what: &str| format!("source {name}: {what}");
    let at = match value.get("cursor") {
        None | Some(Value::Null) => None,
        Some(at) => Some(at.as_f64().ok_or_else(|| fault("cursor is not a number"))?),
    };
    let seq = value
        .get("seq")
        .and_then(Value::as_u64)
        .ok_or_else(|| fault("seq is not a count"))?;
    let status = match value.get("status").and_then(Value::as_str) {
        Some("ok") => Status::Ok,
        Some("error") => Status::Error(
            value
                .get("error")
                .and_then(Value::as_str)
                .ok_or_else(|| fault("an error status has no error"))?
                .to_owned(),
        ),
        _ => return Err(fault("status is neither ok nor error")),
    };
    let time = |key: &str| match value.get(key) {
        None => Ok(None),
        Some(at) => at
            .as_f64()
            .map(Some)
            .ok_or_else(|| fault(&format!("{key} is not a number"))),
    };
    Ok(State {
        name: name.to_owned(),
        cursor: Cursor { at, seq },
        status,
        succeeded_at: time("succeeded_at")?,
        window: time("window")?,
        since: time("since")?,
    })
}
