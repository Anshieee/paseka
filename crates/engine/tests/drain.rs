//! The drain of `paseka-engine serve` at a stop (ADR-0170). Through the built binary and its C6
//! socket, its turns on the fake gateway: SIGTERM during a turn lets it end, keeps its outcome,
//! hands the turn queued behind it back unstarted to its held reader and exits 0
//! within the bound, SIGTERM or SIGINT while idle exits at once, and an inbox event offered
//! during the drain is refused, so it stays with the inbox, and runs once after the restart.
//! Through `paseka_engine::serve::Server` on socketpairs: the bound interrupts an attached turn,
//! and the drain waits for an ended turn's last event to be read, for an inbox turn's delivery
//! to be read by `status` and for the hand-back of a queued turn to be read. The drain's answers
//! keep the wire of v0.1.0-alpha.9: code `internal`, status 500 and the message a channel of it
//! matches.

#![allow(missing_docs, clippy::unwrap_used)]

mod c6_wire;
mod fake_gateway;

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use c6_wire::{
    OWNER, call_server, config, connect, ended, ending, events_request, hold_inbox, inject,
    is_idle, open_inbox, parse, post, prompt, read_inbox, read_page, report, report_delivery,
    request, setup, start, submit, turn_events, until_ended,
};
use fake_gateway::{Answer, FakeGateway, Scratch, route, stop, text, text_step, turns, usage};
use paseka_contracts::generated::c4g::StopReason;
use paseka_contracts::generated::c6::{
    Ack, Delivery, Error as WireError, ErrorCode, InboxTurns, InjectResponse, SessionStatus,
    SubmitTurnResponse, TurnEventType, TurnEventsPage, TurnOutcome, TurnReport, TurnState,
};
use paseka_engine::journal::Journal;
use paseka_engine::serve::{
    DRAINING, Detach, Drain, Drained, Ending, HANDED_BACK, Input, READ_TIMEOUT, RETRY_AFTER_S,
    Runner, STOPPING, Server,
};
use paseka_engine::tools::Interrupt;
use rustix::process::Signal;
use serde_json::{Value, json};

/// How long the binary may take to exit once nothing holds its drain: far below the 150 s of
/// the deployed drain.
const EXIT: Duration = Duration::from_secs(10);

/// A turn the fake answers with `reply` once released.
fn held(reply: &str) -> Answer {
    Answer::Held(vec![route(), text(reply), usage(3), stop(StopReason::End)])
}

/// Reads the events of `turn` of `session` with `turn_events` as a channel does, up to its
/// `end`; the types of all its events.
fn read_to_end(socket: &Path, session: &str, turn: &str) -> Vec<TurnEventType> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut types = Vec::new();
    loop {
        let page = turn_events(socket, session, turn, types.len() as u64);
        types.extend(page.events.iter().map(|e| e.r#type));
        if types.last() == Some(&TurnEventType::End) {
            return types;
        }
        assert!(Instant::now() < deadline, "{turn} did not end: {types:?}");
    }
}

/// `role: text` of each journaled message of session `session` in `dir`.
fn journaled(dir: &Scratch, session: u64) -> Vec<String> {
    Journal::open(&dir.path("journal.sqlite3"))
        .unwrap()
        .records(session)
        .unwrap()
        .into_iter()
        .map(|m| {
            format!(
                "{}: {}",
                m.message["role"].as_str().unwrap(),
                m.message["content"][0]["text"].as_str().unwrap_or("-")
            )
        })
        .collect()
}

/// The message of a call the draining engine refused, with code `internal` and status 500 as in
/// v0.1.0-alpha.9.
fn refusal(response: &c6_wire::Response) -> String {
    assert!(
        response
            .head
            .starts_with("HTTP/1.1 500 Internal Server Error\r\n"),
        "{}",
        response.head
    );
    let error: WireError = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(error.code, ErrorCode::Internal, "{}", error.message);
    error.message
}

/// Compatibility with v0.1.0-alpha.9: its channel tells the drain by code `internal` and the
/// start of the message, and its C6 client does not parse the code `stopping`.
#[test]
fn the_drains_answers_keep_the_code_and_the_text_a_v0_1_0_alpha_9_channel_matches() {
    assert_eq!(DRAINING, ErrorCode::Internal);
    assert_eq!(
        STOPPING,
        "the engine is stopping; send it again once the engine is back"
    );
    assert!(
        HANDED_BACK.starts_with("the engine is stopping"),
        "{HANDED_BACK}"
    );
}

#[test]
fn sigterm_during_a_turn_lets_it_end_keeps_its_outcome_and_exits_0_within_the_bound() {
    let (fake, dir, mut engine) = setup(vec![held("the answer")]);
    let s = engine.socket.clone();
    let turn = prompt(&s, "chat", "the question");
    assert!(fake.wait_hanging("s1-t1-"));
    let queued = submit(
        &s,
        &json!({"session": "chat", "prompt": "the next question"}),
    );
    assert_eq!((queued.accepted, queued.position), (true, Some(1)));
    let queued = queued.turn.unwrap();
    // A reader waits for the queued turn; the channel follows the running one past its `start`.
    let waiting = connect(&s, &events_request("chat", &queued, 0));
    let follow = connect(&s, &events_request("chat", &turn, 1));

    engine.signal(Signal::TERM);
    assert_eq!(
        engine.stderr_starting("paseka-engine: stopping: "),
        "paseka-engine: stopping: 1 attached and 0 detached turns may run to their end within \
         120 s; 1 queued turns are handed back unstarted\n"
    );
    let refused = refusal(&post(
        &s,
        "submit_turn",
        &json!({"session": "other", "prompt": "a new turn"}),
    ));
    assert_eq!(refused, STOPPING);
    assert_eq!(
        engine.exit_within(Duration::from_millis(300)),
        None,
        "the turn still runs"
    );

    fake.release();
    let page = read_page(follow);
    let events: Vec<(TurnEventType, Option<&str>)> = page
        .events
        .iter()
        .map(|e| (e.r#type, e.text.as_deref()))
        .collect();
    assert_eq!(
        events,
        [
            (TurnEventType::Final, Some("the answer")),
            (TurnEventType::End, None)
        ]
    );
    assert_eq!(page.events[1].outcome, Some(TurnOutcome::Completed));
    // The queued turn did not start once the running one ended: its reader gets it back.
    let mut answer = Vec::new();
    let mut waiting = waiting;
    waiting.read_to_end(&mut answer).unwrap();
    assert_eq!(refusal(&parse(&answer)), HANDED_BACK);
    assert_eq!(
        engine.stderr_starting("paseka-engine: queued turn "),
        format!(
            "paseka-engine: queued turn {queued} handed back unstarted: the engine is stopping\n"
        )
    );
    let status = engine
        .exit_within(EXIT)
        .expect("exits once the turn and the hand-back were read");
    assert_eq!(status.code(), Some(0));
    assert_eq!(
        engine.stderr_starting("paseka-engine: stopped"),
        "paseka-engine: stopped\n"
    );
    assert_eq!(
        turns(&fake).len(),
        1,
        "neither the refused nor the handed-back turn ran"
    );
    assert_eq!(
        journaled(&dir, 1),
        ["user: the question", "assistant: the answer"]
    );
}

#[test]
fn sigterm_or_sigint_while_idle_exits_0_at_once() {
    for signal in [Signal::TERM, Signal::INT] {
        let (_fake, _dir, mut engine) = setup(vec![text_step("hi")]);
        let s = engine.socket.clone();
        let turn = prompt(&s, "chat", "hello");
        // A turn the channel read to its end leaves nothing to wait for.
        assert_eq!(
            read_to_end(&s, "chat", &turn),
            [
                TurnEventType::Start,
                TurnEventType::Final,
                TurnEventType::End
            ]
        );

        let signalled = Instant::now();
        engine.signal(signal);
        let status = engine.exit_within(EXIT).expect("exits");
        let took = signalled.elapsed();
        assert_eq!(status.code(), Some(0), "{signal:?}");
        assert!(took < Duration::from_secs(2), "{signal:?}: {took:?}");
        assert_eq!(
            engine.stderr_starting("paseka-engine: stopping: "),
            "paseka-engine: stopping: 0 attached and 0 detached turns may run to their end \
             within 120 s; 0 queued turns are handed back unstarted\n"
        );
        assert_eq!(
            engine.stderr_starting("paseka-engine: stopped"),
            "paseka-engine: stopped\n"
        );
    }
}

#[test]
fn an_event_offered_during_the_drain_stays_with_the_inbox_and_runs_once_after_the_restart() {
    let fake = FakeGateway::start(vec![held("done"), text_step("noted")]);
    let dir = Scratch::new();
    let settings = config(&dir.0, fake.socket(), &dir.path("c6.sock"));
    let mut engine = start(&dir.0, &settings);
    let s = engine.socket.clone();
    // The owner session (journal session 1) is free; another session runs a turn.
    let hold = open_inbox(&s);
    let turn = prompt(&s, "chat", "a long task");
    assert!(fake.wait_hanging("s2-t1-"));
    assert!(is_idle(&s).idle);

    engine.signal(Signal::TERM);
    engine.stderr_starting("paseka-engine: stopping: ");
    assert!(!is_idle(&s).idle, "a draining engine is busy for the inbox");
    assert_eq!(
        inject(&s, "e1", 1),
        InjectResponse {
            accepted: false,
            session_id: None,
            retry_after_s: Some(RETRY_AFTER_S),
            turn: None,
        },
        "refused as by a busy owner session, so the inbox retries it later"
    );
    fake.release();
    read_to_end(&s, "chat", &turn);
    assert_eq!(engine.exit_within(EXIT).unwrap().code(), Some(0));
    drop(hold);
    let journal = Journal::open(&dir.path("journal.sqlite3")).unwrap();
    assert_eq!(
        journal.delivery("e1", Duration::from_secs(1)).unwrap(),
        None,
        "the refused offer left no delivery record"
    );
    assert_eq!(journaled(&dir, 1), Vec::<String>::new());
    drop(journal);

    // The inbox claims the event again after its retry delay, with the next attempt.
    let engine = start(&dir.0, &settings);
    let s = engine.socket.clone();
    let hold = hold_inbox(&s, OWNER);
    let accepted = inject(&s, "e1", 2);
    assert!(accepted.accepted, "{accepted:?}");
    let turn = accepted.turn.unwrap();
    assert_eq!(read_inbox(hold).turn.as_ref(), Some(&turn));
    assert_eq!(
        read_to_end(&s, OWNER, &turn),
        [
            TurnEventType::Start,
            TurnEventType::Final,
            TurnEventType::End
        ]
    );
    assert_eq!(
        ended(&s, OWNER, &turn).outcome,
        Some(TurnOutcome::Completed)
    );
    assert!(report_delivery(&s, OWNER, &turn, "sent").ok);
    assert_eq!(report(&s, OWNER, &turn).delivery, Some(Delivery::Sent));
    assert_eq!(turns(&fake).len(), 2);
    assert_eq!(
        journaled(&dir, 1),
        ["user: RESULT of e1.", "assistant: noted"]
    );
}

/// Runs every turn until its interrupt fires, then ends it `interrupted`.
struct Endless;

impl Runner for Endless {
    fn run(&self, _: &Input, interrupt: &Interrupt, _: &Detach, _: &mut dyn FnMut(&str)) -> Ending {
        while !interrupt.is_interrupted() {
            std::thread::sleep(Duration::from_millis(5));
        }
        ending(TurnOutcome::Interrupted)
    }
}

/// Answers every turn at once as completed.
struct Instantly;

impl Runner for Instantly {
    fn run(&self, _: &Input, _: &Interrupt, _: &Detach, _: &mut dyn FnMut(&str)) -> Ending {
        ending(TurnOutcome::Completed)
    }
}

/// Runs each turn until `release` is set, then ends it completed; `ran` counts the turns it ran.
#[derive(Default)]
struct Gated {
    release: AtomicBool,
    ran: AtomicUsize,
}

impl Runner for Gated {
    fn run(&self, _: &Input, _: &Interrupt, _: &Detach, _: &mut dyn FnMut(&str)) -> Ending {
        self.ran.fetch_add(1, Ordering::SeqCst);
        while !self.release.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        ending(TurnOutcome::Completed)
    }
}

/// A server whose turns `runner` runs over a journal in `dir`, for this process's uid.
fn server_with(dir: &Scratch, runner: Arc<dyn Runner>) -> Server {
    let uid = rustix::process::geteuid().as_raw();
    c6_wire::server_with(dir, runner, uid, READ_TIMEOUT)
}

/// The body of the answer `server` gives to `method` with `body`.
fn call(server: &Server, method: &str, body: &Value) -> Vec<u8> {
    call_server(server, method, body).body
}

/// The report of `turn` of `session` that `server` gives.
fn report_of(server: &Server, session: &str, turn: &str) -> TurnReport {
    let status: SessionStatus = serde_json::from_slice(&call(
        server,
        "status",
        &json!({"session": session, "turn": turn}),
    ))
    .unwrap();
    status.turn.unwrap()
}

/// A turn of `session` with `prompt` submitted to `server`.
fn submitted(server: &Server, session: &str, prompt: &str) -> String {
    let answer: SubmitTurnResponse = serde_json::from_slice(&call(
        server,
        "submit_turn",
        &json!({"session": session, "prompt": prompt}),
    ))
    .unwrap();
    answer.turn.unwrap()
}

#[test]
fn an_attached_turn_still_running_at_the_bound_is_interrupted_and_ends_before_the_drain() {
    let dir = Scratch::new();
    let server = server_with(&dir, Arc::new(Endless));
    let turn = submitted(&server, "chat", "forever");
    let drain = Drain {
        bound: Duration::from_millis(200),
        unwind: Duration::from_secs(5),
        handoff: Duration::ZERO,
        linger: Duration::ZERO,
    };
    let started = Instant::now();
    let drained = server.stopper().drain(&drain);
    let took = started.elapsed();

    assert_eq!(
        drained,
        Drained {
            interrupted: 1,
            cut: 0
        }
    );
    assert!(
        took >= drain.bound && took < drain.bound + drain.unwind,
        "{took:?}"
    );
    let report = report_of(&server, "chat", &turn);
    assert_eq!(
        (report.state, report.outcome),
        (TurnState::Ended, Some(TurnOutcome::Interrupted))
    );
    let refused: WireError = serde_json::from_slice(&call(
        &server,
        "submit_turn",
        &json!({"session": "chat", "prompt": "after the stop"}),
    ))
    .unwrap();
    assert_eq!(
        (refused.code, refused.message.as_str()),
        (ErrorCode::Internal, STOPPING)
    );
}

#[test]
fn the_drain_waits_for_an_ended_turns_last_event_to_be_read() {
    let dir = Scratch::new();
    let server = server_with(&dir, Arc::new(Instantly));
    let turn = submitted(&server, "chat", "hi");
    until_ended(&turn, || report_of(&server, "chat", &turn));
    let drain = Drain {
        bound: Duration::from_secs(10),
        unwind: Duration::from_secs(1),
        handoff: Duration::from_secs(10),
        linger: Duration::ZERO,
    };
    let stopper = server.stopper();
    std::thread::scope(|scope| {
        let draining = scope.spawn(|| stopper.drain(&drain));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!draining.is_finished(), "the end of the turn is not read");

        let page: TurnEventsPage = serde_json::from_slice(&call(
            &server,
            "turn_events",
            &json!({"session": "chat", "turn": turn, "after": 0}),
        ))
        .unwrap();
        assert_eq!(
            page.events.last().map(|e| e.r#type),
            Some(TurnEventType::End)
        );
        let read = Instant::now();
        assert_eq!(
            draining.join().unwrap(),
            Drained {
                interrupted: 0,
                cut: 0
            }
        );
        assert!(
            read.elapsed() < Duration::from_secs(5),
            "{:?}",
            read.elapsed()
        );
    });
}

/// Waits at most 10 s until `server` drains: a call that would start a turn is refused with
/// [`STOPPING`] rather than looked up.
fn until_draining(server: &Server) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let answer: WireError = serde_json::from_slice(&call(
            server,
            "rerun_detached",
            &json!({"turn": "no-such-turn"}),
        ))
        .unwrap();
        if (answer.code, answer.message.as_str()) == (ErrorCode::Internal, STOPPING) {
            return;
        }
        assert_eq!(answer.code, ErrorCode::NotFound, "{}", answer.message);
        assert!(Instant::now() < deadline, "the server does not drain");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_queued_turn_is_handed_back_unstarted_and_the_drain_waits_for_the_hand_back_to_be_read() {
    let dir = Scratch::new();
    let runner = Arc::new(Gated::default());
    let server = server_with(&dir, Arc::clone(&runner) as Arc<dyn Runner>);
    let running = submitted(&server, "chat", "first");
    let queued = submitted(&server, "chat", "second");
    let drain = Drain {
        bound: Duration::from_secs(10),
        unwind: Duration::from_secs(1),
        handoff: Duration::from_secs(10),
        linger: Duration::ZERO,
    };
    let stopper = server.stopper();
    std::thread::scope(|scope| {
        let draining = scope.spawn(|| stopper.drain(&drain));
        until_draining(&server);
        runner.release.store(true, Ordering::SeqCst);
        until_ended(&running, || report_of(&server, "chat", &running));
        let page: TurnEventsPage = serde_json::from_slice(&call(
            &server,
            "turn_events",
            &json!({"session": "chat", "turn": running, "after": 0}),
        ))
        .unwrap();
        assert_eq!(
            page.events.last().map(|e| e.r#type),
            Some(TurnEventType::End)
        );
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            !draining.is_finished(),
            "the hand-back of the queued turn is not read"
        );

        let body = json!({"session": "chat", "turn": queued, "after": 0});
        let answer = call_server(&server, "turn_events", &body);
        assert_eq!(answer.status, 500, "{}", answer.head);
        let handed: WireError = serde_json::from_slice(&answer.body).unwrap();
        assert_eq!(
            (handed.code, handed.message.as_str()),
            (ErrorCode::Internal, HANDED_BACK)
        );
        let read = Instant::now();
        assert_eq!(
            draining.join().unwrap(),
            Drained {
                interrupted: 0,
                cut: 0
            }
        );
        assert!(
            read.elapsed() < Duration::from_secs(5),
            "{:?}",
            read.elapsed()
        );
    });
    assert_eq!(
        runner.ran.load(Ordering::SeqCst),
        1,
        "the handed-back turn never ran"
    );
    let report = report_of(&server, "chat", &queued);
    assert_eq!(report.state, TurnState::Unknown, "{report:?}");
}

#[test]
fn the_drain_waits_for_an_inbox_turns_delivery_to_be_read_by_status() {
    let dir = Scratch::new();
    let server = server_with(&dir, Arc::new(Instantly));
    call(
        &server,
        "set_route",
        &json!({"session": OWNER, "route": "main"}),
    );
    let (mut channel, end) = UnixStream::pair().unwrap();
    channel
        .write_all(&request(
            "inbox_turns",
            json!({"session": OWNER}).to_string().as_bytes(),
        ))
        .unwrap();
    server.serve(&end);
    drop(end);
    let injected: InjectResponse = serde_json::from_slice(&call(
        &server,
        "inject",
        &json!({"event_id": "e1", "kind": "task_result", "prompt": "RESULT of e1.",
                "lease": "0123abcd", "attempt": 1}),
    ))
    .unwrap();
    let turn = injected.turn.unwrap();
    let mut handed = Vec::new();
    channel.read_to_end(&mut handed).unwrap();
    let handed: InboxTurns = serde_json::from_slice(&parse(&handed).body).unwrap();
    assert_eq!(handed.turn.as_ref(), Some(&turn));
    until_ended(&turn, || report_of(&server, OWNER, &turn));
    let page: TurnEventsPage = serde_json::from_slice(&call(
        &server,
        "turn_events",
        &json!({"session": OWNER, "turn": turn, "after": 0}),
    ))
    .unwrap();
    assert_eq!(
        page.events.last().map(|e| e.r#type),
        Some(TurnEventType::End)
    );
    let drain = Drain {
        bound: Duration::from_secs(10),
        unwind: Duration::from_secs(1),
        handoff: Duration::from_secs(10),
        linger: Duration::ZERO,
    };
    let stopper = server.stopper();
    std::thread::scope(|scope| {
        let draining = scope.spawn(|| stopper.drain(&drain));
        let ack: Ack = serde_json::from_slice(&call(
            &server,
            "report_delivery",
            &json!({"session": OWNER, "turn": turn, "delivery": "sent"}),
        ))
        .unwrap();
        assert!(ack.ok);
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            !draining.is_finished(),
            "the channel read the turn, the inbox not yet its delivery"
        );

        assert_eq!(
            report_of(&server, OWNER, &turn).delivery,
            Some(Delivery::Sent)
        );
        let read = Instant::now();
        assert_eq!(
            draining.join().unwrap(),
            Drained {
                interrupted: 0,
                cut: 0
            }
        );
        assert!(
            read.elapsed() < Duration::from_secs(5),
            "{:?}",
            read.elapsed()
        );
    });
}
