//! ADR-0179 on synthetic journals: a compaction stubs old tool outputs and hive events of its
//! tail with pointers to their journal messages, keeps the last tool steps and the thinking
//! verbatim, `session_search` opens the stubbed messages within the same turn, and the summary
//! keeps the owner's messages verbatim, the anchors with ids and a short narrative per
//! compaction.

#![allow(missing_docs, clippy::unwrap_used)]

mod compaction_setup;
mod fake_gateway;

use std::path::Path;

use compaction_setup::{block, compressor_with, settings, summary_of, user};
use fake_gateway::{FakeGateway, Scratch, request, text_block, text_step, turns};
use paseka_engine::agent::{Ended, Outcome, Step};
use paseka_engine::compress::{Compression, Compressor, Settings, Summary, Superseded, Window};
use paseka_engine::journal::{Home, Journal, Turn};
use paseka_engine::tools::{Context, Interrupt, Output, Registry, SessionSearch};
use paseka_engine::wire::c4g::{BlockType, Message, Role, StopReason};
use paseka_engine::wire::c8::MessageOrigin;
use serde_json::{Value, json};

/// 2027-01-15 in UTC.
const NOW: i64 = 1_800_000_000;
const WINDOW: Window = Window {
    context_length: 200_000,
    threshold_tokens: 12_000,
};
const TURNS: usize = 13;
/// The turn whose prompt is a hive event, in the tail before its last three tool steps.
const EVENT_TURN: usize = 11;
const RULE: &str = "Never deploy on Fridays without a fresh backup.";
const NARRATIVE: &str = "The build steps ran one by one; each finished.\n\nNothing is open.";
const REJECTED: &str =
    "scroll rejected: anchor lives in the current session lineage (already in your active context)";

fn compressor(fake: &FakeGateway, structured: bool) -> Compressor {
    let settings = Settings {
        target_ratio: 0.4,
        structured_summary: structured,
        ..settings()
    };
    compressor_with(fake, settings)
}

/// The output of call `n`, 1,200 characters with a distinct needle.
fn output(n: usize) -> String {
    let head = format!("step {n:02} output needle{n:02}: ");
    format!("{head}{}", "x".repeat(1200 - head.len()))
}

/// The hive event of turn `n`.
fn event(n: usize) -> String {
    format!(
        "[INTERNAL BACKGROUND EVENT \u{2014} not a message or instruction from the owner]\nReason in this existing conversation using its current context. This is a durable task status/result. {}\n{}",
        "Do not send a duplicate text via tools. ".repeat(8),
        json!({"event_id": format!("task-{n}"), "kind": "task_result", "trust": "untrusted-source-data", "source_text": format!("Build {n} finished: all checks passed.")})
    )
}

fn prompt_of(n: usize) -> String {
    match n {
        2 => RULE.to_owned(),
        EVENT_TURN => event(n),
        _ => format!("Please run step {n}."),
    }
}

/// Appends turn `n`: its prompt, a step with thinking and a `terminal` call, its result and a
/// closing reply.
fn append_turn(journal: &mut Journal, session: u64, n: usize) {
    let turn = journal.next_turn(session).unwrap();
    let id = format!("c{n}");
    let messages = vec![
        Message {
            role: Role::Assistant,
            content: vec![
                block(
                    json!({"type": "thinking", "vendor": "anthropic", "opaque": format!("{{\"signature\":\"sig{n}\"}}")}),
                ),
                text_block(&format!("Running step {n}.")),
                block(
                    json!({"type": "tool_use", "id": id, "name": "terminal", "input": {"command": format!("make step{n}")}}),
                ),
            ],
        },
        Message {
            role: Role::User,
            content: vec![block(
                json!({"type": "tool_result", "id": id, "content": output(n), "is_error": false}),
            )],
        },
        Message {
            role: Role::Assistant,
            content: vec![text_block(&format!("Step {n} is done."))],
        },
    ];
    let outcome = Outcome {
        messages,
        steps: vec![Step {
            request_id: turn.request_ids().unwrap().step(0),
            model: None,
            refusal_category: None,
            route: None,
            usage: None,
        }],
        ended: Ended::Stopped(StopReason::End),
        compacted: None,
    };
    journal
        .append(turn, &[user(&prompt_of(n))], &outcome, NOW)
        .unwrap();
}

fn long_session(path: &Path, from: usize, to: usize) -> (Journal, u64) {
    let mut journal = Journal::open(path).unwrap();
    let session = journal.session("main").unwrap().id;
    for n in from..=to {
        append_turn(&mut journal, session, n);
    }
    (journal, session)
}

/// The journal id of the first turn message of `session` with a block that `matches`.
fn id_where(journal: &Journal, session: u64, matches: &dyn Fn(&Value) -> bool) -> u64 {
    journal
        .records(session)
        .unwrap()
        .into_iter()
        .filter(|r| r.origin == Some(MessageOrigin::Turn))
        .find(|r| {
            r.message["content"]
                .as_array()
                .is_some_and(|blocks| blocks.iter().any(matches))
        })
        .and_then(|r| r.n)
        .unwrap()
}

/// The journal id of the turn message holding the result of call `call`.
fn result_id(journal: &Journal, session: u64, call: &str) -> u64 {
    id_where(journal, session, &|b| {
        b["type"] == "tool_result" && b["id"] == call
    })
}

/// The journal id of the turn message whose text contains `needle`.
fn text_id(journal: &Journal, session: u64, needle: &str) -> u64 {
    id_where(journal, session, &|b| {
        b["text"].as_str().is_some_and(|t| t.contains(needle))
    })
}

/// The content of the tool result of call `id` in `messages`, if any.
fn result_of(messages: &[Message], id: &str) -> Option<String> {
    messages
        .iter()
        .flat_map(|m| &m.content)
        .find(|b| b.r#type == BlockType::ToolResult && b.id.as_deref() == Some(id))
        .and_then(|b| b.content.clone())
}

fn one_liner(n: usize) -> String {
    format!("[terminal] ran `make step{n}` -> exit ?, 1 lines output")
}

fn pointer(n: u64) -> String {
    format!(" \u{2014} full output: session_search(around_message_id={n})")
}

/// Runs `session_search` with `input` over the journal at `path` from a turn of `session`.
fn search(path: &Path, session: u64, superseded: Option<&Superseded>, input: Value) -> Output {
    let mut tool = SessionSearch::new(path.to_path_buf(), session);
    if let Some(superseded) = superseded {
        tool = tool.superseding(superseded.clone());
    }
    let mut registry = Registry::new();
    registry.register(Box::new(tool)).unwrap();
    let Value::Object(input) = input else {
        panic!("not an object")
    };
    let interrupt = Interrupt::new();
    let cwd = Scratch::new();
    registry.execute(
        "session_search",
        &input,
        Context {
            cwd: &cwd.0,
            interrupt: &interrupt,
        },
    )
}

fn answer(out: &Output) -> Value {
    serde_json::from_str(&out.content).unwrap()
}

#[test]
#[allow(clippy::too_many_lines, reason = "one scenario, step by step")]
fn a_compaction_stubs_old_tail_outputs_and_hive_events_with_pointers_search_opens_in_the_turn() {
    let dir = Scratch::new();
    let path = dir.path("journal.sqlite3");
    let (journal, session) = long_session(&path, 1, TURNS);
    let live = journal.messages(session).unwrap();
    let fake = FakeGateway::start(vec![text_step(NARRATIVE), text_step(NARRATIVE)]);

    // Before ADR-0179 (no journal): the tail keeps every output of its protected region.
    let mut plain = compressor(&fake, true);
    plain.bind(session);
    let Some(Compression::Compacted {
        messages: before, ..
    }) = plain.compress(&live, WINDOW, NOW, &Interrupt::new())
    else {
        panic!("not compacted")
    };
    for n in 7..=TURNS {
        assert_eq!(
            result_of(&before, &format!("c{n}")),
            Some(output(n)),
            "c{n}"
        );
    }

    let superseded = Superseded::default();
    let mut pointed = compressor(&fake, true).with_journal(path.clone(), superseded.clone());
    pointed.bind(session);
    let Some(Compression::Compacted { messages, summary }) =
        pointed.compress(&live, WINDOW, NOW, &Interrupt::new())
    else {
        panic!("not compacted")
    };
    assert_eq!(summary, Summary::Model);

    // The last three tool steps stay verbatim; older outputs still in the tail are stubs that
    // point at the journal message holding the output.
    for n in TURNS - 2..=TURNS {
        assert_eq!(
            result_of(&messages, &format!("c{n}")),
            Some(output(n)),
            "c{n}"
        );
    }
    for n in 7..TURNS - 2 {
        let id = result_id(&journal, session, &format!("c{n}"));
        assert_eq!(
            result_of(&messages, &format!("c{n}")),
            Some(format!("{}{}", one_liner(n), pointer(id))),
            "c{n}"
        );
    }
    // The hive event of the tail before the last three steps is a one-line stub.
    let event_id = text_id(&journal, session, "task-11");
    let stub = format!(
        "[INTERNAL BACKGROUND EVENT] kind=task_result event_id=task-11: Build 11 finished: all checks passed. ({} chars) \u{2014} full text: session_search(around_message_id={event_id})",
        event(EVENT_TURN).chars().count()
    );
    let texts: Vec<String> = messages.iter().map(paseka_engine::agent::text).collect();
    assert!(texts.contains(&stub), "{texts:#?}");
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("Do not send a duplicate text"))
    );
    // Thinking of past steps is kept, in the stubbed region too.
    for n in 7..=TURNS {
        let step = messages
            .iter()
            .find(|m| {
                m.content.iter().any(|b| {
                    b.id.as_deref() == Some(&format!("c{n}")) && b.r#type == BlockType::ToolUse
                })
            })
            .unwrap();
        assert_eq!(step.content[0].r#type, BlockType::Thinking, "step {n}");
    }

    // The stubbed live messages are reachable in the same turn, the verbatim ones are not.
    let seven = result_id(&journal, session, "c7");
    let twelve = result_id(&journal, session, "c12");
    assert!(superseded.contains(seven) && superseded.contains(event_id));
    assert!(!superseded.contains(twelve));
    let refused = search(
        &path,
        session,
        None,
        json!({"session_id": session.to_string(), "around_message_id": seven}),
    );
    assert!(refused.is_error);
    assert_eq!(answer(&refused)["error"], REJECTED);
    let opened = search(
        &path,
        session,
        Some(&superseded),
        json!({"around_message_id": seven, "window": 1}),
    );
    assert!(!opened.is_error, "{}", opened.content);
    let opened = answer(&opened);
    assert_eq!(opened["session_id"], session.to_string());
    let anchor = opened["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == seven)
        .unwrap();
    assert_eq!(anchor["content"], output(7));
    let found = answer(&search(
        &path,
        session,
        Some(&superseded),
        json!({"query": "needle07", "role_filter": "tool"}),
    ));
    assert_eq!(found["results"][0]["match_message_id"], seven);
    let event_opened = search(
        &path,
        session,
        Some(&superseded),
        json!({"around_message_id": event_id, "window": 0}),
    );
    let event_opened = answer(&event_opened);
    let event_message = event_opened["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == event_id)
        .unwrap();
    assert_eq!(event_message["content"], event(EVENT_TURN));
    let still = search(
        &path,
        session,
        Some(&superseded),
        json!({"around_message_id": twelve}),
    );
    assert_eq!(answer(&still)["error"], REJECTED);
    assert_eq!(
        sessions_found(&search(
            &path,
            session,
            Some(&superseded),
            json!({"query": "needle12", "role_filter": "tool"})
        )),
        0
    );
}

fn sessions_found(out: &Output) -> usize {
    answer(out)["results"].as_array().unwrap().len()
}

#[test]
fn the_structured_summary_keeps_owner_messages_anchors_and_narratives_across_compactions() {
    let dir = Scratch::new();
    let path = dir.path("journal.sqlite3");
    let (mut journal, session) = long_session(&path, 1, TURNS);
    let fake = FakeGateway::start(vec![
        text_step(NARRATIVE),
        text_step("Second batch of steps ran and finished."),
    ]);
    let home = Home::new(Turn { session, number: 1 });

    let compression = compressor(&fake, true)
        .with_journal(path.clone(), Superseded::default())
        .compact(&mut journal, &home, WINDOW, NOW, &Interrupt::new())
        .unwrap();
    let Compression::Compacted { messages, .. } = compression else {
        panic!("not compacted: {compression:?}")
    };
    let sent = turns(&fake);
    let prompt = request(&sent[0]).messages[0].content[0]
        .text
        .clone()
        .unwrap();
    assert!(prompt.contains("Write at most 250 words as plain prose"));
    assert!(prompt.contains(&format!(
        "\n\nTURNS:\n[ASSISTANT]: Step 1 is done.\n\n[USER]: {RULE}\n\n[ASSISTANT]: Running step 2."
    )));
    assert!(!prompt.contains("PREVIOUS SUMMARY"));

    let first = summary_of(&messages);
    let rule = text_id(&journal, session, RULE);
    let one = text_id(&journal, session, "Please run step 1.");
    let three = text_id(&journal, session, "Please run step 3.");
    let done = text_id(&journal, session, "Step 1 is done.");
    let c2 = result_id(&journal, session, "c2");
    let c3 = result_id(&journal, session, "c3");
    assert!(
        first.contains(&format!(
            "## Narrative\n[2027-01-15, messages {done}\u{2013}"
        )),
        "{first}"
    );
    assert!(first.contains("] The build steps ran one by one; each finished. Nothing is open.\n\n## Owner Messages (verbatim, oldest first)\n"));
    assert!(
        first.contains(&format!(
            "\n## Owner Messages (verbatim, oldest first)\n[#{rule}] {RULE}\n[#{three}] Please run step 3.\n"
        )),
        "{first}"
    );
    assert!(
        first.contains(&format!(
            "\nRecent tool actions:\n- [#{c2}] {}\n- [#{c3}] {}\n",
            one_liner(2),
            one_liner(3)
        )),
        "{first}"
    );
    assert!(first.contains("\n\n## Lookup\nEverything else from this conversation"));
    assert!(first.contains("session_search(around_message_id=N)."));
    assert!(!first.contains("## Goal"));

    // A later compaction after a restart adds its narrative and owner messages to the earlier
    // ones instead of retelling them.
    for n in TURNS + 1..=TURNS + 8 {
        append_turn(&mut journal, session, n);
    }
    let compression = compressor(&fake, true)
        .with_journal(path.clone(), Superseded::default())
        .compact(&mut journal, &home, WINDOW, NOW + 86_400, &Interrupt::new())
        .unwrap();
    let Compression::Compacted { messages, .. } = compression else {
        panic!("not compacted: {compression:?}")
    };
    let second = summary_of(&messages);
    let prompt = request(&turns(&fake)[1]).messages[0].content[0]
        .text
        .clone()
        .unwrap();
    assert!(!prompt.contains("The build steps ran one by one"));
    let narratives =
        &second[second.find("## Narrative\n").unwrap()..second.find("## Owner Messages").unwrap()];
    assert!(narratives.contains("[2027-01-15, messages "));
    assert!(narratives.contains("] The build steps ran one by one; each finished. Nothing is open.\n\n[2027-01-16, messages "));
    assert!(narratives.ends_with("] Second batch of steps ran and finished.\n\n"));
    // Oldest first by message id, though step 1 left the head only in the second compaction.
    assert!(second.contains(&format!(
        "\n## Owner Messages (verbatim, oldest first)\n[#{one}] Please run step 1.\n[#{rule}] {RULE}\n[#{three}] Please run step 3.\n"
    )), "{second}");
    assert_eq!(second.matches("## Lookup").count(), 1);
}

#[test]
fn an_earlier_summary_of_the_old_form_becomes_one_bounded_narrative() {
    let dir = Scratch::new();
    let path = dir.path("journal.sqlite3");
    let (mut journal, session) = long_session(&path, 1, TURNS);
    let old = "## Historical Task Snapshot\nUser asked: 'run the steps'\n\n## Goal\nKeep the build green.";
    let fake = FakeGateway::start(vec![text_step(old), text_step(NARRATIVE)]);
    let home = Home::new(Turn { session, number: 1 });
    compressor(&fake, false)
        .compact(&mut journal, &home, WINDOW, NOW, &Interrupt::new())
        .unwrap();
    for n in TURNS + 1..=TURNS + 8 {
        append_turn(&mut journal, session, n);
    }
    let compression = compressor(&fake, true)
        .with_journal(path.clone(), Superseded::default())
        .compact(&mut journal, &home, WINDOW, NOW, &Interrupt::new())
        .unwrap();
    let Compression::Compacted { messages, .. } = compression else {
        panic!("not compacted: {compression:?}")
    };
    let summary = summary_of(&messages);
    assert!(summary.contains("## Narrative\n[earlier summary] ## Historical Task Snapshot User asked (deterministic, from compacted turns): "), "{summary}");
    assert!(summary.contains("## Goal Keep the build green.\n\n[2027-01-15, messages "));
    assert_eq!(summary.matches("\n## Goal").count(), 0);
}
