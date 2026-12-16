//! Compaction of an idle session in `paseka-engine serve`: a turn over the compaction threshold
//! answers without compacting between its steps, its lane compacts the session once idle, and a
//! turn submitted or injected during that compaction starts at once on the uncompacted history.

#![allow(missing_docs, clippy::unwrap_used)]

mod c6_wire;
mod fake_gateway;

use std::fs;
use std::path::Path;

use c6_wire::{
    Engine, OWNER, config, converse, ended, events_until_over, inject, open_inbox, prompt,
    read_inbox, start,
};
use fake_gateway::{
    Answer, FakeGateway, Scratch, call, cancels, request, route, text_step, text_step_of,
    tool_step, turns, untagged, usage_of,
};
use paseka_contracts::generated::c4g::{Message, TurnRequest};
use paseka_contracts::generated::c6::{TurnEventType, TurnOutcome};
use paseka_engine::compress::text::SUMMARY_PREFIX;
use paseka_engine::journal::Journal;
use serde_json::json;

const SUMMARY: &str = "## Goal\nKeep the star count.\n\n## Completed Actions\n1. Counted sectors.";
/// Prompt tokens over the threshold of route `main`, 100,000, and under its emergency limit,
/// 150,000.
const FULL: u64 = 120_000;
const STDERR: &str = "paseka-engine: idle compaction of session owner";

/// An engine on a gateway with `script` whose owner session holds 14 earlier turns, its route
/// `main` with a window, and no prompt cache, so an idle session compacts at once.
fn engine(script: Vec<Answer>) -> (FakeGateway, Scratch, Engine) {
    let fake = FakeGateway::start(script);
    let dir = Scratch::new();
    let earlier: Vec<(String, String)> = (1..=14)
        .map(|n| {
            (
                format!("Count sector {n}."),
                format!("Sector {n} has {n} stars."),
            )
        })
        .collect();
    let pairs: Vec<(&str, &str)> = earlier
        .iter()
        .map(|(q, a)| (q.as_str(), a.as_str()))
        .collect();
    converse(
        &mut Journal::open(&dir.path("journal.sqlite3")).unwrap(),
        OWNER,
        &pairs,
    );
    let path = config(&dir.0, fake.socket(), &dir.path("c6.sock"));
    let mut text = fs::read_to_string(&path).unwrap();
    text.push_str(
        "prompt_cache = \"off\"\n\
         [engine.compression]\nthreshold_tokens = 100000\n\
         [engine.routes.main]\ncontext_length = 200000\n",
    );
    fs::write(&path, text).unwrap();
    let engine = start(&dir.0, &path);
    (fake, dir, engine)
}

fn journal(dir: &Scratch) -> Journal {
    Journal::open_read_only(&dir.path("journal.sqlite3")).unwrap()
}

/// The fake's turn requests.
fn sent(fake: &FakeGateway) -> Vec<TurnRequest> {
    turns(fake).iter().map(|b| request(b)).collect()
}

/// Whether no stored message of the owner session is archived or compacted.
fn uncompacted(dir: &Scratch) -> bool {
    journal(dir)
        .records(1)
        .unwrap()
        .iter()
        .all(|r| r.active == Some(true) && r.compacted == Some(false))
}

/// Runs an owner turn whose one step reports [`FULL`], waits until the idle compaction's summary
/// turn hangs at the fake, and returns the owner session's live set then.
fn compacting_while_idle(fake: &FakeGateway, dir: &Scratch, socket: &Path) -> Vec<Message> {
    let full = prompt(socket, OWNER, "Sum every sector.");
    assert_eq!(
        ended(socket, OWNER, &full).outcome,
        Some(TurnOutcome::Completed)
    );
    assert!(fake.wait_hanging("compact-"), "no idle compaction runs");
    journal(dir).messages(1).unwrap()
}

#[test]
fn a_turn_over_the_threshold_answers_without_compacting_and_its_idle_session_compacts() {
    let (fake, dir, mut engine) = engine(vec![
        tool_step(vec![
            call(
                "c1",
                "search_files",
                json!({"pattern": "*", "target": "files"}),
            ),
            usage_of(FULL, 5),
        ]),
        text_step_of("All sectors summed.", FULL + 1_000),
        text_step(SUMMARY),
        text_step("Next answer."),
    ]);
    let s = engine.socket.clone();

    let full = prompt(&s, OWNER, "Sum every sector.");
    let kinds: Vec<TurnEventType> = events_until_over(&s, OWNER, &full)
        .into_iter()
        .map(|e| e.r#type)
        .collect();
    assert_eq!(
        kinds[kinds.len() - 2..],
        [TurnEventType::Final, TurnEventType::End]
    );
    let notice = engine.stderr_starting(STDERR);
    assert!(
        notice.starts_with(&format!("{STDERR} stored: ")) && notice.ends_with(" live messages\n"),
        "{notice}"
    );
    let requests = sent(&fake);
    let ids: Vec<(&str, &str)> = requests
        .iter()
        .map(|r| (r.route.as_str(), r.request_id.as_str()))
        .collect();
    assert_eq!(ids.len(), 3);
    assert_eq!(
        [
            (ids[0].0, untagged(ids[0].1)),
            (ids[1].0, untagged(ids[1].1))
        ],
        [("main", "s1-t15-0"), ("main", "s1-t15-1")]
    );
    assert_eq!(ids[2].0, "compact");
    let live = journal(&dir).messages(1).unwrap();
    assert!(
        live.iter()
            .any(|m| paseka_engine::agent::text(m).contains(SUMMARY_PREFIX)),
        "{live:?}"
    );
    assert!(!uncompacted(&dir));

    let next = prompt(&s, OWNER, "And now?");
    assert_eq!(
        ended(&s, OWNER, &next).outcome,
        Some(TurnOutcome::Completed)
    );
    let requests = sent(&fake);
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[3].route, "main");
    assert_eq!(untagged(&requests[3].request_id), "s1-t16-0");
    assert_eq!(requests[3].messages[..live.len()], live[..]);
}

#[test]
fn an_owner_turn_during_the_idle_compaction_starts_at_once_and_the_compaction_writes_nothing() {
    let (fake, dir, mut engine) = engine(vec![
        text_step_of("All sectors summed.", FULL),
        Answer::Hang(vec![route()]),
        text_step("A quick answer."),
    ]);
    let s = engine.socket.clone();
    fake.hold_cancels();
    let stored = compacting_while_idle(&fake, &dir, &s);

    let quick = prompt(&s, OWNER, "A quick question?");
    assert_eq!(
        ended(&s, OWNER, &quick).outcome,
        Some(TurnOutcome::Completed)
    );
    let requests = sent(&fake);
    assert_eq!(requests.len(), 3);
    assert_eq!(untagged(&requests[2].request_id), "s1-t16-0");
    assert_eq!(requests[2].messages[..stored.len()], stored[..]);

    fake.answer_cancels();
    assert_eq!(
        engine.stderr_starting(STDERR),
        format!("{STDERR} abandoned: a turn started or the engine stops\n")
    );
    let cancelled = cancels(&fake);
    assert_eq!(cancelled.len(), 1);
    assert!(cancelled[0].starts_with("compact-"), "{cancelled:?}");
    assert!(uncompacted(&dir));
    assert_eq!(journal(&dir).next_turn(1).unwrap().number, 17);
}

#[test]
fn an_inbox_turn_during_the_idle_compaction_starts_at_once_and_the_compaction_writes_nothing() {
    let (fake, dir, mut engine) = engine(vec![
        text_step_of("All sectors summed.", FULL),
        Answer::Hang(vec![route()]),
        text_step("The card is done."),
    ]);
    let s = engine.socket.clone();
    let hold = open_inbox(&s);
    fake.hold_cancels();
    let stored = compacting_while_idle(&fake, &dir, &s);

    let answer = inject(&s, "hive:h_1:done", 1);
    assert!(answer.accepted);
    let turn = answer.turn.unwrap();
    assert_eq!(read_inbox(hold).turn.as_ref(), Some(&turn));
    assert_eq!(
        ended(&s, OWNER, &turn).outcome,
        Some(TurnOutcome::Completed)
    );
    let requests = sent(&fake);
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2].messages[..stored.len()], stored[..]);

    fake.answer_cancels();
    assert_eq!(
        engine.stderr_starting(STDERR),
        format!("{STDERR} abandoned: a turn started or the engine stops\n")
    );
    assert!(uncompacted(&dir));
}
