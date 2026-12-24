// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! The C6 server of `paseka-engine serve` (ADR-0008, ADR-0028): HTTP/1.1 JSON over a Unix
//! socket, one request per connection, answered on the accepting thread except a held
//! `turn_events` or `inbox_turns`, which waits on a thread of its own (ADR-0031, ADR-0036). A
//! session runs one turn at a time on a thread of its own and queues the turns submitted
//! meanwhile; turns of different sessions run at the same time. `interrupt` stops the running
//! turn at once; `inject` records an inbox event in the journal and starts its turn in the free
//! owner session, which `inbox_turns` hands over to the channel and `report_delivery` settles in
//! that record, offering a turn taken without a report again to the next request (ADR-0135);
//! `set_route` stores the alias the session's later turns run on, with `global`
//! also as the default route of every session that stores none (ADR-0094); `raw_sessions`
//! pages through the journal's raw dialogue (ADR-0051); `job_results` and `jobs_done` hand the
//! ended background jobs to the owner inbox (ADR-0102). A top-level owner turn still running
//! `engine.detach_after` after its start is detached without being stopped once its hive card is
//! registered: it goes on writing a background session, its events end with `detached` and its
//! session takes its next turn; `detached_turn`, `interrupt` with a turn, `rerun_detached` and
//! `answer_detached`, one more turn on the owner's answer to its card's question, reach it by its
//! id, and `steer_turn` queues a steer for a running turn's next model request (ADR-0140).
//! The journal's record of a detached turn answers for it once memory no longer holds it, and
//! [`lose_detached`] ends `lost` at the start every one a stop left running. `day_summary`
//! answers the stored summary of a past day or has the runner start writing it (ADR-0188). A
//! stop drains the server ([`Stopper::drain`], ADR-0170): no turn starts any more, the running
//! turns go on to their end within a bound and the attached ones still running then are
//! interrupted, a queued turn is handed back unstarted, and the outcome of each ended turn and
//! the hand-back of each queued one are waited for until its reader took them. A session whose
//! attached turn left its live set at the compaction threshold is compacted by its lane once it
//! stayed idle until shortly before the prompt cache of its last request ends; a turn that
//! starts meanwhile abandons that compaction unwritten and never waits for it
//! (ADR-0025 section 4).

use std::any::Any;
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, DirBuilder};
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use paseka_contracts::BUILD_VERSION;
use paseka_contracts::config::Language;
use paseka_contracts::generated::c4g::{Message, Role};
use paseka_contracts::generated::c6::{
    Ack, AnswerDetachedRequest, CorePromptDecideRequest, CorePromptHistory, CorePromptRequest,
    CorePromptRestoreRequest, CorePromptSetRequest, CorePrompts, DaySummaryAnswer,
    DaySummaryRequest, Delivery, DeliveryReport, DetachedTurn as DetachedStatus,
    DetachedTurnRequest, DetachedTurnState, DraftBugReport, DraftBugReportRequest, Empty,
    Error as WireError, ErrorCode, IdleStatus, InboxTurns, InboxTurnsRequest, InjectRequest,
    InjectResponse, InterruptRequest, InterruptResponse, JobResults, JobResultsRequest, JobsDone,
    ProviderSignals, RawMessage, RawSessionsPage, RawSessionsQuery, RawSkipped, RouteSet,
    SessionStatus, SetRouteRequest, StatusRequest, SteerTurnRequest, SubmitTurnRequest,
    SubmitTurnResponse, TurnEvent, TurnEventType, TurnEventsPage, TurnEventsRequest, TurnId,
    TurnOutcome, TurnReport, TurnState,
};
use paseka_contracts::generated::c8::{InboxDelivery, InboxDeliveryDelivery};
use regex_lite::{Captures, Regex};
use serde_json::Value;

use crate::agent::empty::EMPTY_REPLY;
use crate::agent::steer::{self, Pushed, Steers};
use crate::agent::text_message;
use crate::config::{self, Config};
use crate::gateway::{self, Conn, MAX_BODY, Malformed};
use crate::jobs::Jobs;
use crate::journal::raw::{Raw, Window};
use crate::journal::{self, Home, Journal, Writer, unix_now};
use crate::policy::Sender;
use crate::tools::redact::{Flags, Redactor, SPACE};
use crate::tools::{Interrupt, Reaction, re};

/// Longest socket path in bytes: `sun_path` holds 108 bytes with the trailing NUL.
pub const MAX_SOCKET_PATH: usize = 107;
/// How long one connection may take, from `accept`, to send its whole request.
pub const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// Most times one inbox turn is handed over to a channel: the first handover and the offers
/// of it again to a channel that came back without reporting its delivery (ADR-0135).
pub const MAX_HANDOVERS: u8 = 3;
/// Most turns waiting in one session's queue (`_BUSY_QUEUE_MAX_PENDING`).
pub const MAX_QUEUE: usize = 32;
/// Ended turns of one session whose reports are kept.
pub const KEPT_REPORTS: usize = 64;
/// Seconds after which an `inject` refused by a session that is not free asks for the event
/// again: the C1 retry delay the core uses (`RETRY_DELAY`).
pub const RETRY_AFTER_S: u64 = 15;
/// Most messages of one `raw_sessions` page, C6 `RawSessionsQuery.limit` at its maximum.
pub const MAX_RAW_MESSAGES: u64 = 10_000;
/// Results of a `job_results` answer that names no `limit`.
pub const JOB_RESULTS_LIMIT: u64 = 16;
/// Largest `limit` of a `job_results` request and most jobs of a `jobs_done`.
pub const MAX_JOB_RESULTS: u64 = 64;
/// How long a top-level owner turn runs attached when `engine.detach_after` is unset.
pub const DEFAULT_DETACH_AFTER: Duration = Duration::from_secs(90);
/// The hand-off of a detached turn in English, written without a model call.
pub const HAND_OFF_EN: &str = "This will take a bit, I'm on it. \
    Feel free to keep writing, I'll send the answer here when it's ready.";
/// The hand-off of a detached turn in Russian, written without a model call.
pub const HAND_OFF_RU: &str = "Это займёт какое-то время, я работаю над этим. \
    Можешь писать дальше, ответ пришлю сюда, как будет готово.";

/// The answer of a detached turn the engine stopped with it, in English (ADR-0140 section 3).
pub const LOST_EN: &str = "The engine restarted while this task ran in the background, so it \
    stopped before it finished. It will not run again by itself; ask again if it is still needed.";
/// The answer of a detached turn the engine stopped with it, in Russian, a locale file.
const LOST_RU: &str = include_str!("lost.ru.txt");

/// The input of a run again of a detached turn an `interrupt` stopped, in its background session.
pub const RERUN_PROMPT: &str = "Your run of this task was stopped before it finished. Continue the \
    task from where it stopped, without repeating the steps already done, and finish it.";
/// The line of a detached turn whose run on the owner's message and one run again of it both
/// ended `completed` without an answer; the turn ends `failed` (ADR-0140 section 3).
pub const NO_ANSWER_TWICE: &str =
    "The model gave no answer to the owner's message twice, in its run and in one run again.";
/// Most characters of the first-words title of a turn's card.
pub const TITLE_CHARS: usize = 80;
/// Most characters of the first-words description of a turn's card.
pub const DESCRIPTION_CHARS: usize = 400;
/// Most tool names a turn's [`Progress`] keeps, the latest.
pub const KEPT_TOOLS: usize = 32;
/// The message of a C6 call refused because it would start a turn while the server drains
/// (ADR-0170).
pub const STOPPING: &str = "the engine is stopping; send it again once the engine is back";
/// The message `turn_events` answers for a queued turn the draining server handed back unstarted
/// (ADR-0170, amendment of 2026-12-06). It starts as [`STOPPING`] does, which is what a channel
/// matches.
pub const HANDED_BACK: &str =
    "the engine is stopping and handed this queued turn back unstarted; submit it again";
/// The C6 code of [`STOPPING`] and [`HANDED_BACK`]. Compatibility with v0.1.0-alpha.9: it stays
/// `internal`, whose message an alpha.9 channel matches, and is not yet `stopping`, which an
/// alpha.9 C6 client does not parse (ADR-0170, amendment of 2026-12-06).
pub const DRAINING: ErrorCode = ErrorCode::Internal;

/// How a stop drains the server (ADR-0170).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drain {
    /// How long the running turns, attached and detached, may go on to their end.
    pub bound: Duration,
    /// How long the attached turns interrupted at the bound may take to unwind and journal.
    pub unwind: Duration,
    /// How long after its end the outcome of a turn is waited for: its last event read by a
    /// `turn_events` page, or for an inbox turn its delivery read by a `status`.
    pub handoff: Duration,
    /// How long the connection being served then may still take.
    pub linger: Duration,
}

impl Drain {
    /// The deployed drain: 120 s, the wait `deploy/bootstrap.sh` gives the owner's turn, 10 s to
    /// unwind (the tool groups' kill grace and wait, the gateway cancel), 15 s for the channel
    /// to send an answer and report it and for the inbox to read it, and [`READ_TIMEOUT`]. The
    /// units' `TimeoutStopSec=` covers their sum.
    pub const DEFAULT: Self = Self {
        bound: Duration::from_secs(120),
        unwind: Duration::from_secs(10),
        handoff: Duration::from_secs(15),
        linger: READ_TIMEOUT,
    };
}

/// What a drain left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drained {
    /// The attached turns it interrupted at the bound.
    pub interrupted: usize,
    /// The turns still running as it ended, attached ones that did not unwind and detached ones.
    pub cut: usize,
}

/// The hand-off line of a detached turn in `language`.
pub fn hand_off(language: Language) -> &'static str {
    match language {
        Language::Ru => HAND_OFF_RU,
        Language::En => HAND_OFF_EN,
    }
}

/// When `serve` detaches a top-level owner turn under the settings of `config`, with the
/// hand-off in the install language; none when the setting turns it off.
///
/// # Errors
/// [`config::Error`] of `engine.detach_after` or of the install language.
pub fn detaching(
    config: &Config,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Option<Detaching>, config::Error> {
    let Some(after) = config.timeout(config::DETACH_AFTER, env, DEFAULT_DETACH_AFTER)? else {
        return Ok(None);
    };
    Ok(Some(Detaching {
        after,
        hand_off: hand_off(config.language()?).to_owned(),
    }))
}

/// The answer of a detached turn the engine stopped with it, in `language`.
pub fn lost(language: Language) -> &'static str {
    match language {
        Language::Ru => LOST_RU.trim_end(),
        Language::En => LOST_EN,
    }
}

/// The framing of the "now in the background" block and the template of its rows, in English.
const BACKGROUND_EN: &str = "Now in the background: the tasks of this conversation that still run \
    as hive cards. When the owner asks how they are going, answer from this block, and steer a task \
    through its card.
- card {card}: {title}; running {min} min {sec} s, step {step}, last tool: {tool}";
/// The same in Russian, a locale file: the framing on its first line, the row on its second.
const BACKGROUND_RU: &str = include_str!("background.ru.txt");

/// A detached turn of a session still running as a later owner turn of it starts, as that turn's
/// "now in the background" block names it (ADR-0140 section 2).
#[derive(Debug, Clone, PartialEq)]
pub struct Background {
    /// Its hive card.
    pub card: String,
    /// The card's title.
    pub title: String,
    /// Seconds it has run.
    pub elapsed_s: f64,
    /// Model steps it has sent.
    pub step: u64,
    /// The tool it called last.
    pub last_tool: Option<String>,
}

/// The `<background-now>` block of `turns` in `language`: the framing, then one row per turn;
/// none without a turn or when the text of `language` lacks its row line.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "whole seconds of a non-negative duration"
)]
pub fn background_block(turns: &[Background], language: Language) -> Option<String> {
    if turns.is_empty() {
        return None;
    }
    let (framing, row) = match language {
        Language::En => BACKGROUND_EN,
        Language::Ru => BACKGROUND_RU,
    }
    .trim_end()
    .split_once('\n')?;
    let rows: Vec<String> = turns
        .iter()
        .map(|turn| {
            let secs = turn.elapsed_s.max(0.0) as u64;
            row.replace("{card}", &turn.card)
                .replace("{min}", &(secs / 60).to_string())
                .replace("{sec}", &(secs % 60).to_string())
                .replace("{step}", &turn.step.to_string())
                .replace("{tool}", turn.last_tool.as_deref().unwrap_or("-"))
                .replace("{title}", &turn.title)
        })
        .collect();
    Some(format!(
        "<background-now>\n{framing}\n\n{}\n</background-now>",
        rows.join("\n")
    ))
}

/// Ends `lost` with [`lost`] in `language` every detached turn `writer`'s journal holds as running
/// (ADR-0140 section 3), one stderr line each: no turn survives the engine, and none runs again.
/// The ids it ended, for [`tell_lost`].
///
/// # Errors
/// Those of [`Journal::lose_detached`].
pub fn lose_detached(writer: &Writer, language: Language) -> Result<Vec<String>, journal::Error> {
    let lost = writer.write(format_args!("lose_detached"), |journal| {
        journal.lose_detached(lost(language), now(), unix_now())
    })?;
    for turn in &lost {
        eprintln!(
            "paseka-engine: detached turn {turn} ended lost: the engine stopped while it ran"
        );
    }
    Ok(lost)
}

/// Tells the hive through `runner` of the end of each turn of `lost`, on a thread of its own so
/// that the server starts without waiting for the hive (ADR-0140 section 4).
pub fn tell_lost(runner: Arc<dyn Runner>, lost: Vec<String>) {
    if lost.is_empty() {
        return;
    }
    let count = lost.len();
    let spawned = std::thread::Builder::new()
        .name("tell-lost".into())
        .spawn(move || {
            for turn in &lost {
                tell_ended(runner.as_ref(), turn);
            }
        });
    if let Err(e) = spawned {
        eprintln!("paseka-engine: hive not told of the end of {count} lost detached turns: {e}");
    }
}

/// Tells the hive through `runner` that detached turn `turn` ended; a call that failed or was
/// refused is said in one stderr line, and the hive's poll of the turn reads the end instead.
fn tell_ended(runner: &dyn Runner, turn: &str) {
    if let Err(e) = runner.turn_ended(turn) {
        eprintln!(
            "paseka-engine: hive not told of the end of detached turn {turn}: {}",
            e.replace('\n', " ")
        );
    }
}

/// When `serve` detaches a top-level owner turn and what it says then (ADR-0140).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detaching {
    /// How long after its start a turn runs attached.
    pub after: Duration,
    /// The hand-off, journaled as the turn's answer in its session and sent in `detached`.
    pub hand_off: String,
}

/// What one run of a turn shares with the server: the journal home and input a runner seats for
/// a turn that may detach, whether the server detached it and its card then, its progress and its
/// steers.
#[derive(Debug, Default)]
pub struct Detach {
    seat: Mutex<Seating>,
    seating: Condvar,
    detached: AtomicBool,
    card: Arc<OnceLock<String>>,
    progress: Arc<Progress>,
    steers: Arc<Steers>,
    background: Vec<Background>,
}

/// The model steps a run has sent and the tools it called, the latest [`KEPT_TOOLS`].
#[derive(Debug, Default)]
pub struct Progress(Mutex<(u64, VecDeque<String>)>);

impl Progress {
    /// Records that the run has sent `steps` model steps.
    pub fn stepped(&self, steps: u64) {
        self.lock().0 = steps;
    }

    /// Records a call of tool `name`.
    pub fn called(&self, name: &str) {
        let mut done = self.lock();
        if done.1.len() == KEPT_TOOLS {
            done.1.pop_front();
        }
        done.1.push_back(name.to_owned());
    }

    /// The steps sent and the tools called, oldest first.
    pub fn read(&self) -> (u64, Vec<String>) {
        let done = self.lock();
        (done.0, done.1.iter().cloned().collect())
    }

    fn lock(&self) -> MutexGuard<'_, (u64, VecDeque<String>)> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The journal home of a turn that may detach and the input it journals.
#[derive(Debug)]
struct Seat {
    home: Home,
    input: Vec<Message>,
}

/// Where a run is with its seat: not seated yet, seated, or past it for good.
#[derive(Debug, Default)]
enum Seating {
    #[default]
    Waiting,
    Seated(Seat),
    Over,
}

impl Detach {
    /// Lets the server detach the turn while the returned guard lives: it moves `home` to a
    /// background session and journals `input`, the turn's input, with the hand-off in the
    /// session the turn started in. A turn past its detach time detaches once seated; a runner
    /// holds the guard until it is about to return, so a turn whose work is over stays attached.
    #[must_use = "the turn may detach only while the guard lives"]
    pub fn seat(&self, home: Home, input: Vec<Message>) -> Seated<'_> {
        *self.lock_seat() = Seating::Seated(Seat { home, input });
        self.seating.notify_all();
        Seated(self)
    }

    /// Set once the server detached the turn.
    pub fn detached(&self) -> &AtomicBool {
        &self.detached
    }

    /// The hive card of the turn, set as the server detaches it.
    pub fn card(&self) -> &Arc<OnceLock<String>> {
        &self.card
    }

    /// The turn's progress, which its runner records.
    pub fn progress(&self) -> &Arc<Progress> {
        &self.progress
    }

    /// The steers the server queues for the run, which its loop takes (ADR-0140 section 6).
    pub fn steers(&self) -> &Steers {
        &self.steers
    }

    /// The detached turns of the run's session still running as the run started, when the owner's
    /// input started it; none for any other run.
    pub fn background(&self) -> &[Background] {
        &self.background
    }

    /// Waits without a timer until the runner seats the turn or its seat is over; whether the
    /// turn is seated.
    fn wait_seated(&self) -> bool {
        let mut seat = self.lock_seat();
        while matches!(*seat, Seating::Waiting) {
            seat = self
                .seating
                .wait(seat)
                .unwrap_or_else(PoisonError::into_inner);
        }
        matches!(*seat, Seating::Seated(_))
    }

    /// The seat, ending it for good.
    fn take(&self) -> Option<Seat> {
        let taken = std::mem::replace(&mut *self.lock_seat(), Seating::Over);
        self.seating.notify_all();
        match taken {
            Seating::Seated(seat) => Some(seat),
            Seating::Waiting | Seating::Over => None,
        }
    }

    fn lock_seat(&self) -> MutexGuard<'_, Seating> {
        self.seat.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The seat of a turn, withdrawn on drop unless the server took it for a detach.
#[derive(Debug)]
pub struct Seated<'a>(&'a Detach);

impl Drop for Seated<'_> {
    fn drop(&mut self) {
        drop(self.0.take());
    }
}

/// A turn the server detached from its session's lane, running or ended.
#[derive(Debug, Clone, PartialEq)]
pub struct DetachedTurn {
    /// Its session key.
    pub session: String,
    /// Its id.
    pub turn: TurnId,
    /// The background session it writes.
    pub background: u64,
    /// Its hive card.
    pub card: String,
    /// The card's title: the owner's first words, then the cheap tier's once it wrote one.
    pub title: String,
    /// Unix time it started.
    pub since: f64,
    /// Unix time it was detached.
    pub detached: f64,
    /// How it ended and the Unix time it did; none while it runs.
    pub ending: Option<(Ending, f64)>,
}

/// Runs the turns the server starts.
pub trait Runner: Send + Sync {
    /// Runs and journals `input` as `paseka-engine run` does, ending it early when `interrupt`
    /// fires and handing `interim` the text of each interim assistant message, and says how
    /// it ended. A turn that may detach seats its journal home in `detach`.
    fn run(
        &self,
        input: &Input,
        interrupt: &Interrupt,
        detach: &Detach,
        interim: &mut dyn FnMut(&str),
    ) -> Ending;

    /// Registers `_card`, the hive card of a turn about to detach, or sets its title and
    /// description when its turn is registered already (ADR-0140 section 4); the card's id, or
    /// why it is not registered. A runner without a hive registers none, so its turns stay
    /// attached.
    ///
    /// # Errors
    /// The reason the card is not registered.
    fn register_card(&self, _card: &TurnCard) -> Result<String, String> {
        Err("this runtime reaches no hive".to_owned())
    }

    /// Withdraws card `_card`, registered for a detach that did not happen.
    ///
    /// # Errors
    /// The reason the card could not be withdrawn.
    fn withdraw_card(&self, _card: &str) -> Result<(), String> {
        Err("this runtime reaches no hive".to_owned())
    }

    /// Tells the hive that detached turn `_turn` ended, so that it reads the turn's result at once
    /// (ADR-0140 section 4). A runner without a hive tells none.
    ///
    /// # Errors
    /// Why the hive was not told.
    fn turn_ended(&self, _turn: &str) -> Result<(), String> {
        Err("this runtime reaches no hive".to_owned())
    }

    /// The title and description the cheap model tier writes for `_card` from the owner's words
    /// and `_steps`, what the turn did so far.
    ///
    /// # Errors
    /// The reason no title was written.
    fn title_card(&self, _card: &TurnCard, _steps: &[String]) -> Result<(String, String), String> {
        Err("this runtime writes no card titles".to_owned())
    }

    /// Whether the model gateway the turns run on lists the route alias `_alias`, checked
    /// before a global `set_route` makes it the default of every session; `Err` with a short
    /// reason when the gateway cannot be asked. A runner without a gateway to ask lists every
    /// alias.
    ///
    /// # Errors
    /// The gateway could not be reached or answered off its contract.
    fn lists_route(&self, _alias: &str) -> Result<bool, String> {
        Ok(true)
    }

    /// The story of a bug report of `request.session` (C6 `draft_bug_report`, ADR-0134): not a
    /// turn. A runner without a journal and a gateway answers with `error`.
    fn draft_bug_report(&self, _request: &DraftBugReportRequest) -> DraftBugReport {
        DraftBugReport {
            story: None,
            drafted_by: None,
            window: Vec::new(),
            exact: Vec::new(),
            error: Some("this runtime drafts no bug reports".to_owned()),
        }
    }

    /// The summary of one past day of the owner (C6 `day_summary`, ADR-0188), or its error
    /// class and message. A runner without a store of summaries answers `not_found`.
    ///
    /// # Errors
    /// The error class and message of the C6 `Error` reply.
    fn day_summary(
        &self,
        _request: &DaySummaryRequest,
    ) -> Result<DaySummaryAnswer, (ErrorCode, String)> {
        Err((
            ErrorCode::NotFound,
            "this runtime writes no day summaries".to_owned(),
        ))
    }

    /// The answer to one call on the core's prompts (C6 `core_prompts`, `core_prompt`,
    /// `core_prompt_set`, `core_prompt_restore`, `core_prompt_decide`; ADR-0138), or its error
    /// class and message. A runner without a prompts store answers `not_found`.
    ///
    /// # Errors
    /// The error class and message of the C6 `Error` reply.
    fn core_prompts(&self, _call: &PromptCall) -> Result<PromptAnswer, (ErrorCode, String)> {
        Err((
            ErrorCode::NotFound,
            "this runtime keeps no core prompts".to_owned(),
        ))
    }

    /// The compacted live set of journal session `_session`, whose lane is idle, for the server
    /// to store; its summary turn stops at `_interrupt`. None when nothing is due or the
    /// interrupt fired. A runner without a journal compacts nothing.
    ///
    /// # Errors
    /// Why the compaction failed.
    fn compact_idle(
        &self,
        _session: u64,
        _interrupt: &Interrupt,
    ) -> Result<Option<Vec<Message>>, String> {
        Ok(None)
    }
}

/// One call on the core's prompts (ADR-0138).
#[derive(Debug, Clone, PartialEq)]
pub enum PromptCall {
    /// `core_prompts`.
    List,
    /// `core_prompt`.
    History(CorePromptRequest),
    /// `core_prompt_set`, the owner's edit.
    Set(CorePromptSetRequest),
    /// `core_prompt_restore`.
    Restore(CorePromptRestoreRequest),
    /// `core_prompt_decide`.
    Decide(CorePromptDecideRequest),
}

/// The answer to a [`PromptCall`].
#[derive(Debug, Clone, PartialEq)]
pub enum PromptAnswer {
    /// Every prompt, for [`PromptCall::List`].
    List(CorePrompts),
    /// One prompt and its versions, for the others.
    History(CorePromptHistory),
}

/// A turn the server runs: a prompt `submit_turn` took, an inbox event `inject` took, or a run
/// again of a detached turn; the turn of an [`Sender::Event`] input is an inbox turn.
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    /// The session, the prompt, its channel and whether it starts a new session.
    pub request: SubmitTurnRequest,
    /// Who wrote the prompt: the owner for `submit_turn` and a run again, an event for `inject`.
    pub sender: Sender,
    /// The journal session a run again of a detached turn writes, its background session; none
    /// for every other turn, which writes the current session of its key.
    pub background: Option<u64>,
}

/// The fields of the hive card of a detached turn (ADR-0140 section 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnCard {
    /// The turn's id, the job of the card's run.
    pub turn: TurnId,
    /// Its title.
    pub title: String,
    /// The owner's words, verbatim.
    pub goal: String,
    /// What the turn does.
    pub description: String,
    /// The owner session and the turn's id.
    pub details: String,
}

impl TurnCard {
    /// The card of turn `turn` of `input` as first registered: title and description are the
    /// first words of the owner's message.
    pub fn first_words(turn: &str, input: &Input) -> Self {
        let prompt = &input.request.prompt;
        Self {
            turn: turn.to_owned(),
            title: first_words(prompt, TITLE_CHARS),
            goal: prompt.clone(),
            description: first_words(prompt, DESCRIPTION_CHARS),
            details: format!("Owner session: {}\nTurn: {turn}", input.request.session),
        }
    }
}

/// The words of `text` from its first, one space apart, as many as fit `max` characters; a first
/// word longer than that is cut.
pub fn first_words(text: &str, max: usize) -> String {
    let mut out = String::new();
    for word in text.split_whitespace() {
        let len = out.chars().count() + usize::from(!out.is_empty()) + word.chars().count();
        if len > max {
            if out.is_empty() {
                out = word.chars().take(max).collect();
            }
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// How a turn ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Ending {
    /// Its C6 outcome.
    pub outcome: TurnOutcome,
    /// The one line it reports for `quota_exhausted`, `context_exhausted` and `failed`.
    pub line: Option<String>,
    /// The text of the message that ended a `completed`, `max_steps` or `halted` turn; none
    /// for the other outcomes.
    pub answer: Option<String>,
    /// The reactions its `react_to_message` calls recorded, in call order (ADR-0088).
    pub reactions: Vec<Reaction>,
    /// Unix time of the nearest quota reset the gateway named for a `quota_exhausted` turn.
    pub resets_at: Option<u64>,
    /// Whether the turn ran a tool call; none when the runner does not know.
    pub tools_ran: Option<bool>,
    /// What the model provider did instead of a normal answer; none without a signal.
    pub signals: Option<ProviderSignals>,
    /// The compaction its lane runs once idle; none when the live set is under the threshold.
    pub idle_compaction: Option<IdleCompaction>,
}

/// The compaction a lane runs while idle after a turn (ADR-0025 section 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleCompaction {
    /// The journal session whose live set reached the compaction threshold.
    pub session: u64,
    /// How long after the turn's end the compaction starts.
    pub after: Duration,
}

/// Why the socket could not be bound.
#[derive(Debug)]
pub enum BindError {
    /// The path is longer than [`MAX_SOCKET_PATH`] bytes.
    PathTooLong(usize),
    /// The socket's directory is not owned by the engine's uid or is open to other users.
    OpenDirectory(PathBuf),
    /// Something other than a stale socket exists at the path.
    Occupied,
    /// Filesystem or socket failure.
    Io(io::Error),
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PathTooLong(len) => write!(
                f,
                "socket path has {len} bytes, at most {MAX_SOCKET_PATH} are allowed"
            ),
            Self::OpenDirectory(dir) => write!(
                f,
                "socket directory {} must belong to this user with mode 0700 or stricter",
                dir.display()
            ),
            Self::Occupied => f.write_str(
                "socket path exists and is not a stale socket (a live socket or another file)",
            ),
            Self::Io(e) => write!(f, "socket: {e}"),
        }
    }
}

impl std::error::Error for BindError {}

impl From<io::Error> for BindError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Binds and listens at `path` with mode 0600, in a directory of `uid` that no other user can
/// enter; a missing directory is created 0700. An existing path is replaced only when it is a
/// socket that refuses a connection (stale).
///
/// # Errors
/// [`BindError`].
pub fn bind(path: &Path, uid: u32) -> Result<UnixListener, BindError> {
    let len = path.as_os_str().len();
    if len > MAX_SOCKET_PATH {
        return Err(BindError::PathTooLong(len));
    }
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let meta = fs::metadata(dir)?;
    if meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(BindError::OpenDirectory(dir.to_owned()));
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => match UnixStream::connect(path) {
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => fs::remove_file(path)?,
            _ => return Err(BindError::Occupied),
        },
        Ok(_) => return Err(BindError::Occupied),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Whether `text` is a qb route alias, C4G `TurnRequest.route`: `^[a-z][a-z0-9_-]{0,63}$`.
pub fn is_route_alias(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && text.len() <= 64
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// A C6 method the server serves.
#[derive(Debug, Clone, Copy)]
enum Method {
    AnswerDetached,
    CorePrompt(PromptMethod),
    DaySummary,
    DetachedTurn,
    DraftBugReport,
    InboxTurns,
    Inject,
    Interrupt,
    IsIdle,
    JobResults,
    JobsDone,
    RawSessions,
    ReportDelivery,
    RerunDetached,
    SetRoute,
    Status,
    SteerTurn,
    SubmitTurn,
    TurnEvents,
}

/// A C6 method on the core's prompts.
#[derive(Debug, Clone, Copy)]
enum PromptMethod {
    List,
    History,
    Set,
    Restore,
    Decide,
}

/// An HTTP status and its JSON body.
type Reply = (u16, Vec<u8>);

/// The sessions' turns, the condition a turn's thread signals when it appends an event, the
/// runner of the turns, the journal's writer and when a turn is detached.
struct Shared {
    lanes: Mutex<Lanes>,
    appended: Condvar,
    runner: Arc<dyn Runner>,
    writer: Writer,
    detaching: Option<Detaching>,
}

impl Shared {
    fn new(runner: Arc<dyn Runner>, writer: Writer, detaching: Option<Detaching>) -> Self {
        let start = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            lanes: Mutex::new(Lanes {
                started: start.as_secs_f64(),
                epoch: start.as_micros(),
                accepted: 0,
                sessions: HashMap::new(),
                detached: VecDeque::new(),
                tickets: 0,
                holds: HashMap::new(),
                inbox_hold: None,
                draining: false,
                stopped: false,
                serving: false,
            }),
            appended: Condvar::new(),
            runner,
            writer,
            detaching,
        }
    }
}

/// The sessions' turns: running, queued and the reports and events of the ended ones.
struct Lanes {
    /// Unix time of the server's start.
    started: f64,
    /// The server's start in microseconds, the first part of every [`TurnId`] it gives.
    epoch: u128,
    /// Turns accepted so far.
    accepted: u64,
    sessions: HashMap<String, Lane>,
    /// The detached turns, oldest first: every running one and the last [`KEPT_REPORTS`] ended.
    detached: VecDeque<Detached>,
    /// `turn_events` and `inbox_turns` requests so far; each request's number is its ticket.
    tickets: u64,
    /// The ticket of the latest `turn_events` request of each turn that one still waits for.
    holds: HashMap<TurnId, u64>,
    /// The ticket of the `inbox_turns` request that waits for the owner session's next inbox
    /// turn on a connection still open.
    inbox_hold: Option<u64>,
    /// A stop drains the server: no turn starts (ADR-0170).
    draining: bool,
    /// The drain ended: [`Server::run`] serves no connection any more.
    stopped: bool,
    /// [`Server::run`] serves a connection now.
    serving: bool,
}

impl Lanes {
    /// A fresh id: `<epoch>-<n>`, the `n`th turn accepted since the start.
    fn next_id(&mut self) -> TurnId {
        self.accepted += 1;
        format!("{}-{}", self.epoch, self.accepted)
    }

    /// The kept turn `turn` of `session` when it is a handed-over inbox turn without a
    /// delivery.
    fn unreported(&mut self, session: &str, turn: &str) -> Option<&mut Kept> {
        self.sessions
            .get_mut(session)?
            .ended
            .iter_mut()
            .find(|kept| {
                kept.report.turn == turn
                    && kept
                        .inbox
                        .as_ref()
                        .is_some_and(|inbox| inbox.handover == Handover::Done)
                    && kept.report.delivery.is_none()
            })
    }

    /// The answer of the `inbox_turns` request of `ticket` for session `owner`: no turn once a
    /// newer request released it, else the oldest inbox turn a channel took without reporting
    /// its delivery ([`Inbox::resumable`]), else the oldest inbox turn not handed over, then
    /// marked as being written and the hold ended; none while it has to wait.
    ///
    /// A channel asks again only once it read its last turn to the end and reported it, or
    /// when it is a new process: the old one is gone, and a turn it took unreported would
    /// never reach the owner (ADR-0135).
    fn inbox_answer(&mut self, owner: &str, ticket: u64) -> Option<InboxTurns> {
        if self.inbox_hold != Some(ticket) {
            return Some(InboxTurns { turn: None });
        }
        let (mut resumed, mut waiting) = (None, None);
        for (turn, inbox, delivered) in self.sessions.get_mut(owner)?.inboxes() {
            if resumed.is_none() && inbox.resumable(delivered) {
                resumed = Some((turn, inbox));
            } else if waiting.is_none() && inbox.handover == Handover::Waiting {
                waiting = Some((turn, inbox));
            }
        }
        let (turn, inbox) = resumed.or(waiting)?;
        inbox.handover = Handover::Writing;
        let turn = Some(turn.clone());
        self.inbox_hold = None;
        Some(InboxTurns { turn })
    }

    /// Marks inbox turn `turn` of `owner` handed over once more when its answer was `written`,
    /// else waiting for the next request.
    fn handed(&mut self, owner: &str, turn: &str, written: bool) {
        let inbox = self
            .sessions
            .get_mut(owner)
            .and_then(|lane| lane.inboxes().find(|(id, _, _)| *id == turn));
        if let Some((_, inbox, _)) = inbox {
            if written {
                inbox.handover = Handover::Done;
                inbox.handovers = inbox.handovers.saturating_add(1);
            } else {
                inbox.handover = Handover::Waiting;
            }
        }
    }

    /// The state of `turn` of `session` and its events; a queued or unknown turn has none.
    fn events(&self, session: &str, turn: &str) -> (TurnState, &[TurnEvent]) {
        let held = self
            .sessions
            .get(session)
            .map_or((TurnState::Unknown, &[][..]), |lane| lane.events(turn));
        match self.detached_turn(session, turn) {
            Some(detached) if held.0 == TurnState::Unknown => {
                (detached.report().state, &detached.events)
            }
            _ => held,
        }
    }

    /// The report of `turn` of `session`; `unknown` when no lane and no detached turn holds it.
    fn report(&self, session: &str, turn: &str) -> TurnReport {
        let held = self.sessions.get(session).map_or_else(
            || bare_report(turn.to_owned(), TurnState::Unknown),
            |lane| lane.report(turn),
        );
        match self.detached_turn(session, turn) {
            Some(detached) if held.state == TurnState::Unknown => detached.report(),
            _ => held,
        }
    }

    fn detached_turn(&self, session: &str, turn: &str) -> Option<&Detached> {
        self.detached
            .iter()
            .find(|d| d.record.session == session && d.record.turn == turn)
    }

    /// The detached turn `turn`, by its id alone.
    fn detached_by_id(&mut self, turn: &str) -> Option<&mut Detached> {
        self.detached.iter_mut().find(|d| d.record.turn == turn)
    }

    /// The steers of the running turn `turn`, attached or detached, by its id alone, with the
    /// background session of a detached one; why a turn the lanes hold takes none, `Err(None)`
    /// for a turn they do not hold.
    fn steered(&self, turn: &str) -> Result<(Arc<Steers>, Option<u64>), Option<&'static str>> {
        let stopping = Some("an interrupt is stopping the turn");
        for lane in self.sessions.values() {
            match &lane.running {
                Some(running) if running.turn == turn => {
                    if running.interrupt.is_interrupted() {
                        return Err(stopping);
                    }
                    return Ok((Arc::clone(&running.detach.steers), None));
                }
                _ => {}
            }
            if lane.queue.iter().any(|(queued, _)| queued == turn) {
                return Err(Some("the turn has not started"));
            }
            if lane.ended.iter().any(|kept| kept.report.turn == turn) {
                return Err(Some("the turn has ended"));
            }
        }
        match self.detached.iter().find(|d| d.record.turn == turn) {
            Some(d) if d.record.ending.is_some() => Err(Some("the turn has ended")),
            Some(d) if d.interrupt.is_interrupted() => Err(stopping),
            Some(d) => Ok((Arc::clone(&d.steers), Some(d.record.background))),
            None => Err(None),
        }
    }

    /// Records the end of detached turn `turn` with `ending` at `ended`, first in `writer`'s
    /// journal, which answers for it once memory no longer holds it, forgetting the oldest ended
    /// detached turn past [`KEPT_REPORTS`]; a failed write is said in one stderr line.
    fn end_detached(&mut self, writer: &Writer, turn: &str, ending: Ending, ended: f64) {
        if let Some(detached) = self.detached.iter_mut().find(|d| d.record.turn == turn) {
            detached.record.ending = Some((ending, ended));
            journal_end(writer, detached, ended);
        }
        let ended = |d: &Detached| d.record.ending.is_some();
        if self.detached.iter().filter(|d| ended(d)).count() > KEPT_REPORTS
            && let Some(oldest) = self.detached.iter().position(ended)
        {
            self.detached.remove(oldest);
        }
    }

    /// The run once more of the running detached turn `turn`, whose last run gave no answer, on
    /// the owner's original message, when `writer`'s journal grants the turn its one such run;
    /// none when it had that run already, the journal holds no record of it or the write failed,
    /// said in one stderr line.
    fn rerun_unanswered(&mut self, writer: &Writer, turn: &str) -> Option<Rerun> {
        let detached = self.detached_by_id(turn)?;
        match writer.write(format_args!("rerun_unanswered turn={turn}"), |journal| {
            journal.rerun_unanswered(turn)
        }) {
            Ok(true) => {}
            Ok(false) => return None,
            Err(e) => {
                eprintln!("paseka-engine: detached turn {turn} not run again: {e}");
                return None;
            }
        }
        let prompt = detached.input.request.prompt.clone();
        Some(detached.again(&prompt))
    }

    /// The state of the turn `request` names and its events after `after`; none while the
    /// request of `ticket` is the turn's latest and the turn has no such event yet but may. A
    /// queued turn the drain handed back has the C6 error [`HANDED_BACK`] instead.
    fn page(&mut self, request: &TurnEventsRequest, ticket: u64) -> Option<Paged> {
        let current = self.holds.get(&request.turn) == Some(&ticket);
        let handed_back = self
            .sessions
            .get(&request.session)
            .is_some_and(|lane| lane.handed.iter().any(|h| h.turn == request.turn));
        if handed_back {
            if current {
                self.holds.remove(&request.turn);
            }
            return Some(Err(error(DRAINING, HANDED_BACK)));
        }
        let (state, events) = self.events(&request.session, &request.turn);
        let after = usize::try_from(request.after).unwrap_or(usize::MAX);
        let fresh = events.get(after..).unwrap_or_default();
        let last = matches!(
            state,
            TurnState::Ended | TurnState::Dropped | TurnState::Unknown
        );
        if current && fresh.is_empty() && !last {
            return None;
        }
        let page = (state, fresh.to_vec());
        if current {
            self.holds.remove(&request.turn);
        }
        Some(Ok(page))
    }

    /// Marks the kept turn `turn` of `session` read to its last event, or its hand-back read
    /// when the drain handed it back; whether a drain waits.
    fn served(&mut self, session: &str, turn: &str) -> bool {
        if let Some(lane) = self.sessions.get_mut(session) {
            if let Some(kept) = lane.ended.iter_mut().find(|k| k.report.turn == turn) {
                kept.served = true;
            }
            if let Some(handed) = lane.handed.iter_mut().find(|h| h.turn == turn) {
                handed.read = true;
            }
        }
        self.draining
    }

    /// Marks the delivery of the kept inbox turn `turn` of `session` read, when it has one;
    /// whether a drain waits.
    fn delivery_read(&mut self, session: &str, turn: &str) -> bool {
        let inbox = self
            .sessions
            .get_mut(session)
            .and_then(|lane| lane.ended.iter_mut().find(|k| k.report.turn == turn))
            .filter(|kept| kept.report.delivery.is_some())
            .and_then(|kept| kept.inbox.as_mut());
        if let Some(inbox) = inbox {
            inbox.read = true;
        }
        self.draining
    }

    /// The turns running attached in a lane and the detached turns running.
    fn running(&self) -> (usize, usize) {
        let attached = self
            .sessions
            .values()
            .filter(|lane| lane.running.is_some())
            .count();
        let detached = self
            .detached
            .iter()
            .filter(|d| d.record.ending.is_none())
            .count();
        (attached, detached)
    }

    /// Interrupts every turn running attached in a lane; how many it interrupted.
    fn interrupt_attached(&self) -> usize {
        self.sessions
            .values()
            .filter_map(|lane| lane.running.as_ref())
            .filter(|running| running.interrupt.interrupt())
            .count()
    }

    /// When the earliest wait for the outcome of a kept turn ends: of the turns not
    /// [`Kept::settled`] that ended less than `handoff` before `now`, and of the queued turns
    /// handed back less than `handoff` before it whose hand-back was not read; none without one.
    fn handoff(&self, now: Instant, handoff: Duration) -> Option<Instant> {
        let ended = self
            .sessions
            .values()
            .flat_map(|lane| &lane.ended)
            .filter(|kept| !kept.settled())
            .map(|kept| kept.at);
        let handed = self
            .sessions
            .values()
            .flat_map(|lane| &lane.handed)
            .filter(|handed| !handed.read)
            .map(|handed| handed.at);
        ended
            .chain(handed)
            .map(|at| at + handoff)
            .filter(|until| *until > now)
            .min()
    }
}

/// Journals the end of the last run of `detached`, which ended at `ended`, as its status says; a
/// failed write is said in one stderr line.
fn journal_end(writer: &Writer, detached: &Detached, ended: f64) {
    let turn = &detached.record.turn;
    let status = detached.status(ended);
    let Some(outcome) = status.outcome else {
        return;
    };
    let end = journal::detached::End {
        at: ended,
        outcome,
        answer: status.answer.as_deref(),
        line: status.line.as_deref(),
        step: status.step,
        last_tool: status.last_tool.as_deref(),
    };
    match writer.write(format_args!("end_detached turn={turn}"), |journal| {
        journal.end_detached(turn, &end)
    }) {
        Ok(true) => {}
        Ok(false) => eprintln!("paseka-engine: detached turn {turn} has no journal record"),
        Err(e) => eprintln!("paseka-engine: end of detached turn {turn} not journaled: {e}"),
    }
}

/// The event of an inbox turn and how far the turn has been handed over.
struct Inbox {
    event_id: String,
    handover: Handover,
    /// Times an `inbox_turns` answer naming it was written.
    handovers: u8,
    /// Whether a `report_delivery` named it while it was handed over, stored or not.
    reported: bool,
    /// Whether a `status` answered its stored delivery.
    read: bool,
}

impl Inbox {
    /// Whether the turn is offered again to the next `inbox_turns` request: a channel took it
    /// and no `report_delivery` came, neither stored (`delivered`) nor refused, fewer than
    /// [`MAX_HANDOVERS`] times. A report that came and failed is never followed by a second
    /// send; the bound ends a loop of reads that keep failing.
    fn resumable(&self, delivered: bool) -> bool {
        self.handover == Handover::Done
            && !delivered
            && !self.reported
            && self.handovers < MAX_HANDOVERS
    }
}

/// How far an inbox turn has been handed over to the channel that holds `inbox_turns`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Handover {
    Waiting,
    /// An `inbox_turns` answer naming it is being written.
    Writing,
    Done,
}

/// The turn a session runs.
struct Running {
    turn: TurnId,
    /// Unix time it started.
    since: f64,
    /// Fired by `interrupt`; one handle per turn, so a later turn starts uninterrupted.
    interrupt: Interrupt,
    /// What its run shares with the server, its steers among them.
    detach: Arc<Detach>,
    /// Its events so far, from `start`.
    events: Vec<TurnEvent>,
    /// Its event and handover when it is an inbox turn.
    inbox: Option<Inbox>,
}

impl Running {
    /// The turn `turn` started at `since` with the detached turns `background` of its session;
    /// the inbox turn of `event_id` when one is given.
    fn new(
        turn: TurnId,
        since: f64,
        event_id: Option<String>,
        background: Vec<Background>,
    ) -> Self {
        Self {
            turn,
            since,
            interrupt: Interrupt::new(),
            detach: Arc::new(Detach {
                background,
                ..Detach::default()
            }),
            events: vec![event(1, TurnEventType::Start)],
            inbox: event_id.map(|event_id| Inbox {
                event_id,
                handover: Handover::Waiting,
                handovers: 0,
                reported: false,
                read: false,
            }),
        }
    }

    /// Appends `interim` with `text` through [`user_facing`] unless the turn's interrupt fired
    /// (`_run_still_current`).
    fn interim(&mut self, text: &str) {
        if self.interrupt.is_interrupted() {
            return;
        }
        let seq = self.events.len() as u64 + 1;
        self.events.push(TurnEvent {
            text: Some(user_facing(text)),
            ..event(seq, TurnEventType::Interim)
        });
    }

    /// The report and events of the turn ended with `ending` at `ended`: `final` with a
    /// non-empty answer (`_process_message_background` sends no empty response), then `end`.
    /// The reaction, the answer and the line pass [`user_facing`].
    fn end(self, ending: Ending, ended: f64) -> Kept {
        let report = ended_report(self.turn, &ending, ended);
        let (line, signals) = (report.line.clone(), report.signals.clone());
        let mut events = self.events;
        let next = |events: &Vec<TurnEvent>| events.len() as u64 + 1;
        for reaction in ending.reactions {
            events.push(TurnEvent {
                text: Some(user_facing(&reaction.emoji)),
                message_id: Some(reaction.message_id),
                ..event(next(&events), TurnEventType::Reaction)
            });
        }
        if let Some(text) = ending.answer.filter(|text| !text.is_empty()) {
            events.push(TurnEvent {
                text: Some(user_facing(&text)),
                ..event(next(&events), TurnEventType::Final)
            });
        }
        events.push(TurnEvent {
            outcome: Some(ending.outcome),
            line,
            signals,
            ..event(next(&events), TurnEventType::End)
        });
        Kept {
            report,
            events,
            inbox: self.inbox,
            at: Instant::now(),
            served: false,
        }
    }

    /// The detached turn this turn of `input` becomes at `at`, writing `background`, with `card`
    /// titled `title`: its events end with `detached` carrying `hand_off`.
    fn detach(
        self,
        input: &Input,
        (background, card, title): (u64, String, String),
        hand_off: &str,
        at: f64,
    ) -> Detached {
        let mut events = self.events;
        events.push(TurnEvent {
            text: Some(hand_off.to_owned()),
            card: Some(card.clone()),
            ..event(events.len() as u64 + 1, TurnEventType::Detached)
        });
        Detached {
            record: DetachedTurn {
                session: input.request.session.clone(),
                turn: self.turn,
                background,
                card,
                title,
                since: self.since,
                detached: at,
                ending: None,
            },
            events,
            interrupt: self.interrupt,
            progress: Arc::clone(&self.detach.progress),
            steers: Arc::clone(&self.detach.steers),
            input: input.clone(),
        }
    }
}

/// A detached turn: its record, its events up to `detached`, its last on the stream, the
/// interrupt, progress and steers of its current run and the input it was detached with.
struct Detached {
    record: DetachedTurn,
    events: Vec<TurnEvent>,
    interrupt: Interrupt,
    progress: Arc<Progress>,
    steers: Arc<Steers>,
    input: Input,
}

/// A run again of a detached turn: its input and the interrupt and detach it runs under.
struct Rerun {
    input: Input,
    interrupt: Interrupt,
    detach: Arc<Detach>,
}

impl Detached {
    /// The run again of this turn on `prompt` as a new turn of its background session, which
    /// from now on its interrupt, progress and steers are.
    fn again(&mut self, prompt: &str) -> Rerun {
        let mut request = self.input.request.clone();
        prompt.clone_into(&mut request.prompt);
        request.new = None;
        request.images = None;
        let input = Input {
            request,
            sender: self.input.sender,
            background: Some(self.record.background),
        };
        let detach = Arc::new(Detach::default());
        detach.detached.store(true, Ordering::SeqCst);
        detach.card.get_or_init(|| self.record.card.clone());
        self.interrupt = Interrupt::new();
        self.progress = Arc::clone(&detach.progress);
        self.steers = Arc::clone(&detach.steers);
        Rerun {
            input,
            interrupt: self.interrupt.clone(),
            detach,
        }
    }

    /// `running` until it ends, then the report of an ended turn.
    fn report(&self) -> TurnReport {
        match &self.record.ending {
            None => bare_report(self.record.turn.clone(), TurnState::Running),
            Some((ending, ended)) => ended_report(self.record.turn.clone(), ending, *ended),
        }
    }

    /// Its C6 `DetachedTurn` at `now`.
    fn status(&self, now: f64) -> DetachedStatus {
        let record = &self.record;
        let (steps, tools) = self.progress.read();
        let (state, until, outcome, answer, line) = match &record.ending {
            None => (DetachedTurnState::Running, now, None, None, None),
            Some((ending, ended)) => (
                DetachedTurnState::Ended,
                *ended,
                Some(ending.outcome),
                ending
                    .answer
                    .as_deref()
                    .filter(|a| !a.is_empty())
                    .map(user_facing),
                ending.line.as_deref().map(user_facing),
            ),
        };
        DetachedStatus {
            turn: record.turn.clone(),
            session: record.session.clone(),
            card: record.card.clone(),
            state,
            since: record.since,
            elapsed_s: (until - record.since).max(0.0),
            step: steps,
            last_tool: tools.last().cloned(),
            outcome,
            answer,
            line,
        }
    }
}

/// The running detached turns of `input`'s session at `now` when the owner wrote `input` in that
/// session; none for any other input.
fn background(detached: &VecDeque<Detached>, input: &Input, now: f64) -> Vec<Background> {
    if input.sender != Sender::Owner || input.background.is_some() {
        return Vec::new();
    }
    detached
        .iter()
        .filter(|d| d.record.session == input.request.session && d.record.ending.is_none())
        .map(|d| {
            let status = d.status(now);
            Background {
                card: status.card,
                title: d.record.title.clone(),
                elapsed_s: status.elapsed_s,
                step: status.step,
                last_tool: status.last_tool,
            }
        })
        .collect()
}

/// An ended or dropped turn's report and events.
struct Kept {
    report: TurnReport,
    events: Vec<TurnEvent>,
    /// Its event and handover when it is an inbox turn; a dropped turn never is one.
    inbox: Option<Inbox>,
    /// When it ended or was dropped.
    at: Instant,
    /// Whether a `turn_events` page that holds its last event was answered.
    served: bool,
}

impl Kept {
    /// The turn `turn` dropped from its queue at `ended`, before it ran.
    fn dropped(turn: TurnId, ended: f64) -> Self {
        Self {
            report: TurnReport {
                ended: Some(ended),
                ..bare_report(turn, TurnState::Dropped)
            },
            events: vec![event(1, TurnEventType::Dropped)],
            inbox: None,
            at: Instant::now(),
            served: false,
        }
    }

    /// Whether its outcome reached its reader (ADR-0170): an inbox turn's delivery read by a
    /// `status`, any other turn's last event by a `turn_events` page.
    fn settled(&self) -> bool {
        self.inbox.as_ref().map_or(self.served, |inbox| inbox.read)
    }
}

/// A queued turn the drain handed back unstarted (ADR-0170, amendment of 2026-12-06): its
/// `turn_events` answers the C6 error [`HANDED_BACK`].
struct HandedBack {
    turn: TurnId,
    /// When it was handed back.
    at: Instant,
    /// Whether a `turn_events` answer naming it was written.
    read: bool,
}

/// The page of a `turn_events` request, or the C6 error of a turn the drain handed back.
type Paged = Result<(TurnState, Vec<TurnEvent>), Reply>;

/// One session key's turns.
#[derive(Default)]
struct Lane {
    running: Option<Running>,
    queue: VecDeque<(TurnId, Input)>,
    /// The last [`KEPT_REPORTS`] ended or dropped turns, oldest first.
    ended: VecDeque<Kept>,
    /// The queued turns a drain handed back.
    handed: Vec<HandedBack>,
    /// The turn after which the idle lane's compaction waits or runs, and the interrupt that
    /// abandons it.
    idle: Option<(TurnId, Interrupt)>,
}

impl Lane {
    /// Abandons the idle compaction, if any: it stops and writes nothing.
    fn abandon_idle(&mut self) {
        if let Some((_, idle)) = self.idle.take() {
            idle.interrupt();
        }
    }

    /// Hands back every queued turn unstarted, as a draining server does once the session's
    /// running turn ended or was detached; none of them ever runs (ADR-0170, amendment of
    /// 2026-12-06). One stderr line per turn.
    fn hand_back(&mut self) {
        let at = Instant::now();
        for (turn, _) in self.queue.drain(..) {
            eprintln!(
                "paseka-engine: queued turn {turn} handed back unstarted: the engine is stopping"
            );
            self.handed.push(HandedBack {
                turn,
                at,
                read: false,
            });
        }
    }

    /// Whether a turn runs or waits.
    fn busy(&self) -> bool {
        self.running.is_some() || !self.queue.is_empty()
    }

    /// The report of turn `id`; `unknown` when the lane does not hold it.
    fn report(&self, id: &str) -> TurnReport {
        match self.ended.iter().find(|k| k.report.turn == id) {
            Some(kept) => kept.report.clone(),
            None => bare_report(id.to_owned(), self.events(id).0),
        }
    }

    /// The state and events of turn `id`; a queued or unknown turn has none.
    fn events(&self, id: &str) -> (TurnState, &[TurnEvent]) {
        if let Some(running) = self.running.as_ref().filter(|r| r.turn == id) {
            (TurnState::Running, &running.events)
        } else if self.queue.iter().any(|(q, _)| q == id) {
            (TurnState::Queued, &[])
        } else if let Some(kept) = self.ended.iter().find(|k| k.report.turn == id) {
            (kept.report.state, &kept.events)
        } else {
            (TurnState::Unknown, &[])
        }
    }

    /// Keeps `kept`, forgetting the oldest kept turn past [`KEPT_REPORTS`].
    fn keep(&mut self, kept: Kept) {
        if self.ended.len() == KEPT_REPORTS {
            self.ended.pop_front();
        }
        self.ended.push_back(kept);
    }

    /// Each inbox turn the lane holds with its handover and whether its delivery is stored,
    /// oldest first.
    fn inboxes(&mut self) -> impl Iterator<Item = (&TurnId, &mut Inbox, bool)> {
        let ended = self.ended.iter_mut().filter_map(|kept| {
            let delivered = kept.report.delivery.is_some();
            Some((&kept.report.turn, kept.inbox.as_mut()?, delivered))
        });
        let running = self
            .running
            .iter_mut()
            .filter_map(|running| Some((&running.turn, running.inbox.as_mut()?, false)));
        ended.chain(running)
    }

    /// The report of the turn that ended last; a dropped turn never ran, so it is not one.
    fn last_turn(&self) -> Option<&TurnReport> {
        self.ended
            .iter()
            .rev()
            .map(|k| &k.report)
            .find(|r| r.state == TurnState::Ended)
    }
}

/// The server: the journal that holds the sessions' routes, their `last_turn` after a restart
/// and the inbox delivery records, read on its own read-only connection and written through the
/// process's writer, the sessions' turns and the settings read at its start.
pub struct Server {
    journal: Journal,
    shared: Arc<Shared>,
    owner: String,
    route: String,
    uid: u32,
    timeout: Duration,
    jobs: Option<Jobs>,
}

impl Server {
    /// A server over the journal `writer` writes and the read-only `journal` reads, whose turns
    /// `runner` runs, taking `inject` and answering `is_idle` for session key `owner`, with
    /// `route` as the route of a session that stores none, for peers of `uid`; it closes a
    /// connection whose request has not fully arrived within `timeout`.
    pub fn new(
        (writer, journal): (Writer, Journal),
        runner: Arc<dyn Runner>,
        (owner, route): (String, String),
        uid: u32,
        timeout: Duration,
    ) -> Self {
        Self {
            journal,
            shared: Arc::new(Shared::new(runner, writer, None)),
            owner,
            route,
            uid,
            timeout,
            jobs: None,
        }
    }

    /// The server that answers `job_results` and `jobs_done` from `jobs`; without jobs they
    /// hold none.
    #[must_use]
    pub fn with_jobs(mut self, jobs: Option<Jobs>) -> Self {
        self.jobs = jobs;
        self
    }

    /// The server that detaches a top-level owner turn as `detaching` says; without it every
    /// turn stays attached. Called before the server serves.
    #[must_use]
    pub fn with_detach(mut self, detaching: Option<Detaching>) -> Self {
        let (runner, writer) = (Arc::clone(&self.shared.runner), self.shared.writer.clone());
        self.shared = Arc::new(Shared::new(runner, writer, detaching));
        self
    }

    /// The turns detached so far that the server still holds, oldest first.
    pub fn detached(&self) -> Vec<DetachedTurn> {
        lock(&self.shared.lanes)
            .detached
            .iter()
            .map(|d| d.record.clone())
            .collect()
    }

    /// Serves connections one at a time, blocking in `accept`; returns only on an accept
    /// failure other than an aborted connection. Once a drain has ended it closes every
    /// connection unserved, and the drain waits for the one it serves (ADR-0170).
    pub fn run(&self, listener: &UnixListener) -> io::Error {
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    if self.enter() {
                        self.serve(&stream);
                        self.leave();
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::ConnectionAborted => {}
                Err(e) => return e,
            }
        }
    }

    /// Marks a connection served now; false once a drain has ended.
    fn enter(&self) -> bool {
        let mut lanes = lock(&self.shared.lanes);
        lanes.serving = !lanes.stopped;
        lanes.serving
    }

    /// Marks the connection served, waking a drain that waits for it.
    fn leave(&self) {
        let mut lanes = lock(&self.shared.lanes);
        lanes.serving = false;
        if lanes.draining {
            self.shared.appended.notify_all();
        }
    }

    /// The handle that drains this server at a stop.
    pub fn stopper(&self) -> Stopper {
        Stopper(Arc::clone(&self.shared))
    }

    /// Serves one accepted connection: checks the peer uid before reading, then reads one
    /// request, answers it with `Connection: close` and closes. A connection that fails or
    /// times out is closed without an answer. A `turn_events` or `inbox_turns` that has to wait
    /// is answered from a thread of its own, which holds the connection until then.
    pub fn serve(&self, stream: &UnixStream) {
        let answer = match rustix::net::sockopt::socket_peercred(stream) {
            Ok(cred) if cred.uid.as_raw() == self.uid => self.answer(stream),
            Ok(_) => Some(error(
                ErrorCode::Forbidden,
                "peer uid differs from the engine",
            )),
            Err(_) => Some(error(ErrorCode::Internal, "peer credentials unavailable")),
        };
        if let Some(reply) = answer {
            self.send(stream, &reply);
        }
    }

    /// Writes `reply` within the request timeout; a failed write is a client gone.
    fn send(&self, stream: &UnixStream, reply: &Reply) {
        send(stream, reply, self.timeout);
    }

    /// Answers `inbox_turns` at once when an inbox turn waits for its handover, else hands
    /// `stream` to a thread that waits for one; a new request releases the held one, and so does
    /// the hang-up of its connection.
    fn inbox_turns(&self, stream: &UnixStream, input: Value) -> Result<Option<Reply>, Reply> {
        let request: InboxTurnsRequest =
            serde_json::from_value(input).map_err(|_| invalid_body())?;
        if request.session != self.owner {
            return Err(error(
                ErrorCode::BadRequest,
                "session is not the owner session",
            ));
        }
        let (ticket, ready) = {
            let mut lanes = lock(&self.shared.lanes);
            lanes.tickets += 1;
            let ticket = lanes.tickets;
            lanes.inbox_hold = Some(ticket);
            self.shared.appended.notify_all();
            (ticket, lanes.inbox_answer(&self.owner, ticket))
        };
        if let Some(answer) = ready {
            hand_over(&self.shared, &self.owner, stream, answer, self.timeout);
            return Ok(None);
        }
        let failed = || {
            let mut lanes = lock(&self.shared.lanes);
            if lanes.inbox_hold == Some(ticket) {
                lanes.inbox_hold = None;
            }
            error(ErrorCode::Internal, "cannot hold the answer")
        };
        let held = stream.try_clone().map_err(|_| failed())?;
        let watched = stream.try_clone().map_err(|_| failed())?;
        watched.set_read_timeout(None).map_err(|_| failed())?;
        let shared = Arc::clone(&self.shared);
        std::thread::Builder::new()
            .spawn(move || watch_inbox(&shared, &watched, ticket))
            .map_err(|_| failed())?;
        let (shared, owner, timeout) = (Arc::clone(&self.shared), self.owner.clone(), self.timeout);
        std::thread::Builder::new()
            .spawn(move || {
                let answer = hold_inbox(&shared, &owner, ticket);
                hand_over(&shared, &owner, &held, answer, timeout);
                let _ = held.shutdown(Shutdown::Read);
            })
            .map_err(|_| {
                let _ = stream.shutdown(Shutdown::Read);
                failed()
            })?;
        Ok(None)
    }

    fn answer(&self, stream: &UnixStream) -> Option<Reply> {
        let deadline = Instant::now() + self.timeout;
        let mut conn = Conn::new(stream, Arc::new(AtomicBool::new(false)), self.timeout);
        conn.deadline = Some(deadline);
        let (line, length) = match conn.request_head() {
            Ok(head) => head,
            Err(e) => return refusal(&e),
        };
        let Some(length) = length else {
            return Some(error(ErrorCode::BadRequest, "Content-Length is required"));
        };
        if length > MAX_BODY {
            // Closing with the body unread would reset the client's read of the answer, and a
            // client still writing the body would not read it at all.
            self.send(stream, &error(ErrorCode::TooLarge, "body over 512 KiB"));
            let _ = stream.shutdown(Shutdown::Write);
            conn.discard(length);
            return None;
        }
        // The body is read before the method is known: a socket closed with unread bytes
        // resets the client's read of the answer.
        let body = match conn.body(Some(length), MAX_BODY) {
            Ok(body) => body,
            Err(e) => return refusal(&e),
        };
        method(&line)
            .and_then(|method| self.dispatch(method, &body, (deadline, stream)))
            .unwrap_or_else(Some)
    }

    /// Answers `turn_events` at once when its page is ready, else hands `stream` to a thread
    /// that waits for it; a request releases the held one of the same turn. A page that holds
    /// the last event of an ended or dropped turn marks it read, and so does the error
    /// [`HANDED_BACK`] of a queued turn the drain handed back, which a drain waits for.
    fn turn_events(&self, stream: &UnixStream, input: Value) -> Result<Option<Reply>, Reply> {
        let request: TurnEventsRequest =
            serde_json::from_value(input).map_err(|_| invalid_body())?;
        if journal::check_key(&request.session).is_err() || !is_turn_id(&request.turn) {
            return Err(invalid_body());
        }
        let (ticket, ready) = {
            let mut lanes = lock(&self.shared.lanes);
            lanes.tickets += 1;
            let ticket = lanes.tickets;
            lanes.holds.insert(request.turn.clone(), ticket);
            self.shared.appended.notify_all();
            (ticket, lanes.page(&request, ticket))
        };
        if let Some(page) = ready {
            let (reply, ends) = match page {
                Ok(page) => page_reply(&request.turn, page)?,
                Err(handed_back) => (handed_back, true),
            };
            // Written after this returns, while [`Server::run`] holds `serving`.
            if ends && lock(&self.shared.lanes).served(&request.session, &request.turn) {
                self.shared.appended.notify_all();
            }
            return Ok(Some(reply));
        }
        let turn = request.turn.clone();
        let failed = || {
            let mut lanes = lock(&self.shared.lanes);
            if lanes.holds.get(&turn) == Some(&ticket) {
                lanes.holds.remove(&turn);
            }
            error(ErrorCode::Internal, "cannot hold the answer")
        };
        let held = stream.try_clone().map_err(|_| failed())?;
        let (shared, timeout) = (Arc::clone(&self.shared), self.timeout);
        std::thread::Builder::new()
            .spawn(move || {
                let (reply, ends) = match hold(&shared, &request, ticket) {
                    Ok(page) => page_reply(&request.turn, page).unwrap_or_else(|e| (e, false)),
                    Err(handed_back) => (handed_back, true),
                };
                if send(&held, &reply, timeout)
                    && ends
                    && lock(&shared.lanes).served(&request.session, &request.turn)
                {
                    shared.appended.notify_all();
                }
            })
            .map_err(|_| failed())?;
        Ok(None)
    }

    /// Runs `method` on its input `body` before `deadline`; `Err` is a C6 `Error` reply and
    /// none is a `turn_events` or `inbox_turns` whose answer is written to `stream` elsewhere.
    fn dispatch(
        &self,
        method: Method,
        body: &[u8],
        (deadline, stream): (Instant, &UnixStream),
    ) -> Result<Option<Reply>, Reply> {
        let fields = match serde_json::from_slice::<Value>(body) {
            Ok(Value::Object(fields)) if !fields.values().any(Value::is_null) => fields,
            _ => return Err(invalid_body()),
        };
        let input = Value::Object(fields);
        let out = match method {
            Method::CorePrompt(which) => return self.core_prompt(which, input).map(Some),
            Method::InboxTurns => return self.inbox_turns(stream, input),
            Method::Inject => {
                let event: InjectRequest =
                    serde_json::from_value(input).map_err(|_| invalid_body())?;
                if !is_event_id(&event.event_id) || event.prompt.is_empty() || event.attempt == 0 {
                    return Err(invalid_body());
                }
                serde_json::to_vec(&self.inject(event, deadline)?)
            }
            Method::Interrupt
            | Method::DetachedTurn
            | Method::RerunDetached
            | Method::AnswerDetached => {
                return self.handle(method, input).map(Some);
            }
            Method::DaySummary => return self.day_summary(input).map(Some),
            Method::DraftBugReport => {
                let request: DraftBugReportRequest =
                    serde_json::from_value(input).map_err(|_| invalid_body())?;
                serde_json::to_vec(&self.shared.runner.draft_bug_report(&request))
            }
            Method::IsIdle => {
                let Empty {} = serde_json::from_value(input).map_err(|_| invalid_body())?;
                serde_json::to_vec(&self.is_idle(deadline)?)
            }
            Method::JobResults => {
                let request: JobResultsRequest =
                    serde_json::from_value(input).map_err(|_| invalid_body())?;
                serde_json::to_vec(&self.job_results(&request, deadline)?)
            }
            Method::JobsDone => {
                let done: JobsDone = serde_json::from_value(input).map_err(|_| invalid_body())?;
                serde_json::to_vec(&self.jobs_done(&done, deadline)?)
            }
            Method::RawSessions => {
                let query: RawSessionsQuery =
                    serde_json::from_value(input).map_err(|_| invalid_body())?;
                return self.raw_sessions(&query, deadline).map(Some);
            }
            Method::ReportDelivery => {
                let report: DeliveryReport =
                    serde_json::from_value(input).map_err(|_| invalid_body())?;
                if journal::check_key(&report.session).is_err() || !is_turn_id(&report.turn) {
                    return Err(invalid_body());
                }
                serde_json::to_vec(&self.report_delivery(&report, deadline))
            }
            Method::SetRoute => {
                let request: SetRouteRequest =
                    serde_json::from_value(input).map_err(|_| invalid_body())?;
                if journal::check_key(&request.session).is_err() || !is_route_alias(&request.route)
                {
                    return Err(invalid_body());
                }
                serde_json::to_vec(&self.set_route(request, deadline)?)
            }
            Method::Status => {
                let request: StatusRequest =
                    serde_json::from_value(input).map_err(|_| invalid_body())?;
                if journal::check_key(&request.session).is_err()
                    || request.turn.as_deref().is_some_and(|t| !is_turn_id(t))
                {
                    return Err(invalid_body());
                }
                serde_json::to_vec(&self.status(request, deadline)?)
            }
            Method::SteerTurn => {
                let request: SteerTurnRequest =
                    serde_json::from_value(input).map_err(|_| invalid_body())?;
                if !is_turn_id(&request.turn) || request.text.is_empty() {
                    return Err(invalid_body());
                }
                serde_json::to_vec(&self.steer(&request)?)
            }
            Method::SubmitTurn => {
                let turn: SubmitTurnRequest =
                    serde_json::from_value(input).map_err(|_| invalid_body())?;
                if journal::check_key(&turn.session).is_err()
                    || turn.prompt.is_empty()
                    || turn.channel.as_deref().is_some_and(str::is_empty)
                    || turn.context.as_deref().is_some_and(str::is_empty)
                {
                    return Err(invalid_body());
                }
                serde_json::to_vec(&self.submit(turn)?)
            }
            Method::TurnEvents => return self.turn_events(stream, input),
        }
        .map_err(|_| error(ErrorCode::Internal, "answer does not serialize"))?;
        Ok(Some((200, out)))
    }

    /// The `200` answer of `day_summary` with its `input`, or its C6 error (ADR-0188).
    fn day_summary(&self, input: Value) -> Result<Reply, Reply> {
        let request: DaySummaryRequest =
            serde_json::from_value(input).map_err(|_| invalid_body())?;
        let answer = self
            .shared
            .runner
            .day_summary(&request)
            .map_err(|(code, message)| error(code, &message))?;
        serde_json::to_vec(&answer)
            .map(|out| (200, out))
            .map_err(|_| error(ErrorCode::Internal, "answer does not serialize"))
    }

    /// The `200` answer of a call on the core's prompts with its `input`, or its C6 error.
    fn core_prompt(&self, which: PromptMethod, input: Value) -> Result<Reply, Reply> {
        let parse = |input: Value| -> Result<PromptCall, serde_json::Error> {
            Ok(match which {
                PromptMethod::List => {
                    let Empty {} = serde_json::from_value(input)?;
                    PromptCall::List
                }
                PromptMethod::History => PromptCall::History(serde_json::from_value(input)?),
                PromptMethod::Set => PromptCall::Set(serde_json::from_value(input)?),
                PromptMethod::Restore => PromptCall::Restore(serde_json::from_value(input)?),
                PromptMethod::Decide => PromptCall::Decide(serde_json::from_value(input)?),
            })
        };
        let call = parse(input).map_err(|_| invalid_body())?;
        let id_ok = match &call {
            PromptCall::List => true,
            PromptCall::History(r) => is_prompt_id(&r.id),
            PromptCall::Set(r) => is_prompt_id(&r.id) && !r.text.is_empty(),
            PromptCall::Restore(r) => is_prompt_id(&r.id) && r.version != Some(0),
            PromptCall::Decide(r) => is_prompt_id(&r.id) && r.version > 0,
        };
        if !id_ok {
            return Err(invalid_body());
        }
        let out = match self.shared.runner.core_prompts(&call) {
            Ok(PromptAnswer::List(list)) => serde_json::to_vec(&list),
            Ok(PromptAnswer::History(history)) => serde_json::to_vec(&history),
            Err((code, message)) => return Err(error(code, &message)),
        }
        .map_err(|_| error(ErrorCode::Internal, "answer does not serialize"))?;
        Ok((200, out))
    }

    /// Whether the owner key has a session in the journal, read before `deadline`. A session
    /// is never removed, so the answer stays true once it is.
    fn owner_journaled(&self, deadline: Instant) -> Result<bool, Reply> {
        self.journal
            .has_session(
                &self.owner,
                deadline.saturating_duration_since(Instant::now()),
            )
            .map_err(|_| error(ErrorCode::Internal, "journal read failed"))
    }

    /// Whether the owner session is free for an inbox turn: the server does not drain, the
    /// session runs and queues none, a channel holds `inbox_turns` for it and its key is
    /// `journaled` (`Bridge.tick`, `Bridge.blocked`). A draining server refuses the event, which
    /// stays in the inbox for the next start (ADR-0170).
    fn free(&self, lanes: &Lanes, journaled: bool) -> bool {
        journaled
            && !lanes.draining
            && lanes.inbox_hold.is_some()
            && !lanes.sessions.get(&self.owner).is_some_and(Lane::busy)
    }

    /// Whether a channel holds `inbox_turns` for the owner session or follows the inbox turn
    /// of that hold, which the session runs.
    fn channel(&self, lanes: &Lanes) -> bool {
        let follows = || {
            lanes
                .sessions
                .get(&self.owner)
                .and_then(|lane| lane.running.as_ref()?.inbox.as_ref())
                .is_some_and(|inbox| inbox.handover != Handover::Waiting)
        };
        lanes.inbox_hold.is_some() || follows()
    }

    fn is_idle(&self, deadline: Instant) -> Result<IdleStatus, Reply> {
        let journaled = self.owner_journaled(deadline)?;
        let lanes = lock(&self.shared.lanes);
        let channel = Some(self.channel(&lanes));
        if !self.free(&lanes, journaled) {
            return Ok(IdleStatus {
                idle: false,
                since: None,
                channel,
                version: Some(format!("paseka-engine {BUILD_VERSION}")),
            });
        }
        let lane = lanes.sessions.get(&self.owner);
        Ok(IdleStatus {
            idle: true,
            since: Some(lane.and_then(last_end).unwrap_or(lanes.started)),
            channel,
            version: Some(format!("paseka-engine {BUILD_VERSION}")),
        })
    }

    /// The `200` answer of `query`: the journal's raw messages after its cursor, read before
    /// `deadline`, at most its `limit` and as many as fit [`MAX_BODY`], with a cursor when more
    /// follow. A message that does not fit an answer alone is named in `skipped` without its
    /// bytes, so no message stalls the reader.
    fn raw_sessions(&self, query: &RawSessionsQuery, deadline: Instant) -> Result<Reply, Reply> {
        let bound = |t: Option<f64>| t.is_none_or(|t| t.is_finite() && t >= 0.0);
        let after = match query.cursor.as_deref() {
            None => Some(0),
            Some(c) if !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()) => c.parse().ok(),
            Some(_) => None,
        };
        let limit = query.limit.unwrap_or(MAX_RAW_MESSAGES);
        let (Some(after), true, true, 1..=MAX_RAW_MESSAGES) =
            (after, bound(query.since), bound(query.until), limit)
        else {
            return Err(invalid_body());
        };
        let unserializable = || error(ErrorCode::Internal, "answer does not serialize");
        let size_of = |page: &RawSessionsPage| {
            serde_json::to_vec(page)
                .map(|bytes| bytes.len())
                .map_err(|_| unserializable())
        };
        let mut page = RawSessionsPage {
            messages: Vec::new(),
            skipped: None,
            cursor: Some(u64::MAX.to_string()),
        };
        let base = size_of(&page)?;
        let skipped_field = size_of(&RawSessionsPage {
            skipped: Some(Vec::new()),
            ..page.clone()
        })? - base;
        let mut skipped = Vec::new();
        let mut size = base;
        let (mut last, mut more, mut failed) = (None, false, false);
        let window = Window {
            since: query.since,
            until: query.until,
        };
        let count = usize::try_from(limit).unwrap_or(usize::MAX);
        self.journal
            .raw(
                after,
                window,
                count + 1,
                deadline.saturating_duration_since(Instant::now()),
                |raw| {
                    if page.messages.len() + skipped.len() == count {
                        more = true;
                        return false;
                    }
                    let n = raw.n;
                    let Ok((entry, bytes)) = raw_entry(raw, base) else {
                        failed = true;
                        return false;
                    };
                    size += bytes
                        + match &entry {
                            Ok(_) => usize::from(!page.messages.is_empty()),
                            Err(_) if skipped.is_empty() => skipped_field,
                            Err(_) => 1,
                        };
                    if size > MAX_BODY {
                        more = true;
                        return false;
                    }
                    match entry {
                        Ok(message) => page.messages.push(message),
                        Err(skip) => skipped.push(skip),
                    }
                    last = Some(n);
                    true
                },
            )
            .map_err(|_| error(ErrorCode::Internal, "journal read failed"))?;
        if failed {
            return Err(unserializable());
        }
        if more && last.is_none() {
            return Err(error(
                ErrorCode::Internal,
                "a skipped message's reference does not fit the body limit",
            ));
        }
        page.skipped = (!skipped.is_empty()).then_some(skipped);
        page.cursor = last.filter(|_| more).map(|n| n.to_string());
        Ok((
            200,
            serde_json::to_vec(&page).map_err(|_| unserializable())?,
        ))
    }

    /// Stores `report.delivery` when its turn is a handed-over inbox turn that has ended and
    /// has none yet: first in the turn's delivery record, committed before `deadline`, then on
    /// the turn's report. A failed write stores nothing. The turn is marked reported first, so
    /// it is never offered again, also when the write fails (ADR-0135).
    fn report_delivery(&self, report: &DeliveryReport, deadline: Instant) -> Ack {
        let refused = |message: Option<&str>| Ack {
            ok: false,
            message: message.map(str::to_owned),
        };
        let event_id = lock(&self.shared.lanes)
            .unreported(&report.session, &report.turn)
            .and_then(|kept| {
                let inbox = kept.inbox.as_mut()?;
                inbox.reported = true;
                Some(inbox.event_id.clone())
            });
        let Some(event_id) = event_id else {
            return refused(None);
        };
        let settled = self.shared.writer.write(
            format_args!("settle_delivery event={event_id} turn={}", report.turn),
            |journal| {
                journal.settle_delivery(
                    &event_id,
                    &report.turn,
                    recorded(report.delivery),
                    deadline.saturating_duration_since(Instant::now()),
                )
            },
        );
        match settled {
            Ok(true) => {}
            Ok(false) => return refused(Some("no delivery record names the turn")),
            Err(_) => return refused(Some("journal write failed")),
        }
        if let Some(kept) = lock(&self.shared.lanes).unreported(&report.session, &report.turn) {
            kept.report.delivery = Some(report.delivery);
        }
        Ack {
            ok: true,
            message: None,
        }
    }

    /// The ended jobs `request` asks for, read before `deadline`, oldest first and as many as
    /// fit [`MAX_BODY`].
    fn job_results(
        &self,
        request: &JobResultsRequest,
        deadline: Instant,
    ) -> Result<JobResults, Reply> {
        let limit = request.limit.unwrap_or(JOB_RESULTS_LIMIT);
        if !(1..=MAX_JOB_RESULTS).contains(&limit) {
            return Err(invalid_body());
        }
        let Some(jobs) = &self.jobs else {
            return Ok(JobResults {
                results: Vec::new(),
            });
        };
        let mut results = jobs
            .results(
                usize::try_from(limit).unwrap_or(usize::MAX),
                deadline.saturating_duration_since(Instant::now()),
            )
            .map_err(|_| error(ErrorCode::Internal, "journal read failed"))?;
        let mut size = 16;
        let fit = results
            .iter()
            .take_while(|result| {
                size += serde_json::to_vec(result).map_or(MAX_BODY, |bytes| bytes.len() + 1);
                size <= MAX_BODY
            })
            .count();
        results.truncate(fit);
        Ok(JobResults { results })
    }

    /// Forgets the ended jobs `done` names, written before `deadline`.
    fn jobs_done(&self, done: &JobsDone, deadline: Instant) -> Result<Ack, Reply> {
        let count = done.jobs.len() as u64;
        if !(1..=MAX_JOB_RESULTS).contains(&count) || !done.jobs.iter().all(|id| is_job_id(id)) {
            return Err(invalid_body());
        }
        let Some(jobs) = &self.jobs else {
            return Ok(Ack {
                ok: true,
                message: Some("no job is held".to_owned()),
            });
        };
        jobs.confirm(
            &done.jobs,
            deadline.saturating_duration_since(Instant::now()),
        )
        .map_err(|_| error(ErrorCode::Internal, "journal write failed"))?;
        Ok(Ack {
            ok: true,
            message: None,
        })
    }

    /// The status `request` asks for; a journal read is given up at `deadline`. An inbox turn
    /// answered with its delivery has its outcome read, which a drain waits for (ADR-0170).
    fn status(&self, request: StatusRequest, deadline: Instant) -> Result<SessionStatus, Reply> {
        let journal = &self.journal;
        let failed = |_| error(ErrorCode::Internal, "journal read failed");
        let within = || deadline.saturating_duration_since(Instant::now());
        let route = match journal.route(&request.session, within()).map_err(failed)? {
            Some(route) => route,
            None => journal
                .default_route(within())
                .map_err(failed)?
                .unwrap_or_else(|| self.route.clone()),
        };
        let mut status = {
            let mut lanes = lock(&self.shared.lanes);
            let lane = lanes.sessions.get(&request.session);
            let running = lane.and_then(|lane| lane.running.as_ref());
            let status = SessionStatus {
                running: running.is_some(),
                since: running
                    .map(|r| r.since)
                    .or_else(|| lane.and_then(last_end))
                    .unwrap_or(lanes.started),
                queue_depth: lane.map_or(0, |lane| lane.queue.len() as u64),
                route,
                last_turn: lane.and_then(Lane::last_turn).cloned(),
                turn: request
                    .turn
                    .as_deref()
                    .map(|id| lanes.report(&request.session, id)),
                session: request.session,
            };
            // The inbox reads the delivery of its turn here and settles the event by it.
            if let Some(turn) = status.turn.as_ref().filter(|t| t.delivery.is_some())
                && lanes.delivery_read(&status.session, &turn.turn)
            {
                self.shared.appended.notify_all();
            }
            status
        };
        if status.last_turn.is_none() {
            let stored = journal
                .last_turn(
                    &status.session,
                    deadline.saturating_duration_since(Instant::now()),
                )
                .map_err(failed)?;
            status.last_turn = stored.map(|turn| {
                bare_report(
                    format!("s{}-t{}", turn.session, turn.number),
                    TurnState::Ended,
                )
            });
        }
        Ok(status)
    }

    /// Starts `turn` when its session runs none, else queues it behind the session's turns
    /// (`_queue_or_replace_pending_event`, `_enqueue_fifo`); a full queue refuses it, and a
    /// draining server answers [`STOPPING`] (ADR-0170).
    fn submit(&self, turn: SubmitTurnRequest) -> Result<SubmitTurnResponse, Reply> {
        let mut lanes = lock(&self.shared.lanes);
        if lanes.draining {
            return Err(error(DRAINING, STOPPING));
        }
        let busy = lanes
            .sessions
            .get(&turn.session)
            .is_some_and(|lane| lane.running.is_some());
        let depth = lanes
            .sessions
            .get(&turn.session)
            .map_or(0, |lane| lane.queue.len());
        if busy && depth >= MAX_QUEUE {
            return Ok(SubmitTurnResponse {
                accepted: false,
                turn: None,
                position: None,
                queue_depth: MAX_QUEUE as u64,
            });
        }
        let id = lanes.next_id();
        let input = Input {
            request: turn,
            sender: Sender::Owner,
            background: None,
        };
        if busy {
            let lane = lanes
                .sessions
                .entry(input.request.session.clone())
                .or_default();
            lane.queue.push_back((id.clone(), input));
            let depth = lane.queue.len() as u64;
            return Ok(SubmitTurnResponse {
                accepted: true,
                turn: Some(id),
                position: Some(depth),
                queue_depth: depth,
            });
        }
        start(&self.shared, &mut lanes, id.clone(), input, None)?;
        Ok(SubmitTurnResponse {
            accepted: true,
            turn: Some(id),
            position: Some(0),
            queue_depth: 0,
        })
    }

    /// Delivers inbox event `event` (ADR-0037 section 3): a recorded turn of the event answers
    /// unless the request's attempt is higher and the recorded delivery is `silent`; else, when
    /// the owner session is free, the delivery is recorded and committed, then its turn starts
    /// as an event's prompt and wakes the held `inbox_turns`. Journal reads and writes are given
    /// up at `deadline` and never wait under the lanes' lock.
    fn inject(&self, event: InjectRequest, deadline: Instant) -> Result<InjectResponse, Reply> {
        let accepted = |turn: TurnId| InjectResponse {
            accepted: true,
            session_id: Some(self.owner.clone()),
            retry_after_s: None,
            turn: Some(turn),
        };
        let within = || deadline.saturating_duration_since(Instant::now());
        let recorded = self
            .journal
            .delivery(&event.event_id, within())
            .map_err(|_| error(ErrorCode::Internal, "journal read failed"))?;
        if let Some(recorded) = recorded.filter(|r| {
            r.attempt >= event.attempt || r.delivery != Some(InboxDeliveryDelivery::Silent)
        }) {
            return Ok(accepted(recorded.turn));
        }
        let journaled = self.owner_journaled(deadline)?;
        // Only this thread adds turns, so the session stays free until the turn starts below.
        let id = {
            let mut lanes = lock(&self.shared.lanes);
            if !self.free(&lanes, journaled) {
                return Ok(InjectResponse {
                    accepted: false,
                    session_id: None,
                    retry_after_s: Some(RETRY_AFTER_S),
                    turn: None,
                });
            }
            lanes.next_id()
        };
        let record = InboxDelivery {
            event_id: event.event_id,
            attempt: event.attempt,
            turn: id.clone(),
            delivery: None,
        };
        self.shared
            .writer
            .write(
                format_args!("record_delivery event={} turn={id}", record.event_id),
                |journal| journal.record_delivery(&record, within()),
            )
            .map_err(|_| error(ErrorCode::Internal, "journal write failed"))?;
        let input = Input {
            request: SubmitTurnRequest {
                session: self.owner.clone(),
                prompt: event.prompt,
                new: None,
                channel: None,
                context: None,
                images: None,
                message_id: None,
                received_at: None,
                stt_ms: None,
            },
            sender: Sender::Event,
            background: None,
        };
        let started = start(
            &self.shared,
            &mut lock(&self.shared.lanes),
            id.clone(),
            input,
            Some(record.event_id.clone()),
        );
        if let Err(reply) = started {
            // A record left behind names a turn that never ran, which reads `unknown`.
            let _ = self.shared.writer.write(
                format_args!("forget_delivery event={} turn={id}", record.event_id),
                |journal| journal.forget_delivery(&record.event_id, &id, within()),
            );
            return Err(reply);
        }
        self.shared.appended.notify_all();
        Ok(accepted(id))
    }

    /// Stores `request.route` with the current session of its key, which a missing session
    /// creates, and for a global request first as the default route, which an alias the
    /// gateway does not list never becomes and the configured alias clears; a journal lock is
    /// given up at `deadline`.
    fn set_route(&self, request: SetRouteRequest, deadline: Instant) -> Result<RouteSet, Reply> {
        let within = || deadline.saturating_duration_since(Instant::now());
        let failed = |_| error(ErrorCode::Internal, "journal write failed");
        let global = request.global.unwrap_or(false);
        if global {
            match self.shared.runner.lists_route(&request.route) {
                Ok(true) => {}
                Ok(false) => {
                    return Err(error(
                        ErrorCode::BadRequest,
                        &format!("unknown route alias {:?}", request.route),
                    ));
                }
                Err(reason) => {
                    return Err(error(
                        ErrorCode::Internal,
                        &format!("could not list the gateway's routes: {reason}"),
                    ));
                }
            }
            let stored = (request.route != self.route).then_some(request.route.as_str());
            self.shared
                .writer
                .write(format_args!("store_default_route"), |journal| {
                    journal.store_default_route(stored, within())
                })
                .map_err(failed)?;
        }
        self.shared
            .writer
            .write(
                format_args!("store_route key={}", request.session),
                |journal| journal.store_route(&request.session, &request.route, within()),
            )
            .map_err(failed)?;
        Ok(RouteSet {
            session: request.session,
            route: request.route,
            global: Some(global),
        })
    }

    /// Hard-interrupts the running turn of `session` and drops its queue head
    /// (`_interrupt_and_clear_session`); answers before the turn has unwound. An idle session,
    /// or one whose running turn is interrupted or finished already, is left as it is.
    fn interrupt(&self, session: &str) -> InterruptResponse {
        let mut lanes = lock(&self.shared.lanes);
        let Some(lane) = lanes.sessions.get_mut(session) else {
            return InterruptResponse {
                interrupted: false,
                turn: None,
                dropped: None,
                queue_depth: 0,
            };
        };
        let fired = match &lane.running {
            Some(running) if running.interrupt.interrupt() => Some(running.turn.clone()),
            _ => None,
        };
        let dropped = fired.as_ref().and_then(|_| lane.queue.pop_front());
        let dropped = dropped.map(|(id, _)| {
            lane.keep(Kept::dropped(id.clone(), now()));
            self.shared.appended.notify_all();
            id
        });
        InterruptResponse {
            interrupted: fired.is_some(),
            turn: fired,
            dropped,
            queue_depth: lane.queue.len() as u64,
        }
    }
}

impl Server {
    /// The `200` answer of `interrupt`, `detached_turn`, `rerun_detached` or `answer_detached`
    /// with its `input`, or its C6 error.
    fn handle(&self, method: Method, input: Value) -> Result<Reply, Reply> {
        let out = if let Method::AnswerDetached = method {
            let request: AnswerDetachedRequest =
                serde_json::from_value(input).map_err(|_| invalid_body())?;
            if !is_turn_id(&request.turn) || request.text.is_empty() {
                return Err(invalid_body());
            }
            serde_json::to_vec(&self.again(&request.turn, Again::Answer(&request.text))?)
        } else if let Method::Interrupt = method {
            let request: InterruptRequest =
                serde_json::from_value(input).map_err(|_| invalid_body())?;
            if journal::check_key(&request.session).is_err()
                || request.turn.as_deref().is_some_and(|t| !is_turn_id(t))
            {
                return Err(invalid_body());
            }
            serde_json::to_vec(&match &request.turn {
                None => self.interrupt(&request.session),
                Some(turn) => self.interrupt_detached(&request.session, turn),
            })
        } else {
            let request: DetachedTurnRequest =
                serde_json::from_value(input).map_err(|_| invalid_body())?;
            if !is_turn_id(&request.turn) {
                return Err(invalid_body());
            }
            serde_json::to_vec(&match method {
                Method::DetachedTurn => self.detached_status(&request.turn)?,
                _ => self.again(&request.turn, Again::Rerun)?,
            })
        }
        .map_err(|_| error(ErrorCode::Internal, "answer does not serialize"))?;
        Ok((200, out))
    }

    /// Interrupts detached turn `turn` of `session` while it runs; the session's running turn and
    /// queue stay as they are.
    fn interrupt_detached(&self, session: &str, turn: &str) -> InterruptResponse {
        let lanes = lock(&self.shared.lanes);
        let fired = lanes
            .detached_turn(session, turn)
            .filter(|d| d.record.ending.is_none())
            .is_some_and(|d| d.interrupt.interrupt());
        InterruptResponse {
            interrupted: fired,
            turn: fired.then(|| turn.to_owned()),
            dropped: None,
            queue_depth: lanes
                .sessions
                .get(session)
                .map_or(0, |lane| lane.queue.len() as u64),
        }
    }

    /// The C6 `DetachedTurn` of `turn`, from memory, else from its journal record; `not_found`
    /// when no detached turn has that id.
    fn detached_status(&self, turn: &str) -> Result<DetachedStatus, Reply> {
        let held = lock(&self.shared.lanes)
            .detached_by_id(turn)
            .map(|d| d.status(now()));
        match held {
            Some(status) => Ok(status),
            None => self.journaled(turn),
        }
    }

    /// The C6 `DetachedTurn` of `turn` from its journal record, which memory no longer holds:
    /// after a restart or past [`KEPT_REPORTS`] ended detached turns. A record without an end is
    /// a detach that committed after memory was read, and reads `running` with no step yet.
    fn journaled(&self, turn: &str) -> Result<DetachedStatus, Reply> {
        let failed = |e: &dyn fmt::Display| error(ErrorCode::Internal, &format!("journal: {e}"));
        let record = self
            .journal
            .detached(turn)
            .map_err(|e| failed(&e))?
            .ok_or_else(|| error(ErrorCode::NotFound, "no detached turn has this id"))?;
        let session = self
            .journal
            .session_by_id(record.session)
            .map_err(|e| failed(&e))?;
        let (state, until, outcome) = match (record.ended, record.outcome) {
            (Some(ended), Some(outcome)) => (
                DetachedTurnState::Ended,
                ended,
                Some(
                    serde_json::from_value(Value::from(outcome.as_str()))
                        .map_err(|e| failed(&e))?,
                ),
            ),
            _ => (DetachedTurnState::Running, now(), None),
        };
        Ok(DetachedStatus {
            turn: record.turn,
            session: session.key,
            card: record.card,
            state,
            since: record.since,
            elapsed_s: (until - record.since).max(0.0),
            step: record.step.unwrap_or(0),
            last_tool: record.last_tool,
            outcome,
            answer: record.answer.as_deref().map(user_facing),
            line: record.line.as_deref().map(user_facing),
        })
    }

    /// Queues the steer of `request` for its running turn (ADR-0140 section 6): `ok` once queued,
    /// and with a message when the turn holds the text already, queued or, for a detached turn,
    /// in its background session's journal. A turn that ended, has not started or is being
    /// stopped is `bad_request`; one the engine does not hold `not_found`.
    fn steer(&self, request: &SteerTurnRequest) -> Result<Ack, Reply> {
        let refused = |why: &str| error(ErrorCode::BadRequest, why);
        let held = |message: &str| Ack {
            ok: true,
            message: Some(message.to_owned()),
        };
        let found = lock(&self.shared.lanes).steered(&request.turn);
        let (steers, background) = match found {
            Ok(found) => found,
            Err(Some(why)) => return Err(refused(why)),
            Err(None) => {
                let record = self
                    .journal
                    .detached(&request.turn)
                    .map_err(|e| error(ErrorCode::Internal, &format!("journal: {e}")))?;
                return Err(match record {
                    Some(_) => refused("the turn has ended"),
                    None => error(ErrorCode::NotFound, "no running turn has this id"),
                });
            }
        };
        if let Some(background) = background {
            let failed =
                |e: &dyn fmt::Display| error(ErrorCode::Internal, &format!("journal: {e}"));
            let messages = self
                .journal
                .records(background)
                .map_err(|e| failed(&e))?
                .into_iter()
                .map(|record| serde_json::from_value(Value::Object(record.message)))
                .collect::<Result<Vec<Message>, _>>()
                .map_err(|e| failed(&e))?;
            if steer::held(&messages, &request.text) {
                return Ok(held("the turn's journal holds this steer already"));
            }
        }
        match steers.push(&request.text) {
            Pushed::Queued => Ok(Ack {
                ok: true,
                message: None,
            }),
            Pushed::Held => Ok(held("the turn holds this steer already")),
            Pushed::Closed => Err(refused("the turn has ended")),
        }
    }

    /// Runs detached turn `turn` once more under its id as a new turn of its background session
    /// on a thread of its own, as `again` says; its status then. A draining server answers
    /// [`STOPPING`] (ADR-0170).
    fn again(&self, turn: &str, again: Again<'_>) -> Result<DetachedStatus, Reply> {
        let mut lanes = lock(&self.shared.lanes);
        if lanes.draining {
            return Err(error(DRAINING, STOPPING));
        }
        let Some(detached) = lanes.detached_by_id(turn) else {
            drop(lanes);
            let journaled = self.journaled(turn)?;
            return Err(error(
                ErrorCode::BadRequest,
                if journaled.outcome == Some(TurnOutcome::Lost) {
                    "a turn stopped with the engine never runs again"
                } else {
                    "only a detached turn this engine run holds runs again"
                },
            ));
        };
        let prompt = match (&detached.record.ending, again) {
            (None, _) => return Err(error(ErrorCode::BadRequest, "the turn is running")),
            (Some((ending, _)), Again::Rerun) if ending.outcome != TurnOutcome::Interrupted => {
                return Err(error(
                    ErrorCode::BadRequest,
                    "only a turn an interrupt stopped runs again",
                ));
            }
            (Some(_), Again::Rerun) => RERUN_PROMPT,
            (Some(_), Again::Answer(text)) => text,
        };
        // Before the run starts, which journals its end with its last append.
        match self
            .shared
            .writer
            .write(format_args!("rerun_detached turn={turn}"), |journal| {
                journal.rerun_detached(turn)
            }) {
            Ok(true) => {}
            Ok(false) => eprintln!("paseka-engine: detached turn {turn} has no journal record"),
            Err(e) => {
                eprintln!("paseka-engine: run again of detached turn {turn} not journaled: {e}");
            }
        }
        let rerun = detached.again(prompt);
        let (shared, id) = (Arc::clone(&self.shared), turn.to_owned());
        let spawned = std::thread::Builder::new().spawn(move || {
            let ending = run(
                &shared,
                &id,
                &rerun.input,
                &rerun.interrupt,
                &rerun.detach,
                &mut |_| {},
            );
            end_detached_run(&shared, &id, ending, now());
        });
        if spawned.is_err() {
            if let Some((_, ended)) = detached.record.ending {
                journal_end(&self.shared.writer, detached, ended);
            }
            return Err(error(ErrorCode::Internal, "cannot start the turn"));
        }
        detached.record.ending = None;
        Ok(detached.status(now()))
    }
}

/// Drains the server of [`Server::stopper`] at a stop (ADR-0170).
#[derive(Clone)]
pub struct Stopper(Arc<Shared>);

impl Stopper {
    /// Drains the server as `drain` says and returns once the process may exit, one stderr line
    /// at its start and one at the bound. From the call on no turn starts and no idle compaction
    /// is stored: `submit_turn`, `rerun_detached` and `answer_detached` answer [`STOPPING`],
    /// `inject` is refused as by a busy owner session and `is_idle` answers busy, so the inbox
    /// keeps its event for the next start, and the queued turns of a session are handed back
    /// unstarted once its running turn ends or is detached: `turn_events` of each answers
    /// [`HANDED_BACK`], and its caller submits it again after the start. The running turns, attached and detached, go on to
    /// their end until `drain.bound`; then the attached ones are interrupted and have
    /// `drain.unwind` to be journaled, and the detached ones are left to the next start, which
    /// ends them `lost`. Each turn that ended less than `drain.handoff` ago is waited for until
    /// its outcome is read (`Kept::settled`), and each queued turn handed back less than
    /// `drain.handoff` ago until its hand-back is read; then the connection being served for at
    /// most `drain.linger`. Then the server serves no connection any more. Waits without a
    /// timer but these deadlines, woken by every turn's end, page and delivery read.
    pub fn drain(&self, drain: &Drain) -> Drained {
        let shared = &self.0;
        let bound = Instant::now() + drain.bound;
        let mut lanes = lock(&shared.lanes);
        lanes.draining = true;
        for lane in lanes.sessions.values_mut() {
            lane.abandon_idle();
        }
        let (attached, detached) = lanes.running();
        let queued: usize = lanes.sessions.values().map(|lane| lane.queue.len()).sum();
        eprintln!(
            "paseka-engine: stopping: {attached} attached and {detached} detached turns may run \
             to their end within {} s; {queued} queued turns are handed back unstarted",
            drain.bound.as_secs()
        );
        let mut interrupted = None;
        let mut linger = None;
        loop {
            let now = Instant::now();
            if interrupted.is_none() && now >= bound {
                let fired = lanes.interrupt_attached();
                if fired > 0 {
                    eprintln!(
                        "paseka-engine: stop bound reached: {fired} running turns interrupted"
                    );
                }
                interrupted = Some((fired, now + drain.unwind));
            }
            let (attached, detached) = lanes.running();
            let turns = match interrupted {
                None => attached + detached,
                Some((_, unwind)) if now < unwind => attached,
                Some(_) => 0,
            };
            let handoff = lanes.handoff(now, drain.handoff);
            if turns == 0 && handoff.is_none() {
                let until = *linger.get_or_insert(now + drain.linger);
                if !lanes.serving || now >= until {
                    lanes.stopped = true;
                    return Drained {
                        interrupted: interrupted.map_or(0, |(fired, _)| fired),
                        cut: attached + detached,
                    };
                }
            } else {
                linger = None;
            }
            let next = [
                interrupted.is_none().then_some(bound),
                interrupted.map(|(_, unwind)| unwind).filter(|u| *u > now),
                handoff,
                linger,
            ]
            .into_iter()
            .flatten()
            .min();
            lanes = match next {
                Some(next) => {
                    shared
                        .appended
                        .wait_timeout(lanes, next.saturating_duration_since(now))
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
                None => shared
                    .appended
                    .wait(lanes)
                    .unwrap_or_else(PoisonError::into_inner),
            };
        }
    }
}

/// What runs a detached turn that has ended once more.
#[derive(Debug, Clone, Copy)]
enum Again<'a> {
    /// `rerun_detached`: a turn an `interrupt` stopped continues ([`RERUN_PROMPT`]).
    Rerun,
    /// `answer_detached`: the owner's answer to its card's question is the input.
    Answer(&'a str),
}

/// Starts `input` as turn `id` of its session, which runs none, on a thread that then runs the
/// turns the session queues meanwhile; with `event` it is that event's inbox turn.
fn start(
    shared: &Arc<Shared>,
    lanes: &mut Lanes,
    id: TurnId,
    input: Input,
    event: Option<String>,
) -> Result<(), Reply> {
    let lane = lanes
        .sessions
        .entry(input.request.session.clone())
        .or_default();
    lane.abandon_idle();
    let since = now();
    let background = background(&lanes.detached, &input, since);
    let running = Running::new(id.clone(), since, event, background);
    let handles = (running.interrupt.clone(), Arc::clone(&running.detach));
    lane.running = Some(running);
    let shared = Arc::clone(shared);
    let spawned = std::thread::Builder::new().spawn(move || drive(&shared, id, input, handles));
    if spawned.is_err() {
        lane.running = None;
        return Err(error(ErrorCode::Internal, "cannot start the turn"));
    }
    Ok(())
}

/// Runs `input` as turn `id` under `interrupt` and `detach` and then each turn its session queued
/// meanwhile, each under handles of its own, in order, until the queue is empty, a turn is
/// detached or the server drains, which hands the queue back (`_dequeue_pending_event`,
/// `_promote_queued_event`). A turn's outcome is decided as its handle is finished, under the
/// handle's lock: a turn an `interrupt` claimed first ends `interrupted`, and an `interrupt` that
/// comes later neither claims the turn nor drops the queue head. A turn appends its `interim`
/// events while it runs in its lane, and none and no `final` once claimed
/// (`_is_session_run_current`) or detached; a detached turn's ending goes to its record only. A
/// runner that panics ends its turn `failed` in unwind builds. Every event appended wakes the
/// held `turn_events`.
fn drive(
    shared: &Arc<Shared>,
    mut id: TurnId,
    mut input: Input,
    (mut interrupt, mut detach): (Interrupt, Arc<Detach>),
) {
    loop {
        let session = input.request.session.clone();
        watch(shared, (&id, &input), &detach);
        let mut interim = |text: &str| {
            let mut lanes = lock(&shared.lanes);
            let running = lanes
                .sessions
                .get_mut(&session)
                .and_then(|lane| lane.running.as_mut())
                .filter(|running| running.turn == id);
            if let Some(running) = running {
                running.interim(text);
                shared.appended.notify_all();
            }
        };
        let ending = run(shared, &id, &input, &interrupt, &detach, &mut interim);
        let ended = now();
        let mut guard = lock(&shared.lanes);
        let lanes = &mut *guard;
        if detach.detached.load(Ordering::SeqCst) {
            drop(guard);
            end_detached_run(shared, &id, ending, ended);
            return;
        }
        let draining = lanes.draining;
        let lane = lanes.sessions.entry(session.clone()).or_default();
        let due = ending.idle_compaction;
        if let Some(running) = lane.running.take() {
            lane.keep(running.end(ending, ended));
        }
        // A draining server starts no turn: it hands the queue back (ADR-0170, amendment of
        // 2026-12-06).
        let next = if draining {
            lane.hand_back();
            None
        } else {
            lane.queue.pop_front()
        };
        if let Some((next, queued)) = &next {
            let background = background(&lanes.detached, queued, ended);
            let running = Running::new(next.clone(), ended, None, background);
            interrupt = running.interrupt.clone();
            detach = Arc::clone(&running.detach);
            lane.running = Some(running);
        }
        let idle = due.filter(|_| next.is_none() && !draining).map(|due| {
            let abandon = Interrupt::new();
            lane.idle = Some((id.clone(), abandon.clone()));
            (due, abandon)
        });
        shared.appended.notify_all();
        let Some(next) = next else {
            drop(guard);
            if let Some((due, abandon)) = idle {
                compact_idle(shared, (&session, &id), due, &abandon);
            }
            return;
        };
        (id, input) = next;
    }
}

/// Ends the run of detached turn `id` that ended with `ending` at `ended`, on the thread that ran
/// it (ADR-0140 section 3): a run [`unanswered`] runs once more on the owner's original message
/// while the journal grants the turn that one run, and otherwise the turn ends `failed` with
/// [`NO_ANSWER_TWICE`]; any other ending ends the turn as it is. Once the end is recorded the
/// hive is told of it, outside the lanes lock.
fn end_detached_run(shared: &Shared, id: &str, mut ending: Ending, mut ended: f64) {
    loop {
        let mut lanes = lock(&shared.lanes);
        if unanswered(&ending) {
            if let Some(rerun) = lanes.rerun_unanswered(&shared.writer, id) {
                drop(lanes);
                ending = run(
                    shared,
                    id,
                    &rerun.input,
                    &rerun.interrupt,
                    &rerun.detach,
                    &mut |_| {},
                );
                ended = now();
                continue;
            }
            ending = Ending {
                outcome: TurnOutcome::Failed,
                line: Some(NO_ANSWER_TWICE.to_owned()),
                answer: None,
                ..ending
            };
            let session = lanes
                .detached_by_id(id)
                .map_or_else(String::new, |detached| {
                    detached.input.request.session.clone()
                });
            log_unended(id, &session, &ending);
        }
        lanes.end_detached(&shared.writer, id, ending, ended);
        shared.appended.notify_all();
        drop(lanes);
        tell_ended(shared.runner.as_ref(), id);
        return;
    }
}

/// Whether `ending` is a `completed` run without a usable answer: none, a blank one, or the
/// `(empty)` stand-in of a model that kept answering nothing.
fn unanswered(ending: &Ending) -> bool {
    ending.outcome == TurnOutcome::Completed
        && ending
            .answer
            .as_deref()
            .map(str::trim)
            .is_none_or(|answer| answer.is_empty() || answer == EMPTY_REPLY)
}

/// Compacts journal session `due.session` of lane `session` once the lane has stayed idle for
/// `due.after` since turn `after` ended (ADR-0025 section 4). `abandon`, which a turn's start and a
/// drain fire, stops the wait and the summary turn; the compacted live set is stored under the
/// lanes lock only while the lane still holds this compaction, so a turn that starts meanwhile
/// runs on the history as it was and never waits for the summary. One stderr line when the set
/// is stored, the compaction failed, or it was abandoned after its wait.
fn compact_idle(
    shared: &Shared,
    (session, after): (&str, &TurnId),
    due: IdleCompaction,
    abandon: &Interrupt,
) {
    if !abandon.sleep(due.after) {
        return;
    }
    let compacted = shared.runner.compact_idle(due.session, abandon);
    let mut lanes = lock(&shared.lanes);
    let held = lanes
        .sessions
        .get_mut(session)
        .and_then(|lane| lane.idle.take_if(|(turn, _)| *turn == *after))
        .is_some();
    let prefix = format!("paseka-engine: idle compaction of session {session}");
    let messages = match compacted {
        _ if !held => {
            eprintln!("{prefix} abandoned: a turn started or the engine stops");
            return;
        }
        Ok(Some(messages)) => messages,
        Ok(None) => return,
        Err(e) => {
            eprintln!("{prefix} failed: {}", e.replace('\n', " "));
            return;
        }
    };
    let stored = shared.writer.write(
        format_args!("idle compaction session={}", due.session),
        |journal| journal.compact(due.session, &messages, unix_now()),
    );
    drop(lanes);
    match stored {
        Ok(()) => eprintln!("{prefix} stored: {} live messages", messages.len()),
        Err(e) => eprintln!("{prefix} failed: {e}"),
    }
}

/// Runs turn `id` of `input` under `interrupt` and `detach`, handing `interim` its interim texts;
/// its ending, decided as its handle is finished, under the handle's lock: a turn an `interrupt`
/// claimed first ends `interrupted`. A runner that panics ends its turn `failed` in unwind builds.
/// Its seat and steers close as it returns, a steer it never took said in one stderr line, and
/// an ending without an answer in another ([`log_unended`]).
fn run(
    shared: &Shared,
    id: &str,
    input: &Input,
    interrupt: &Interrupt,
    detach: &Detach,
    interim: &mut dyn FnMut(&str),
) -> Ending {
    let ran = panic::catch_unwind(AssertUnwindSafe(|| {
        shared.runner.run(input, interrupt, detach, interim)
    }));
    drop(detach.take());
    let untaken = detach.steers.close().len();
    if untaken > 0 {
        eprintln!("paseka-engine: {untaken} queued steers were not taken: the turn ended first");
    }
    let finished = interrupt.finish();
    match ran {
        Err(payload) => panicked(payload.as_ref()),
        Ok(ending) if finished => {
            log_unended(id, &input.request.session, &ending);
            ending
        }
        // An interrupted turn still hands over the reactions it recorded, as the reference set
        // each one at its call, and whether its tools ran.
        Ok(ending) => Ending {
            outcome: TurnOutcome::Interrupted,
            line: None,
            answer: None,
            resets_at: None,
            signals: None,
            ..ending
        },
    }
}

/// Starts the thread that detaches turn `id` of `input` through `detach` once it has run
/// [`Detaching::after`], when the server detaches turns and the owner wrote the input; a thread
/// that cannot start leaves the turn attached, said in one stderr line.
fn watch(shared: &Arc<Shared>, (id, input): (&TurnId, &Input), detach: &Arc<Detach>) {
    let Some(detaching) = shared.detaching.clone() else {
        return;
    };
    if input.sender != Sender::Owner {
        return;
    }
    let deadline = Instant::now() + detaching.after;
    let (shared, detach) = (Arc::clone(shared), Arc::clone(detach));
    let (turn, input) = (id.clone(), input.clone());
    let spawned = std::thread::Builder::new().spawn(move || {
        detach_at(
            &shared,
            (deadline, &detaching.hand_off),
            (&turn, &input),
            &detach,
        );
    });
    if let Err(e) = spawned {
        eprintln!("paseka-engine: turn {id} stays attached: no detach thread: {e}");
    }
}

/// Waits without polling until `deadline` or the end of turn `id`; a turn still running in its
/// lane then is detached once its runner seats it, unless its run is over first (ADR-0140
/// sections 1, 2 and 4): a turn that ended or that an `interrupt` claimed by its seat stays
/// attached with no card; else its card is registered first, outside the lanes lock; a refused
/// registration leaves the turn attached, said in one stderr line. Then [`commit`] detaches it
/// under the lock, and a turn that ended, was interrupted or lost its seat meanwhile stays
/// attached and its card is withdrawn. After a detach the cheap tier's title and description
/// replace the first words on the card.
fn detach_at(
    shared: &Arc<Shared>,
    (deadline, hand_off): (Instant, &str),
    (id, input): (&TurnId, &Input),
    detach: &Arc<Detach>,
) {
    let session = &input.request.session;
    let running = |lanes: &Lanes| {
        lanes
            .sessions
            .get(session)
            .and_then(|lane| lane.running.as_ref())
            .is_some_and(|running| running.turn == *id)
    };
    {
        let mut lanes = lock(&shared.lanes);
        loop {
            if !running(&lanes) {
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            lanes = shared
                .appended
                .wait_timeout(lanes, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
    if !detach.wait_seated() {
        return;
    }
    // [`commit`] would refuse such a turn and withdraw its card: no hive round trip for it.
    let claimed = |lanes: &Lanes| {
        lanes
            .sessions
            .get(session)
            .and_then(|lane| lane.running.as_ref())
            .is_none_or(|running| running.turn != *id || running.interrupt.is_interrupted())
    };
    if claimed(&lock(&shared.lanes)) {
        return;
    }
    let card = TurnCard::first_words(id, input);
    let registered = match shared.runner.register_card(&card) {
        Ok(registered) => registered,
        Err(e) => {
            eprintln!(
                "paseka-engine: turn {id} stays attached: card not registered: {}",
                e.replace('\n', " ")
            );
            return;
        }
    };
    let Some(steps) = commit(
        shared,
        (hand_off, &registered, &card.title),
        (id, input),
        detach,
    ) else {
        if let Err(e) = shared.runner.withdraw_card(&registered) {
            eprintln!(
                "paseka-engine: card {registered} of turn {id}, which stays attached, not withdrawn: {}",
                e.replace('\n', " ")
            );
        }
        return;
    };
    let titled = shared
        .runner
        .title_card(&card, &steps)
        .and_then(|(title, description)| {
            shared.runner.register_card(&TurnCard {
                title: title.clone(),
                description,
                ..card
            })?;
            Ok(title)
        });
    match titled {
        Ok(title) => {
            if let Some(detached) = lock(&shared.lanes).detached_by_id(id) {
                detached.record.title = title;
            }
        }
        Err(e) => eprintln!(
            "paseka-engine: card {registered} of turn {id} keeps its first words: {}",
            e.replace('\n', " ")
        ),
    }
}

/// Under the lanes lock, detaches turn `id` of `input` with its card `card` titled `title`, when
/// it still runs in its lane, its runner still holds its seat and no `interrupt` claimed it: its
/// home moved to a background session with the request and `hand_off` journaled in its session as
/// one turn, its events ended with `detached`, its record kept and its session's next queued turn
/// started, or its queue handed back when the server drains; the texts of its interim events and
/// the tools it called, the steps it did so far. None leaves the turn attached; a failed journal
/// write is said in one stderr line unless the turn had already appended.
fn commit(
    shared: &Arc<Shared>,
    (hand_off, card, title): (&str, &str, &str),
    (id, input): (&TurnId, &Input),
    detach: &Arc<Detach>,
) -> Option<Vec<String>> {
    let session = &input.request.session;
    let mut lanes = lock(&shared.lanes);
    let draining = lanes.draining;
    let lane = lanes.sessions.get_mut(session)?;
    // Only a turn its runner still works on and no `interrupt` claimed: its runner holds the
    // seat until it returns, and an interrupted turn ends `interrupted`.
    let turn = lane
        .running
        .take_if(|running| running.turn == *id && !running.interrupt.is_interrupted())?;
    let Some(seat) = detach.take() else {
        lane.running = Some(turn);
        return None;
    };
    let answer = text_message(Role::Assistant, hand_off);
    let record = journal::detached::Start {
        turn: id,
        card,
        since: turn.since,
    };
    let moved = shared.writer.write(
        format_args!("detach turn={id} from {}", seat.home),
        |journal| {
            seat.home
                .detach(journal, record, (&seat.input, &answer), unix_now())
        },
    );
    let background = match moved {
        Ok(background) => background.id,
        Err(e) => {
            if !matches!(e, journal::Error::StaleTurn { .. }) {
                eprintln!("paseka-engine: turn {id} stays attached: {e}");
            }
            lane.running = Some(turn);
            return None;
        }
    };
    detach.card.get_or_init(|| card.to_owned());
    detach.detached.store(true, Ordering::SeqCst);
    let at = now();
    // A draining server starts no turn: it hands the queue back (ADR-0170, amendment of
    // 2026-12-06).
    let next = if draining {
        lane.hand_back();
        None
    } else {
        lane.queue.pop_front()
    };
    let mut steps: Vec<String> = turn
        .events
        .iter()
        .filter(|e| e.r#type == TurnEventType::Interim)
        .filter_map(|e| e.text.clone())
        .collect();
    steps.extend(
        detach
            .progress
            .read()
            .1
            .into_iter()
            .map(|tool| format!("called {tool}")),
    );
    let detached = turn.detach(
        input,
        (background, card.to_owned(), title.to_owned()),
        hand_off,
        at,
    );
    lanes.detached.push_back(detached);
    if let Some((next, queued)) = next
        && let Err((_, body)) = start(shared, &mut lanes, next.clone(), queued, None)
    {
        eprintln!(
            "paseka-engine: queued turn {next} dropped: {}",
            String::from_utf8_lossy(&body)
        );
        lanes
            .sessions
            .entry(session.clone())
            .or_default()
            .keep(Kept::dropped(next, at));
    }
    shared.appended.notify_all();
    Some(steps)
}

/// One stderr line for turn `id` of `session` that ended `failed`, `quota_exhausted` or
/// `context_exhausted`: its id, session, outcome and line, never the prompt; the journal of the
/// unit then shows why every turn fails, such as a gateway socket that cannot be reached.
fn log_unended(id: &str, session: &str, ending: &Ending) {
    if !matches!(
        ending.outcome,
        TurnOutcome::Failed | TurnOutcome::QuotaExhausted | TurnOutcome::ContextExhausted
    ) {
        return;
    }
    let line = ending.line.as_deref().unwrap_or("no line");
    let line = line.strip_prefix("paseka-engine: ").unwrap_or(line);
    eprintln!(
        "paseka-engine: turn {id} of session {session} ended {}: {}",
        ending.outcome.as_str(),
        line.replace('\n', " ")
    );
}

/// The `failed` ending of a turn whose runner panicked with `payload`, its line also written to
/// stderr (`_handle_message_with_agent` logs the error and answers the turn as failed; the
/// `finally` of `_run_agent_inner` then frees the session).
fn panicked(payload: &(dyn Any + Send)) -> Ending {
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("no message");
    let line = format!("paseka-engine: turn runner panicked: {message}").replace('\n', " ");
    eprintln!("{line}");
    Ending {
        outcome: TurnOutcome::Failed,
        line: Some(line),
        answer: None,
        reactions: Vec::new(),
        resets_at: None,
        tools_ran: None,
        signals: None,
        idle_compaction: None,
    }
}

/// The only redaction of turn text handed to C6 (`_redact_gateway_user_facing_secrets`): the
/// full redactor forced whatever `security.redact_secrets` says, then the narrow second pass.
fn user_facing(text: &str) -> String {
    let force = Flags {
        force: true,
        ..Flags::default()
    };
    let mut text = Redactor { enabled: true }
        .sensitive_text(text, force)
        .into_owned();
    for pattern in second_pass() {
        if let Cow::Owned(masked) = pattern.replace_all(&text, |c: &Captures<'_>| {
            format!("{}[REDACTED]", c.get(1).map_or("", |m| m.as_str()))
        }) {
            text = masked;
        }
    }
    text
}

/// `_GATEWAY_SECRET_PATTERNS`, compiled by the first call that needs them.
fn second_pass() -> &'static [Regex; 7] {
    static PATTERNS: OnceLock<[Regex; 7]> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            re(r"\bsk-[A-Za-z0-9][A-Za-z0-9_\-]{12,}\b"),
            re(r"\bgh[pousr]_[A-Za-z0-9_]{20,}\b"),
            re(r"\bxapp-\d+-[A-Za-z0-9\-]{20,}\b"),
            re(r"\bxox[baprs]-[A-Za-z0-9\-]{20,}\b"),
            re(r"\bhf_[A-Za-z0-9]{20,}\b"),
            re(r"\bglpat-[A-Za-z0-9_\-]{20,}\b"),
            re(&format!(
                r"(?i)\b(Bearer[{SPACE}]+)[A-Za-z0-9._\-]{{20,}}\b"
            )),
        ]
    })
}

/// Waits without a timer until the turn of `request` has a page for `ticket` and takes it.
fn hold(shared: &Shared, request: &TurnEventsRequest, ticket: u64) -> Paged {
    let mut lanes = lock(&shared.lanes);
    loop {
        if let Some(page) = lanes.page(request, ticket) {
            return page;
        }
        lanes = shared
            .appended
            .wait(lanes)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

/// Waits without a timer until the `inbox_turns` request of `ticket` has its answer and takes
/// it.
fn hold_inbox(shared: &Shared, owner: &str, ticket: u64) -> InboxTurns {
    let mut lanes = lock(&shared.lanes);
    loop {
        if let Some(answer) = lanes.inbox_answer(owner, ticket) {
            return answer;
        }
        lanes = shared
            .appended
            .wait(lanes)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

/// Blocks in a read of the held `inbox_turns` connection `stream` until its end of stream or
/// failure, then releases the hold of `ticket` if it still waits: a peer that hung up or died
/// holds nothing. The holder's `Shutdown::Read` after its answer ends the read too.
fn watch_inbox(shared: &Shared, mut stream: &UnixStream, ticket: u64) {
    let mut sink = [0u8; 64];
    loop {
        match stream.read(&mut sink) {
            Ok(0) => break,
            Err(e) if e.kind() != io::ErrorKind::Interrupted => break,
            _ => {}
        }
    }
    let mut lanes = lock(&shared.lanes);
    if lanes.inbox_hold == Some(ticket) {
        lanes.inbox_hold = None;
        shared.appended.notify_all();
    }
}

/// Writes the `inbox_turns` `answer` on `stream`; the turn it names is handed over when the
/// write succeeds and waits for the next request when it fails.
fn hand_over(
    shared: &Shared,
    owner: &str,
    stream: &UnixStream,
    answer: InboxTurns,
    timeout: Duration,
) {
    let reply = match serde_json::to_vec(&answer) {
        Ok(body) => (200, body),
        Err(_) => error(ErrorCode::Internal, "answer does not serialize"),
    };
    let written = send(stream, &reply, timeout) && reply.0 == 200;
    if let Some(turn) = answer.turn {
        let mut lanes = lock(&shared.lanes);
        lanes.handed(owner, &turn, written);
        if !written {
            shared.appended.notify_all();
        }
    }
}

/// The `200` answer of `turn`'s `events` in `state`, as many from the first as fit
/// [`MAX_BODY`], and whether it holds the turn's last event, `end` or `dropped`; `500` when the
/// first does not fit alone.
fn page_reply(
    turn: &str,
    (state, mut events): (TurnState, Vec<TurnEvent>),
) -> Result<(Reply, bool), Reply> {
    let unserializable = || error(ErrorCode::Internal, "answer does not serialize");
    let mut page = TurnEventsPage {
        turn: turn.to_owned(),
        state,
        events: Vec::new(),
    };
    let mut size = serde_json::to_vec(&page)
        .map_err(|_| unserializable())?
        .len();
    let mut fit = 0;
    for (n, event) in events.iter().enumerate() {
        let comma = usize::from(n > 0);
        size += serde_json::to_vec(event)
            .map_err(|_| unserializable())?
            .len()
            + comma;
        if size > MAX_BODY {
            break;
        }
        fit += 1;
    }
    if fit == 0 && !events.is_empty() {
        return Err(error(ErrorCode::Internal, "an event is over 512 KiB"));
    }
    events.truncate(fit);
    let ends = events
        .last()
        .is_some_and(|last| matches!(last.r#type, TurnEventType::End | TurnEventType::Dropped));
    page.events = events;
    Ok((
        (
            200,
            serde_json::to_vec(&page).map_err(|_| unserializable())?,
        ),
        ends,
    ))
}

/// The C6 entry of `raw` and its serialized length: its message, or its skip when the message
/// does not fit an answer of `base` bytes alone.
fn raw_entry(raw: Raw, base: usize) -> serde_json::Result<(Result<RawMessage, RawSkipped>, usize)> {
    let len = raw.message.len() as u64;
    let message = raw_message(raw);
    let bytes = serde_json::to_vec(&message)?.len();
    if base + bytes <= MAX_BODY {
        return Ok((Ok(message), bytes));
    }
    let skip = RawSkipped {
        session_id: message.session_id,
        session_key: message.session_key,
        seq: message.seq,
        ts: message.ts,
        len,
    };
    let bytes = serde_json::to_vec(&skip)?.len();
    Ok((Err(skip), bytes))
}

/// The C6 message of the journal's raw message `raw`.
fn raw_message(raw: Raw) -> RawMessage {
    RawMessage {
        session_id: raw.session.to_string(),
        session_key: Some(raw.key),
        seq: Some(raw.seq),
        #[allow(clippy::cast_precision_loss)]
        ts: raw.at.map(|at| at as f64),
        role: raw.role.as_str().to_owned(),
        content: raw.content,
        message: Some(raw.message),
    }
}

/// Writes `reply` within `timeout`; false when the write fails, a client gone.
fn send(mut stream: &UnixStream, (status, body): &Reply, timeout: Duration) -> bool {
    stream.set_write_timeout(Some(timeout)).is_ok()
        && stream.write_all(&response(*status, body)).is_ok()
}

/// An event of `r#type` at `seq` without payload.
fn event(seq: u64, r#type: TurnEventType) -> TurnEvent {
    TurnEvent {
        seq,
        r#type,
        text: None,
        message_id: None,
        outcome: None,
        line: None,
        signals: None,
        card: None,
    }
}

/// The C8 record value of `delivery`.
fn recorded(delivery: Delivery) -> InboxDeliveryDelivery {
    match delivery {
        Delivery::Sent => InboxDeliveryDelivery::Sent,
        Delivery::SendFailed => InboxDeliveryDelivery::SendFailed,
        Delivery::Silent => InboxDeliveryDelivery::Silent,
        Delivery::SilentDone => InboxDeliveryDelivery::SilentDone,
        Delivery::NoAnswer => InboxDeliveryDelivery::NoAnswer,
    }
}

/// The end of the lane's last ended turn.
fn last_end(lane: &Lane) -> Option<f64> {
    lane.last_turn().and_then(|report| report.ended)
}

/// The report of `turn` ended with `ending` at `ended`; its line passes [`user_facing`].
fn ended_report(turn: TurnId, ending: &Ending, ended: f64) -> TurnReport {
    TurnReport {
        turn,
        state: TurnState::Ended,
        outcome: Some(ending.outcome),
        ended: Some(ended),
        line: ending.line.as_deref().map(user_facing),
        signals: ending.signals.clone(),
        resets_at: ending.resets_at,
        tools_ran: ending.tools_ran,
        delivery: None,
    }
}

fn bare_report(turn: TurnId, state: TurnState) -> TurnReport {
    TurnReport {
        turn,
        state,
        outcome: None,
        ended: None,
        line: None,
        signals: None,
        resets_at: None,
        tools_ran: None,
        delivery: None,
    }
}

fn lock(lanes: &Mutex<Lanes>) -> MutexGuard<'_, Lanes> {
    lanes.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `text` matches C6 `InjectRequest.event_id`: `^[a-zA-Z0-9:_-]{1,96}$`.
fn is_event_id(text: &str) -> bool {
    (1..=96).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-'))
}

/// Whether `text` matches C6 `JobId`: `^[a-zA-Z0-9_-]{1,64}$`.
fn is_job_id(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// Whether `text` matches C6 `CorePromptId`: `^[a-z][a-z0-9_]{0,63}$`.
fn is_prompt_id(text: &str) -> bool {
    text.len() <= 64
        && text.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Whether `text` matches C6 `TurnId`: `^[a-zA-Z0-9:._-]{1,128}$`.
fn is_turn_id(text: &str) -> bool {
    (1..=128).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'.' | b'_' | b'-'))
}

/// The method of a request line `POST /v1/<name> HTTP/1.1`.
fn method(line: &str) -> Result<Method, Reply> {
    let mut parts = line.split(' ');
    let (Some(verb), Some(target), Some("HTTP/1.1"), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(error(ErrorCode::BadRequest, "malformed request line"));
    };
    if verb.is_empty() || target.is_empty() {
        return Err(error(ErrorCode::BadRequest, "malformed request line"));
    }
    let method = match target.strip_prefix("/v1/").filter(|_| verb == "POST") {
        Some("answer_detached") => Method::AnswerDetached,
        Some("core_prompts") => Method::CorePrompt(PromptMethod::List),
        Some("core_prompt") => Method::CorePrompt(PromptMethod::History),
        Some("core_prompt_set") => Method::CorePrompt(PromptMethod::Set),
        Some("core_prompt_restore") => Method::CorePrompt(PromptMethod::Restore),
        Some("core_prompt_decide") => Method::CorePrompt(PromptMethod::Decide),
        Some("day_summary") => Method::DaySummary,
        Some("detached_turn") => Method::DetachedTurn,
        Some("draft_bug_report") => Method::DraftBugReport,
        Some("inbox_turns") => Method::InboxTurns,
        Some("inject") => Method::Inject,
        Some("interrupt") => Method::Interrupt,
        Some("is_idle") => Method::IsIdle,
        Some("job_results") => Method::JobResults,
        Some("jobs_done") => Method::JobsDone,
        Some("raw_sessions") => Method::RawSessions,
        Some("report_delivery") => Method::ReportDelivery,
        Some("rerun_detached") => Method::RerunDetached,
        Some("set_route") => Method::SetRoute,
        Some("status") => Method::Status,
        Some("steer_turn") => Method::SteerTurn,
        Some("submit_turn") => Method::SubmitTurn,
        Some("turn_events") => Method::TurnEvents,
        _ => {
            return Err(error(ErrorCode::NotFound, "no such method or path"));
        }
    };
    Ok(method)
}

/// The answer to a request that could not be read: `413` for a head over its limit, `400`
/// for a malformed one, none for a timeout, a failure or the end of the stream.
fn refusal(e: &gateway::Error) -> Option<Reply> {
    match e {
        gateway::Error::Malformed(Malformed::HeadTooLarge) => {
            Some(error(ErrorCode::TooLarge, "headers over 8 KiB"))
        }
        gateway::Error::Malformed(what) => Some(error(ErrorCode::BadRequest, &what.to_string())),
        _ => None,
    }
}

fn invalid_body() -> Reply {
    error(
        ErrorCode::BadRequest,
        "body is not valid for the method input",
    )
}

/// The status and C6 `Error` body of `code`.
fn error(code: ErrorCode, message: &str) -> Reply {
    let status = match code {
        ErrorCode::BadRequest => 400,
        ErrorCode::Forbidden => 403,
        ErrorCode::NotFound => 404,
        ErrorCode::TooLarge => 413,
        ErrorCode::Internal => 500,
        ErrorCode::Stopping => 503,
    };
    let body = WireError {
        code,
        message: message.to_owned(),
    };
    // Two string fields always serialize.
    (status, serde_json::to_vec(&body).unwrap_or_default())
}

fn response(status: u16, body: &[u8]) -> Vec<u8> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Content Too Large",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    let mut out = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

/// Seconds since the unix epoch; a clock set before it reads 0.
fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}
