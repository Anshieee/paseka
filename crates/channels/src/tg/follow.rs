// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! The readers of submitted turns (ADR-0034): one `follow` thread per chat reads each turn's
//! C6 `turn_events` in the order the turns were accepted and renders them through the
//! [`Outbox`]. A queued turn the draining engine hands back unstarted goes back to the engine
//! thread, which holds it and submits it again (ADR-0033, amendment of 2026-12-06).

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::io;
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use paseka_civil::{Zone, days_from_civil};
use paseka_contracts::config::Language;
use paseka_contracts::generated::c6::{ProviderSignals, TurnEventsRequest, TurnOutcome, TurnState};

use super::link::Back;
use super::outbound::{Closed, Outbox};
use super::provider::{self, FailureReply};
use super::signals::{refusal_line, switch_line};
use crate::c6::{self, Event, session_key};
use crate::ingress::Turn;
use crate::render::is_intentional_silence;
use crate::uds::Cancel;

/// The answer of a model that gave no visible text after its retries.
pub(super) const EMPTY_SENTINEL: &str = "(empty)";

/// What the owner sees instead of the `(empty)` answer of a model that gave no visible text.
pub const EMPTY_ANSWER: &str = "⚠️ The model returned no response after processing tool results. \
     This can happen with some models — try again or rephrase your question.";

/// The engine's failure line names the C4G class after this prefix (`Ended::Gateway`).
const GATEWAY_ERROR: &str = "gateway error ";
/// What precedes the reset time in the engine's quota line.
const NEAREST_RESET: &str = "; nearest reset ";
/// The Russian of the quota text with its reset time at `{time}`, a locale file.
pub const QUOTA_RESET_RU: &str = include_str!("quota_reset.ru.txt");
/// The Russian of the quota text without a reset time, a locale file.
pub const QUOTA_RU: &str = include_str!("quota.ru.txt");
/// The classes of a transient gateway error, which the engine resends before it gives up.
const TRANSIENT_CLASSES: &[&str] = &["unavailable", "overloaded"];
/// How the message of qb's own busy `overloaded` starts (qb's `GATEWAY_BUSY`), as opposed to a
/// vendor's overload.
const GATEWAY_BUSY: &str = "qb gateway busy, not the vendor";
/// The classes of a gateway whose route has no usable login: a refused login, or `no_route`
/// when qb has marked every login of the route dead.
const AUTH_CLASSES: &[&str] = &["auth", "no_route"];

/// A turn as the engine thread submitted it, which it takes again when the engine hands the
/// turn back unstarted.
pub(super) struct Submitted {
    /// The owner's turn; its answers reply to its message.
    pub(super) turn: Turn,
    /// Whether the submission started a new session of the key (`/new` ran before it).
    pub(super) fresh: bool,
    /// When the turn first reached the engine thread: held work keeps this order.
    pub(super) arrived: Instant,
}

/// A turn the engine accepted as `id`.
struct Followed {
    id: String,
    submitted: Submitted,
}

impl Followed {
    /// The message its answers reply to.
    fn reply_to(&self) -> Option<i64> {
        self.submitted.turn.message_id
    }
}

/// The `follow` thread of each chat that submitted a turn.
pub(super) struct Followers {
    client: c6::Client,
    outbox: Outbox,
    language: Language,
    zone: Zone,
    back: Back,
    chats: HashMap<i64, Reader>,
}

struct Reader {
    turns: mpsc::Sender<Followed>,
    cancel: Cancel,
    thread: JoinHandle<()>,
}

impl Followers {
    /// Readers over `client` that render through `outbox` with the failure replies in
    /// `language`, the reset time of an exhausted quota in `zone`, and hand a turn the engine
    /// handed back to the engine thread through `back`.
    pub(super) fn new(
        client: c6::Client,
        outbox: Outbox,
        language: Language,
        zone: Zone,
        back: Back,
    ) -> Self {
        Self {
            client,
            outbox,
            language,
            zone,
            back,
            chats: HashMap::new(),
        }
    }

    /// Queues `submitted`, which the engine accepted as turn `id`, for its chat's reader.
    ///
    /// # Errors
    /// The chat's reader thread could not be spawned.
    pub(super) fn follow(&mut self, id: String, submitted: Submitted) -> io::Result<()> {
        let chat_id = submitted.turn.chat_id;
        let reader = match self.chats.entry(chat_id) {
            Entry::Occupied(reader) => reader.into_mut(),
            Entry::Vacant(slot) => {
                let (turns, inbox) = mpsc::channel();
                let cancel = Cancel::new();
                let mut follow = Follow {
                    client: self.client.clone(),
                    outbox: self.outbox.clone(),
                    cancel: cancel.clone(),
                    language: self.language,
                    zone: self.zone.clone(),
                    back: self.back.clone(),
                    chat_id,
                };
                let thread = thread::Builder::new()
                    .name("follow".into())
                    .spawn(move || follow.run(&inbox))?;
                slot.insert(Reader {
                    turns,
                    cancel,
                    thread,
                })
            }
        };
        // A reader ends early only when the delivery threads are gone: nothing could be shown.
        let _ = reader.turns.send(Followed { id, submitted });
        Ok(())
    }

    /// Ends every reader at once, a held `turn_events` included, and waits for the threads;
    /// turns not read to their end stay unread.
    pub(super) fn stop(self) {
        for reader in self.chats.values() {
            reader.cancel.cancel();
        }
        for (chat_id, reader) in self.chats {
            drop(reader.turns);
            if reader.thread.join().is_err() {
                eprintln!("paseka-tg: reader of chat {chat_id} ended abnormally");
            }
        }
    }
}

struct Follow {
    client: c6::Client,
    outbox: Outbox,
    cancel: Cancel,
    language: Language,
    zone: Zone,
    back: Back,
    chat_id: i64,
}

/// What the owner was shown of the turn being read.
#[derive(Default)]
struct Shown {
    /// The typing indicator runs.
    typing: bool,
    /// The reply to an empty final, held until the turn's end tells whether a refusal replaces
    /// it.
    empty: Option<String>,
}

/// How reading one turn ended.
pub(super) enum Read {
    /// `end`, `dropped`, `detached`, or no more events.
    Done,
    /// The engine went away or the turn is gone from it.
    Lost,
    /// The draining engine handed the queued turn back unstarted ([`c6::Error::stopping`]).
    HandedBack,
    /// The reader was cancelled or the delivery threads are gone.
    Stopped,
}

impl Follow {
    fn run(&mut self, inbox: &Receiver<Followed>) {
        for followed in inbox {
            let mut shown = Shown::default();
            let read = self.read(&followed, &mut shown);
            let ended = if shown.typing {
                self.outbox.turn_ended(self.chat_id)
            } else {
                Ok(())
            };
            // A turn read without its `end` still answers its empty final.
            let emptied = self.show_empty(followed.reply_to(), &mut shown);
            let stopped = matches!(read, Read::Stopped);
            let noticed = match read {
                Read::Lost => self.reply(
                    followed.reply_to(),
                    FailureReply::EngineUnreachable.text(self.language),
                ),
                Read::HandedBack => self.hand_back(followed),
                Read::Done | Read::Stopped => Ok(()),
            };
            if stopped || ended.and(emptied).and(noticed).is_err() {
                return;
            }
        }
    }

    /// Reads the events of `followed` to the turn's end, noting in `shown` what the owner saw.
    fn read(&self, followed: &Followed, shown: &mut Shown) -> Read {
        read_turn(
            &self.client,
            &self.cancel,
            self.chat_id,
            &followed.id,
            |event| self.render(event, followed.reply_to(), shown),
        )
    }

    /// Hands `followed`, which the engine handed back unstarted, to the engine thread, which
    /// holds it and submits it again; once that thread takes no more work, at the channel's
    /// stop, the owner gets the restarting reply instead.
    fn hand_back(&self, followed: Followed) -> Result<(), Closed> {
        let reply_to = followed.reply_to();
        if self.back.send(followed.submitted) {
            return Ok(());
        }
        eprintln!(
            "paseka-tg: turn {} of chat {} handed back by the engine given up: the channel is \
             stopping",
            followed.id, self.chat_id
        );
        self.reply(reply_to, FailureReply::EngineRestarting.text(self.language))
    }

    /// Shows one event to the owner; true when it ends the turn.
    fn render(
        &self,
        event: &Event,
        reply_to: Option<i64>,
        shown: &mut Shown,
    ) -> Result<bool, Closed> {
        match event {
            Event::Start => {
                self.outbox.turn_started(self.chat_id)?;
                shown.typing = true;
                Ok(false)
            }
            // The owner gets only the turn's final text; typing shows the work before it.
            Event::Interim(_) => Ok(false),
            Event::Reaction { message_id, emoji } => {
                self.outbox
                    .react(self.chat_id, *message_id, emoji.as_str())?;
                Ok(false)
            }
            Event::Final(text) => {
                self.stop_typing(shown)?;
                if is_intentional_silence(text) {
                    return Ok(false);
                }
                let answer = if text == EMPTY_SENTINEL {
                    EMPTY_ANSWER
                } else if provider::looks_like_error(text) {
                    provider::reply(text).text(self.language)
                } else {
                    text
                };
                if text == EMPTY_SENTINEL || text.trim().is_empty() {
                    shown.empty = Some(answer.to_owned());
                } else {
                    self.reply(reply_to, answer)?;
                }
                Ok(false)
            }
            Event::End {
                outcome,
                line,
                signals,
            } => {
                self.stop_typing(shown)?;
                self.end(*outcome, line.as_deref(), signals.as_ref(), reply_to, shown)?;
                Ok(true)
            }
            Event::Dropped => {
                self.stop_typing(shown)?;
                Ok(true)
            }
            Event::Detached { text, .. } => {
                self.stop_typing(shown)?;
                self.show_empty(reply_to, shown)?;
                self.reply(reply_to, text.as_str())?;
                Ok(true)
            }
        }
    }

    /// Shows the turn's end: a refusal's line in place of the reply to an empty final, else
    /// that reply; then the outcome's text, and last the line of a model switch.
    fn end(
        &self,
        outcome: TurnOutcome,
        line: Option<&str>,
        signals: Option<&ProviderSignals>,
        reply_to: Option<i64>,
        shown: &mut Shown,
    ) -> Result<(), Closed> {
        if let Some(refusal) = signals.and_then(|s| s.refusal.as_ref()) {
            shown.empty = None;
            self.reply(reply_to, refusal_line(refusal, self.language))?;
        } else {
            self.show_empty(reply_to, shown)?;
        }
        if let Some(text) = outcome_text(outcome, line, self.language, &self.zone) {
            self.reply(reply_to, text)?;
        }
        if let Some(switch) = signals.and_then(|s| s.model_switch.as_ref()) {
            self.reply(reply_to, switch_line(switch, self.language))?;
        }
        Ok(())
    }

    /// Sends the held reply to the turn's empty final, if any.
    fn show_empty(&self, reply_to: Option<i64>, shown: &mut Shown) -> Result<(), Closed> {
        if let Some(text) = shown.empty.take() {
            self.reply(reply_to, text)?;
        }
        Ok(())
    }

    fn stop_typing(&self, shown: &mut Shown) -> Result<(), Closed> {
        if std::mem::take(&mut shown.typing) {
            self.outbox.turn_ended(self.chat_id)?;
        }
        Ok(())
    }

    fn reply(&self, reply_to: Option<i64>, text: impl Into<String>) -> Result<(), Closed> {
        self.outbox.deliver(self.chat_id, reply_to, text)
    }
}

/// Reads the events of `turn` of the session of `chat_id` in order and hands each to `each`,
/// which says whether it ends the turn, until the turn's end or a failure.
pub(super) fn read_turn(
    client: &c6::Client,
    cancel: &Cancel,
    chat_id: i64,
    turn: &str,
    mut each: impl FnMut(&Event) -> Result<bool, Closed>,
) -> Read {
    let mut after = 0;
    loop {
        let request = TurnEventsRequest {
            session: session_key(chat_id),
            turn: turn.to_owned(),
            after,
        };
        let page = match client.turn_events(&request, cancel) {
            Ok(page) => page,
            // ADR-0031 section 2: a caller that bounds its wait calls again.
            Err(c6::Error::Timeout) => continue,
            Err(c6::Error::Cancelled) => return Read::Stopped,
            Err(e) if e.stopping() => return Read::HandedBack,
            Err(e) => {
                eprintln!("paseka-tg: reading turn {turn} of chat {chat_id} failed: {e}");
                return Read::Lost;
            }
        };
        if page.events.is_empty() {
            match page.state {
                TurnState::Unknown => {
                    eprintln!("paseka-tg: turn {turn} of chat {chat_id} is unknown to the engine");
                    return Read::Lost;
                }
                TurnState::Ended | TurnState::Dropped => return Read::Done,
                TurnState::Queued | TurnState::Running => continue,
            }
        }
        for event in &page.events {
            after += 1;
            match each(event) {
                Ok(false) => {}
                Ok(true) => return Read::Done,
                Err(Closed) => return Read::Stopped,
            }
        }
    }
}

/// The owner's text for how a turn ended, the reference's normalisation of an empty answer:
/// the quota text of the quota line with its reset time in `zone`, the failure texts for
/// `failed` and `context_exhausted`, both in `language`, nothing for the outcomes whose answer
/// is `final`, for `interrupted` and for `lost`, which only a detached turn's card carries.
fn outcome_text(
    outcome: TurnOutcome,
    line: Option<&str>,
    language: Language,
    zone: &Zone,
) -> Option<String> {
    match outcome {
        TurnOutcome::QuotaExhausted => line.map(|line| quota_text(line, language, zone)),
        TurnOutcome::Failed | TurnOutcome::ContextExhausted => {
            line.map(|line| failure_text(line, language).to_owned())
        }
        TurnOutcome::Completed
        | TurnOutcome::MaxSteps
        | TurnOutcome::Halted
        | TurnOutcome::Interrupted
        | TurnOutcome::Lost => None,
    }
}

/// The owner's text of the engine's quota line (`quota exhausted on route <route>; nearest
/// reset <YYYY-MM-DD HH:MM:SS> UTC`, `Ended::QuotaExhausted`) in `language`: without the
/// route, with the reset time in the owner's `zone`, or the text without a time when the line
/// gives none.
fn quota_text(line: &str, language: Language, zone: &Zone) -> String {
    let Some(reset) = quota_reset(line) else {
        return match language {
            Language::Ru => QUOTA_RU.trim_end().to_owned(),
            Language::En => "⏳ The model's usage limit is used up, and the gateway did not say \
                             when it resets. Please try again later."
                .to_owned(),
        };
    };
    let time = zone.local(reset).dmy_hm();
    match language {
        Language::Ru => QUOTA_RESET_RU.trim_end().replace("{time}", &time),
        Language::En => format!(
            "⏳ The model's usage limit is used up. It resets at {time} (your time); please \
             write again after that."
        ),
    }
}

/// The Unix time of the reset in the engine's quota line: the `YYYY-MM-DD HH:MM:SS UTC` after
/// [`NEAREST_RESET`].
fn quota_reset(line: &str) -> Option<i64> {
    let (_, rest) = line.split_once(NEAREST_RESET)?;
    let (date, rest) = rest.split_once(' ')?;
    let (time, rest) = rest.split_once(' ')?;
    if !rest.starts_with("UTC") {
        return None;
    }
    let numbers = |text: &str, sep: char| -> Option<[i64; 3]> {
        let mut parts = text.split(sep).map(str::parse::<i64>);
        let parsed = [
            parts.next()?.ok()?,
            parts.next()?.ok()?,
            parts.next()?.ok()?,
        ];
        parts.next().is_none().then_some(parsed)
    };
    let [year, month, day] = numbers(date, '-')?;
    let [hour, minute, second] = numbers(time, ':')?;
    let valid = (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && (0..24).contains(&hour)
        && (0..60).contains(&minute)
        && (0..60).contains(&second);
    valid.then(|| days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second)
}

/// Whether `line` names one of `classes` as its gateway class: `gateway error <class>:`.
fn gateway_class(line: &str, classes: &[&str]) -> bool {
    line.split(GATEWAY_ERROR).skip(1).any(|rest| {
        classes.iter().any(|class| {
            rest.strip_prefix(class)
                .is_some_and(|after| after.starts_with(':'))
        })
    })
}

/// Whether `line` is qb's own busy answer: `gateway error overloaded: ` and [`GATEWAY_BUSY`].
fn gateway_busy(line: &str) -> bool {
    line.split(GATEWAY_ERROR).skip(1).any(|rest| {
        rest.strip_prefix("overloaded: ")
            .is_some_and(|message| message.starts_with(GATEWAY_BUSY))
    })
}

/// The failed-run branch of the reference's empty-answer normalisation over the turn's line,
/// with no raw line in the chat: qb's busy answer gives the busy-gateway reply, another
/// transient gateway error the transient reply, the gateway's `auth` and `no_route` classes the
/// auth reply, and a line no other branch takes its provider category reply; those replies are
/// in `language`.
fn failure_text(error: &str, language: Language) -> &'static str {
    let lower = error.to_lowercase();
    if lower.contains("session storage") {
        return if lower.contains("disk") {
            "⚠️ Session storage was temporarily unavailable, so this turn was stopped to protect \
             your conversation history. Please check available disk space, then send your \
             message again."
        } else {
            "⚠️ Session storage was temporarily unavailable, so this turn was stopped to protect \
             your conversation history. Your message should already be saved — please send it \
             again in a moment."
        };
    }
    if gateway_busy(&lower) {
        return FailureReply::GatewayBusy.text(language);
    }
    if gateway_class(&lower, TRANSIENT_CLASSES) {
        return FailureReply::Transient.text(language);
    }
    // The class is the gateway's own verdict; a login error naming a token must not read as
    // a context overflow below.
    if gateway_class(&lower, AUTH_CLASSES) {
        return FailureReply::Auth.text(language);
    }
    let context = [
        "context",
        "token",
        "too large",
        "too long",
        "exceed",
        "payload",
    ];
    if context.iter().any(|p| lower.contains(p)) {
        return "⚠️ Session too large for the model's context window.\n\
                Use /compact to compress the conversation, or /reset to start fresh.";
    }
    provider::reply(error).text(language)
}
