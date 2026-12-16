//! The debug trace of the engine's turns (ADR-0092) and the event journal built from it
//! (ADR-0116).
//!
//! With `engine.trace_file` set, the engine appends one JSON object per line for each turn, its
//! turn context, each model request, each tool call, each compaction and each break of the
//! cache prefix: what the journal does not keep (the turn context sent after the messages of
//! each request, the garden's recall, the tool definitions, times) and nothing it keeps
//! (no message or result text, and no tool argument but the masked command of a `terminal`
//! call with its class, ADR-0092's amendment of 2026-12-15; the journal keeps neither).
//! With `engine.events_file` set, each such line goes through [`events::project`] into that file
//! with the build version. The model never sees either file. Unset, nothing is written; tool
//! calls are timed either way (two clock reads each). A write that fails is one stderr line per
//! file and process and never fails or delays the turn beyond the write itself.
//!
//! Every trace line carries `v` ([`VERSION`]), `at` (Unix seconds with milliseconds), `kind`,
//! `session` and `turn`; the other fields per kind are listed in ADR-0092. Past
//! [`MAX_BYTES`] a file is renamed to `<file>.1`, replacing an older one, before the next
//! line.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use paseka_contracts::generated::c4g::{Message, Tool, TurnRequest};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

use crate::agent::Ended;
use crate::events;
use crate::tools::hex;

/// Version of the line format; a reader skips the lines of another version.
pub const VERSION: u64 = 1;
/// Size at which a file is renamed to `<file>.1` before the next line.
pub const MAX_BYTES: u64 = 64 << 20;
/// Longest text of a `turn_end` line's `ended`.
const ENDED_CHARS: usize = 300;

/// Serializes the appends and the rotation of this process: the C6 server runs turns on threads.
static FILE: Mutex<()> = Mutex::new(());
/// Hashes of the tool sets this process has already written.
static TOOL_SETS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Set once a failure of the trace file has been reported.
static TRACE_WARNED: AtomicBool = AtomicBool::new(false);
/// Set once a failure of the journal file has been reported.
static EVENTS_WARNED: AtomicBool = AtomicBool::new(false);
/// The last request of each traced session of this process, oldest first.
static PREFIXES: Mutex<Vec<Prefix>> = Mutex::new(Vec::new());
/// Most sessions whose last request the prefix check keeps.
const MAX_PREFIXES: usize = 64;

/// Why the messages of a request do not start with those of the session's previous request,
/// the `cause` of a `prefix_break` line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Break {
    /// A compaction replaced the history since the previous request.
    Compaction,
    /// A proactive prune replaced the history since the previous request.
    Prune,
    /// The previous request was of an earlier turn whose input carried images the journal
    /// does not keep.
    Context,
    /// The route changed.
    ModelSwitch,
    /// Anything else, such as a history changed outside the loop or a nudge dropped.
    Other,
}

impl Break {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Compaction => "compaction",
            Self::Prune => "prune",
            Self::Context => "context",
            Self::ModelSwitch => "model_switch",
            Self::Other => "other",
        }
    }
}

/// The trace files and the session a request's prefix is compared within.
type PrefixKey = (Option<PathBuf>, Option<PathBuf>, u64);

/// What the prefix check keeps of the last request of one session.
struct Prefix {
    key: PrefixKey,
    messages: usize,
    hash: Vec<u8>,
    route: String,
    turn: u64,
    images: bool,
    rewrite: Option<Break>,
}

/// The lines of one turn: the files they go to and the turn's numbers every line carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trace {
    debug_file: Option<PathBuf>,
    events_file: Option<PathBuf>,
    max_bytes: u64,
    session: u64,
    turn: u64,
}

impl Trace {
    /// The lines of turn `turn` of session `session` to the debug trace `trace` and the event
    /// journal `events`; `None` when neither file is given.
    #[must_use]
    pub fn new(
        trace: Option<PathBuf>,
        events: Option<PathBuf>,
        session: u64,
        turn: u64,
    ) -> Option<Self> {
        (trace.is_some() || events.is_some()).then_some(Self {
            debug_file: trace,
            events_file: events,
            max_bytes: MAX_BYTES,
            session,
            turn,
        })
    }

    /// The same lines rotating at `max_bytes` instead of [`MAX_BYTES`].
    #[must_use]
    pub fn with_max_bytes(mut self, max_bytes: u64) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    /// Appends one line of `kind` with the fields of the object `fields`.
    pub fn record(&self, kind: &str, fields: Value) {
        self.record_with(kind, fields, &[]);
    }

    /// [`Trace::record`] whose journal line also sets each field of `journal`, or drops it when
    /// its value is null, before [`events::project`] decides what it keeps; the trace line does
    /// not carry them.
    pub fn record_with(&self, kind: &str, fields: Value, journal: &[(&str, Value)]) {
        let mut line = Map::new();
        line.insert("v".to_owned(), json!(VERSION));
        line.insert("at".to_owned(), json!(now()));
        line.insert("kind".to_owned(), json!(kind));
        line.insert("session".to_owned(), json!(self.session));
        line.insert("turn".to_owned(), json!(self.turn));
        if let Value::Object(fields) = fields {
            for (key, value) in fields {
                line.insert(key, value);
            }
        }
        if let Some(path) = &self.events_file {
            let mut merged = line.clone();
            merged.insert("v".to_owned(), json!(events::VERSION));
            merged.insert("paseka".to_owned(), json!(paseka_contracts::BUILD_VERSION));
            for (key, value) in journal {
                if value.is_null() {
                    merged.remove(*key);
                } else {
                    merged.insert((*key).to_owned(), value.clone());
                }
            }
            if let Some(kept) = events::project(&merged) {
                self.write(path, &Value::Object(kept), &EVENTS_WARNED, "events");
            }
        }
        if let Some(path) = &self.debug_file {
            self.write(path, &Value::Object(line), &TRACE_WARNED, "trace");
        }
    }

    /// The hash of `tools` as a request sends them; the first time this process meets the set,
    /// also a `tools` line with the definitions.
    pub fn tools(&self, tools: &[Tool]) -> Option<String> {
        let bytes = serde_json::to_vec(tools).ok()?;
        let hash = tool_hash(&bytes);
        let first = {
            let mut seen = TOOL_SETS.lock().unwrap_or_else(PoisonError::into_inner);
            let first = !seen.contains(&hash);
            if first {
                seen.push(hash.clone());
            }
            first
        };
        if first {
            self.record(
                "tools",
                json!({"hash": hash, "count": tools.len(), "bytes": bytes.len(), "tools": tools}),
            );
        }
        Some(hash)
    }

    /// Labels the next break of this session's prefix with `cause`, a compaction or a prune
    /// that replaced its history.
    pub(crate) fn rewrote(&self, cause: Break) {
        let key = self.prefix_key();
        let mut prefixes = PREFIXES.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(prefix) = prefixes.iter_mut().find(|p| p.key == key) {
            prefix.rewrite = Some(cause);
        }
    }

    /// The prefix check of `request`, whose messages end before its turn context: keeps their
    /// hash for the session's next request and, when they do not start with the messages of its
    /// previous request, writes a `prefix_break` line with the cause. `images`: the turn's input
    /// carries images the journal does not keep.
    pub(crate) fn prefix(&self, request: &TurnRequest, images: bool) {
        let key = self.prefix_key();
        let mut prefixes = PREFIXES.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = prefixes
            .iter()
            .position(|p| p.key == key)
            .map(|at| prefixes.remove(at));
        let Some((hash, head)) = digests(&request.messages, previous.as_ref().map(|p| p.messages))
        else {
            return;
        };
        if prefixes.len() >= MAX_PREFIXES {
            prefixes.remove(0);
        }
        prefixes.push(Prefix {
            key,
            messages: request.messages.len(),
            hash,
            route: request.route.clone(),
            turn: self.turn,
            images,
            rewrite: None,
        });
        drop(prefixes);
        let Some(previous) = previous else {
            return;
        };
        if head.as_ref() == Some(&previous.hash) {
            return;
        }
        let cause = match previous.rewrite {
            Some(rewrite) => rewrite,
            None if previous.route != request.route => Break::ModelSwitch,
            None if previous.images && previous.turn != self.turn => Break::Context,
            None => Break::Other,
        };
        self.record(
            "prefix_break",
            json!({
                "request_id": request.request_id,
                "cause": cause.as_str(),
                "expected": matches!(cause, Break::Compaction | Break::Prune),
                "messages": request.messages.len(),
                "previous_messages": previous.messages,
            }),
        );
    }

    fn prefix_key(&self) -> PrefixKey {
        (
            self.debug_file.clone(),
            self.events_file.clone(),
            self.session,
        )
    }

    /// The `turn_end` line: how many steps sent a request and how the loop ended, its debug
    /// text cut to `ENDED_CHARS` characters; the journal gets the end's class instead.
    pub fn turn_end(&self, steps: usize, ended: &Ended) {
        let text: String = format!("{ended:?}").chars().take(ENDED_CHARS).collect();
        self.record_with(
            "turn_end",
            json!({"steps": steps, "ended": text}),
            &events::turn_end_fields(ended),
        );
    }

    fn write(&self, path: &Path, line: &Value, warned: &AtomicBool, name: &str) {
        let mut bytes = match serde_json::to_vec(line) {
            Ok(bytes) => bytes,
            Err(e) => return warn(warned, name, &e),
        };
        bytes.push(b'\n');
        if let Err(e) = self.append(path, &bytes) {
            warn(warned, name, &format_args!("{}: {e}", path.display()));
        }
    }

    fn append(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let _file = FILE.lock().unwrap_or_else(PoisonError::into_inner);
        if fs::metadata(path).is_ok_and(|m| m.len() >= self.max_bytes) {
            fs::rename(path, rotated(path))?;
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)?
            .write_all(bytes)
    }
}

/// The file `path` is renamed to past [`MAX_BYTES`]: `<path>.1`.
#[must_use]
pub fn rotated(path: &Path) -> PathBuf {
    let mut rotated = path.as_os_str().to_owned();
    rotated.push(".1");
    PathBuf::from(rotated)
}

/// The hash of all the messages of a request, and of its first ones when there are enough.
type Digests = (Vec<u8>, Option<Vec<u8>>);

/// The SHA-256 of `messages` as JSON, and of their first `head` when there are that many;
/// `None` when a message does not serialize.
fn digests(messages: &[Message], head: Option<usize>) -> Option<Digests> {
    let mut hasher = Sha256::new();
    let mut prefix = None;
    for (at, message) in messages.iter().enumerate() {
        if head == Some(at) {
            prefix = Some(hasher.clone().finalize().to_vec());
        }
        serde_json::to_writer(Hashing(&mut hasher), message).ok()?;
    }
    let all = hasher.finalize().to_vec();
    if head == Some(messages.len()) {
        prefix = Some(all.clone());
    }
    Some((all, prefix))
}

/// Feeds what is written to a hash.
struct Hashing<'h>(&'h mut Sha256);

impl io::Write for Hashing<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The first 16 hex digits of the SHA-256 of a tool set's JSON.
fn tool_hash(json: &[u8]) -> String {
    hex(Sha256::digest(json).get(..8).unwrap_or_default())
}

/// The time now as Unix seconds with milliseconds; 0 before the epoch.
#[must_use]
pub fn now() -> f64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    // Milliseconds since 1970 stay far below 2^53, so the conversion is exact.
    #[allow(clippy::cast_precision_loss)]
    let seconds = millis as f64 / 1000.0;
    seconds
}

/// Milliseconds between two [`now`] values, never negative.
#[must_use]
pub fn millis(start: f64, end: f64) -> f64 {
    ((end - start) * 1000.0).max(0.0).round()
}

fn warn(warned: &AtomicBool, name: &str, error: &dyn std::fmt::Display) {
    if !warned.swap(true, Ordering::Relaxed) {
        let _ = writeln!(
            io::stderr().lock(),
            "paseka-engine: {name}: {error}; later {name} failures are not reported"
        );
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn lines(path: &Path) -> Vec<Value> {
        fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("paseka-trace-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("trace.ndjson")
    }

    #[test]
    fn a_line_carries_the_common_fields_and_its_own() {
        let path = temp("fields");
        Trace::new(Some(path.clone()), None, 2, 7)
            .unwrap()
            .record("tool", json!({"name": "terminal", "ms": 12.0}));
        let got = lines(&path);
        assert_eq!(got.len(), 1);
        let line = &got[0];
        assert_eq!(line["v"], json!(VERSION));
        assert_eq!(line["kind"], json!("tool"));
        assert_eq!(
            (line["session"].clone(), line["turn"].clone()),
            (json!(2), json!(7))
        );
        assert_eq!(line["name"], json!("terminal"));
        assert!(line["at"].as_f64().unwrap() > 1.7e9);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn a_tool_set_is_written_once_per_process() {
        let path = temp("tools");
        let trace = Trace::new(Some(path.clone()), None, 1, 1).unwrap();
        let tools = vec![Tool {
            name: "trace_test_tool".to_owned(),
            description: "d".to_owned(),
            input_schema: Map::new(),
            native: None,
        }];
        let first = trace.tools(&tools).unwrap();
        let again = trace.tools(&tools).unwrap();
        assert_eq!(first, again);
        assert_eq!(first.len(), 16);
        let got = lines(&path);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0]["kind"], json!("tools"));
        assert_eq!(got[0]["tools"][0]["name"], json!("trace_test_tool"));
    }

    #[test]
    fn the_file_rotates_past_its_size() {
        let path = temp("rotate");
        let trace = Trace::new(Some(path.clone()), None, 1, 1)
            .unwrap()
            .with_max_bytes(200);
        for i in 0..10 {
            trace.record("request", json!({"i": i}));
        }
        let kept = lines(&path);
        let older = lines(&rotated(&path));
        assert!(!kept.is_empty() && !older.is_empty());
        assert_eq!(kept.last().unwrap()["i"], json!(9));
        assert!(fs::metadata(&path).unwrap().len() < 400);
    }

    #[test]
    fn a_failed_write_does_not_panic() {
        let missing = PathBuf::from("/nonexistent-dir/trace.ndjson");
        let trace = Trace::new(Some(missing.clone()), Some(missing), 1, 1).unwrap();
        trace.record("turn", json!({}));
        trace.turn_end(0, &Ended::Interrupted);
    }

    #[test]
    fn a_journal_field_outside_its_fixed_set_is_dropped_on_write() {
        let path = temp("override");
        let trace = Trace::new(None, Some(path.clone()), 1, 1).unwrap();
        trace.record_with(
            "request",
            json!({"ms": 2.0}),
            &[("error", json!("free text")), ("note", json!(3))],
        );
        trace.record_with(
            "turn_end",
            json!({"steps": 1}),
            &[
                ("end", json!("not an end")),
                ("paseka", json!("has spaces")),
            ],
        );
        let keys = |line: &Value| {
            let mut keys: Vec<String> = line.as_object().unwrap().keys().cloned().collect();
            keys.sort();
            keys
        };
        let got = lines(&path);
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(
            keys(&got[0]),
            ["at", "kind", "ms", "paseka", "session", "turn", "v"]
        );
        assert_eq!(
            keys(&got[1]),
            ["at", "kind", "session", "steps", "turn", "v"]
        );
    }

    #[test]
    fn neither_file_is_no_trace() {
        assert_eq!(Trace::new(None, None, 1, 1), None);
    }

    #[test]
    fn the_journal_gets_the_projected_line_with_the_build_version() {
        let path = temp("events");
        let trace = Trace::new(None, Some(path.clone()), 4, 5).unwrap();
        trace.record_with(
            "tool",
            json!({"name": "made up", "id": "c1", "ms": 3.0, "is_error": true}),
            &[("name", Value::Null)],
        );
        trace.turn_end(1, &Ended::Interrupted);
        trace.record("not_listed", json!({"ms": 1.0}));
        let got = lines(&path);
        assert_eq!(got.len(), 2, "{got:?}");
        let at = got[0]["at"].clone();
        assert_eq!(
            got[0],
            json!({"v": events::VERSION, "at": at, "kind": "tool", "session": 4, "turn": 5,
                "paseka": paseka_contracts::BUILD_VERSION, "ms": 3.0, "is_error": true})
        );
        let at = got[1]["at"].clone();
        assert_eq!(
            got[1],
            json!({"v": events::VERSION, "at": at, "kind": "turn_end", "session": 4, "turn": 5,
                "paseka": paseka_contracts::BUILD_VERSION, "steps": 1, "end": "error",
                "error": "interrupted"})
        );
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn millis_is_never_negative() {
        assert_eq!(millis(10.0, 10.25), 250.0);
        assert_eq!(millis(10.0, 9.0), 0.0);
    }
}
