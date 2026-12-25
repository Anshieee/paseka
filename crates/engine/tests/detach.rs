//! The detach of a long top-level owner turn in `paseka-engine serve` (ADR-0140) through the
//! built binary on its C6 socket, its turns on the fake gateway: the `detached` event within the
//! detach time and a second, the session's next turn at once, the detached turn run once to its
//! end in its background session, run once more on the owner's message when it ends without an
//! answer and then ended `failed`, the turns that stay attached, the default detach time and a
//! queued turn's detach time counted from its own start, the owner call budget, the
//! marks of both turns, the journal answering for a detached turn after a restart, which ends it
//! `lost`, and once memory keeps it no longer, the steer of a running turn by its id, and the
//! "now in the background" block of an owner turn while a detached turn of its session runs.

#![allow(missing_docs, clippy::unwrap_used)]

mod c6_wire;
mod fake_gateway;
mod fake_mcp;

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use c6_wire::{
    Engine, OWNER, command, config, converse, ended, inject, interrupt, open_inbox, report, start,
    submit, turn_events, until_over,
};
use fake_gateway::{
    Answer, FakeGateway, Scratch, call, empty_step, error_event, gateway_error, last_user_texts,
    request, route, stop, text, text_step, tool_step, turns, usage,
};
use fake_mcp::{FakeMcp, Reply, Spec};
use paseka_contracts::config::Language;
use paseka_contracts::generated::c4g::{
    BlockType, ErrorClass, RouteState, RouteStatus, RoutesAnswer, StopReason,
};
use paseka_contracts::generated::c6::{TurnOutcome, TurnState};
use paseka_engine::agent::steer;
use paseka_engine::config::Config;
use paseka_engine::hive::TURN_ENDED_TIMEOUT;
use paseka_engine::journal::Journal;
use paseka_engine::serve::{
    Detaching, HAND_OFF_EN, KEPT_REPORTS, NO_ANSWER_TWICE, RERUN_PROMPT, detaching, hand_off, lost,
};
use serde_json::{Value, json};

/// The detach time of every engine of these tests but the ones that turn it off.
const AFTER: Duration = Duration::from_millis(500);
const CHANNEL: &str = "tg";
const SESSION: &str = "chat";
const SUMMARY: &str =
    "## Goal\nKeep the star count.\n\n## Completed Actions\n1. Counted the stars.";

/// The card the fake hive registers every turn as.
const CARD: &str = "h_0000002a";

/// The settings of an engine in `dir` on `fake` whose owner channel is [`CHANNEL`], with
/// `extra` in `[engine]` and `hive` as its MCP server `hive` when given.
fn settings(dir: &Scratch, fake: &FakeGateway, hive: Option<&FakeMcp>, extra: &str) -> PathBuf {
    let path = config(&dir.0, fake.socket(), &dir.path("c6.sock"));
    let mut text = fs::read_to_string(&path).unwrap();
    writeln!(text, "main_channel = \"{CHANNEL}\"\n{extra}").unwrap();
    if let Some(hive) = hive {
        writeln!(
            text,
            "mcp_servers = \"hive\"\n\n[engine.mcp.hive]\nurl = \"{}\"",
            hive.url()
        )
        .unwrap();
    }
    fs::write(&path, text).unwrap();
    path
}

/// The answer of a `tools/call` with `output` as its structured content.
fn tool_answer(output: &Value) -> Value {
    json!({
        "content": [{"type": "text", "text": output.to_string()}],
        "structuredContent": output,
        "isError": false,
    })
}

/// A hive whose `hive_register_turn` answers [`CARD`] and whose `hive_cancel` and
/// `hive_turn_ended` answer ok, with no tools listed.
fn hive() -> FakeMcp {
    hive_with(Vec::new(), Vec::new())
}

/// The answer of a `hive_register_turn` that registered [`CARD`].
fn registered() -> Reply {
    let created =
        json!({"card_id": CARD, "created": true, "state": "running", "card_class": "turn"});
    Reply::Json(tool_answer(&created))
}

/// A hive that answers each tool of `replies` with its reply and, unless `replies` names it,
/// `hive_register_turn` with [`registered`] and `hive_cancel` and `hive_turn_ended` ok, listing
/// `tools`, each of which answers ok.
fn hive_with(replies: Vec<(&str, Reply)>, tools: Vec<Value>) -> FakeMcp {
    let ok = Reply::Json(tool_answer(&json!({"ok": true})));
    let defaults = [
        ("hive_register_turn", registered()),
        ("hive_cancel", ok.clone()),
        ("hive_turn_ended", ok.clone()),
    ];
    let mut spec = Spec::new(Vec::new());
    for (tool, reply) in replies.into_iter().chain(defaults) {
        if !spec.calls.iter().any(|(scripted, _)| scripted == tool) {
            spec = spec.reply(tool, reply);
        }
    }
    for tool in tools {
        spec = spec.reply(tool["name"].as_str().unwrap(), ok.clone());
        spec.tools.push(tool);
    }
    spec.capabilities = json!({"tools": {}});
    FakeMcp::start(spec)
}

/// The arguments of every `tools/call` of `tool` the hive got, in order.
fn hive_calls(hive: &FakeMcp, tool: &str) -> Vec<Value> {
    hive.seen()
        .iter()
        .filter(|s| s.method() == "tools/call" && s.body["params"]["name"] == tool)
        .map(|s| s.body["params"]["arguments"].clone())
        .collect()
}

/// The `detach_after` line of [`AFTER`].
fn after() -> String {
    format!("detach_after = \"{}\"", AFTER.as_secs_f64())
}

/// A gateway with `script`, a hive and an engine detaching at [`AFTER`] with `extra` in
/// `[engine]`, on a journal `prepare` wrote first.
fn engine(
    script: Vec<Answer>,
    extra: &str,
    prepare: impl FnOnce(&mut Journal),
) -> (FakeGateway, Scratch, Engine, FakeMcp) {
    let fake = FakeGateway::start(script);
    let hive = hive();
    let (dir, engine) = engine_on(&fake, &hive, extra, prepare);
    (fake, dir, engine, hive)
}

/// An engine on `fake` and `hive` detaching at [`AFTER`] with `extra` in `[engine]`, on a
/// journal `prepare` wrote first.
fn engine_on(
    fake: &FakeGateway,
    hive: &FakeMcp,
    extra: &str,
    prepare: impl FnOnce(&mut Journal),
) -> (Scratch, Engine) {
    let dir = Scratch::new();
    prepare(&mut Journal::open(&dir.path("journal.sqlite3")).unwrap());
    let path = settings(&dir, fake, Some(hive), &format!("{}\n{extra}", after()));
    let engine = start(&dir.0, &path);
    (dir, engine)
}

/// Submits `prompt` to [`SESSION`] on the owner's channel; its turn id.
fn owner(socket: &Path, prompt: &str) -> String {
    let answer = submit(
        socket,
        &json!({"session": SESSION, "prompt": prompt, "channel": CHANNEL}),
    );
    assert!(answer.accepted);
    answer.turn.unwrap()
}

/// A turn the fake answers with `reply` once released.
fn held(reply: &str) -> Answer {
    Answer::Held(vec![route(), text(reply), usage(3), stop(StopReason::End)])
}

/// The events of turn `turn` of `session` read from the first until one is `detached`.
fn until_detached(socket: &Path, session: &str, turn: &str) -> Value {
    let mut events = Vec::new();
    loop {
        let page = turn_events(socket, session, turn, events.len() as u64);
        events.extend(page.events);
        let last = events.last().map(|e| e.r#type.as_str());
        assert_ne!(last, Some("end"), "{turn} ended attached");
        if last == Some("detached") {
            return serde_json::to_value(&events).unwrap();
        }
    }
}

/// The events of turn `turn` of `session` from the first.
fn events(socket: &Path, session: &str, turn: &str) -> Value {
    serde_json::to_value(turn_events(socket, session, turn, 0).events).unwrap()
}

/// `start` and `detached` with the hand-off, the events of a turn detached before any interim.
fn detached_at_once() -> Value {
    json!([
        {"seq": 1, "type": "start"},
        {"seq": 2, "type": "detached", "text": HAND_OFF_EN, "card": CARD},
    ])
}

/// The journal of `dir`, read-only beside the engine's writer.
fn journal(dir: &Scratch) -> Journal {
    Journal::open_read_only(&dir.path("journal.sqlite3")).unwrap()
}

/// `(turn, role, text)` of every message of `session` that is one text block.
fn texts(journal: &Journal, session: u64) -> Vec<(u64, String, String)> {
    journal
        .records(session)
        .unwrap()
        .into_iter()
        .filter(|m| m.message["content"][0]["type"] == "text")
        .map(|m| {
            (
                m.turn,
                m.message["role"].as_str().unwrap().to_owned(),
                m.message["content"][0]["text"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn said(turn: u64, role: &str, text: &str) -> (u64, String, String) {
    (turn, role.to_owned(), text.to_owned())
}

/// The content and error flag of the result of call `id` in the `n`th turn request of `fake`.
fn result(fake: &FakeGateway, n: usize, id: &str) -> (String, bool) {
    let sent = request(&turns(fake)[n]);
    let block = sent
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .find(|b| b.r#type == BlockType::ToolResult && b.id.as_deref() == Some(id))
        .unwrap_or_else(|| panic!("no result of {id}"));
    (block.content.clone().unwrap(), block.is_error.unwrap())
}

#[test]
fn a_slow_owner_turn_is_detached_within_n_and_a_second_with_one_hand_off_in_chat_and_journal() {
    let (fake, dir, engine, _hive) = engine(vec![held("There are 42.")], "", |_| {});
    let s = &engine.socket;

    let started = Instant::now();
    let turn = owner(s, "Count the stars.");
    let detached = until_detached(s, SESSION, &turn);

    assert!(started.elapsed() < AFTER + Duration::from_secs(1));
    assert_eq!(detached, detached_at_once());
    assert_eq!(report(s, SESSION, &turn).state, TurnState::Running);
    fake.release();
    assert_eq!(
        ended(s, SESSION, &turn).outcome,
        Some(TurnOutcome::Completed)
    );
    let after = turn_events(s, SESSION, &turn, 2);
    assert_eq!((after.state, after.events.len()), (TurnState::Ended, 0));
    let journal = journal(&dir);
    assert_eq!(
        texts(&journal, 1),
        [
            said(1, "user", "Count the stars."),
            said(1, "assistant", HAND_OFF_EN),
        ]
    );
    let background = journal.session_by_id(2).unwrap();
    assert_eq!(
        (
            background.key.as_str(),
            background.parent,
            background.detached_turn
        ),
        (SESSION, Some(1), Some(turn))
    );
    assert_eq!(
        texts(&journal, 2),
        [
            said(1, "user", "Count the stars."),
            said(1, "assistant", "There are 42."),
        ]
    );
}

#[test]
fn the_hand_off_is_the_install_language_s_in_the_event_and_in_the_owner_history() {
    let (fake, dir, engine, _hive) = engine(vec![held("Их 42.")], "language = \"ru\"", |_| {});
    let s = &engine.socket;

    let turn = owner(s, "Посчитай звёзды.");
    let detached = until_detached(s, SESSION, &turn);
    fake.release();
    ended(s, SESSION, &turn);

    let line = hand_off(Language::Ru);
    assert_eq!(detached[1]["text"], line);
    assert_eq!(
        texts(&journal(&dir), 1),
        [
            said(1, "user", "Посчитай звёзды."),
            said(1, "assistant", line),
        ]
    );
}

#[test]
fn the_queued_and_the_next_owner_message_run_at_once_and_end_while_the_detached_turn_runs() {
    let (fake, dir, engine, _hive) = engine(
        vec![
            held("The long answer."),
            text_step("The queued answer."),
            text_step("The later answer."),
        ],
        "",
        |_| {},
    );
    let s = &engine.socket;

    let long = owner(s, "A long task.");
    let queued = submit(
        s,
        &json!({"session": SESSION, "prompt": "A quick question.", "channel": CHANNEL}),
    );
    assert_eq!(queued.position, Some(1));
    let queued = queued.turn.unwrap();
    until_detached(s, SESSION, &long);
    assert_eq!(
        ended(s, SESSION, &queued).outcome,
        Some(TurnOutcome::Completed)
    );
    let later = submit(
        s,
        &json!({"session": SESSION, "prompt": "A later question.", "channel": CHANNEL}),
    );
    assert_eq!(later.position, Some(0));
    let later = later.turn.unwrap();
    assert_eq!(
        ended(s, SESSION, &later).outcome,
        Some(TurnOutcome::Completed)
    );

    assert_eq!(report(s, SESSION, &long).state, TurnState::Running);
    assert_eq!(
        events(s, SESSION, &later),
        json!([
            {"seq": 1, "type": "start"},
            {"seq": 2, "type": "final", "text": "The later answer."},
            {"seq": 3, "type": "end", "outcome": "completed"},
        ])
    );
    fake.release();
    assert_eq!(
        ended(s, SESSION, &long).outcome,
        Some(TurnOutcome::Completed)
    );
    assert_eq!(
        texts(&journal(&dir), 1),
        [
            said(1, "user", "A long task."),
            said(1, "assistant", HAND_OFF_EN),
            said(2, "user", "A quick question."),
            said(2, "assistant", "The queued answer."),
            said(3, "user", "A later question."),
            said(3, "assistant", "The later answer."),
        ]
    );
}

#[test]
fn a_detached_turn_runs_once_to_its_end_its_tool_calls_once_and_its_later_interims_unsent() {
    let (fake, dir, engine, _hive) = engine(
        vec![
            tool_step(vec![
                text("Starting."),
                call(
                    "c1",
                    "terminal",
                    json!({"command": "echo first >> calls.txt; sleep 1"}),
                ),
            ]),
            tool_step(vec![
                text("Still going."),
                call(
                    "c2",
                    "terminal",
                    json!({"command": "echo second >> calls.txt"}),
                ),
            ]),
            text_step("Done."),
        ],
        "",
        |_| {},
    );
    let s = &engine.socket;

    let turn = owner(s, "Run both steps.");
    let detached = until_detached(s, SESSION, &turn);
    assert_eq!(
        ended(s, SESSION, &turn).outcome,
        Some(TurnOutcome::Completed)
    );

    assert_eq!(
        detached,
        json!([
            {"seq": 1, "type": "start"},
            {"seq": 2, "type": "interim", "text": "Starting."},
            {"seq": 3, "type": "detached", "text": HAND_OFF_EN, "card": CARD},
        ])
    );
    assert_eq!(events(s, SESSION, &turn), detached);
    assert_eq!(
        fs::read_to_string(dir.path("calls.txt")).unwrap(),
        "first\nsecond\n"
    );
    assert_eq!(turns(&fake).len(), 3);
    let steps: Vec<String> = journal(&dir)
        .steps(2)
        .unwrap()
        .into_iter()
        .map(|s| s.request_id)
        .collect();
    assert_eq!(steps.len(), 3);
    assert!(steps.iter().all(|id| id.starts_with("s1-t1-")), "{steps:?}");
}

#[test]
fn a_detached_turn_compacts_only_its_background_session_and_neither_session_goes_stale() {
    let earlier: Vec<(String, String)> = (1..=14)
        .map(|n| {
            (
                format!("Count the stars of sector {n}."),
                format!("Sector {n} has {} stars.", n * 3),
            )
        })
        .collect();
    let pairs: Vec<(&str, &str)> = earlier
        .iter()
        .map(|(q, a)| (q.as_str(), a.as_str()))
        .collect();
    let (fake, dir, engine, _hive) = engine(
        vec![
            Answer::Held(vec![
                route(),
                error_event(gateway_error(ErrorClass::ContextTooLong)),
            ]),
            text_step("The short answer."),
            text_step(SUMMARY),
            text_step("The long answer."),
        ],
        "",
        |journal| converse(journal, SESSION, &pairs),
    );
    let s = &engine.socket;
    let stored = journal(&dir).records(1).unwrap();

    let long = owner(s, "Sum every sector.");
    until_detached(s, SESSION, &long);
    let short = owner(s, "A short question.");
    assert_eq!(
        ended(s, SESSION, &short).outcome,
        Some(TurnOutcome::Completed)
    );
    fake.release();
    assert_eq!(
        ended(s, SESSION, &long).outcome,
        Some(TurnOutcome::Completed)
    );

    let journal = journal(&dir);
    let owner_records = journal.records(1).unwrap();
    assert_eq!(owner_records[..stored.len()], stored[..]);
    assert!(
        owner_records
            .iter()
            .all(|r| r.active == Some(true) && r.compacted == Some(false))
    );
    assert_eq!(
        texts(&journal, 1)[stored.len()..],
        [
            said(15, "user", "Sum every sector."),
            said(15, "assistant", HAND_OFF_EN),
            said(16, "user", "A short question."),
            said(16, "assistant", "The short answer."),
        ]
    );
    assert_eq!(journal.next_turn(1).unwrap().number, 17);
    let background = journal.records(2).unwrap();
    assert!(background.iter().any(|r| r.compacted == Some(true)));
    let live: Vec<String> = journal
        .messages(2)
        .unwrap()
        .iter()
        .map(paseka_engine::agent::text)
        .collect();
    assert!(
        live.iter().any(|t| t.contains("Keep the star count.")),
        "{live:?}"
    );
    assert_eq!(live.last().map(String::as_str), Some("The long answer."));
    assert_eq!(journal.next_turn(2).unwrap().number, 3);
    let routes: Vec<String> = turns(&fake).iter().map(|t| request(t).route).collect();
    assert_eq!(routes, ["main", "main", "compact", "main"]);
}

#[test]
fn with_the_detach_off_a_slow_owner_turn_holds_its_lane_to_its_end() {
    let fake = FakeGateway::start(vec![
        held("The slow answer."),
        text_step("The next answer."),
    ]);
    let dir = Scratch::new();
    let hive = hive();
    let engine = start(
        &dir.0,
        &settings(&dir, &fake, Some(&hive), "detach_after = 0"),
    );
    let s = &engine.socket;

    let slow = owner(s, "A slow task.");
    let next = owner(s, "The next question.");
    std::thread::sleep(AFTER * 2);

    assert_eq!(report(s, SESSION, &slow).state, TurnState::Running);
    assert_eq!(report(s, SESSION, &next).state, TurnState::Queued);
    fake.release();
    assert_eq!(
        ended(s, SESSION, &slow).outcome,
        Some(TurnOutcome::Completed)
    );
    assert_eq!(
        events(s, SESSION, &slow),
        json!([
            {"seq": 1, "type": "start"},
            {"seq": 2, "type": "final", "text": "The slow answer."},
            {"seq": 3, "type": "end", "outcome": "completed"},
        ])
    );
    assert_eq!(
        ended(s, SESSION, &next).outcome,
        Some(TurnOutcome::Completed)
    );
    assert!(journal(&dir).session_by_id(2).is_err());
}

#[test]
fn with_the_detach_unset_turns_detach_after_ninety_seconds_and_a_shorter_owner_turn_answers_inline()
{
    let fake = FakeGateway::start(vec![held("The photo shows a bee.")]);
    let dir = Scratch::new();
    let hive = hive();
    let path = settings(&dir, &fake, Some(&hive), "");
    let file = Config::read(Some(path.as_path()), &|_| None).unwrap();
    assert_eq!(
        detaching(&file, &|_| None).unwrap(),
        Some(Detaching {
            after: Duration::from_secs(90),
            hand_off: HAND_OFF_EN.to_owned(),
        })
    );
    let engine = start(&dir.0, &path);
    let s = &engine.socket;

    let turn = owner(s, "What is on this photo?");
    std::thread::sleep(AFTER * 2);
    fake.release();

    assert_eq!(
        ended(s, SESSION, &turn).outcome,
        Some(TurnOutcome::Completed)
    );
    assert_eq!(
        events(s, SESSION, &turn),
        json!([
            {"seq": 1, "type": "start"},
            {"seq": 2, "type": "final", "text": "The photo shows a bee."},
            {"seq": 3, "type": "end", "outcome": "completed"},
        ])
    );
    assert_eq!(hive_calls(&hive, "hive_register_turn"), [] as [Value; 0]);
    assert!(journal(&dir).session_by_id(2).is_err());
}

#[test]
fn a_turn_that_waited_in_its_session_s_queue_detaches_no_sooner_than_n_after_its_own_start() {
    let (fake, _dir, engine, _hive) = engine(
        vec![held("The first answer."), held("The queued answer.")],
        "",
        |_| {},
    );
    let s = &engine.socket;

    let first = owner(s, "A first question.");
    let queued = submit(
        s,
        &json!({"session": SESSION, "prompt": "A queued task.", "channel": CHANNEL}),
    );
    assert_eq!(queued.position, Some(1));
    let queued = queued.turn.unwrap();
    std::thread::sleep(AFTER / 2);
    let released = Instant::now();
    fake.release();
    let detached = until_detached(s, SESSION, &queued);

    assert!(released.elapsed() >= AFTER);
    assert_eq!(detached, detached_at_once());
    assert_eq!(
        ended(s, SESSION, &first).outcome,
        Some(TurnOutcome::Completed)
    );
    fake.release();
    assert_eq!(
        ended(s, SESSION, &queued).outcome,
        Some(TurnOutcome::Completed)
    );
}

#[test]
fn an_owner_turn_interrupted_before_n_and_still_unwinding_past_it_ends_interrupted() {
    let fake = FakeGateway::start(vec![Answer::Hang(vec![route()])]);
    let dir = Scratch::new();
    let after = Duration::from_secs(1);
    let hive = hive();
    let engine = start(
        &dir.0,
        &settings(
            &dir,
            &fake,
            Some(&hive),
            &format!("detach_after = \"{}\"", after.as_secs()),
        ),
    );
    let s = &engine.socket;

    let started = Instant::now();
    let turn = owner(s, "A slow task.");
    assert!(fake.wait_hanging("s1-t1-"));
    fake.hold_cancels();
    assert!(interrupt(s, SESSION).interrupted);
    assert!(started.elapsed() < after);
    std::thread::sleep((after + after / 2).saturating_sub(started.elapsed()));
    assert_eq!(report(s, SESSION, &turn).state, TurnState::Running);
    fake.answer_cancels();

    assert_eq!(
        ended(s, SESSION, &turn).outcome,
        Some(TurnOutcome::Interrupted)
    );
    assert_eq!(
        events(s, SESSION, &turn),
        json!([
            {"seq": 1, "type": "start"},
            {"seq": 2, "type": "end", "outcome": "interrupted"},
        ])
    );
    let journal = journal(&dir);
    assert!(
        texts(&journal, 1)
            .iter()
            .all(|(_, _, text)| text != HAND_OFF_EN)
    );
    assert!(journal.session_by_id(2).is_err());
}

#[test]
fn an_inbox_event_turn_and_a_turn_of_another_channel_stay_attached_past_n() {
    let (fake, dir, engine, _hive) =
        engine(vec![held("The other answer."), held("Noted.")], "", |_| {});
    let s = &engine.socket;

    let other = submit(
        s,
        &json!({"session": SESSION, "prompt": "From the terminal.", "channel": "cli"}),
    )
    .turn
    .unwrap();
    let _inbox = open_inbox(s);
    let event = inject(s, "ev-1", 1).turn.unwrap();
    std::thread::sleep(AFTER * 2);

    for (session, turn) in [(SESSION, &other), (OWNER, &event)] {
        assert_eq!(report(s, session, turn).state, TurnState::Running);
        assert_eq!(
            events(s, session, turn),
            json!([{"seq": 1, "type": "start"}])
        );
    }
    fake.release();
    fake.release();
    for (session, turn) in [(SESSION, &other), (OWNER, &event)] {
        assert_eq!(
            ended(s, session, turn).outcome,
            Some(TurnOutcome::Completed)
        );
        let kinds: Vec<Value> = turn_events(s, session, turn, 0)
            .events
            .iter()
            .map(|e| json!(e.r#type.as_str()))
            .collect();
        assert_eq!(kinds, [json!("start"), json!("final"), json!("end")]);
    }
    let journal = journal(&dir);
    assert!((1..=2).all(|id| journal.session_by_id(id).unwrap().parent.is_none()));
    assert!(journal.session_by_id(3).is_err());
}

#[test]
fn the_owner_call_budget_stops_an_attached_call_and_lets_a_detached_one_end() {
    let script = || {
        vec![
            tool_step(vec![call(
                "c1",
                "terminal",
                json!({"command": "sleep 2; echo built"}),
            )]),
            text_step("Built."),
        ]
    };
    let budget = "owner_call_budget = \"1\"";
    let (detaching, _detaching_dir, detaching_engine, _hive) = engine(script(), budget, |_| {});
    let attached = FakeGateway::start(script());
    let attached_dir = Scratch::new();
    let attached_engine = start(
        &attached_dir.0,
        &settings(
            &attached_dir,
            &attached,
            None,
            &format!("detach_after = 0\n{budget}"),
        ),
    );

    let detached_turn = owner(&detaching_engine.socket, "Build it.");
    let attached_turn = owner(&attached_engine.socket, "Build it.");
    until_detached(&detaching_engine.socket, SESSION, &detached_turn);
    for (engine, turn) in [
        (&detaching_engine, &detached_turn),
        (&attached_engine, &attached_turn),
    ] {
        assert_eq!(
            ended(&engine.socket, SESSION, turn).outcome,
            Some(TurnOutcome::Completed)
        );
    }

    let (output, failed) = result(&detaching, 1, "c1");
    assert!(output.contains("built") && !failed, "{output}");
    let (output, failed) = result(&attached, 1, "c1");
    let output: Value = serde_json::from_str(&output).unwrap();
    assert_eq!((output["status"].as_str(), failed), (Some("timeout"), true));
}

#[test]
fn the_marks_of_a_detached_turn_and_of_the_next_owner_turn_keep_their_own_provenance() {
    let fake = FakeGateway::start(vec![
        Answer::Held(vec![
            route(),
            call(
                "f1",
                "forget",
                json!({"refs": ["c8:1"], "reason": "Withdrawn."}),
            ),
            stop(StopReason::ToolUse),
        ]),
        tool_step(vec![call(
            "f2",
            "forget",
            json!({"refs": ["c8:2"], "reason": "Withdrawn too."}),
        )]),
        text_step("Forgotten."),
        text_step("Done."),
    ]);
    let hive = hive();
    let dir = Scratch::new();
    converse(
        &mut Journal::open(&dir.path("journal.sqlite3")).unwrap(),
        SESSION,
        &[("Seedlings by the fence.", "Fine.")],
    );
    let path = settings(&dir, &fake, Some(&hive), &after());
    // `forget` is offered only with a store beyond the journal: an archive socket nobody serves,
    // which marks of journal refs never call.
    let mut text = fs::read_to_string(&path).unwrap();
    writeln!(
        text,
        "\n[memory]\nsocket = \"{}\"",
        dir.path("memory.sock").display()
    )
    .unwrap();
    fs::write(&path, text).unwrap();
    let engine = start(&dir.0, &path);
    let s = &engine.socket;

    let detached = owner(s, "Forget the fence.");
    until_detached(s, SESSION, &detached);
    let next = owner(s, "Forget the answer.");
    assert_eq!(
        ended(s, SESSION, &next).outcome,
        Some(TurnOutcome::Completed)
    );
    fake.release();
    assert_eq!(
        ended(s, SESSION, &detached).outcome,
        Some(TurnOutcome::Completed)
    );

    let journal = journal(&dir);
    let prompt = |session: u64, turn: u64| {
        journal
            .records(session)
            .unwrap()
            .into_iter()
            .find(|r| r.turn == turn && r.message["role"] == "user")
            .and_then(|r| r.n)
            .unwrap()
    };
    assert_eq!(
        journal.marks(1).unwrap()[0].provenance,
        format!("s2-t2-n{}", prompt(2, 2))
    );
    assert_eq!(
        journal.marks(2).unwrap()[0].provenance,
        format!("s1-t3-n{}", prompt(1, 3))
    );
}

/// `paseka-engine turn --config <dir's config> VERB JOB --json`: its exit status and stdout.
fn client(dir: &Scratch, verb: &str, job: &str) -> (i32, String) {
    let config = dir.path("paseka.toml");
    let out = command(
        &dir.0,
        &[
            "turn",
            "--config",
            config.to_str().unwrap(),
            verb,
            job,
            "--json",
        ],
    )
    .output()
    .unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
    )
}

/// The JSON `get` printed for an ended turn.
fn got(dir: &Scratch, job: &str) -> Value {
    let (code, out) = client(dir, "get", job);
    assert_eq!(code, 0, "{out}");
    serde_json::from_str(&out).unwrap()
}

/// A prompt longer than the first-words title.
const LONG: &str = "Count the stars over the garden tonight, then compare the count with the one \
    of last week and tell me which constellations were hidden by the clouds.";

#[test]
fn a_detached_turn_is_registered_once_as_a_card_with_the_owner_s_words_and_its_card_in_detached() {
    let (fake, _dir, engine, hive) = engine(vec![held("There are 42.")], "", |_| {});
    let s = &engine.socket;

    let turn = owner(s, LONG);
    let detached = until_detached(s, SESSION, &turn);
    fake.release();
    ended(s, SESSION, &turn);

    assert_eq!(detached, detached_at_once());
    assert_eq!(
        hive_calls(&hive, "hive_register_turn"),
        [json!({
            "turn_id": turn,
            "title": "Count the stars over the garden tonight, then compare the count with the one of",
            "goal": LONG,
            "description": LONG,
            "details": format!("Owner session: {SESSION}\nTurn: {turn}"),
        })]
    );
    assert_eq!(hive_calls(&hive, "hive_cancel"), Vec::<Value>::new());
}

#[test]
fn a_refused_registration_keeps_the_turn_attached_to_its_end() {
    let fake = FakeGateway::start(vec![held("There are 42.")]);
    let refused = json!({
        "content": [{"type": "text", "text": "no [executors.engine] in the config"}],
        "isError": true,
    });
    let hive = hive_with(
        vec![("hive_register_turn", Reply::Json(refused))],
        Vec::new(),
    );
    let (dir, engine) = engine_on(&fake, &hive, "", |_| {});
    let s = &engine.socket;

    let turn = owner(s, "Count the stars.");
    assert!(hive.wait_for("tools/call", 1));
    std::thread::sleep(AFTER);
    assert_eq!(report(s, SESSION, &turn).state, TurnState::Running);
    fake.release();

    assert_eq!(
        ended(s, SESSION, &turn).outcome,
        Some(TurnOutcome::Completed)
    );
    assert_eq!(
        events(s, SESSION, &turn),
        json!([
            {"seq": 1, "type": "start"},
            {"seq": 2, "type": "final", "text": "There are 42."},
            {"seq": 3, "type": "end", "outcome": "completed"},
        ])
    );
    assert!(journal(&dir).session_by_id(2).is_err());
    assert_eq!(hive_calls(&hive, "hive_register_turn").len(), 1);
}

#[test]
fn the_client_s_status_cancel_rerun_and_get_reach_only_the_detached_turn_they_name() {
    let (fake, dir, engine, _hive) = engine(
        vec![
            Answer::Hang(vec![route()]),
            held("B is done."),
            text_step("A is done."),
        ],
        "",
        |_| {},
    );
    let s = &engine.socket;
    let a = owner(s, "Task A.");
    until_detached(s, SESSION, &a);
    let b = owner(s, "Task B.");
    until_detached(s, SESSION, &b);

    let (code, out) = client(&dir, "status", &a);
    assert_eq!(code, 0, "{out}");
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        (
            &status["state"],
            &status["step"],
            &status["last_tool"],
            &status["card"],
            &status["session"]
        ),
        (
            &json!("running"),
            &json!(1),
            &Value::Null,
            &json!(CARD),
            &json!(SESSION)
        )
    );
    assert!(status["elapsed_s"].as_f64().unwrap() >= AFTER.as_secs_f64());
    assert_eq!(client(&dir, "get", &a).0, 2);
    assert_eq!(client(&dir, "get", &b).0, 2);

    assert_eq!(client(&dir, "cancel", &a).0, 0);
    assert_eq!(
        ended(s, SESSION, &a).outcome,
        Some(TurnOutcome::Interrupted)
    );
    assert_eq!(
        got(&dir, &a),
        json!({"text": "The task was stopped before it finished.", "files": [], "failed": true})
    );
    assert_eq!(report(s, SESSION, &b).state, TurnState::Running);
    assert_eq!(client(&dir, "get", &b).0, 2);

    assert_eq!(client(&dir, "rerun", &a).0, 0);
    assert_eq!(ended(s, SESSION, &a).outcome, Some(TurnOutcome::Completed));
    assert_eq!(
        got(&dir, &a),
        json!({"text": "A is done.", "files": [], "failed": false})
    );
    assert_eq!(client(&dir, "get", &b).0, 2);
    assert_eq!(client(&dir, "send", &b).0, 1);
    assert_eq!(client(&dir, "rerun", &b).0, 1);
    fake.release();
    assert_eq!(ended(s, SESSION, &b).outcome, Some(TurnOutcome::Completed));
    assert_eq!(
        got(&dir, &b),
        json!({"text": "B is done.", "files": [], "failed": false})
    );

    let background = texts(&journal(&dir), 2);
    assert_eq!(
        background[background.len() - 2..],
        [
            said(2, "user", RERUN_PROMPT),
            said(2, "assistant", "A is done."),
        ]
    );
}

/// A model step with no text and no output token, answered once released.
fn held_empty() -> Answer {
    Answer::Held(vec![route(), usage(0), stop(StopReason::End)])
}

#[test]
fn a_detached_turn_without_an_answer_runs_once_more_on_the_owner_s_message_then_ends_failed() {
    let empty = || empty_step(vec![usage(0)]);
    let (fake, dir, engine, hive) = engine(
        vec![held_empty(), empty(), held_empty(), empty()],
        "",
        |_| {},
    );
    let s = &engine.socket;
    let turn = owner(s, "Plant the seedlings.");
    until_detached(s, SESSION, &turn);
    fake.release();

    assert!(fake.wait_hanging("s2-t2-"));
    assert_eq!(client(&dir, "get", &turn).0, 2);
    assert_eq!(report(s, SESSION, &turn).state, TurnState::Running);
    assert_eq!(hive_calls(&hive, "hive_turn_ended"), Vec::<Value>::new());
    fake.release();
    assert_eq!(until_over(s, SESSION, &turn), TurnState::Ended);
    assert!(hive.wait_for_call("hive_turn_ended", 1));

    let line = format!("The task ended without an answer (failed): {NO_ANSWER_TWICE}");
    assert_eq!(report(s, SESSION, &turn).outcome, Some(TurnOutcome::Failed));
    assert_eq!(
        got(&dir, &turn),
        json!({"text": line, "files": [], "failed": true})
    );
    assert_eq!(turns(&fake).len(), 4);
    assert_eq!(
        texts(&journal(&dir), 2),
        [
            said(1, "user", "Plant the seedlings."),
            said(1, "assistant", "(empty)"),
            said(2, "user", "Plant the seedlings."),
            said(2, "assistant", "(empty)"),
        ]
    );
    let record = journal(&dir).detached(&turn).unwrap().unwrap();
    assert_eq!(
        (
            serde_json::to_value(record.outcome).unwrap(),
            record.line.as_deref(),
            record.answer
        ),
        (json!("failed"), Some(NO_ANSWER_TWICE), None)
    );
    let mut writer = Journal::open(&dir.path("journal.sqlite3")).unwrap();
    assert!(!writer.rerun_unanswered(&turn).unwrap());
    assert_eq!(
        hive_calls(&hive, "hive_turn_ended"),
        [json!({"turn_id": turn})]
    );
}

#[test]
fn a_detached_turn_s_end_is_told_once_after_get_answers_it_and_a_hanging_notice_delays_no_turn() {
    let fake = FakeGateway::start(vec![held("There are 42."), text_step("It is late.")]);
    let hive = hive_with(vec![("hive_turn_ended", Reply::Hang)], Vec::new());
    let (dir, engine) = engine_on(&fake, &hive, "", |_| {});
    let s = &engine.socket;
    let turn = owner(s, "Count the stars.");
    until_detached(s, SESSION, &turn);
    assert_eq!(hive_calls(&hive, "hive_turn_ended"), Vec::<Value>::new());
    fake.release();

    assert!(hive.wait_for_call("hive_turn_ended", 1));
    // The notice hangs, so `get` answers the end only if it was recorded before the call.
    assert_eq!(
        got(&dir, &turn),
        json!({"text": "There are 42.", "files": [], "failed": false})
    );
    let started = Instant::now();
    let next = owner(s, "How late is it?");
    assert_eq!(
        ended(s, SESSION, &next).outcome,
        Some(TurnOutcome::Completed)
    );
    assert!(started.elapsed() < TURN_ENDED_TIMEOUT / 2);
    assert_eq!(
        hive_calls(&hive, "hive_turn_ended"),
        [json!({"turn_id": turn})]
    );
}

#[test]
fn a_refused_end_notice_is_one_stderr_line_and_changes_neither_get_nor_the_next_owner_turn() {
    let fake = FakeGateway::start(vec![held("There are 42."), text_step("It is late.")]);
    let refused = json!({
        "content": [{"type": "text", "text": "no turn card runs this job"}],
        "isError": true,
    });
    let hive = hive_with(vec![("hive_turn_ended", Reply::Json(refused))], Vec::new());
    let (dir, mut engine) = engine_on(&fake, &hive, "", |_| {});
    let s = engine.socket.clone();
    let turn = owner(&s, "Count the stars.");
    until_detached(&s, SESSION, &turn);
    fake.release();

    let line = engine.stderr_starting("paseka-engine: hive not told");
    assert!(
        line.starts_with(&format!(
            "paseka-engine: hive not told of the end of detached turn {turn}: "
        )) && line.contains("no turn card runs this job"),
        "{line}"
    );
    assert_eq!(
        got(&dir, &turn),
        json!({"text": "There are 42.", "files": [], "failed": false})
    );
    let next = owner(&s, "How late is it?");
    assert_eq!(
        ended(&s, SESSION, &next).outcome,
        Some(TurnOutcome::Completed)
    );
    assert_eq!(
        hive_calls(&hive, "hive_turn_ended"),
        [json!({"turn_id": turn})]
    );
}

#[test]
fn the_cheap_tier_s_title_and_description_re_register_the_card_once() {
    let small = RouteStatus {
        alias: "small".into(),
        state: RouteState::Ready,
        vendor: None,
        model: None,
        resets_at: None,
    };
    let fake = FakeGateway::with_routes(
        vec![
            held("There are 42."),
            text_step(r#"{"title": "Star count", "description": "Counts the stars tonight."}"#),
        ],
        RoutesAnswer {
            routes: vec![small],
        },
    );
    let hive = hive();
    let (_dir, engine) = engine_on(&fake, &hive, "", |_| {});
    let s = &engine.socket;

    let turn = owner(s, LONG);
    until_detached(s, SESSION, &turn);
    assert!(hive.wait_for("tools/call", 2));
    fake.release();
    ended(s, SESSION, &turn);

    let first = json!({
        "turn_id": turn,
        "title": "Count the stars over the garden tonight, then compare the count with the one of",
        "goal": LONG,
        "description": LONG,
        "details": format!("Owner session: {SESSION}\nTurn: {turn}"),
    });
    let mut titled = first.clone();
    titled["title"] = json!("Star count");
    titled["description"] = json!("Counts the stars tonight.");
    assert_eq!(hive_calls(&hive, "hive_register_turn"), [first, titled]);
    let sent = request(&turns(&fake)[1]);
    assert_eq!(sent.route, "small");
    assert!(
        serde_json::to_string(&sent.messages)
            .unwrap()
            .contains("Count the stars over the garden tonight")
    );
}

#[test]
fn an_engine_restart_ends_a_detached_turn_lost_once_in_the_install_language_and_never_runs_it() {
    let (fake, dir, engine, hive) = engine(
        vec![
            tool_step(vec![call(
                "c1",
                "terminal",
                json!({"command": "echo first >> calls.txt"}),
            )]),
            Answer::Hang(vec![route()]),
        ],
        "language = \"ru\"",
        |_| {},
    );
    let turn = owner(&engine.socket, "Посчитай звёзды.");
    until_detached(&engine.socket, SESSION, &turn);
    assert!(fake.wait_hanging("s1-t1-"));
    assert_eq!(client(&dir, "get", &turn).0, 2);
    drop(engine);
    assert_eq!(hive_calls(&hive, "hive_turn_ended"), Vec::<Value>::new());

    let config = dir.path("paseka.toml");
    let restarted = start(&dir.0, &config);
    assert!(hive.wait_for_call("hive_turn_ended", 1));
    let answer = json!({"text": lost(Language::Ru), "files": [], "failed": false});
    assert_eq!(got(&dir, &turn), answer);
    let (code, out) = client(&dir, "status", &turn);
    assert_eq!(code, 0, "{out}");
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        (&status["state"], &status["outcome"], &status["card"]),
        (&json!("ended"), &json!("lost"), &json!(CARD))
    );
    assert_eq!(client(&dir, "rerun", &turn).0, 1);
    let (code, refused) = piped(&dir, "answer", &turn, ANSWER);
    assert_eq!(code, 1);
    assert!(refused.contains("never runs again"), "{refused}");
    let background = [
        said(1, "user", "Посчитай звёзды."),
        said(1, "assistant", lost(Language::Ru)),
    ];
    assert_eq!(texts(&journal(&dir), 2), background);
    drop(restarted);

    let _again = start(&dir.0, &config);
    assert_eq!(got(&dir, &turn), answer);
    assert_eq!(texts(&journal(&dir), 2), background);
    assert_eq!(
        fs::read_to_string(dir.path("calls.txt")).unwrap(),
        "first\n"
    );
    assert_eq!(turns(&fake).len(), 2);
    assert_eq!(
        hive_calls(&hive, "hive_turn_ended"),
        [json!({"turn_id": turn})]
    );
}

#[test]
fn a_detached_turn_memory_keeps_no_longer_still_answers_get_with_its_final_answer() {
    let fake = FakeGateway::start((0..=KEPT_REPORTS).map(|_| held("The answer.")).collect());
    let dir = Scratch::new();
    let hive = hive();
    let engine = start(
        &dir.0,
        &settings(&dir, &fake, Some(&hive), "detach_after = \"2\""),
    );
    let s = &engine.socket;
    let turns: Vec<(String, String)> = (0..=KEPT_REPORTS)
        .map(|n| {
            let session = format!("chat-{n}");
            let answer = submit(
                s,
                &json!({"session": session, "prompt": "A long task.", "channel": CHANNEL}),
            );
            (session, answer.turn.unwrap())
        })
        .collect();
    for (session, turn) in &turns {
        until_detached(s, session, turn);
    }
    for _ in &turns {
        fake.release();
    }
    for (session, turn) in &turns {
        until_over(s, session, turn);
    }
    // Read only once every turn is over: an early read can see a turn ended that a later end
    // evicts.
    let states: Vec<TurnState> = turns
        .iter()
        .map(|(session, turn)| report(s, session, turn).state)
        .collect();
    let evicted: Vec<&String> = turns
        .iter()
        .zip(&states)
        .filter(|(_, state)| **state == TurnState::Unknown)
        .map(|((_, turn), _)| turn)
        .collect();

    assert_eq!(evicted.len(), 1);
    assert_eq!(
        got(&dir, evicted[0]),
        json!({"text": "The answer.", "files": [], "failed": false})
    );
}

/// `paseka-engine turn --config <dir's config> VERB JOB` with `text` on stdin: its exit status
/// and stderr.
fn piped(dir: &Scratch, verb: &str, job: &str, text: &str) -> (i32, String) {
    let config = dir.path("paseka.toml");
    let mut child = command(
        &dir.0,
        &["turn", "--config", config.to_str().unwrap(), verb, job],
    )
    .stdin(Stdio::piped())
    .stdout(Stdio::null())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

/// `paseka-engine turn --config <dir's config> steer JOB` with `text` on stdin: its exit status.
fn steer(dir: &Scratch, job: &str, text: &str) -> i32 {
    piped(dir, "steer", job, text).0
}

/// How many blocks of the `n`th turn request of `fake` are the steer of `text`.
fn steers_in(fake: &FakeGateway, n: usize, text: &str) -> usize {
    let wanted = steer::block(text);
    request(&turns(fake)[n])
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .filter(|b| **b == wanted)
        .count()
}

/// How many messages of journal session `session` hold the steer of `text`.
fn journaled_steers(journal: &Journal, session: u64, text: &str) -> usize {
    let wanted = serde_json::to_value(steer::block(text)).unwrap();
    journal
        .records(session)
        .unwrap()
        .iter()
        .filter(|r| r.message["content"].as_array().unwrap().contains(&wanted))
        .count()
}

/// A `terminal` call `id` that appends `started` to `calls.txt`, waits for the file `go` and then
/// appends `finished`: a tool call that runs until the test lets it end.
fn gated_call(id: &str) -> Answer {
    tool_step(vec![call(
        id,
        "terminal",
        json!({"command": "echo started >> calls.txt; while [ ! -e go ]; do sleep 0.05; done; echo finished >> calls.txt"}),
    )])
}

/// Waits at most 10 s until `calls.txt` in `dir` says `started`.
fn until_started(dir: &Scratch) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fs::read_to_string(dir.path("calls.txt")).is_ok_and(|t| t.contains("started")) {
        assert!(Instant::now() < deadline, "the gated call never started");
        std::thread::sleep(Duration::from_millis(10));
    }
}

const STEER: &str = "Count the planets too.";

#[test]
fn a_steer_reaches_the_detached_turn_s_next_request_after_its_tool_call_and_no_other_turn() {
    let (fake, dir, engine, _hive) = engine(
        vec![
            gated_call("a1"),
            Answer::Held(vec![
                route(),
                call("b1", "terminal", json!({"command": "true"})),
                stop(StopReason::ToolUse),
            ]),
            text_step("B is done."),
            text_step("A is done."),
        ],
        "",
        |_| {},
    );
    let s = &engine.socket;
    let a = owner(s, "Task A.");
    until_detached(s, SESSION, &a);
    until_started(&dir);
    let b = owner(s, "Task B.");
    until_detached(s, SESSION, &b);

    assert_eq!(steer(&dir, &a, STEER), 0);
    fake.release();
    assert_eq!(ended(s, SESSION, &b).outcome, Some(TurnOutcome::Completed));
    fs::write(dir.path("go"), "").unwrap();
    assert_eq!(ended(s, SESSION, &a).outcome, Some(TurnOutcome::Completed));

    assert_eq!(
        fs::read_to_string(dir.path("calls.txt")).unwrap(),
        "started\nfinished\n"
    );
    let (output, failed) = result(&fake, 3, "a1");
    assert!(!failed, "{output}");
    assert_eq!(
        (0..4)
            .map(|n| steers_in(&fake, n, STEER))
            .collect::<Vec<_>>(),
        [0, 0, 0, 1]
    );
    let journal = journal(&dir);
    assert_eq!(
        (1..=3)
            .map(|session| journaled_steers(&journal, session, STEER))
            .collect::<Vec<_>>(),
        [0, 1, 0]
    );
    assert_ne!(steer(&dir, &a, "Count the moons too."), 0);
    assert_ne!(steer(&dir, "1764590400000000-99", STEER), 0);
}

#[test]
fn a_steer_the_stopped_run_journaled_is_acknowledged_and_not_added_again_after_a_rerun() {
    let (fake, dir, engine, _hive) = engine(
        vec![
            gated_call("a1"),
            Answer::Hang(vec![route()]),
            Answer::Held(vec![
                route(),
                call("a2", "terminal", json!({"command": "true"})),
                stop(StopReason::ToolUse),
            ]),
            text_step("A is done."),
        ],
        "",
        |_| {},
    );
    let s = &engine.socket;
    let a = owner(s, "Task A.");
    until_detached(s, SESSION, &a);
    until_started(&dir);
    assert_eq!(steer(&dir, &a, STEER), 0);
    fs::write(dir.path("go"), "").unwrap();
    assert!(fake.wait_hanging("s1-t1-"));
    assert_eq!(client(&dir, "cancel", &a).0, 0);
    assert_eq!(
        ended(s, SESSION, &a).outcome,
        Some(TurnOutcome::Interrupted)
    );

    assert_eq!(client(&dir, "rerun", &a).0, 0);
    assert!(fake.wait_hanging("s2-t2-"));
    assert_eq!(steer(&dir, &a, STEER), 0);
    fake.release();
    assert_eq!(ended(s, SESSION, &a).outcome, Some(TurnOutcome::Completed));

    assert_eq!(
        (0..4)
            .map(|n| steers_in(&fake, n, STEER))
            .collect::<Vec<_>>(),
        [0, 1, 1, 1]
    );
    assert_eq!(journaled_steers(&journal(&dir), 2, STEER), 1);
}

#[test]
fn a_steer_of_an_attached_turn_waits_for_its_tool_call_and_reaches_its_next_request() {
    let fake = FakeGateway::start(vec![gated_call("a1"), text_step("A is done.")]);
    let dir = Scratch::new();
    let engine = start(&dir.0, &settings(&dir, &fake, None, "detach_after = 0"));
    let s = &engine.socket;
    let a = owner(s, "Task A.");
    until_started(&dir);

    assert_eq!(steer(&dir, &a, STEER), 0);
    assert_eq!(report(s, SESSION, &a).state, TurnState::Running);
    fs::write(dir.path("go"), "").unwrap();
    assert_eq!(ended(s, SESSION, &a).outcome, Some(TurnOutcome::Completed));

    assert_eq!(
        fs::read_to_string(dir.path("calls.txt")).unwrap(),
        "started\nfinished\n"
    );
    assert_eq!(
        (0..2)
            .map(|n| steers_in(&fake, n, STEER))
            .collect::<Vec<_>>(),
        [0, 1]
    );
    assert_eq!(journaled_steers(&journal(&dir), 1, STEER), 1);
}

/// Submits `prompt` to the owner session [`OWNER`] on `channel`; its turn id.
fn to_owner(socket: &Path, prompt: &str, channel: &str) -> String {
    let answer = submit(
        socket,
        &json!({"session": OWNER, "prompt": prompt, "channel": channel}),
    );
    assert!(answer.accepted);
    answer.turn.unwrap()
}

/// Whether the `n`th turn request of `fake` carries a "now in the background" block.
fn has_background(fake: &FakeGateway, n: usize) -> bool {
    String::from_utf8(turns(fake)[n].clone())
        .unwrap()
        .contains("<background-now>")
}

/// The seconds of the row of `input`'s background block that starts with `prefix`, after checking
/// the rest of it: 0 `minutes`, the seconds with `seconds`, then `suffix`.
fn row_seconds(input: &str, (prefix, minutes, seconds): (&str, &str, &str), suffix: &str) -> u64 {
    let row = input
        .lines()
        .find(|line| line.starts_with(prefix))
        .unwrap_or_else(|| panic!("no row {prefix:?} in {input}"));
    let rest = row[prefix.len()..]
        .strip_prefix(&format!("0 {minutes} "))
        .unwrap();
    let (secs, tail) = rest.split_once(&format!(" {seconds}")).unwrap();
    assert_eq!(tail, suffix, "{row}");
    secs.parse().unwrap()
}

#[test]
fn an_owner_turn_names_the_running_detached_turn_in_its_background_block_and_no_other_turn_does() {
    let (fake, dir, engine, _hive) = engine(
        vec![
            gated_call("a1"),
            text_step("Still counting."),
            text_step("From the terminal, noted."),
            text_step("Noted."),
            text_step("There are 42."),
            text_step("You are welcome."),
        ],
        "",
        |_| {},
    );
    let s = &engine.socket;
    let started = Instant::now();
    let long = to_owner(s, "Count the stars.", CHANNEL);
    until_detached(s, OWNER, &long);
    until_started(&dir);

    let asked = to_owner(s, "ну что там", CHANNEL);
    assert_eq!(
        ended(s, OWNER, &asked).outcome,
        Some(TurnOutcome::Completed)
    );
    let bound = started.elapsed().as_secs();
    let cli = to_owner(s, "From the terminal.", "cli");
    assert_eq!(ended(s, OWNER, &cli).outcome, Some(TurnOutcome::Completed));
    let _inbox = open_inbox(s);
    let event = inject(s, "ev-1", 1).turn.unwrap();
    assert_eq!(
        ended(s, OWNER, &event).outcome,
        Some(TurnOutcome::Completed)
    );
    fs::write(dir.path("go"), "").unwrap();
    assert_eq!(ended(s, OWNER, &long).outcome, Some(TurnOutcome::Completed));
    let thanks = to_owner(s, "Thanks.", CHANNEL);
    assert_eq!(
        ended(s, OWNER, &thanks).outcome,
        Some(TurnOutcome::Completed)
    );

    let sent = last_user_texts(&fake, 1);
    let [input, context] = &sent[..] else {
        panic!("{sent:?}")
    };
    assert_eq!(input, "ну что там");
    assert!(
        context.starts_with(
            "<background-now>\nNow in the background: the tasks of this \
             conversation that still run as hive cards. When the owner asks how they are going, \
             answer from this block, and steer a task through its card.\n\n"
        ),
        "{context}"
    );
    assert!(context.ends_with("\n</background-now>"), "{context}");
    let secs = row_seconds(
        context,
        (
            &format!("- card {CARD}: Count the stars.; running "),
            "min",
            "s",
        ),
        ", step 1, last tool: terminal",
    );
    assert!((0..=bound).contains(&secs), "{secs} of at most {bound}");
    assert_eq!(context.matches("\n- card ").count(), 1, "{context}");
    assert_eq!(
        (2..=5)
            .map(|n| has_background(&fake, n))
            .collect::<Vec<_>>(),
        [false, false, false, false],
        "the other channel's, the inbox event's, the detached turn's own and the next owner turn"
    );
}

#[test]
fn the_background_block_speaks_the_install_language() {
    let (fake, dir, engine, _hive) = engine(
        vec![gated_call("a1"), text_step("Считаю."), text_step("Их 42.")],
        "language = \"ru\"",
        |_| {},
    );
    let s = &engine.socket;
    let long = to_owner(s, "Посчитай звёзды.", CHANNEL);
    until_detached(s, OWNER, &long);
    until_started(&dir);

    let asked = to_owner(s, "ну что там", CHANNEL);
    assert_eq!(
        ended(s, OWNER, &asked).outcome,
        Some(TurnOutcome::Completed)
    );
    fs::write(dir.path("go"), "").unwrap();
    assert_eq!(ended(s, OWNER, &long).outcome, Some(TurnOutcome::Completed));

    let sent = last_user_texts(&fake, 1);
    let [input, context] = &sent[..] else {
        panic!("{sent:?}")
    };
    assert_eq!(input, "ну что там");
    assert!(
        context.starts_with("<background-now>\nСейчас в фоне: задачи этого разговора"),
        "{context}"
    );
    row_seconds(
        context,
        (
            &format!("- карточка {CARD}: Посчитай звёзды.; идёт "),
            "мин",
            "с",
        ),
        ", шаг 1, последний инструмент: terminal",
    );
}

/// The hive's `hive_ask` as the hive lists it.
fn hive_ask() -> Value {
    json!({
        "name": "hive_ask",
        "description": "Ask the owner a clarifying question on a card.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "card_id": {"type": "string"},
                "question": {"type": "string"},
            },
            "required": ["card_id", "question"],
        },
    })
}

/// The input schema of `hive_ask` the `n`th turn request of `fake` offers.
fn ask_schema(fake: &FakeGateway, n: usize) -> Value {
    let sent = request(&turns(fake)[n]);
    let tool = sent
        .tools
        .unwrap_or_default()
        .into_iter()
        .find(|t| t.name == "mcp__hive__hive_ask")
        .expect("hive_ask offered");
    Value::Object(tool.input_schema)
}

const QUESTION: &str = "Which bed should I plant: the north or the south one?";
const ANSWER: &str = "The north bed.";

#[test]
fn a_detached_turn_s_hive_ask_reaches_the_hive_once_on_its_own_card() {
    let fake = FakeGateway::start(vec![
        Answer::Held(vec![
            route(),
            call("q1", "mcp__hive__hive_ask", json!({"question": QUESTION})),
            stop(StopReason::ToolUse),
        ]),
        text_step("I asked the owner."),
    ]);
    let hive = hive_with(Vec::new(), vec![hive_ask()]);
    let (_dir, engine) = engine_on(&fake, &hive, "", |_| {});
    let s = &engine.socket;

    let turn = owner(s, "Plant the seedlings.");
    until_detached(s, SESSION, &turn);
    fake.release();
    assert_eq!(
        ended(s, SESSION, &turn).outcome,
        Some(TurnOutcome::Completed)
    );

    assert_eq!(
        hive_calls(&hive, "hive_ask"),
        [json!({"question": QUESTION, "card_id": CARD})]
    );
    let (output, failed) = result(&fake, 1, "q1");
    assert!(!failed, "{output}");
    assert_eq!(
        ask_schema(&fake, 0)["required"],
        json!(["card_id", "question"])
    );
}

#[test]
fn an_answer_runs_one_more_turn_of_the_ended_detached_turn_in_its_background_session() {
    let fake = FakeGateway::start(vec![held(QUESTION), held("Planted in the north bed.")]);
    let hive = hive_with(Vec::new(), vec![hive_ask()]);
    let (dir, engine) = engine_on(&fake, &hive, "", |_| {});
    let s = &engine.socket;
    let turn = owner(s, "Plant the seedlings.");
    until_detached(s, SESSION, &turn);

    let (code, running) = piped(&dir, "answer", &turn, ANSWER);
    assert_eq!(code, 1);
    assert!(running.contains("the turn is running"), "{running}");
    fake.release();
    assert_eq!(
        ended(s, SESSION, &turn).outcome,
        Some(TurnOutcome::Completed)
    );
    assert_eq!(
        got(&dir, &turn),
        json!({"text": QUESTION, "files": [], "failed": false})
    );

    assert_eq!(piped(&dir, "answer", &turn, ANSWER), (0, String::new()));
    assert_eq!(client(&dir, "get", &turn).0, 2);
    fake.release();
    assert_eq!(
        ended(s, SESSION, &turn).outcome,
        Some(TurnOutcome::Completed)
    );
    assert_eq!(
        got(&dir, &turn),
        json!({"text": "Planted in the north bed.", "files": [], "failed": false})
    );

    let journal = journal(&dir);
    assert_eq!(
        texts(&journal, 2),
        [
            said(1, "user", "Plant the seedlings."),
            said(1, "assistant", QUESTION),
            said(2, "user", ANSWER),
            said(2, "assistant", "Planted in the north bed."),
        ]
    );
    assert_eq!(
        texts(&journal, 1),
        [
            said(1, "user", "Plant the seedlings."),
            said(1, "assistant", HAND_OFF_EN),
        ]
    );
    let schema = ask_schema(&fake, 1);
    assert_eq!(
        (&schema["required"], schema["properties"].get("card_id")),
        (&json!(["question"]), None)
    );
    let (code, unknown) = piped(&dir, "answer", "1764590400000000-99", ANSWER);
    assert_eq!(code, 1);
    assert!(unknown.contains("not_found"), "{unknown}");
}
