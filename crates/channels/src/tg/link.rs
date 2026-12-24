// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! The [`Dispatch`] of `paseka-tg` (ADR-0032 section 2, ADR-0033, ADR-0034, ADR-0035): notices go
//! straight to the owner; turns and commands go to the engine on a thread of their own, which
//! echoes a turn's voice transcripts to the owner before submitting it, whose replies and
//! failures reach the owner through the [`Outbox`], and every accepted turn is read to its end
//! by its chat's reader. While the engine is away (draining at a stop, restarting, not up yet)
//! that thread holds the turns and commands in arrival order and hands them over once it is
//! back, within the bounds of a [`Hold`] (ADR-0033, amendment of 2026-12-06), and so it does
//! with a queued turn the draining engine hands back unstarted.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Write};
use std::panic::{self, AssertUnwindSafe};
use std::process;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use paseka_civil::Zone;
use paseka_contracts::config::Language;

use super::channel::Dispatch;
use super::follow::{Followers, Submitted};
use super::outbound::{Closed, Outbox};
use super::provider::FailureReply;
use super::stash::Stash;
use crate::c6::{self, ChatSession};
use crate::ingress::{Command, Engine, MessageKind, Output, Turn, run_command};

/// Outputs by kind that reached [`Link`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Turns for the engine.
    pub turns: u64,
    /// Owner commands.
    pub commands: u64,
    /// Notices to the owner.
    pub notices: u64,
}

/// How the engine thread holds the owner's turns and commands while the engine cannot take
/// them ([`c6::Error::engine_away`]): it drains at a stop (ADR-0170), restarts or is not
/// listening yet. The held ones go to the engine in arrival order once it takes the oldest. A
/// queued turn the draining engine handed back unstarted is held the same way, in its arrival
/// order, its wait counted from the hand-back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hold {
    /// Longest wait of a job from its arrival at the engine thread, or from the engine's
    /// hand-back of a queued turn; then it gets [`FailureReply::EngineRestarting`].
    pub wait: Duration,
    /// Most jobs held at once; a job that finds them all taken gets that reply at once.
    pub max: usize,
    /// Pause between two attempts of the oldest held job.
    pub retry: Duration,
}

impl Hold {
    /// 180 s, the engine units' `TimeoutStopSec`: the longest drain (150 s), the restart 2 s
    /// after it and the start; 20 jobs; an attempt a second.
    pub const DEFAULT: Self = Self {
        wait: Duration::from_secs(180),
        max: 20,
        retry: Duration::from_secs(1),
    };
}

impl Default for Hold {
    fn default() -> Self {
        Self::DEFAULT
    }
}

enum Job {
    Turn(Turn),
    Command {
        chat_id: i64,
        message_id: i64,
        command: Command,
    },
    /// A turn the engine accepted, queued and handed back unstarted as it drained (ADR-0170):
    /// a chat's reader hands it back to be held and submitted again, without a second echo.
    HandedBack(Submitted),
}

impl Job {
    fn chat_id(&self) -> i64 {
        match self {
            Self::Turn(turn) | Self::HandedBack(Submitted { turn, .. }) => turn.chat_id,
            Self::Command { chat_id, .. } => *chat_id,
        }
    }

    /// The message a reply to the job replies to.
    fn reply_to(&self) -> Option<i64> {
        match self {
            Self::Turn(turn) | Self::HandedBack(Submitted { turn, .. }) => turn.message_id,
            Self::Command { message_id, .. } => Some(*message_id),
        }
    }

    /// How a log line names the job: never by its text.
    fn label(&self) -> String {
        match self {
            Self::Turn(turn) | Self::HandedBack(Submitted { turn, .. }) => match turn.message_id {
                Some(id) => format!("the turn of message {id} of chat {}", turn.chat_id),
                None => format!("an internal turn of chat {}", turn.chat_id),
            },
            Self::Command {
                chat_id,
                message_id,
                ..
            } => format!("the command of message {message_id} of chat {chat_id}"),
        }
    }
}

/// The way of a chat's reader back to the engine thread, for a turn the engine handed back
/// unstarted; it reaches nothing once the [`Link`] is finished, so it never keeps the engine
/// thread from its stop.
#[derive(Clone)]
pub(super) struct Back(Weak<mpsc::Sender<Job>>);

impl Back {
    /// Queues `submitted` for the engine thread to hold and submit again; false once the link
    /// is finished.
    pub(super) fn send(&self, submitted: Submitted) -> bool {
        self.0
            .upgrade()
            .is_some_and(|jobs| jobs.send(Job::HandedBack(submitted)).is_ok())
    }
}

/// A job the engine thread holds for an engine that is away.
struct Waiting {
    job: Job,
    /// When it first reached the engine thread: the held jobs keep this order.
    arrived: Instant,
    /// When its wait began: its arrival, or the engine's hand-back of a queued turn.
    since: Instant,
}

/// Hands turns and commands to the `engine` thread, which makes the C6 calls in order, so the
/// loop thread never waits for the engine.
pub struct Link {
    /// The engine thread's queue; the chats' readers hold it only weakly ([`Back`]), so its
    /// drop at [`Link::finish`] ends that thread.
    jobs: Arc<mpsc::Sender<Job>>,
    worker: JoinHandle<()>,
    outbox: Outbox,
    counts: Counts,
    stash: Option<Stash>,
    language: Language,
}

impl Link {
    /// Starts the engine thread over `client` with [`Hold::DEFAULT`]; replies and notices go
    /// out through `outbox`, with the dates of `/status` and the reset time of an exhausted quota
    /// in `zone` and the command and failure replies in `language`, and voice transcripts are echoed when
    /// `echo_transcripts` holds.
    ///
    /// # Errors
    /// The thread could not be spawned.
    pub fn start(
        client: c6::Client,
        outbox: Outbox,
        zone: Zone,
        language: Language,
        echo_transcripts: bool,
    ) -> io::Result<Self> {
        Self::start_holding(
            client,
            outbox,
            zone,
            language,
            echo_transcripts,
            Hold::DEFAULT,
        )
    }

    /// [`Self::start`] whose engine thread holds work for an engine away by `hold`.
    ///
    /// # Errors
    /// The thread could not be spawned.
    pub fn start_holding(
        client: c6::Client,
        outbox: Outbox,
        zone: Zone,
        language: Language,
        echo_transcripts: bool,
        hold: Hold,
    ) -> io::Result<Self> {
        let (jobs, inbox) = mpsc::channel();
        let jobs = Arc::new(jobs);
        let back = Back(Arc::downgrade(&jobs));
        let worker = Worker {
            followers: Followers::new(client.clone(), outbox.clone(), language, zone.clone(), back),
            sessions: Sessions {
                client,
                chats: HashMap::new(),
            },
            outbox: outbox.clone(),
            zone,
            language,
            engine_failed: FailureReply::EngineUnreachable.text(language),
            restarting: FailureReply::EngineRestarting.text(language),
            echo_transcripts,
            hold,
            held: VecDeque::new(),
            next_try: Instant::now(),
        };
        let worker = spawn_vital("engine", move || worker.run(&inbox))?;
        Ok(Self {
            jobs,
            worker,
            outbox,
            counts: Counts::default(),
            stash: None,
            language,
        })
    }

    /// Answers the owner's stash requests from `stash` (ADR-0128) on the loop thread, never
    /// through the engine; without one they get a fixed refusal.
    #[must_use]
    pub fn with_stash(mut self, stash: Stash) -> Self {
        self.stash = Some(stash);
        self
    }

    /// Outputs dispatched so far.
    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// Waits until every queued turn and command has been handed to the engine, then stops
    /// reading the turns at once. A job still held for an engine that is away gets
    /// [`FailureReply::EngineRestarting`] at once: the stop does not wait for the engine.
    ///
    /// # Errors
    /// [`Closed`] when the engine thread ended abnormally.
    pub fn finish(self) -> Result<(), Closed> {
        drop(self.jobs);
        self.worker.join().map_err(|_| Closed)
    }

    fn queue(&self, chat_id: i64, job: Job) {
        if self.jobs.send(job).is_err() {
            eprintln!("paseka-tg: engine thread gone, work for chat {chat_id} dropped");
        }
    }
}

impl Dispatch for Link {
    fn dispatch(&mut self, output: Output) {
        match output {
            Output::Turn(turn) => {
                self.counts.turns += 1;
                self.queue(turn.chat_id, Job::Turn(turn));
            }
            Output::Command {
                chat_id,
                message_id,
                command,
            } => {
                self.counts.commands += 1;
                self.queue(
                    chat_id,
                    Job::Command {
                        chat_id,
                        message_id,
                        command,
                    },
                );
            }
            Output::Stash {
                chat_id,
                message_id,
                request,
                owner_language,
            } => {
                self.counts.commands += 1;
                let (text, markup, event) = match self.stash.as_mut() {
                    Some(stash) => {
                        let reply = stash.answer(&request, owner_language, Instant::now());
                        (reply.text, reply.markup, reply.event)
                    }
                    None => ("The secret store is not set up.".to_owned(), None, None),
                };
                if let Err(e) = self.outbox.plain(chat_id, Some(message_id), text, markup) {
                    eprintln!("paseka-tg: reply to chat {chat_id} dropped: {e}");
                }
                // The assistant learns of a saved or deleted secret at once: an internal turn
                // with its name and comment, never its value, after the owner's reply.
                if let Some(event) = event {
                    self.counts.turns += 1;
                    self.queue(chat_id, Job::Turn(system_event(chat_id, event)));
                }
            }
            Output::Feedback {
                chat_id,
                message_id,
                request,
            } => {
                self.counts.commands += 1;
                super::feedback::spawn(&self.outbox, chat_id, message_id, request, self.language);
            }
            Output::Dashboard {
                chat_id,
                message_id,
            } => {
                self.counts.commands += 1;
                super::dashboard::spawn(&self.outbox, chat_id, message_id, self.language);
            }
            Output::Notice {
                chat_id,
                reply_to,
                text,
            } => {
                self.counts.notices += 1;
                deliver(&self.outbox, chat_id, Some(reply_to), text);
            }
        }
    }
}

/// An internal turn of `chat_id` whose prompt is the system event `text`; its answer is a plain
/// message, not a reply.
fn system_event(chat_id: i64, text: String) -> Turn {
    Turn {
        chat_id,
        message_id: None,
        update_id: 0,
        date: 0,
        kind: MessageKind::Text,
        text,
        context: None,
        attachments: Vec::new(),
        transcripts: Vec::new(),
        reply: None,
        internal: true,
    }
}

struct Worker {
    followers: Followers,
    sessions: Sessions,
    outbox: Outbox,
    zone: Zone,
    language: Language,
    engine_failed: &'static str,
    restarting: &'static str,
    echo_transcripts: bool,
    hold: Hold,
    /// The jobs waiting for the engine in arrival order.
    held: VecDeque<Waiting>,
    /// When the oldest held job is tried again.
    next_try: Instant,
}

/// The session of each chat that sent work, on one client.
struct Sessions {
    client: c6::Client,
    chats: HashMap<i64, ChatSession>,
}

impl Sessions {
    fn of(&mut self, chat_id: i64) -> &mut ChatSession {
        self.chats
            .entry(chat_id)
            .or_insert_with(|| ChatSession::new(self.client.clone(), chat_id))
    }
}

impl Worker {
    fn run(mut self, inbox: &Receiver<Job>) {
        loop {
            let received = if self.held.is_empty() {
                inbox.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                inbox.recv_timeout(self.next_try.saturating_duration_since(Instant::now()))
            };
            match received {
                Ok(job) => self.arrive(job),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            // Due also while jobs keep arriving.
            if !self.held.is_empty() && Instant::now() >= self.next_try {
                self.retry();
            }
        }
        // The stop: what the engine takes now goes, the rest is answered.
        self.hand_over();
        for waiting in std::mem::take(&mut self.held) {
            let why = format!(
                "held {} s, the channel is stopping",
                waiting.since.elapsed().as_secs()
            );
            self.give_up(&waiting.job, &why);
        }
        self.followers.stop();
    }

    /// Takes `job` off the queue: echoes a turn's transcripts, then runs it, or holds it behind
    /// the held ones; a turn the engine handed back is held among them in its arrival order.
    fn arrive(&mut self, job: Job) {
        let now = Instant::now();
        let arrived = match &job {
            Job::HandedBack(submitted) => submitted.arrived,
            Job::Turn(turn) => {
                self.echo(turn);
                now
            }
            Job::Command { .. } => now,
        };
        let waiting = Waiting {
            job,
            arrived,
            since: now,
        };
        if let Job::HandedBack(_) = waiting.job {
            self.take_back(waiting);
            return;
        }
        if !self.held.is_empty() {
            self.hold(waiting, None);
            return;
        }
        if let Err(away) = self.attempt(&waiting) {
            self.next_try = Instant::now() + self.hold.retry;
            self.hold(waiting, Some(&away));
        }
    }

    /// Holds `waiting` behind the held ones, or answers it when they are at the cap; `away` is
    /// the refusal of its own attempt, if it had one.
    fn hold(&mut self, waiting: Waiting, away: Option<&c6::Error>) {
        let held = self.held.len();
        if held >= self.hold.max {
            self.give_up(&waiting.job, &format!("{held} already held"));
            return;
        }
        match away {
            Some(e) => eprintln!(
                "paseka-tg: the engine cannot take {} yet ({e}); held, {} waiting",
                waiting.job.label(),
                held + 1
            ),
            None => eprintln!(
                "paseka-tg: {} held behind {held} waiting for the engine",
                waiting.job.label()
            ),
        }
        self.held.push_back(waiting);
    }

    /// Holds `waiting`, a turn the engine handed back unstarted, among the held jobs in
    /// arrival order, its wait counted from the hand-back; answers it when they are at the cap.
    /// The engine is draining, so its next attempt waits for the retry.
    fn take_back(&mut self, waiting: Waiting) {
        let held = self.held.len();
        if held >= self.hold.max {
            let why = format!("handed back by the engine, {held} already held");
            self.give_up(&waiting.job, &why);
            return;
        }
        eprintln!(
            "paseka-tg: the engine handed {} back unstarted; held, {} waiting",
            waiting.job.label(),
            held + 1
        );
        if self.held.is_empty() {
            self.next_try = waiting.since + self.hold.retry;
        }
        let at = self.held.partition_point(|w| w.arrived <= waiting.arrived);
        self.held.insert(at, waiting);
    }

    /// Hands the held jobs to the engine, then answers those held longer than the wait.
    fn retry(&mut self) {
        self.hand_over();
        let now = Instant::now();
        let wait = self.hold.wait;
        let (expired, held): (VecDeque<_>, VecDeque<_>) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(|w| now.saturating_duration_since(w.since) >= wait);
        self.held = held;
        for waiting in expired {
            let why = format!(
                "held {} s, the engine is still away",
                now.saturating_duration_since(waiting.since).as_secs()
            );
            self.give_up(&waiting.job, &why);
        }
        self.next_try = now + self.hold.retry;
    }

    /// Runs the held jobs oldest first until the engine is away for one.
    fn hand_over(&mut self) {
        while let Some(waiting) = self.held.pop_front() {
            if self.attempt(&waiting).is_err() {
                self.held.push_front(waiting);
                return;
            }
            eprintln!(
                "paseka-tg: held {} handed to the engine after {} s",
                waiting.job.label(),
                waiting.since.elapsed().as_secs()
            );
        }
    }

    /// Answers `job` with the restarting reply instead of handing it over, for `why`.
    fn give_up(&self, job: &Job, why: &str) {
        eprintln!("paseka-tg: {} given up: {why}", job.label());
        deliver(&self.outbox, job.chat_id(), job.reply_to(), self.restarting);
    }

    /// Runs the job of `waiting` on the engine: `Ok` once the engine took it or its failure
    /// was answered; the error of a call the engine was away for, with nothing sent to the
    /// owner.
    fn attempt(&mut self, waiting: &Waiting) -> Result<(), c6::Error> {
        match &waiting.job {
            Job::Turn(turn) => self.turn(turn, false, waiting.arrived),
            Job::HandedBack(submitted) => {
                self.turn(&submitted.turn, submitted.fresh, waiting.arrived)
            }
            Job::Command {
                chat_id,
                message_id,
                command,
            } => self.command(*chat_id, *message_id, command),
        }
    }

    fn echo(&self, turn: &Turn) {
        if !self.echo_transcripts {
            return;
        }
        for transcript in &turn.transcripts {
            if let Err(e) = self
                .outbox
                .echo(turn.chat_id, format!("🎙️ \"{transcript}\""))
            {
                eprintln!("paseka-tg: echo to chat {} dropped: {e}", turn.chat_id);
            }
        }
    }

    /// Submits `turn`, which first arrived at `arrived`, and has its chat's reader follow it;
    /// with `fresh` it starts a new session of the key, as its first submission did.
    fn turn(&mut self, turn: &Turn, fresh: bool, arrived: Instant) -> Result<(), c6::Error> {
        let session = self.sessions.of(turn.chat_id);
        if fresh {
            session.start_fresh();
        }
        let fresh = session.starts_fresh();
        let accepted = session.submit_turn(turn);
        let failure = session.take_failure();
        let followed = match accepted {
            Ok(id) => {
                let submitted = Submitted {
                    turn: turn.clone(),
                    fresh,
                    arrived,
                };
                self.followers.follow(id, submitted)
            }
            Err(e) => {
                let failure = unless_away(failure)?;
                failed(turn.chat_id, &e.message, failure.as_ref());
                deliver(
                    &self.outbox,
                    turn.chat_id,
                    turn.message_id,
                    self.engine_failed,
                );
                return Ok(());
            }
        };
        if let Err(e) = followed {
            eprintln!(
                "paseka-tg: reader of chat {} not started: {e}",
                turn.chat_id
            );
            deliver(
                &self.outbox,
                turn.chat_id,
                turn.message_id,
                self.engine_failed,
            );
        }
        Ok(())
    }

    /// Runs `command`; an engine C6 error is the reply only for `/model <alias>`, as the
    /// reference shows a failed switch.
    fn command(
        &mut self,
        chat_id: i64,
        message_id: i64,
        command: &Command,
    ) -> Result<(), c6::Error> {
        let session = self.sessions.of(chat_id);
        let reply = run_command(session, command, &self.zone, self.language);
        let failure = unless_away(session.take_failure())?;
        let text = match (reply, &failure) {
            (Ok(text), None | Some(c6::Error::Remote { .. })) => text,
            (Ok(_), Some(e)) => {
                failed(chat_id, &e.to_string(), failure.as_ref());
                self.engine_failed.to_owned()
            }
            (Err(e), _) => {
                failed(chat_id, &e.message, failure.as_ref());
                self.engine_failed.to_owned()
            }
        };
        deliver(&self.outbox, chat_id, Some(message_id), text);
        Ok(())
    }
}

/// `failure` as it is, or its error when the engine was away for the call.
fn unless_away(failure: Option<c6::Error>) -> Result<Option<c6::Error>, c6::Error> {
    match failure {
        Some(e) if e.engine_away() => Err(e),
        other => Ok(other),
    }
}

/// Spawns thread `name` running `body`. A panic in `body` writes one stderr line and exits the
/// process with status 1 at once, as the abort of the release build does, so no later work is
/// dropped and the updates not yet confirmed are polled again after the restart.
///
/// # Errors
/// The thread could not be spawned.
pub fn spawn_vital(name: &str, body: impl FnOnce() + Send + 'static) -> io::Result<JoinHandle<()>> {
    let label = name.to_owned();
    thread::Builder::new().name(label.clone()).spawn(move || {
        let Err(payload) = panic::catch_unwind(AssertUnwindSafe(body)) else {
            return;
        };
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("no message");
        let _ = writeln!(
            io::stderr().lock(),
            "paseka-tg: {label} thread panicked: {}",
            message.replace('\n', " ")
        );
        process::exit(1);
    })
}

fn failed(chat_id: i64, message: &str, failure: Option<&c6::Error>) {
    match failure {
        Some(e) => eprintln!("paseka-tg: engine call for chat {chat_id} failed: {e}"),
        None => eprintln!("paseka-tg: engine call for chat {chat_id} failed: {message}"),
    }
}

fn deliver(outbox: &Outbox, chat_id: i64, reply_to: Option<i64>, text: impl Into<String>) {
    if let Err(e) = outbox.deliver(chat_id, reply_to, text) {
        eprintln!("paseka-tg: reply to chat {chat_id} dropped: {e}");
    }
}
