//! The event journal of the engine's turns (ADR-0116).
//!
//! With `engine.events_file` set, every line the debug trace builds is projected through
//! [`project`] and appended to that file, whether or not the trace itself is written. [`project`]
//! is the one place that decides what leaves the conversation: per kind, a fixed list of fields,
//! each kept only as a number, a boolean, a value of a fixed set or a short token. Every other
//! field and every other kind is dropped. [`export`] applies it again to the files it reads.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead as _, BufReader, BufWriter, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use paseka_contracts::generated::c4g::ErrorClass;
use paseka_contracts::routes;
use serde_json::{Map, Value, json};

use crate::agent::Ended;
use crate::gateway::Error;
use crate::mcp::TOOL_NAME_PREFIX;
use crate::tools::realpath;
use crate::trace;

/// Version of the journal's line format.
pub const VERSION: u64 = 1;

/// The error classes a line may carry; no other error text reaches the journal.
pub const ERROR_CLASSES: &[&str] = &[
    "timeout",
    "gateway_unavailable",
    "quota",
    "overloaded",
    "context_too_long",
    "refused",
    "cancelled",
    "interrupted",
    "malformed",
];

/// How a turn ended, the `end` of a `turn_end` line.
const ENDS: &[&str] = &["stopped", "max_steps", "halted", "error"];
const STOPS: &[&str] = &["end", "tool_use", "max_tokens", "refusal"];
const ORIGINS: &[&str] = &["TopLevelOwner", "Other"];
const TRIGGERS: &[&str] = &["threshold", "context_too_long", "proactive_prune"];

/// Longest [`Field::Token`].
const TOKEN_CHARS: usize = 128;

/// What an owner's own route alias becomes.
const CUSTOM_ROUTE: &str = "custom";

/// What the name of a tool of an MCP server becomes: the server's name is the owner's.
const MCP_TOOL: &str = "mcp";

/// How a field's value must look to be kept.
#[derive(Clone, Copy)]
enum Field {
    Number,
    Bool,
    /// A string of 1 to [`TOKEN_CHARS`] ASCII letters, digits and `._-:/+@`: a route alias, a
    /// vendor, a model id, a tool name, a build version.
    Token,
    /// A [`Field::Token`] naming a tool; a tool of an MCP server (`mcp__<server>__<tool>`) is kept
    /// as [`MCP_TOOL`].
    ToolName,
    /// A [`Field::Token`] naming a route alias; one paseka does not name ([`routes::ALL`]) is
    /// kept as [`CUSTOM_ROUTE`].
    RouteAlias,
    OneOf(&'static [&'static str]),
    Object(&'static [(&'static str, Field)]),
}

use Field::{Bool, Number, Object, OneOf, RouteAlias, Token, ToolName};

/// The fields every kind keeps.
const COMMON: &[(&str, Field)] = &[
    ("v", Number),
    ("at", Number),
    ("session", Number),
    ("turn", Number),
    ("paseka", Token),
];

/// The allowlist: each kind the journal keeps and its fields besides [`COMMON`].
const KINDS: &[(&str, &[(&str, Field)])] = &[
    (
        "turn",
        &[
            ("route", RouteAlias),
            ("caller_context_chars", Number),
            ("input_chars", Number),
            ("images", Number),
            ("garden", Object(&[("ms", Number), ("pointers", Number)])),
            ("queue_ms", Number),
            ("stt_ms", Number),
            ("similar_to_previous", Bool),
            ("gap_s", Number),
        ],
    ),
    (
        "context",
        &[
            ("origin", OneOf(ORIGINS)),
            ("chars", Number),
            ("images", Number),
        ],
    ),
    ("tools", &[("count", Number), ("bytes", Number)]),
    (
        "request",
        &[
            ("start", Number),
            ("end", Number),
            ("ms", Number),
            ("messages", Number),
            (
                "usage",
                Object(&[
                    ("input", Number),
                    ("output", Number),
                    ("cache_read", Number),
                    ("cache_write", Number),
                ]),
            ),
            ("route", Object(&[("vendor", Token), ("model", Token)])),
            ("stop", OneOf(STOPS)),
            ("error", OneOf(ERROR_CLASSES)),
        ],
    ),
    (
        "tool",
        &[
            ("name", ToolName),
            ("start", Number),
            ("end", Number),
            ("ms", Number),
            ("result_chars", Number),
            ("is_error", Bool),
            ("spilled", Bool),
        ],
    ),
    (
        "compaction",
        &[
            ("trigger", OneOf(TRIGGERS)),
            ("start", Number),
            ("end", Number),
            ("ms", Number),
            ("messages_before", Number),
            ("messages_after", Number),
            ("ok", Bool),
        ],
    ),
    (
        "turn_end",
        &[
            ("steps", Number),
            ("end", OneOf(ENDS)),
            ("stop", OneOf(STOPS)),
            ("error", OneOf(ERROR_CLASSES)),
        ],
    ),
    (
        "timing",
        &[
            ("first_visible_ms", Number),
            ("total_ms", Number),
            ("reply_chars", Number),
        ],
    ),
    ("reset", &[("gap_s", Number)]),
];

impl Field {
    fn admit(self, value: &Value) -> Option<Value> {
        let kept = match self {
            Number => value.is_number(),
            Bool => value.is_boolean(),
            Token => value.as_str().is_some_and(is_token),
            ToolName => {
                let name = value.as_str().filter(|s| is_token(s))?;
                let name = if name.starts_with(TOOL_NAME_PREFIX) {
                    MCP_TOOL
                } else {
                    name
                };
                return Some(json!(name));
            }
            RouteAlias => {
                let alias = value.as_str().filter(|s| is_token(s))?;
                let alias = if routes::ALL.contains(&alias) {
                    alias
                } else {
                    CUSTOM_ROUTE
                };
                return Some(json!(alias));
            }
            OneOf(set) => value.as_str().is_some_and(|s| set.contains(&s)),
            Object(fields) => {
                let kept = keep(value.as_object()?, fields);
                return (!kept.is_empty()).then_some(Value::Object(kept));
            }
        };
        kept.then(|| value.clone())
    }
}

fn is_token(s: &str) -> bool {
    (1..=TOKEN_CHARS).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:/+@".contains(&b))
}

fn keep(from: &Map<String, Value>, fields: &[(&str, Field)]) -> Map<String, Value> {
    let mut kept = Map::new();
    for (name, field) in fields {
        if let Some(value) = from.get(*name).and_then(|v| field.admit(v)) {
            kept.insert((*name).to_owned(), value);
        }
    }
    kept
}

/// The journal line of the trace or journal line `line`: its allowlisted fields that pass their
/// check, or `None` when its kind is not on the list.
#[must_use]
pub fn project(line: &Map<String, Value>) -> Option<Map<String, Value>> {
    let kind = line.get("kind")?.as_str()?;
    let (kind, fields) = KINDS.iter().find(|(k, _)| *k == kind)?;
    let mut kept = keep(line, COMMON);
    kept.insert("kind".to_owned(), json!(kind));
    kept.extend(keep(line, fields));
    Some(kept)
}

/// The class of an error that ended a request or a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// The connect or idle timeout passed.
    Timeout,
    /// The gateway could not be reached, was unavailable or cut the stream.
    GatewayUnavailable,
    /// Every login of the route is out of quota.
    Quota,
    /// The vendor was overloaded past the retries.
    Overloaded,
    /// The context did not fit the window.
    ContextTooLong,
    /// The gateway refused the request: auth, a bad request, no route or no login for its tag.
    Refused,
    /// The gateway cancelled the turn.
    Cancelled,
    /// The interrupt handle fired.
    Interrupted,
    /// The answer broke the wire format, or a request was not sent for its shape.
    Malformed,
}

impl ErrorKind {
    /// The class of `ended`; `None` for an end that is no error.
    #[must_use]
    pub fn of(ended: &Ended) -> Option<Self> {
        Some(match ended {
            Ended::Stopped(_) | Ended::MaxSteps | Ended::Halted => return None,
            Ended::Interrupted => Self::Interrupted,
            Ended::ContextExhausted { .. } => Self::ContextTooLong,
            Ended::QuotaExhausted { .. } => Self::Quota,
            Ended::Gateway(error) | Ended::Transport(Error::Rejected { error, .. }) => {
                Self::of_class(error.class)
            }
            Ended::Transport(Error::Timeout) => Self::Timeout,
            Ended::Transport(Error::Io(_) | Error::Cut) => Self::GatewayUnavailable,
            Ended::Transport(Error::Malformed(_)) | Ended::Unsendable(_) => Self::Malformed,
            Ended::Transport(Error::Cancelled) => Self::Cancelled,
        })
    }

    fn of_class(class: ErrorClass) -> Self {
        match class {
            ErrorClass::QuotaExhausted => Self::Quota,
            ErrorClass::Unavailable => Self::GatewayUnavailable,
            ErrorClass::Overloaded => Self::Overloaded,
            ErrorClass::ContextTooLong => Self::ContextTooLong,
            ErrorClass::Auth
            | ErrorClass::BadRequest
            | ErrorClass::NoRoute
            | ErrorClass::NoLoginForTag => Self::Refused,
            ErrorClass::Cancelled => Self::Cancelled,
        }
    }

    /// The class's value in [`ERROR_CLASSES`].
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::GatewayUnavailable => "gateway_unavailable",
            Self::Quota => "quota",
            Self::Overloaded => "overloaded",
            Self::ContextTooLong => "context_too_long",
            Self::Refused => "refused",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
            Self::Malformed => "malformed",
        }
    }
}

/// The `end`, `stop` and `error` fields a `turn_end` line adds for the journal.
#[must_use]
pub fn turn_end_fields(ended: &Ended) -> Vec<(&'static str, Value)> {
    match (ended, ErrorKind::of(ended)) {
        (_, Some(class)) => vec![("end", json!("error")), ("error", json!(class.as_str()))],
        (Ended::Stopped(reason), None) => {
            vec![("end", json!("stopped")), ("stop", json!(reason.as_str()))]
        }
        (Ended::MaxSteps, None) => vec![("end", json!("max_steps"))],
        (_, None) => vec![("end", json!("halted"))],
    }
}

/// Why an export failed.
#[derive(Debug)]
pub enum ExportError {
    /// Neither the journal nor its rotated file exists.
    NoJournal(PathBuf),
    /// The output path is the journal or its rotated file.
    OutIsJournal(PathBuf),
    /// Reading the journal or writing the export failed.
    Io(PathBuf, io::Error),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoJournal(path) => write!(f, "no event journal at {}", path.display()),
            Self::OutIsJournal(path) => write!(
                f,
                "--out {} is the event journal or its rotated file",
                path.display()
            ),
            Self::Io(path, e) => write!(f, "{}: {e}", path.display()),
        }
    }
}

/// Lines an export kept and dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exported {
    /// Lines [`project`] kept.
    pub kept: usize,
    /// Lines that were no JSON object or whose kind is not on the list.
    pub dropped: usize,
}

/// Writes to `out`, mode 0600, a header line with the build version and the time, then each line
/// of the journal `events` as [`project`] keeps it, its rotated file `<events>.1` first.
///
/// # Errors
/// [`ExportError::NoJournal`] when neither file exists; [`ExportError::OutIsJournal`] when `out`
/// resolves to either, before anything is opened for writing; [`ExportError::Io`] when one cannot
/// be read or `out` cannot be written.
pub fn export(events: &Path, out: &Path) -> Result<Exported, ExportError> {
    let journal = [trace::rotated(events), events.to_path_buf()];
    let real = |path: &Path| {
        std::path::absolute(path)
            .map(|path| realpath(&path))
            .map_err(|e| ExportError::Io(path.to_path_buf(), e))
    };
    let target = real(out)?;
    for path in &journal {
        if real(path)? == target {
            return Err(ExportError::OutIsJournal(out.to_path_buf()));
        }
    }
    let mut inputs = Vec::new();
    for path in journal {
        match File::open(&path) {
            Ok(file) => inputs.push((path, file)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(ExportError::Io(path, e)),
        }
    }
    if inputs.is_empty() {
        return Err(ExportError::NoJournal(events.to_path_buf()));
    }
    let failed = |e| ExportError::Io(out.to_path_buf(), e);
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(out)
        .map_err(failed)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(failed)?;
    let mut writer = BufWriter::new(file);
    let header = json!({
        "v": VERSION,
        "kind": "export",
        "paseka": paseka_contracts::BUILD_VERSION,
        "at": trace::now(),
    });
    writeln!(writer, "{header}").map_err(failed)?;
    let mut exported = Exported {
        kept: 0,
        dropped: 0,
    };
    for (path, file) in inputs {
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => return Err(ExportError::Io(path, e)),
            }
            let projected = serde_json::from_slice::<Map<String, Value>>(&line)
                .ok()
                .as_ref()
                .and_then(project);
            let Some(projected) = projected else {
                exported.dropped += 1;
                continue;
            };
            writeln!(writer, "{}", Value::Object(projected)).map_err(failed)?;
            exported.kept += 1;
        }
    }
    writer.flush().map_err(failed)?;
    Ok(exported)
}

#[cfg(test)]
mod tests {
    use paseka_contracts::generated::c4g::{Error as GatewayError, StopReason};

    use super::*;

    fn object(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(map) => map,
            other => panic!("not an object: {other}"),
        }
    }

    #[test]
    fn a_request_line_keeps_numbers_and_fixed_values_only() {
        let line = object(json!({
            "v": 1, "at": 1.5, "kind": "request", "session": 2, "turn": 3,
            "request_id": "req-0", "start": 1.0, "end": 1.5, "ms": 500.0, "messages": 4,
            "tools_hash": "0123456789abcdef",
            "usage": {"input": 10, "output": 2, "cache_read": 0, "cache_write": 0},
            "route": {"vendor": "v", "model": "m-1", "login_label": "someone", "lease": "l-9"},
            "stop": null, "error": "Gateway(Error { message: \"secret\" })",
        }));
        let kept = project(&line).unwrap();
        assert_eq!(
            Value::Object(kept),
            json!({
                "v": 1, "at": 1.5, "kind": "request", "session": 2, "turn": 3,
                "start": 1.0, "end": 1.5, "ms": 500.0, "messages": 4,
                "usage": {"input": 10, "output": 2, "cache_read": 0, "cache_write": 0},
                "route": {"vendor": "v", "model": "m-1"},
            })
        );
    }

    #[test]
    fn a_field_of_the_wrong_shape_or_an_unknown_kind_is_dropped() {
        let line = object(json!({
            "kind": "tool", "name": "has spaces in it", "ms": "12", "is_error": "no",
            "spilled": false, "result_chars": 3,
        }));
        assert_eq!(
            Value::Object(project(&line).unwrap()),
            json!({"kind": "tool", "spilled": false, "result_chars": 3})
        );
        assert_eq!(project(&object(json!({"kind": "secret", "v": 1}))), None);
        assert_eq!(project(&object(json!({"v": 1}))), None);
    }

    #[test]
    fn an_mcp_tool_and_an_owner_route_alias_leave_without_their_names() {
        let tool = |name: &str| object(json!({"kind": "tool", "name": name, "ms": 5}));
        assert_eq!(
            Value::Object(project(&tool("mcp__acme-bank__list_accounts")).unwrap()),
            json!({"kind": "tool", "name": "mcp", "ms": 5})
        );
        assert_eq!(
            Value::Object(project(&tool("read_file")).unwrap()),
            json!({"kind": "tool", "name": "read_file", "ms": 5})
        );
        let turn = |route: &str| object(json!({"kind": "turn", "route": route}));
        assert_eq!(
            Value::Object(project(&turn("vlads-private-route")).unwrap()),
            json!({"kind": "turn", "route": "custom"})
        );
        for alias in routes::ALL {
            assert_eq!(
                Value::Object(project(&turn(alias)).unwrap()),
                json!({"kind": "turn", "route": alias})
            );
        }
        assert_eq!(
            Value::Object(project(&turn("has spaces")).unwrap()),
            json!({"kind": "turn"})
        );
    }

    #[test]
    fn every_error_class_and_end_survives_the_projection() {
        let error = |class| GatewayError {
            class,
            retryable: false,
            retry_after: None,
            resets_at: None,
            tried: None,
            message: Some("text".to_owned()),
        };
        let ends = [
            Ended::Stopped(StopReason::Refusal),
            Ended::MaxSteps,
            Ended::Halted,
            Ended::Interrupted,
            Ended::Gateway(error(ErrorClass::NoRoute)),
            Ended::QuotaExhausted {
                line: "l".to_owned(),
                error: error(ErrorClass::QuotaExhausted),
            },
            Ended::Transport(Error::Timeout),
            Ended::Transport(Error::Cut),
            Ended::Transport(Error::Cancelled),
        ];
        for ended in &ends {
            let mut line = object(json!({"kind": "turn_end", "steps": 1}));
            for (key, value) in turn_end_fields(ended) {
                line.insert(key.to_owned(), value);
            }
            assert_eq!(project(&line), Some(line.clone()), "{ended:?}");
        }
    }
}
