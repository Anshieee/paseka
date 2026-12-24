// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! The tool loop: one model turn on the qb gateway, the tool calls it makes run through the
//! policy chain, their results sent back, until the model stops, a policy halts the turn after
//! a tool batch or the step limit asks for a summary. Every request is built only from the
//! loop's inputs, so a replayed conversation sends the same bytes.

mod command;
mod dispatch;
pub(crate) mod empty;
pub mod steer;
pub(crate) mod summary;
pub(crate) mod think;

use std::borrow::{Borrow, Cow};
use std::fmt;
use std::path::Path;
use std::time::{Duration, Instant};

use paseka_contracts::generated::c4g::{
    Block, BlockType, CacheMode, Effort, Error as GatewayError, ErrorClass, Message, Role,
    RouteInfo, StopReason, StreamEvent, Tool, ToolCall, TurnRequest, Usage,
};
use paseka_contracts::generated::c6::TurnOutcome;

use crate::compress::{self, Compaction, Compression, MAX_COMPRESSION_ATTEMPTS};
use crate::events::ErrorKind;
use crate::gateway::{Client, Error, Turn};
use crate::images;
use crate::jobs::OwnerBudget;
use crate::policy::{Chain, Origin, StopDecision};
use crate::tools::{
    Context, Interrupt, Output, Registry, VIEW_IMAGE, py_strip, squeeze, thousands,
};
use crate::trace::{self, Break, Trace};
use empty::{EMPTY_REPLY, EMPTY_TOOL_RESPONSE_NUDGE, Guard, Recovery};
use steer::Steers;

pub use dispatch::DEFAULT_CONCURRENT_TOOL_TIMEOUT;

/// Most resends of one step after transient gateway errors: `overloaded`, and `unavailable`
/// such as a vendor stream that broke mid-answer (the reference's `api_max_retries`).
pub const MAX_STEP_RETRIES: u32 = 3;
/// First wait before a step is resent after a transient error without `retry_after`.
const TRANSIENT_BACKOFF_BASE_SECS: f64 = 2.0;
/// How the message of an `overloaded` error from qb itself starts (qb's `GATEWAY_BUSY`), as
/// opposed to a vendor's overload.
const GATEWAY_BUSY: &str = "qb gateway busy, not the vendor";
/// Most nudges in a row after replies that stopped for tool use without a call.
const MAX_DROPPED_TOOL_CALL_RETRIES: u32 = 3;
/// The user message sent after a reply that stopped for tool use without a call.
pub(crate) const DROPPED_TOOL_CALL_NUDGE: &str = "Your previous turn indicated a tool call but none was included. Do not narrate a plan or restate intent — issue the actual tool call now to continue the task.";
/// Default step limit of one turn.
pub const DEFAULT_MAX_STEPS: usize = 200;
/// Wait before the step a compaction after `context_too_long` retries.
pub const COMPRESSION_RETRY_WAIT: Duration = Duration::from_secs(2);

/// The fields every turn request of a loop shares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    /// Route alias configured in qb.
    pub route: String,
    /// System prompt.
    pub system: Option<String>,
    /// Upper bound of output tokens per model turn.
    pub max_tokens: u64,
    /// Reasoning effort.
    pub effort: Option<Effort>,
    /// Opaque session id passed to qb.
    pub session_key: Option<String>,
    /// Prompt cache mode of every request of the turn; `None` sends none.
    pub cache: Option<CacheMode>,
}

/// Waits between retries; tests inject one that records instead of sleeping.
pub trait Sleeper {
    /// Blocks the loop for `duration`, or until `interrupt` fires.
    fn sleep(&mut self, duration: Duration, interrupt: &Interrupt);
}

/// A [`Sleeper`] that blocks the calling thread until the wait ends or the interrupt fires.
#[derive(Debug, Clone, Copy, Default)]
pub struct ThreadSleeper;

impl Sleeper for ThreadSleeper {
    fn sleep(&mut self, duration: Duration, interrupt: &Interrupt) {
        interrupt.sleep(duration);
    }
}

/// What the gateway reported for one step, from its last attempt.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// `request_id` of the step's request.
    pub request_id: String,
    /// The last `route` event.
    pub route: Option<RouteInfo>,
    /// The last `usage` event.
    pub usage: Option<Usage>,
    /// The model the vendor says answered, from the `stop` event; it may differ from the
    /// `route` event's model.
    pub model: Option<String>,
    /// The vendor's category of a `refusal` stop.
    pub refusal_category: Option<String>,
}

impl Step {
    pub(crate) fn new(request_id: String) -> Self {
        Self {
            request_id,
            route: None,
            usage: None,
            model: None,
            refusal_category: None,
        }
    }
}

/// How a loop ended.
#[derive(Debug)]
pub enum Ended {
    /// The model stopped for this reason without tool calls and no policy continued; an
    /// empty reply the retries did not mend leaves an `(empty)` answer.
    Stopped(StopReason),
    /// The step limit was reached; the last message is the summary or the text standing for a
    /// summary that failed.
    MaxSteps,
    /// A policy ended the turn after a tool batch; the last message is its answer.
    Halted,
    /// The interrupt handle fired.
    Interrupted,
    /// The gateway answered `context_too_long` and compaction could not make the step fit.
    ContextExhausted {
        /// One line saying why.
        line: String,
        /// The gateway's error.
        error: GatewayError,
    },
    /// Every login of the route is out of quota.
    QuotaExhausted {
        /// One line naming the route and the nearest reset in UTC.
        line: String,
        /// The gateway's error.
        error: GatewayError,
    },
    /// Another gateway error class, or a transient one past [`MAX_STEP_RETRIES`].
    Gateway(GatewayError),
    /// The connection failed, timed out, broke the wire format or was cut.
    Transport(Error),
    /// A step's request did not end in a user message, so it was not sent; one line naming
    /// the step.
    Unsendable(String),
}

impl fmt::Display for Ended {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped(reason) => write!(f, "the model stopped: {}", reason.as_str()),
            Self::MaxSteps => write!(f, "the turn reached its step limit"),
            Self::Halted => write!(f, "a policy halted the turn"),
            Self::Interrupted => write!(f, "the turn was interrupted"),
            Self::ContextExhausted { line, .. }
            | Self::QuotaExhausted { line, .. }
            | Self::Unsendable(line) => write!(f, "{line}"),
            Self::Gateway(error) => write!(
                f,
                "gateway error {}: {}",
                error.class.as_str(),
                error.message.as_deref().unwrap_or("no message")
            ),
            Self::Transport(error) => write!(f, "{error}"),
        }
    }
}

/// The result of [`Agent::run`].
#[derive(Debug)]
pub struct Outcome {
    /// Messages appended to the conversation, in order.
    pub messages: Vec<Message>,
    /// One entry per step that sent a request.
    pub steps: Vec<Step>,
    /// How the loop ended.
    pub ended: Ended,
    /// The live set of the turn's last compaction, if one ran.
    pub compacted: Option<Compacted>,
}

/// The live set a compaction inside a turn left.
#[derive(Debug, Clone, PartialEq)]
pub struct Compacted {
    /// The messages that replaced the history, the input and the turn's first
    /// [`Compacted::after`] messages.
    pub live: Vec<Message>,
    /// How many of [`Outcome::messages`] came before the compaction; the rest follow
    /// [`Compacted::live`].
    pub after: usize,
    /// The rough tokens [`Compacted::live`] must reach before the session's next proactive
    /// prune, 0 when the last rewrite was a compaction
    /// ([`Compressor::prune_rearm`](crate::compress::Compressor::prune_rearm)).
    pub prune_rearm: u64,
}

impl Outcome {
    /// The turn's C6 outcome.
    pub fn turn_outcome(&self) -> TurnOutcome {
        match &self.ended {
            Ended::Stopped(_) => TurnOutcome::Completed,
            Ended::MaxSteps => TurnOutcome::MaxSteps,
            Ended::Halted => TurnOutcome::Halted,
            Ended::Interrupted => TurnOutcome::Interrupted,
            Ended::ContextExhausted { .. } => TurnOutcome::ContextExhausted,
            Ended::QuotaExhausted { .. } => TurnOutcome::QuotaExhausted,
            Ended::Gateway(_) | Ended::Transport(_) | Ended::Unsendable(_) => TurnOutcome::Failed,
        }
    }

    /// The answer of a turn that ended `completed`, `max_steps` or `halted`: the text of its last
    /// message when the assistant wrote it, else empty; none for the other ends.
    pub fn answer(&self) -> Option<String> {
        matches!(
            self.ended,
            Ended::Stopped(_) | Ended::MaxSteps | Ended::Halted
        )
        .then(|| {
            self.messages
                .last()
                .filter(|m| m.role == Role::Assistant)
                .map(text)
                .unwrap_or_default()
        })
    }

    /// The one line of a turn that ended without an answer; none for one with an answer.
    pub fn line(&self) -> Option<String> {
        match &self.ended {
            Ended::Stopped(_) | Ended::MaxSteps | Ended::Halted => None,
            Ended::ContextExhausted { line, .. } | Ended::QuotaExhausted { line, .. } => {
                Some(line.clone())
            }
            ended => Some(format!("paseka-engine: {ended}")),
        }
    }

    /// Whether a step of the turn ran tool calls: a kept message carries their results.
    pub fn tools_ran(&self) -> bool {
        self.messages
            .iter()
            .flat_map(|m| &m.content)
            .any(|b| b.r#type == BlockType::ToolResult)
    }
}

/// The pieces a loop runs with.
pub struct Agent<'a> {
    /// The qb gateway.
    pub client: &'a Client,
    /// Tools the model may call.
    pub tools: &'a Registry,
    /// Policies around tool calls and turn ends.
    pub chain: &'a mut Chain,
    /// Working directory of the tool calls.
    pub cwd: &'a Path,
    /// Fields every request shares.
    pub template: &'a Template,
    /// Deadline of one parallel segment of tool calls; `None` waits for every call.
    pub batch_timeout: Option<Duration>,
    /// How long one tool call may keep the turn waiting, set for the top-level owner turns of
    /// `serve` (ADR-0102); `None` waits for every call.
    pub owner_budget: Option<OwnerBudget<'a>>,
    /// Whether two empty replies with zero output tokens from one route end the retries early.
    pub empty_guard: bool,
    /// Who sent the turn's input and where, as the policies scope on it.
    pub origin: Origin,
    /// Compaction before a step and after `context_too_long`; `None` never compacts.
    pub compaction: Option<Compaction<'a>>,
    /// The context the caller sent with the turn's input, before the chain's turn context.
    pub context: Option<&'a str>,
    /// Blocks attached after the turn's input in every request and never kept in the outcome:
    /// the owner's images ([`crate::images::blocks`]). The first turn takes them, so no second
    /// copy waits beside its request.
    pub images: Vec<Block>,
    /// Takes the interim text of each assistant message with tool calls before its calls run.
    pub interim: Option<&'a mut (dyn FnMut(&str) + 'a)>,
    /// The debug trace of the turn (ADR-0092); `None` writes nothing.
    pub trace: Option<&'a Trace>,
    /// The steers the server queues for the turn (ADR-0140 section 6); `None` takes none.
    pub steers: Option<&'a Steers>,
}

/// The assistant message of one step, its tool calls and its stop reason.
pub(crate) struct Reply {
    pub(crate) message: Message,
    calls: Vec<ToolCall>,
    reason: StopReason,
}

/// Where a message of the turn stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// It stays in the conversation.
    Kept,
    /// A thinking-only reply that counts toward the prefill limit; no request sends it.
    Prefill,
    /// The `(empty)` stand-in of a reply to tool results, a reply that stopped for tool use
    /// without a call, or the nudge after either.
    Nudge,
}

/// The messages of the turn so far; of those after the history, the turn keeps the
/// [`Kind::Kept`] ones and the requests send all but the [`Kind::Prefill`] ones, then the tail.
/// A compaction makes its live set the history.
struct Live {
    request: TurnRequest,
    history: usize,
    kinds: Vec<Kind>,
    input: Option<Input>,
    /// The turn context as one user message, sent after the messages of every request and
    /// never kept.
    tail: Option<Message>,
    /// The kept messages of the turn before its last compaction.
    earlier: Vec<Message>,
    compacted: bool,
    /// The proactive prune wait of the last compacted set, 0 after a compaction.
    prune_rearm: u64,
    /// Set once the vendor refused a thinking block's signature: the requests of the rest of
    /// the turn leave every thinking block out.
    unsigned: bool,
    /// Whether the turn came with images, also once a compaction dropped the message that
    /// carried them.
    images: bool,
    /// The owner's images the history points to, by the ids of their labels (ADR-0184).
    image_ids: images::Ids,
    /// The text blocks of the history the labels changed, as they were.
    labelled: Vec<images::Original>,
}

/// The turn's input when the request carries it with the turn's images, and its context as the
/// tail message.
type Opened = (Option<Input>, Option<Message>);

/// The turn's input where the request carries it with the turn's images: `stored` as the turn got
/// it, the message at `at` its blocks and then the images.
struct Input {
    at: usize,
    stored: Message,
}

impl Live {
    /// The turn before its first step: `messages` are the history, `input` the turn's and
    /// `tail` its context.
    fn new(
        template: &Template,
        tools: Vec<Tool>,
        messages: Vec<Message>,
        (input, tail): Opened,
    ) -> Self {
        let mut live = Self {
            history: messages.len(),
            request: TurnRequest {
                route: template.route.clone(),
                system: template.system.clone(),
                messages,
                tools: (!tools.is_empty()).then_some(tools),
                max_tokens: template.max_tokens,
                effort: template.effort,
                session_key: template.session_key.clone(),
                cache: template.cache,
                request_id: String::new(),
                tag: None,
            },
            kinds: Vec::new(),
            input,
            tail,
            earlier: Vec::new(),
            compacted: false,
            prune_rearm: 0,
            unsigned: false,
            images: false,
            image_ids: Vec::new(),
            labelled: Vec::new(),
        };
        live.label();
        live
    }

    /// Labels the owner's images in the history ([`images::label`]); the turn's input, when
    /// the request carries it with its images, says they are attached below.
    fn label(&mut self) {
        let current = self.input.as_ref().map(|input| input.at);
        let history = &mut self.request.messages[..self.history];
        (self.image_ids, self.labelled) = images::label(history, current);
    }

    fn push(&mut self, message: Message, kind: Kind) {
        self.request.messages.push(message);
        self.kinds.push(kind);
    }

    /// Adds the blocks of `steers` to the turn: to its last message when that is a kept user
    /// message of the turn, such as the results of its tool calls, else as a user message;
    /// whether there was one.
    fn steer(&mut self, steers: Option<Vec<String>>) -> bool {
        let Some(steers) = steers.filter(|steers| !steers.is_empty()) else {
            return false;
        };
        let blocks = steers.iter().map(|text| steer::block(text));
        match (self.kinds.last(), self.request.messages.last_mut()) {
            (Some(Kind::Kept), Some(last)) if last.role == Role::User => {
                last.content.extend(blocks);
            }
            _ => self.push(
                Message {
                    role: Role::User,
                    content: blocks.collect(),
                },
                Kind::Kept,
            ),
        }
        true
    }

    /// Drops the trailing messages of a kind in `kinds`; whether one was dropped.
    fn drop_trailing(&mut self, kinds: &[Kind]) -> bool {
        let mut dropped = false;
        while self.kinds.last().is_some_and(|k| kinds.contains(k)) {
            self.kinds.pop();
            self.request.messages.pop();
            dropped = true;
        }
        dropped
    }

    /// The request to send before its tail: without prefills, and once one is left out, with
    /// every run of adjacent user messages without tool results merged into one; without
    /// thinking blocks once [`Live::unsigned`] is set.
    fn sent(&self) -> Cow<'_, TurnRequest> {
        let sent = self.without_prefills();
        if self.unsigned {
            return Cow::Owned(without_thinking(&sent));
        }
        sent
    }

    fn without_prefills(&self) -> Cow<'_, TurnRequest> {
        if !self.kinds.contains(&Kind::Prefill) {
            return Cow::Borrowed(&self.request);
        }
        let mut messages: Vec<Message> = Vec::with_capacity(self.request.messages.len());
        for message in self.unmerged() {
            match messages.last_mut() {
                Some(last) if plain_user(last) && plain_user(message) => {
                    last.content.extend(message.content.iter().cloned());
                }
                _ => messages.push(message.clone()),
            }
        }
        let request = &self.request;
        Cow::Owned(TurnRequest {
            route: request.route.clone(),
            system: request.system.clone(),
            messages,
            tools: request.tools.clone(),
            max_tokens: request.max_tokens,
            effort: request.effort,
            session_key: request.session_key.clone(),
            cache: request.cache,
            request_id: request.request_id.clone(),
            tag: request.tag.clone(),
        })
    }

    /// The messages the next request sends, its tail aside, before any are merged.
    fn unmerged(&self) -> impl Iterator<Item = &Message> {
        let kinds = std::iter::repeat_n(Kind::Kept, self.history).chain(self.kinds.iter().copied());
        self.request
            .messages
            .iter()
            .zip(kinds)
            .filter(|(_, kind)| *kind != Kind::Prefill)
            .map(|(message, _)| message)
    }

    /// Hands `call` the next request with the turn context after its messages, `check` having
    /// seen it without. Only this call holds a copy of the messages, and only for a turn with
    /// prefills or without its thinking blocks: whoever then waits for the answer holds none.
    fn with_tail<T>(
        &mut self,
        check: impl FnOnce(&TurnRequest),
        call: impl FnOnce(&TurnRequest) -> T,
    ) -> T {
        let mut copy = match self.sent() {
            Cow::Owned(copy) => Some(copy),
            Cow::Borrowed(_) => None,
        };
        let request = copy.as_mut().unwrap_or(&mut self.request);
        check(request);
        let count = request.messages.len();
        request.messages.extend(self.tail.clone());
        let answer = call(request);
        request.messages.truncate(count);
        answer
    }

    /// The step of the next request, sent as `request_id`; the end of the turn instead when that
    /// request does not end in a user message, which the tail and the cache boundary on the
    /// block before it need.
    fn begin(&mut self, request_id: String) -> Result<Step, Ended> {
        self.request.request_id = request_id;
        let sent = self.sent();
        if sent.messages.last().is_some_and(|m| m.role == Role::User) {
            return Ok(Step::new(sent.request_id.clone()));
        }
        Err(Ended::Unsendable(format!(
            "step {}: the request does not end in a user message, so it was not sent",
            sent.request_id
        )))
    }

    /// The kept messages after the history.
    fn kept(&self) -> impl Iterator<Item = &Message> {
        self.request.messages[self.history..]
            .iter()
            .zip(&self.kinds)
            .filter(|(_, kind)| **kind == Kind::Kept)
            .map(|(message, _)| message)
    }

    /// The kept messages after the history, as stored: without the images `view_image` showed.
    fn turn(&self) -> impl Iterator<Item = Message> + '_ {
        self.kept().map(images::copy_without_images)
    }

    /// The conversation as stored: the history without its image labels and with the input as
    /// the turn got it, and the kept messages after it. Only a message with a label or an image
    /// is a copy.
    fn conversation(&self) -> Vec<Cow<'_, Message>> {
        let mut messages: Vec<Cow<'_, Message>> = Vec::with_capacity(self.request.messages.len());
        let history = self.request.messages[..self.history].iter().enumerate();
        messages.extend(history.map(|(at, message)| match &self.input {
            Some(input) if input.at == at => Cow::Borrowed(&input.stored),
            _ => Cow::Borrowed(message),
        }));
        for (at, index, text) in &self.labelled {
            if let Some(message) = messages.get_mut(*at)
                && let Some(block) = message.to_mut().content.get_mut(*index)
            {
                block.text = Some(text.clone());
            }
        }
        messages.extend(self.kept().map(|message| {
            if images::has_image(message) {
                Cow::Owned(images::copy_without_images(message))
            } else {
                Cow::Borrowed(message)
            }
        }));
        messages
    }

    /// Makes `compacted` the history, with `prune_rearm` the wait of the next proactive prune;
    /// the input takes back its images where the compacted set keeps it as it was.
    fn replace(&mut self, compacted: Vec<Message>, prune_rearm: u64) {
        let turn: Vec<Message> = self.turn().collect();
        self.earlier.extend(turn);
        let attached = self.input.as_ref().map(|input| {
            let content = &mut self.request.messages[input.at].content;
            content.split_off(input.stored.content.len())
        });
        self.history = compacted.len();
        self.request.messages = compacted;
        self.kinds.clear();
        self.compacted = true;
        self.prune_rearm = prune_rearm;
        if let Some(input) = &mut self.input {
            match self
                .request
                .messages
                .iter()
                .rposition(|m| *m == input.stored)
            {
                Some(at) => {
                    input.at = at;
                    let content = &mut self.request.messages[at].content;
                    content.extend(attached.into_iter().flatten());
                }
                None => self.input = None,
            }
        }
        self.label();
    }

    fn outcome(mut self, steps: Vec<Step>, ended: Ended) -> Outcome {
        images::unlabel(&mut self.request.messages, &self.labelled);
        if let Some(input) = self.input {
            self.request.messages[input.at] = input.stored;
        }
        let turn = self.request.messages.split_off(self.history);
        let mut messages = self.earlier;
        let after = messages.len();
        messages.extend(
            turn.into_iter()
                .zip(self.kinds)
                .filter(|(_, kind)| *kind == Kind::Kept)
                .map(|(message, _)| images::without_images(message)),
        );
        let live = self.request.messages;
        Outcome {
            messages,
            steps,
            ended,
            compacted: self.compacted.then_some(Compacted {
                live,
                after,
                prune_rearm: self.prune_rearm,
            }),
        }
    }
}

impl Agent<'_> {
    /// Runs the loop after `history`, whose last message is the turn's input; the chain sees
    /// that input once at the start. Every request sends it with the turn's images after it and
    /// ends with the turn context, computed once, as one user message of one text block; the
    /// outcome never carries either. A step whose request would not end in a user message
    /// ends the turn with [`Ended::Unsendable`] before anything is sent. Step `n` sends
    /// `request_id(n)`. A step with tool calls hands
    /// its interim text to the listener, then runs them as
    /// [`crate::tools::plan`] splits them and keeps their results in call order; a policy that
    /// halts then ends the turn with its answer, else the loop continues; a reply to `end` or
    /// `tool_use` without visible text takes the text of the last step whose calls were all
    /// housekeeping as its reply, which the stop policies then see, else is nudged, kept as a
    /// prefill or retried; a `tool_use` reply without a call is nudged up to 3 times in a row;
    /// any other step ends the loop with its stop reason unless `end` or `tool_use` and a policy
    /// continues. After `max_steps` steps one more request without tools asks for a summary.
    /// With a compaction, a step whose prompt reached [`Compaction::between_steps`] is preceded
    /// by one, and a step answered `context_too_long` is compacted and retried;
    /// [`MAX_COMPRESSION_ATTEMPTS`] bounds both until a step's usage proves a compaction brought
    /// the prompt under that limit.
    pub fn run(
        &mut self,
        history: Vec<Message>,
        request_id: &dyn Fn(usize) -> String,
        interrupt: &Interrupt,
        max_steps: usize,
        sleeper: &mut dyn Sleeper,
    ) -> Outcome {
        let mut live = self.start(history);
        let mut guard = Guard::new(self.empty_guard);
        let mut dropped_calls = 0;
        let mut compactions = 0;
        let mut delivered = Vec::new();
        let mut steps: Vec<Step> = Vec::new();
        let ended = loop {
            if steps.len() == max_steps {
                break self.summarize(
                    &mut live, &mut steps, request_id, interrupt, sleeper, max_steps,
                );
            }
            match self.before_step(&mut live, &mut compactions, interrupt) {
                Ok(true) => (guard, dropped_calls) = (Guard::new(self.empty_guard), 0),
                Ok(false) => {}
                Err(ended) => break ended,
            }
            let mut step = match live.begin(request_id(steps.len())) {
                Ok(step) => step,
                Err(ended) => break ended,
            };
            let Reply {
                mut message,
                calls,
                reason,
            } = match self.answer(&mut live, interrupt, sleeper, &mut step) {
                Ok(reply) => reply,
                Err(ended) => {
                    steps.push(step);
                    match self.retry(ended, &mut live, &mut compactions, interrupt, sleeper) {
                        Ok(()) => (guard, dropped_calls) = (Guard::new(self.empty_guard), 0),
                        Err(ended) => break ended,
                    }
                    continue;
                }
            };
            if let Some(usage) = &step.usage {
                self.observe(usage, &mut compactions);
            }
            if !calls.is_empty() {
                steps.push(step);
                let prefilled = live.drop_trailing(&[Kind::Prefill]);
                let message = empty::without_marker(message);
                self.interim(&message, &mut delivered);
                guard.tools_ran(prefilled, &message, &calls);
                live.push(message, Kind::Kept);
                live.push(self.call_tools(&calls, &live, interrupt), Kind::Kept);
                dropped_calls = 0;
                if let Some(answer) = self.chain.halt() {
                    live.push(text_message(Role::Assistant, &answer), Kind::Kept);
                    break Ended::Halted;
                }
                if interrupt.is_interrupted() {
                    break Ended::Interrupted;
                }
                continue;
            }
            let final_reply = matches!(reason, StopReason::End | StopReason::ToolUse);
            let mut dropped_call =
                reason == StopReason::ToolUse && dropped_calls < MAX_DROPPED_TOOL_CALL_RETRIES;
            if final_reply {
                let content = text(&message);
                if empty::visible(&content) {
                    guard.visible();
                } else if let Some(answer) = guard.housekeeping_answer() {
                    message = text_message(Role::Assistant, &answer);
                    dropped_call = false;
                } else {
                    let recovery =
                        guard.recover(&message, &content, &live.request.messages, &step, reason);
                    steps.push(step);
                    if recover(&mut live, recovery, message, (sleeper, interrupt)) {
                        continue;
                    }
                    break Ended::Stopped(reason);
                }
            }
            steps.push(step);
            if dropped_call {
                dropped_calls += 1;
                nudge_dropped_call(&mut live, message);
                continue;
            }
            dropped_calls = 0;
            live.drop_trailing(&[Kind::Prefill, Kind::Nudge]);
            let decision = if final_reply {
                self.chain.on_stop(&message, interrupt)
            } else {
                StopDecision::Stop
            };
            if !message.content.is_empty() {
                live.push(message, Kind::Kept);
            }
            if let StopDecision::Continue(text) = decision {
                live.push(text_message(Role::User, &text), Kind::Kept);
            } else if !live.steer(self.steers.map(Steers::close_or_take)) {
                break Ended::Stopped(reason);
            }
        };
        self.finish(live, steps, ended)
    }

    /// The request the first step of [`Agent::run`] sends after `history` when no compaction or
    /// steer comes before it, with an empty `request_id`; nothing reaches the gateway.
    pub fn request(&mut self, history: Vec<Message>) -> TurnRequest {
        let live = self.start(history);
        let mut request = live.sent().into_owned();
        request.messages.extend(live.tail);
        request
    }

    /// The turn of `history` before its first step.
    fn start(&mut self, history: Vec<Message>) -> Live {
        let images = !self.images.is_empty();
        let (messages, opened) = self.open(history);
        let mut live = Live::new(self.template, self.tools.definitions(), messages, opened);
        live.images = images;
        live
    }

    /// The turn's outcome, its steers closed, a steer left untaken said in one stderr line; with a
    /// trace, its `turn_end` line written first.
    fn finish(&self, live: Live, steps: Vec<Step>, ended: Ended) -> Outcome {
        let untaken = self.steers.map_or(0, |steers| steers.close().len());
        if untaken > 0 {
            eprintln!("paseka-engine: {untaken} queued steers were not taken: {ended}");
        }
        if let Some(trace) = self.trace {
            trace.turn_end(steps.len(), &ended);
        }
        live.outcome(steps, ended)
    }

    /// `messages`, the history, after the chain saw its last message as the turn's input, with
    /// the turn's images after that message when it is a user message; the input when they changed it,
    /// and the turn context as a user message of one text block when it is not empty. With a
    /// trace, writes its `context` line.
    fn open(&mut self, mut messages: Vec<Message>) -> (Vec<Message>, Opened) {
        let attached = self.images.len();
        let Some(at) = messages.len().checked_sub(1) else {
            return (messages, (None, None));
        };
        let stored = messages[at].clone();
        self.chain.on_turn_start(self.origin, &stored);
        let user = stored.role == Role::User;
        let context = if user {
            messages[at].content.append(&mut self.images);
            self.chain.turn_context(self.origin, self.context)
        } else {
            String::new()
        };
        let input = (user && attached > 0).then_some(Input { at, stored });
        self.trace_context(&context, attached);
        let tail = (!context.is_empty()).then(|| text_message(Role::User, &context));
        (messages, (input, tail))
    }

    /// Hands the listener the visible text of `message`: its text without reasoning and
    /// tool-call markup, stripped. Not when it is empty, `(empty)` or, with every whitespace run
    /// made one space, in `delivered`, which keeps the texts handed over.
    fn interim(&mut self, message: &Message, delivered: &mut Vec<String>) {
        let Some(listener) = self.interim.as_deref_mut() else {
            return;
        };
        let content = think::strip_blocks(&text(message));
        let visible = py_strip(&content);
        let key = squeeze(visible);
        if key.is_empty() || visible == EMPTY_REPLY || delivered.contains(&key) {
            return;
        }
        listener(visible);
        delivered.push(key);
    }

    /// Takes a step's usage; the first prompt size after a compaction that is under the limit
    /// of [`Compaction::between_steps`] in the window in use proves the compaction worked and
    /// gives the turn its compactions back. A rough estimate never does.
    fn observe(&mut self, usage: &Usage, compactions: &mut usize) {
        let max_tokens = self.template.max_tokens;
        let Some(compaction) = &mut self.compaction else {
            return;
        };
        let limit = compaction.between_steps(compaction.overflow_window(max_tokens));
        let after = compaction.compressor.observe(usage, compaction.window);
        if after.is_some_and(|tokens| tokens > 0 && tokens < limit) {
            *compactions = 0;
        }
    }

    /// [`Agent::compact_if_due`], then the steers queued since the last step join the turn;
    /// whether it compacted, or how the turn ends.
    fn before_step(
        &mut self,
        live: &mut Live,
        compactions: &mut usize,
        interrupt: &Interrupt,
    ) -> Result<bool, Ended> {
        // An interrupt before the request is sent ends the turn with no step: the journal must
        // not name a request id the gateway never received.
        if interrupt.is_interrupted() {
            return Err(Ended::Interrupted);
        }
        let compacted = self.compact_if_due(live, compactions, interrupt)?;
        live.steer(self.steers.map(Steers::take));
        Ok(compacted)
    }

    /// Compacts the turn when the next step's prompt reached [`Compaction::between_steps`] of a
    /// known window and the turn has compactions left; whether it did, or how the turn ends.
    /// Otherwise, with or without a window, a step after tool calls may prune old tool results
    /// ([`Agent::prune`]).
    fn compact_if_due(
        &mut self,
        live: &mut Live,
        compactions: &mut usize,
        interrupt: &Interrupt,
    ) -> Result<bool, Ended> {
        let max_tokens = self.template.max_tokens;
        let Some(compaction) = &mut self.compaction else {
            return Ok(false);
        };
        let now = (compaction.clock)();
        let due = compaction.window.is_some_and(|window| {
            let limit = compaction.between_steps(window);
            *compactions < MAX_COMPRESSION_ATTEMPTS
                && compaction
                    .compressor
                    .should_compress(&live.sent(), limit, now)
        });
        if !due {
            self.prune(live);
            return Ok(false);
        }
        *compactions += 1;
        let (trace, started, before) = (self.trace, trace::now(), live.request.messages.len());
        let compacted = compact(compaction, max_tokens, live, interrupt);
        trace_compaction(trace, "threshold", started, before, live, compacted.is_ok());
        compacted?;
        Ok(true)
    }

    /// The reference's post-tool proactive prune ([`crate::compress::Compressor::prune`]): when
    /// the last message is the results of the step's tool calls and the turn holds no prefill
    /// or nudge, a kept prune becomes the history as a compaction does, with its wait for the
    /// next one, and writes a `compaction` trace line with trigger `proactive_prune`.
    fn prune(&mut self, live: &mut Live) {
        let Some(compaction) = &mut self.compaction else {
            return;
        };
        let after_tools = !live.kinds.is_empty()
            && live.kinds.iter().all(|k| *k == Kind::Kept)
            && live
                .request
                .messages
                .last()
                .is_some_and(|m| m.content.iter().any(|b| b.r#type == BlockType::ToolResult));
        if !after_tools {
            return;
        }
        let (started, before) = (trace::now(), live.request.messages.len());
        let Some(pruned) = compaction
            .compressor
            .prune(&live.sent(), &live.conversation())
        else {
            return;
        };
        let rearm = compaction.compressor.prune_rearm();
        live.replace(pruned, rearm);
        trace_compaction(self.trace, "proactive_prune", started, before, live, true);
    }

    /// Readies a step that `ended` to be sent again: after `context_too_long` the turn is
    /// compacted and the retry waits [`COMPRESSION_RETRY_WAIT`]. Otherwise the turn ends: with
    /// `ended` without a compaction or for another end, past [`MAX_COMPRESSION_ATTEMPTS`] or
    /// when the compaction made no progress with one line.
    fn retry(
        &mut self,
        ended: Ended,
        live: &mut Live,
        compactions: &mut usize,
        interrupt: &Interrupt,
        sleeper: &mut dyn Sleeper,
    ) -> Result<(), Ended> {
        let max_tokens = self.template.max_tokens;
        let (error, compaction) = match (ended, &mut self.compaction) {
            (Ended::Gateway(error), Some(compaction))
                if error.class == ErrorClass::ContextTooLong =>
            {
                (error, compaction)
            }
            (ended, _) => return Err(ended),
        };
        *compactions += 1;
        if *compactions > MAX_COMPRESSION_ATTEMPTS {
            return Err(Ended::ContextExhausted {
                line: format!(
                    "Context length exceeded: max compression attempts ({MAX_COMPRESSION_ATTEMPTS}) reached."
                ),
                error,
            });
        }
        let before = {
            let conversation = live.conversation();
            Size::of(&conversation)
        };
        let (trace, started, count) = (self.trace, trace::now(), live.request.messages.len());
        let compression = compact(compaction, max_tokens, live, interrupt);
        trace_compaction(
            trace,
            "context_too_long",
            started,
            count,
            live,
            compression.is_ok(),
        );
        if let Some(tokens) = no_progress(before, compression?) {
            return Err(Ended::ContextExhausted {
                line: format!(
                    "Context length exceeded ({} tokens). Cannot compress further.",
                    thousands(tokens)
                ),
                error,
            });
        }
        sleeper.sleep(COMPRESSION_RETRY_WAIT, interrupt);
        Ok(())
    }

    /// The `context` line of the turn: its turn context and the number of `images` attached to
    /// its input.
    fn trace_context(&self, context: &str, images: usize) {
        let Some(trace) = self.trace else {
            return;
        };
        trace.record(
            "context",
            serde_json::json!({
                "origin": format!("{:?}", self.origin),
                "text": context,
                "chars": context.chars().count(),
                "images": images,
            }),
        );
    }

    /// Runs `calls`, the tool calls of the last step of `live`, and answers them with one message
    /// of their results in call order, then the image of each `view_image` call that showed one
    /// (ADR-0184); the turn keeps that message without the images.
    fn call_tools(&mut self, calls: &[ToolCall], live: &Live, interrupt: &Interrupt) -> Message {
        self.tools.show_images(&live.image_ids);
        let ctx = Context {
            cwd: self.cwd,
            interrupt,
        };
        let (mut outputs, spans): (Vec<Output>, Vec<dispatch::Span>) = dispatch::run_calls(
            self.chain,
            self.tools,
            calls,
            ctx,
            (self.batch_timeout, self.owner_budget),
        )
        .into_iter()
        .unzip();
        let window = self
            .compaction
            .as_ref()
            .and_then(|c| c.window)
            .map(|w| w.context_length);
        let spilled = self.tools.persist_step(calls, &mut outputs, window);
        if let Some(trace) = self.trace {
            for (((call, output), (start, end)), spilled) in
                calls.iter().zip(&outputs).zip(&spans).zip(&spilled)
            {
                // A name the registry does not know is text the model wrote.
                let unknown: &[(&str, serde_json::Value)] = if self.tools.knows(&call.name) {
                    &[]
                } else {
                    &[("name", serde_json::Value::Null)]
                };
                let mut entry = serde_json::json!({
                    "request_id": live.request.request_id,
                    "id": call.id,
                    "name": call.name,
                    "start": start,
                    "end": end,
                    "ms": trace::millis(*start, *end),
                    "result_chars": output.content.chars().count(),
                    "is_error": output.is_error,
                    "spilled": spilled,
                });
                // The debug trace only: the event journal projects neither field.
                if let (Some((class, command)), Some(fields)) = (
                    command::describe(&call.name, &call.input),
                    entry.as_object_mut(),
                ) {
                    fields.insert("class".to_owned(), serde_json::json!(class));
                    fields.insert("command".to_owned(), serde_json::json!(command));
                }
                trace.record_with("tool", entry, unknown);
            }
        }
        let shown: Vec<String> = calls
            .iter()
            .zip(&outputs)
            .filter(|(call, output)| call.name == VIEW_IMAGE && !output.is_error)
            .filter_map(|(call, _)| {
                let id = call.input.get("id").and_then(serde_json::Value::as_str)?;
                images::path_of(&live.image_ids, id).map(str::to_owned)
            })
            .collect();
        let mut results: Vec<Block> = calls
            .iter()
            .zip(outputs)
            .map(|(call, output)| Block {
                id: Some(call.id.clone()),
                content: Some(output.content),
                is_error: Some(output.is_error),
                ..block(BlockType::ToolResult)
            })
            .collect();
        results.extend(images::blocks(&shown));
        Message {
            role: Role::User,
            content: results,
        }
    }

    /// One step: the next request of `live`, its tail sent after its messages, sent again up to
    /// [`MAX_STEP_RETRIES`] times after a transient gateway error ([`transient_wait`]), and sent
    /// once more at once without its thinking blocks when the vendor refused one of their
    /// signatures; [`Live::unsigned`] then stays set so the turn's later requests leave them out
    /// as well. A failed attempt's partial reply is dropped: only a complete step reaches the
    /// conversation, so its tool calls never run.
    fn answer(
        &self,
        live: &mut Live,
        interrupt: &Interrupt,
        sleeper: &mut dyn Sleeper,
        step: &mut Step,
    ) -> Result<Reply, Ended> {
        let Some(trace) = self.trace else {
            return self.answer_untraced(live, interrupt, sleeper, step);
        };
        let messages = live.sent().messages.len() + usize::from(live.tail.is_some());
        let tools_hash = live
            .request
            .tools
            .as_deref()
            .and_then(|tools| trace.tools(tools));
        let start = trace::now();
        let reply = self.answer_untraced(live, interrupt, sleeper, step);
        let end = trace::now();
        let (stop_reason, error, class) = match &reply {
            Ok(reply) => (Some(reply.reason), None, None),
            Err(ended) => (
                None,
                Some(format!("{ended:?}").chars().take(300).collect::<String>()),
                ErrorKind::of(ended).map(ErrorKind::as_str),
            ),
        };
        trace.record_with(
            "request",
            serde_json::json!({
                "request_id": step.request_id,
                "start": start,
                "end": end,
                "ms": trace::millis(start, end),
                "messages": messages,
                "tools_hash": tools_hash,
                "usage": step.usage,
                "route": step.route,
                "stop": stop_reason,
                "error": error,
            }),
            &[("error", serde_json::json!(class))],
        );
        reply
    }

    /// [`Agent::answer`] without the trace line.
    fn answer_untraced(
        &self,
        live: &mut Live,
        interrupt: &Interrupt,
        sleeper: &mut dyn Sleeper,
        step: &mut Step,
    ) -> Result<Reply, Ended> {
        let mut retries = 0;
        let mut resend = false;
        loop {
            // The first attempt is not checked here: the step loop checks the interrupt before it
            // allocates the request id, and an attempt that starts has written its request
            // (`Client::turn` sends it), so the step it leaves is a sent one. Each resend checks.
            if resend && interrupt.is_interrupted() {
                return Err(Ended::Interrupted);
            }
            resend = true;
            let error = match self.attempt(live, interrupt, step) {
                Err(Ended::Gateway(error)) => error,
                other => return other,
            };
            if !live.unsigned && thinking_signature(&error) && live.unmerged().any(carries_thinking)
            {
                live.unsigned = true;
                continue;
            }
            if error.class == ErrorClass::QuotaExhausted {
                return Err(Ended::QuotaExhausted {
                    line: quota_line(&live.request.route, error.resets_at),
                    error,
                });
            }
            if retries == MAX_STEP_RETRIES {
                return Err(Ended::Gateway(error));
            }
            let Some(wait) = transient_wait(&error, retries + 1) else {
                return Err(Ended::Gateway(error));
            };
            retries += 1;
            eprintln!(
                "paseka-engine: step {} resent after {} ({retries}/{MAX_STEP_RETRIES}) in {} ms",
                live.request.request_id,
                error.class.as_str(),
                wait.as_millis()
            );
            sleeper.sleep(wait, interrupt);
        }
    }

    /// Sends the next request of `live` once and reads its stream while `interrupt` can cancel
    /// it; with a trace, checks its prefix first.
    fn attempt(
        &self,
        live: &mut Live,
        interrupt: &Interrupt,
        step: &mut Step,
    ) -> Result<Reply, Ended> {
        step.route = None;
        step.usage = None;
        step.model = None;
        step.refusal_category = None;
        let attached = live.images;
        let turn = live.with_tail(
            |request| {
                if let Some(trace) = self.trace {
                    let pixels = attached || request.messages.iter().any(images::has_image);
                    trace.prefix(request, pixels);
                }
            },
            |request| self.client.turn(request),
        );
        read_unless_interrupted(turn.map_err(ended)?, interrupt, step)
    }
}

/// The text of the answer to the side `request`; past `timeout` from now the turn is
/// cancelled at qb, and `interrupt` cancels it as it does a step.
pub(crate) fn side_turn(
    client: &Client,
    request: &TurnRequest,
    timeout: Option<Duration>,
    interrupt: &Interrupt,
) -> Result<String, Ended> {
    let deadline = timeout.map(|t| Instant::now() + t);
    let mut turn = client.turn(request).map_err(Ended::Transport)?;
    if let Some(deadline) = deadline {
        turn.set_deadline(deadline);
    }
    let cancel = turn.cancel_handle();
    let step = &mut Step::new(request.request_id.clone());
    read_unless_interrupted(turn, interrupt, step)
        .map(|reply| text(&reply.message))
        .inspect_err(|ended| {
            if matches!(ended, Ended::Transport(Error::Timeout)) {
                let _ = cancel.cancel();
            }
        })
}

/// Reads `turn` while `interrupt` can end it; a turn the interrupt ended is cancelled at qb
/// before this returns.
pub(crate) fn read_unless_interrupted(
    turn: Turn,
    interrupt: &Interrupt,
    step: &mut Step,
) -> Result<Reply, Ended> {
    let cancel = turn.cancel_handle();
    if !interrupt.attach_stream(cancel.clone()) {
        let _ = cancel.cancel();
        return Err(Ended::Interrupted);
    }
    let reply = read(turn, step);
    interrupt.detach_stream();
    if matches!(reply, Err(Ended::Interrupted)) {
        // The answer of qb changes nothing: the local stream has ended either way.
        let _ = cancel.cancel();
    }
    reply
}

/// The `compaction` line of a compaction that started at `started` with `before` messages in
/// the request; `ok` is false when the interrupt stopped it.
fn trace_compaction(
    trace: Option<&Trace>,
    trigger: &str,
    started: f64,
    before: usize,
    live: &Live,
    ok: bool,
) {
    let Some(trace) = trace else {
        return;
    };
    if ok {
        trace.rewrote(if trigger == "proactive_prune" {
            Break::Prune
        } else {
            Break::Compaction
        });
    }
    let end = trace::now();
    trace.record(
        "compaction",
        serde_json::json!({
            "trigger": trigger,
            "start": started,
            "end": end,
            "ms": trace::millis(started, end),
            "messages_before": before,
            "messages_after": live.request.messages.len(),
            "ok": ok,
        }),
    );
}

/// Compacts the turn's conversation, sized for requests reserving `max_tokens`, and makes a
/// compacted result its history; the size of that history, `None` when nothing was compacted.
///
/// # Errors
/// [`Ended::Interrupted`] when the interrupt fired.
fn compact(
    compaction: &mut Compaction<'_>,
    max_tokens: u64,
    live: &mut Live,
    interrupt: &Interrupt,
) -> Result<Option<Size>, Ended> {
    let window = compaction.overflow_window(max_tokens);
    let now = (compaction.clock)();
    let compression = compaction
        .compressor
        .compress(&live.conversation(), window, now, interrupt)
        .ok_or(Ended::Interrupted)?;
    let Compression::Compacted { messages, .. } = compression else {
        return Ok(None);
    };
    let size = Size::of(&messages);
    live.replace(messages, 0);
    Ok(Some(size))
}

/// How large a conversation is.
#[derive(Debug, Clone, Copy)]
struct Size {
    messages: usize,
    /// Its rough tokens.
    tokens: usize,
}

impl Size {
    fn of<M: Borrow<Message>>(messages: &[M]) -> Self {
        Self {
            messages: messages.len(),
            tokens: compress::messages_tokens_rough(messages),
        }
    }
}

/// The rough tokens of the conversation when the compaction that made `before` into `after`
/// neither dropped a message from it nor cut its rough tokens by 5 %, or there was none: the
/// overflow cannot be retried.
fn no_progress(before: Size, after: Option<Size>) -> Option<usize> {
    let Some(after) = after else {
        return Some(before.tokens);
    };
    let progress = after.messages < before.messages
        || (after.tokens > 0
            && after.tokens.saturating_mul(100) < before.tokens.saturating_mul(95));
    (!progress).then_some(after.tokens)
}

/// The wait before resend `attempt` (from 1) of a step the gateway failed with `error`, or
/// `None` when the error is not transient. A vendor's `overloaded` with `retry_after` resends
/// after that wait; qb's own busy `overloaded` ([`gateway_busy`]), `overloaded` without it and
/// `unavailable` (a vendor or qbd failure, such as a vendor stream that broke after some output)
/// wait as the reference's `jittered_backoff` with `base_delay=2.0`, `max_delay=60.0`: 2 s
/// doubled per attempt up to 60 s, plus up to half of that again at random. Only errors qb
/// marks `retryable` are transient; `quota_exhausted` has its own end, `context_too_long` its
/// compaction, `bad_request` the thinking-signature resend, and `auth`, `cancelled`, `no_route`
/// and `no_login_for_tag` never succeed when sent again.
fn transient_wait(error: &GatewayError, attempt: u32) -> Option<Duration> {
    let retry_after = error
        .retry_after
        .filter(|_| !gateway_busy(error))
        .map(Duration::from_secs);
    match error.class {
        ErrorClass::Overloaded if retry_after.is_some() => retry_after,
        ErrorClass::Overloaded | ErrorClass::Unavailable if error.retryable => Some(
            retry_after
                .unwrap_or_else(|| empty::jittered_backoff(attempt, TRANSIENT_BACKOFF_BASE_SECS)),
        ),
        _ => None,
    }
}

/// Whether `error` is qb refusing a turn because the gateway itself is busy: an `overloaded`
/// whose message starts with [`GATEWAY_BUSY`]. Its `retry_after` of 1 s is too short to outlast
/// the turns that keep qb busy.
fn gateway_busy(error: &GatewayError) -> bool {
    error.class == ErrorClass::Overloaded
        && error
            .message
            .as_deref()
            .is_some_and(|message| message.starts_with(GATEWAY_BUSY))
}

/// Whether `error` is the vendor refusing the signature of a thinking block the request
/// replays, as when a changed system prompt or tool set no longer matches the prefix the block
/// was bound to: a `bad_request` whose message, lowercased, names `thinking` together with
/// `signature`, `cannot be modified`, `must remain as they were`, or `redacted_thinking` and
/// `invalid`.
fn thinking_signature(error: &GatewayError) -> bool {
    if error.class != ErrorClass::BadRequest {
        return false;
    }
    let Some(message) = error.message.as_deref() else {
        return false;
    };
    let message = message.to_lowercase();
    message.contains("thinking")
        && (message.contains("signature")
            || message.contains("cannot be modified")
            || message.contains("must remain as they were")
            || (message.contains("redacted_thinking") && message.contains("invalid")))
}

/// Whether `message` carries a thinking block.
fn carries_thinking(message: &Message) -> bool {
    message
        .content
        .iter()
        .any(|b| b.r#type == BlockType::Thinking)
}

/// A copy of `request` without thinking blocks; a message they were all of is left out and the
/// user messages without tool results it leaves adjacent are merged, as for prefills. The
/// conversation the turn keeps and stores is not touched.
fn without_thinking(request: &TurnRequest) -> TurnRequest {
    let mut messages: Vec<Message> = Vec::with_capacity(request.messages.len());
    for message in &request.messages {
        let content = message
            .content
            .iter()
            .filter(|b| b.r#type != BlockType::Thinking)
            .cloned();
        match messages.last_mut() {
            _ if message
                .content
                .iter()
                .all(|b| b.r#type == BlockType::Thinking) => {}
            Some(last) if plain_user(last) && plain_user(message) => last.content.extend(content),
            _ => messages.push(Message {
                role: message.role,
                content: content.collect(),
            }),
        }
    }
    TurnRequest {
        route: request.route.clone(),
        system: request.system.clone(),
        messages,
        tools: request.tools.clone(),
        max_tokens: request.max_tokens,
        effort: request.effort,
        session_key: request.session_key.clone(),
        cache: request.cache,
        request_id: request.request_id.clone(),
        tag: request.tag.clone(),
    }
}

/// Sends `reply`, which stopped for tool use without a call, and the nudge after it; both are
/// kept out of the history.
fn nudge_dropped_call(live: &mut Live, reply: Message) {
    live.push(reply, Kind::Nudge);
    live.push(
        text_message(Role::User, DROPPED_TOOL_CALL_NUDGE),
        Kind::Nudge,
    );
}

/// Applies `recovery` from the empty `reply`; false when the turn ends with an `(empty)` answer.
fn recover(
    live: &mut Live,
    recovery: Recovery,
    reply: Message,
    (sleeper, interrupt): (&mut dyn Sleeper, &Interrupt),
) -> bool {
    match recovery {
        Recovery::Nudge => {
            let mut stand_in = text_message(Role::Assistant, EMPTY_REPLY);
            let thinking = reply
                .content
                .into_iter()
                .filter(|b| b.r#type == BlockType::Thinking);
            stand_in.content.splice(0..0, thinking);
            live.push(stand_in, Kind::Nudge);
            live.push(
                text_message(Role::User, EMPTY_TOOL_RESPONSE_NUDGE),
                Kind::Nudge,
            );
        }
        Recovery::Prefill => live.push(reply, Kind::Prefill),
        Recovery::Retry(wait) => sleeper.sleep(wait, interrupt),
        Recovery::GiveUp => {
            live.push(text_message(Role::Assistant, EMPTY_REPLY), Kind::Kept);
            return false;
        }
    }
    true
}

/// Collects the blocks of one stream in order; consecutive text deltas form one block.
fn read(turn: Turn, step: &mut Step) -> Result<Reply, Ended> {
    let mut content: Vec<Block> = Vec::new();
    let mut calls = Vec::new();
    for item in turn {
        let StreamEvent {
            route,
            text,
            thinking,
            tool_call,
            usage,
            reason,
            refusal_category,
            model,
            error,
            ..
        } = item.map_err(ended)?;
        if let Some(route) = route {
            step.route = Some(route);
        }
        if let Some(usage) = usage {
            step.usage = Some(usage);
        }
        if let Some(delta) = text {
            match content.last_mut() {
                Some(Block {
                    r#type: BlockType::Text,
                    text: Some(text),
                    ..
                }) => text.push_str(&delta),
                _ => content.push(Block {
                    text: Some(delta),
                    ..block(BlockType::Text)
                }),
            }
        }
        if let Some(thinking) = thinking {
            content.push(Block {
                vendor: Some(thinking.vendor),
                opaque: Some(thinking.opaque),
                ..block(BlockType::Thinking)
            });
        }
        if let Some(call) = tool_call {
            content.push(Block {
                id: Some(call.id.clone()),
                name: Some(call.name.clone()),
                input: Some(call.input.clone()),
                ..block(BlockType::ToolUse)
            });
            calls.push(call);
        }
        if let Some(error) = error {
            return Err(Ended::Gateway(error));
        }
        if let Some(reason) = reason {
            step.model = model;
            step.refusal_category = refusal_category;
            return Ok(Reply {
                message: Message {
                    role: Role::Assistant,
                    content,
                },
                calls,
                reason,
            });
        }
    }
    Err(Ended::Transport(Error::Cut))
}

fn ended(error: Error) -> Ended {
    match error {
        Error::Rejected { error, .. } => Ended::Gateway(error),
        Error::Cancelled => Ended::Interrupted,
        other => Ended::Transport(other),
    }
}

/// A block of `kind` with no fields set.
pub fn block(kind: BlockType) -> Block {
    Block {
        r#type: kind,
        text: None,
        media_type: None,
        path: None,
        base64: None,
        id: None,
        name: None,
        input: None,
        content: None,
        is_error: None,
        parts: None,
        vendor: None,
        opaque: None,
    }
}

/// A message of one text block.
pub fn text_message(role: Role, text: &str) -> Message {
    Message {
        role,
        content: vec![Block {
            text: Some(text.to_owned()),
            ..block(BlockType::Text)
        }],
    }
}

/// A user message that the reference keeps in the user role: it carries no tool result.
fn plain_user(message: &Message) -> bool {
    message.role == Role::User
        && !message
            .content
            .iter()
            .any(|b| b.r#type == BlockType::ToolResult)
}

/// The text blocks of `message`, joined with a newline.
pub fn text(message: &Message) -> String {
    message
        .content
        .iter()
        .filter(|b| b.r#type == BlockType::Text)
        .filter_map(|b| b.text.as_deref())
        .collect::<Vec<_>>()
        .join("\n")
}

fn quota_line(route: &str, resets_at: Option<u64>) -> String {
    match resets_at {
        Some(unix) => format!(
            "quota exhausted on route {route}; nearest reset {}",
            utc(unix)
        ),
        None => format!("quota exhausted on route {route}; the gateway gave no reset time"),
    }
}

/// `YYYY-MM-DD HH:MM:SS UTC` of a unix time.
pub(crate) fn utc(unix: u64) -> String {
    let (days, seconds) = (unix / 86_400, unix % 86_400);
    let (year, month, day) = paseka_civil::civil_from_days(days.cast_signed());
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        seconds / 3_600,
        seconds % 3_600 / 60,
        seconds % 60
    )
}
