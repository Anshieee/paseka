//! The uncertain alerter (ADR-0097 section 5, ADR-0135): one run reads the owner inbox's
//! `uncertain` events over C1 and tells the owner through [`notify::notify`], in one sentence
//! giving their count, of those the agent did not settle when they are new, every 24 h while any
//! stay, and when the inbox cannot be read; its state file holds what was told. The inbox hands
//! each `uncertain` event to the agent first, so only the last resort reaches the owner directly:
//! a handoff that itself ended `uncertain`, and an event still `uncertain` [`AGENT_SECS`] after it
//! was stored.

use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use paseka_contracts::config::Language;
use paseka_contracts::generated::c1::UncertainEvent;
use serde::{Deserialize, Serialize};

use crate::bot_api::Sender;
use crate::c1;
use crate::notify::{self, NotifyError, Receipt};

/// Most events one run asks the inbox for: C1's largest `limit`.
pub const LIMIT: u64 = 100;
/// Seconds after a notice before the same notice is sent again.
pub const REPEAT_SECS: u64 = 24 * 60 * 60;
/// Seconds after an event was stored during which the agent settles it once it is `uncertain`;
/// one still `uncertain` after them is told directly.
pub const AGENT_SECS: u64 = 6 * 60 * 60;
/// The id prefix of the event by which the inbox hands an `uncertain` event to the agent
/// (`paseka_core::inbox::UNCERTAIN_EVENT_PREFIX`); such an event that is `uncertain` itself is
/// told directly at once.
pub const HANDOFF_PREFIX: &str = "inbox:uncertain:";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// The Russian of [`events_notice`] with `{count}` for the number, a locale file.
const EVENTS_RU: &str = include_str!("uncertain.ru.txt");
/// [`EVENTS_RU`] when the inbox listed as many events as it gives.
const EVENTS_FULL_RU: &str = include_str!("uncertain_full.ru.txt");

/// What the owner was told, as the state file holds it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    /// Ids of the uncertain events the last notice counted that are still uncertain.
    reported: Vec<String>,
    /// Unix seconds of the last notice of uncertain events while any stay.
    notice_at: Option<u64>,
    /// Unix seconds of the last notice that the inbox could not be read.
    fault_at: Option<u64>,
}

/// What one run did.
#[derive(Debug)]
pub struct Run {
    /// The receipt of the notice sent, if one was due.
    pub receipt: Option<Receipt>,
    /// Why the inbox could not be read, if it could not.
    pub inbox_error: Option<String>,
}

/// Why a run ended without doing its duty. No variant carries the token or a notice's text.
#[derive(Debug)]
pub enum AlertError {
    /// The state file is unreadable or malformed, or its directory is missing; nothing was sent.
    State(String),
    /// The notice failed; the state is unchanged, so the next run sends it again.
    Send(NotifyError),
    /// The state could not be written; a notice may have gone out (`receipt`).
    Save {
        /// The notice sent before the write failed, if any.
        receipt: Option<Receipt>,
        /// The write's failure.
        error: String,
    },
}

impl AlertError {
    /// Whether the run stopped before any message went out.
    pub fn is_refusal(&self) -> bool {
        match self {
            Self::State(_) => true,
            Self::Send(e) => e.is_refusal(),
            Self::Save { .. } => false,
        }
    }
}

impl fmt::Display for AlertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::State(line) => f.write_str(line),
            Self::Send(e) => e.fmt(f),
            Self::Save { receipt, error } => {
                let sent = if receipt.is_some() {
                    "notice sent, "
                } else {
                    ""
                };
                write!(f, "{sent}state not written: {error}")
            }
        }
    }
}

impl std::error::Error for AlertError {}

/// One owner inbox, its owner's chats and the state file of what they were told.
pub struct Alerter<'a> {
    inbox: c1::Client,
    sender: &'a Sender,
    owner_ids: &'a [i64],
    state: PathBuf,
    language: Language,
}

impl<'a> Alerter<'a> {
    /// An alerter of the inbox at `inbox_socket`, which must run as this process's uid, telling
    /// `owner_ids` through `sender` and keeping its state in the file `state`.
    ///
    /// # Errors
    /// The effective uid cannot be read.
    pub fn new(
        inbox_socket: PathBuf,
        sender: &'a Sender,
        owner_ids: &'a [i64],
        state: PathBuf,
    ) -> io::Result<Self> {
        Ok(Self {
            inbox: c1::Client::new(inbox_socket, CONNECT_TIMEOUT, CALL_TIMEOUT)?,
            sender,
            owner_ids,
            state,
            language: Language::En,
        })
    }

    /// The alerter that words its notices in `language` (`engine.language`).
    #[must_use]
    pub fn with_language(mut self, language: Language) -> Self {
        self.language = language;
        self
    }

    /// One run at Unix time `now`: reads the state, asks the inbox, sends the notice that is due
    /// and writes the new state, which a failed send leaves as it was.
    ///
    /// # Errors
    /// [`AlertError`].
    pub fn run(&self, now: u64) -> Result<Run, AlertError> {
        let state = load(&self.state).map_err(AlertError::State)?;
        let read = self.inbox.uncertain(LIMIT);
        let inbox_error = read.as_ref().err().map(ToString::to_string);
        let (text, next) = decide(&state, read, now, self.language);
        let receipt = match text {
            Some(text) => {
                Some(notify::notify(self.sender, self.owner_ids, &text).map_err(AlertError::Send)?)
            }
            None => None,
        };
        if next != state {
            save(&self.state, &next).map_err(|e| AlertError::Save {
                receipt: receipt.clone(),
                error: format!("{}: {e}", self.state.display()),
            })?;
        }
        Ok(Run {
            receipt,
            inbox_error,
        })
    }
}

/// The notice due at `now` in `language`, if any, and the state once it is sent.
fn decide(
    state: &State,
    read: Result<Vec<UncertainEvent>, c1::Error>,
    now: u64,
    language: Language,
) -> (Option<String>, State) {
    let events = match read {
        Ok(events) => events,
        Err(e) if due(state.fault_at, now) => {
            let next = State {
                fault_at: Some(now),
                ..state.clone()
            };
            return (Some(fault_notice(&e, language)), next);
        }
        Err(_) => return (None, state.clone()),
    };
    let full = events.len() as u64 >= LIMIT;
    let ids: Vec<String> = events
        .into_iter()
        .filter(|e| direct(e, now))
        .map(|e| e.id)
        .collect();
    let quiet = State {
        reported: ids.clone(),
        notice_at: state.notice_at.filter(|_| !ids.is_empty()),
        fault_at: state.fault_at,
    };
    let reported: HashSet<&str> = state.reported.iter().map(String::as_str).collect();
    let new = ids.iter().any(|id| !reported.contains(id.as_str()));
    if ids.is_empty() || (!new && !due(state.notice_at, now)) {
        return (None, quiet);
    }
    let notice = events_notice(ids.len(), full, language);
    let next = State {
        notice_at: Some(now),
        ..quiet
    };
    (Some(notice), next)
}

/// Whether `event` is told to the owner directly at `now`: the agent's own handoff of an
/// `uncertain` event ended `uncertain`, or the agent left `event` unsettled [`AGENT_SECS`] after
/// it was stored. Any other `uncertain` event is with the agent (ADR-0135).
fn direct(event: &UncertainEvent, now: u64) -> bool {
    #[allow(
        clippy::cast_precision_loss,
        reason = "a Unix time in seconds is exact in f64"
    )]
    let (now, window) = (now as f64, AGENT_SECS as f64);
    event.id.starts_with(HANDOFF_PREFIX) || now - event.time >= window
}

/// Whether a notice last sent at `last` is due again at `now`; a clock that went back makes it
/// due rather than silent until the clock catches up.
fn due(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|last| now < last || now - last >= REPEAT_SECS)
}

/// One sentence in `language`: the assistant did not settle `n` events, at least `n` when
/// `full`. Never an event's id, kind, source or time: the agent reads those in the inbox.
fn events_notice(n: usize, full: bool, language: Language) -> String {
    match language {
        Language::En => {
            let count = match (full, n) {
                (true, _) => format!("at least {n} background events"),
                (false, 1) => "1 background event".to_owned(),
                (false, _) => format!("{n} background events"),
            };
            format!("The assistant did not settle {count} whose delivery is unconfirmed.")
        }
        Language::Ru => {
            let text = if full { EVENTS_FULL_RU } else { EVENTS_RU };
            text.trim_end().replace("{count}", &n.to_string())
        }
    }
}

fn fault_notice(error: &c1::Error, language: Language) -> String {
    match language {
        Language::En => format!(
            "paseka inbox: cannot read the inbox ({error}); uncertain events, if any, are not \
             known. This notice repeats every 24 h while it lasts."
        ),
        Language::Ru => format!(
            "paseka inbox: не удалось прочитать входящие ({error}); неподтверждённые события, \
             если они есть, неизвестны. Это сообщение повторяется раз в 24 ч, пока сбой длится."
        ),
    }
}

/// The state in `path`: empty when the file does not exist in its existing directory.
fn load(path: &Path) -> Result<State, String> {
    let at = |e: &dyn fmt::Display| format!("{}: {e}", path.display());
    let dir = parent(path);
    if !dir.is_dir() {
        return Err(format!("{}: no such directory", dir.display()));
    }
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| at(&e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(at(&e)),
    }
}

/// Writes `state` to `path` atomically: a temporary file of mode 0600 beside it, synced and
/// renamed over it, then the directory synced.
fn save(path: &Path, state: &State) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(state).map_err(io::Error::other)?;
    bytes.push(b'\n');
    let mut name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?
        .to_owned();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path)?;
    File::open(parent(path))?.sync_all()
}

fn parent(path: &Path) -> &Path {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    }
}
