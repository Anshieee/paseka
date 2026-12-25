//! The session journal: its file and records, and turns on the scripted fake gateway whose
//! requests after a restart are the bytes of an engine that never stopped.

#![allow(missing_docs, clippy::unwrap_used)]

mod agent_setup;
mod fake_gateway;
mod journal_turns;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use agent_setup::agent;
use fake_gateway::{
    Answer, FakeGateway, Recorder, SUMMARY_REQUEST, Scratch, call, empty_step, gateway_error,
    request, route, route_info, search_step, text, text_block, text_step, thinking, tool_step,
    turns, untagged, untagged_bodies, usage,
};
use journal_turns::find;
use paseka_engine::agent::{Compacted, Ended, Outcome, Step, Template};
use paseka_engine::gateway::Client;
use paseka_engine::journal::detached::Start;
use paseka_engine::journal::marks::Target;
use paseka_engine::journal::raw::Window;
use paseka_engine::journal::search::{Hit, MAX_QUERY_CHARS, MessageRole, Search, Sort, fts5_query};
use paseka_engine::journal::{Error, Home, Journal, SCHEMA_VERSION, Turn};
use paseka_engine::policy::Chain;
use paseka_engine::tools::redact::Redactor;
use paseka_engine::tools::{Interrupt, Registry};
use paseka_engine::wire::c4g::{
    Block, BlockType, Error as GatewayError, ErrorClass, Message, Role, StopReason,
};
use paseka_engine::wire::c8::{
    DetachedOutcome, InboxDelivery, InboxDeliveryDelivery, MessageOrigin, Session,
};
use serde_json::json;

const SLOW: Duration = Duration::from_secs(2);
const KEY: &str = "main";
const STEPS: usize = 16;
const AT: i64 = 1_700_000_000;

fn user(text: &str) -> Message {
    Message {
        role: Role::User,
        content: vec![text_block(text)],
    }
}

fn assistant(text: &str) -> Message {
    Message {
        role: Role::Assistant,
        content: vec![text_block(text)],
    }
}

fn block(value: serde_json::Value) -> Block {
    serde_json::from_value(value).unwrap()
}

fn step(request_id: &str) -> Step {
    Step {
        request_id: request_id.into(),
        model: None,
        refusal_category: None,
        route: Some(route_info()),
        usage: None,
    }
}

fn outcome(messages: Vec<Message>, steps: Vec<Step>) -> Outcome {
    Outcome {
        messages,
        steps,
        ended: Ended::Stopped(StopReason::End),
        compacted: None,
    }
}

/// Appends a turn of `prompt` whose model answered `reply` in one step.
fn append_text_turn(journal: &mut Journal, session: u64, prompt: &str, reply: &str) -> Turn {
    let turn = journal.next_turn(session).unwrap();
    let ids = turn.request_ids().unwrap();
    let out = outcome(vec![assistant(reply)], vec![step(&ids.step(0))]);
    journal.append(turn, &[user(prompt)], &out, AT).unwrap();
    turn
}

fn db(dir: &Scratch) -> PathBuf {
    dir.0.join("journal.sqlite3")
}

/// Runs the loop once after `history` with the request ids of `turn`; waits are only recorded.
fn run(
    client: &Client,
    cwd: &Path,
    history: &[Message],
    turn: Turn,
    interrupt: &Interrupt,
    max_steps: usize,
) -> Outcome {
    let ids = turn.request_ids().unwrap();
    let tools = Registry::builtin(
        cwd,
        Redactor { enabled: true },
        None,
        &fake_gateway::skills(cwd),
        None,
    );
    let mut chain = Chain::default();
    let template = Template {
        route: "chat".into(),
        system: Some("You are a test.".into()),
        max_tokens: 1024,
        effort: None,
        session_key: Some(KEY.into()),
        cache: None,
    };
    let mut agent = agent(client, &tools, &mut chain, cwd, &template);
    agent.run(
        history.to_vec(),
        &|n| ids.step(n),
        interrupt,
        max_steps,
        &mut Recorder::default(),
    )
}

/// One engine process: it knows only its journal file and its gateway.
struct Engine<'a> {
    journal: Journal,
    client: Client,
    cwd: &'a Path,
    max_steps: usize,
}

impl<'a> Engine<'a> {
    fn start(db: &Path, fake: &FakeGateway, cwd: &'a Path) -> Self {
        Self {
            journal: Journal::open(db).unwrap(),
            client: Client::new(fake.socket(), SLOW, SLOW),
            cwd,
            max_steps: STEPS,
        }
    }

    /// One turn of the key's current session from its journaled history, then journaled.
    fn turn(&mut self, prompt: &str, interrupt: &Interrupt) -> Outcome {
        let session = self.journal.session(KEY).unwrap();
        let turn = self.journal.next_turn(session.id).unwrap();
        let mut history = self.journal.messages(session.id).unwrap();
        history.push(user(prompt));
        let out = run(
            &self.client,
            self.cwd,
            &history,
            turn,
            interrupt,
            self.max_steps,
        );
        self.journal
            .append(turn, &[user(prompt)], &out, AT)
            .unwrap();
        out
    }
}

/// Every `tool_use` of `messages` is answered by a `tool_result` in the next message.
fn tool_uses_answered(messages: &[Message]) -> bool {
    messages.iter().enumerate().all(|(i, m)| {
        m.content
            .iter()
            .filter(|b| b.r#type == BlockType::ToolUse)
            .all(|u| {
                messages.get(i + 1).is_some_and(|next| {
                    next.content
                        .iter()
                        .any(|b| b.r#type == BlockType::ToolResult && b.id == u.id)
                })
            })
    })
}

#[test]
fn a_new_file_reopens_with_its_session_messages_and_steps() {
    let dir = Scratch::new();
    let path = db(&dir);
    let mut journal = Journal::open(&path).unwrap();
    let session = journal.session(KEY).unwrap();
    assert_eq!(
        session,
        Session {
            id: 1,
            key: KEY.into(),
            system_prompt: None,
            route: None,
            parent: None,
            detached_turn: None,
        }
    );
    assert_eq!(journal.messages(1).unwrap(), []);
    assert_eq!(
        journal.next_turn(1).unwrap(),
        Turn {
            session: 1,
            number: 1
        }
    );
    append_text_turn(&mut journal, 1, "Hello.", "Hi.");
    drop(journal);

    let mut journal = Journal::open(&path).unwrap();
    assert_eq!(journal.session(KEY).unwrap(), session);
    assert_eq!(
        journal.messages(1).unwrap(),
        [user("Hello."), assistant("Hi.")]
    );
    let steps = journal.steps(1).unwrap();
    assert_eq!(steps.len(), 1);
    assert_eq!((steps[0].session, steps[0].turn, steps[0].step), (1, 1, 0));
    assert_eq!(untagged(&steps[0].request_id), "s1-t1-0");
    assert_eq!(
        steps[0].route,
        Some(serde_json::from_value(serde_json::to_value(route_info()).unwrap()).unwrap())
    );
    assert_eq!(steps[0].usage, None);
    assert_eq!(journal.next_turn(1).unwrap().number, 2);
    assert!(matches!(journal.messages(2), Err(Error::UnknownSession(2))));
}

#[test]
fn equal_turns_of_two_journals_and_a_rerun_send_different_request_ids() {
    let dir = Scratch::new();
    let mut a = Journal::open(&dir.path("a.sqlite3")).unwrap();
    let mut b = Journal::open(&dir.path("b.sqlite3")).unwrap();
    let (session_a, session_b) = (a.session(KEY).unwrap().id, b.session(KEY).unwrap().id);
    let turn_a = a.next_turn(session_a).unwrap();
    let turn_b = b.next_turn(session_b).unwrap();
    assert_eq!(turn_a, turn_b);
    // A run killed before its append leaves the journal as it was, so its rerun takes the turn.
    let rerun = a.next_turn(turn_a.session).unwrap();
    assert_eq!(rerun, turn_a);

    let ids: Vec<String> = [turn_a, turn_b, rerun]
        .iter()
        .map(|turn| turn.request_ids().unwrap().step(0))
        .collect();
    for id in &ids {
        assert_eq!(untagged(id), "s1-t1-0");
    }
    assert_ne!(ids[0], ids[1]);
    assert_ne!(ids[0], ids[2]);
    assert_ne!(ids[1], ids[2]);
}

#[test]
fn the_steps_of_one_run_send_distinct_request_ids_within_64_bytes() {
    let largest = i64::MAX.cast_unsigned();
    let ids = Turn {
        session: largest,
        number: largest,
    }
    .request_ids()
    .unwrap();
    let steps = [0, 1, 2, 999_999_999].map(|n| ids.step(n));
    for (i, id) in steps.iter().enumerate() {
        assert!(id.len() <= 64, "{id}");
        assert!(steps[..i].iter().all(|other| other != id), "{steps:?}");
    }
    assert_eq!(
        untagged(&steps[3]),
        format!("s{largest}-t{largest}-999999999")
    );
}

#[test]
fn appends_keep_message_and_step_order_across_turns() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let id = journal.session(KEY).unwrap().id;
    let turn = journal.next_turn(id).unwrap();
    let ids = turn.request_ids().unwrap();
    let first = outcome(
        vec![assistant("one"), user("nudge"), assistant("two")],
        vec![step(&ids.step(0)), step(&ids.step(1))],
    );
    journal.append(turn, &[user("go")], &first, AT).unwrap();
    append_text_turn(&mut journal, id, "again", "three");

    assert_eq!(
        journal.messages(id).unwrap(),
        [
            user("go"),
            assistant("one"),
            user("nudge"),
            assistant("two"),
            user("again"),
            assistant("three"),
        ]
    );
    let steps: Vec<(u64, u64, String)> = journal
        .steps(id)
        .unwrap()
        .into_iter()
        .map(|s| (s.turn, s.step, untagged(&s.request_id).to_owned()))
        .collect();
    assert_eq!(
        steps,
        [
            (1, 0, "s1-t1-0".into()),
            (1, 1, "s1-t1-1".into()),
            (2, 0, "s1-t2-0".into()),
        ]
    );
}

#[test]
fn stored_messages_round_trip_to_the_same_values_and_bytes() {
    let dir = Scratch::new();
    let path = db(&dir);
    let messages = vec![
        Message {
            role: Role::Assistant,
            content: vec![
                block(json!({"type": "thinking", "vendor": "vendor-a", "opaque": "sig\n1"})),
                block(json!({"type": "text", "text": "Ünïcode \u{2028} \"quoted\" / \t"})),
                block(json!({
                    "type": "tool_use", "id": "c1", "name": "write_file",
                    "input": {"z": 1, "a": {"y": [1, 2.5, -0.0, 1e300], "b": null}, "m": true}
                })),
            ],
        },
        Message {
            role: Role::User,
            content: vec![
                block(
                    json!({"type": "tool_result", "id": "c1", "content": "ok", "is_error": false}),
                ),
                block(json!({"type": "image", "media_type": "image/png", "base64": "iVBORw0K"})),
            ],
        },
    ];
    let mut journal = Journal::open(&path).unwrap();
    let id = journal.session(KEY).unwrap().id;
    let turn = journal.next_turn(id).unwrap();
    journal
        .append(
            turn,
            &[user("Write.")],
            &outcome(messages.clone(), vec![]),
            AT,
        )
        .unwrap();
    drop(journal);

    let loaded = Journal::open(&path).unwrap().messages(id).unwrap();
    let mut want = vec![user("Write.")];
    want.extend(messages);
    assert_eq!(loaded, want);
    assert_eq!(
        serde_json::to_vec(&loaded).unwrap(),
        serde_json::to_vec(&want).unwrap()
    );
}

#[test]
fn a_failed_append_leaves_the_previous_state() {
    let dir = Scratch::new();
    let path = db(&dir);
    let mut journal = Journal::open(&path).unwrap();
    let id = journal.session(KEY).unwrap().id;
    append_text_turn(&mut journal, id, "first", "one");
    let reused = journal.steps(id).unwrap().remove(0).request_id;
    let turn = journal.next_turn(id).unwrap();
    // The second step reuses a request id of turn 1, so its insert fails after the messages.
    let failing = outcome(
        vec![assistant("two")],
        vec![step(&turn.request_ids().unwrap().step(0)), step(&reused)],
    );
    assert!(matches!(
        journal.append(turn, &[user("second")], &failing, AT),
        Err(Error::Sqlite(_))
    ));
    drop(journal);

    let mut journal = Journal::open(&path).unwrap();
    assert_eq!(
        journal.messages(id).unwrap(),
        [user("first"), assistant("one")]
    );
    assert_eq!(journal.steps(id).unwrap().len(), 1);
    assert_eq!(journal.next_turn(id).unwrap(), turn);
    append_text_turn(&mut journal, id, "second", "two");
    assert_eq!(journal.messages(id).unwrap().len(), 4);
}

#[test]
fn an_append_of_a_turn_that_is_not_the_next_is_refused() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let id = journal.session(KEY).unwrap().id;
    let turn = append_text_turn(&mut journal, id, "first", "one");
    assert!(matches!(
        journal.append(turn, &[user("again")], &outcome(vec![], vec![]), AT),
        Err(Error::StaleTurn { turn: 1, next: 2 })
    ));
    assert_eq!(journal.messages(id).unwrap().len(), 2);
}

/// A file an earlier or a later release wrote is refused naming the file and what to do, and is
/// left as it was: no journal is converted.
#[test]
fn a_file_of_another_schema_version_is_refused_naming_it_and_left_alone() {
    for other in [1, SCHEMA_VERSION - 1, SCHEMA_VERSION + 1] {
        let dir = Scratch::new();
        let path = db(&dir);
        drop(Journal::open(&path).unwrap());
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(&format!("PRAGMA user_version={other}"))
            .unwrap();

        let err = Journal::open(&path).unwrap_err();
        assert!(
            matches!(&err, Error::SchemaVersion(p, v) if *p == path && *v == other),
            "{err}"
        );
        assert_eq!(
            err.to_string(),
            format!(
                "journal {} has schema version {other}, this engine reads only \
                 {SCHEMA_VERSION}: remove the file or reinstall",
                path.display()
            )
        );
        assert!(matches!(
            Journal::open_read_only(&path),
            Err(Error::SchemaVersion(_, v)) if v == other
        ));
        let version: i64 = rusqlite::Connection::open(&path)
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, other);
    }
}

/// Opening a journal already at [`SCHEMA_VERSION`] commits nothing: its version is written only
/// when the file is created, so an engine start costs no WAL commit.
#[test]
fn reopening_a_current_journal_writes_nothing() {
    let dir = Scratch::new();
    let path = db(&dir);
    drop(Journal::open(&path).unwrap());
    // Another connection sees `data_version` change when any other one commits.
    let observer = rusqlite::Connection::open(&path).unwrap();
    let data_version = |conn: &rusqlite::Connection| -> i64 {
        conn.query_row("PRAGMA data_version", [], |r| r.get(0))
            .unwrap()
    };
    let before = data_version(&observer);

    drop(Journal::open(&path).unwrap());
    drop(Journal::open_read_only(&path).unwrap());

    assert_eq!(data_version(&observer), before);
    let version: i64 = observer
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
}

#[test]
fn the_default_route_survives_a_reopen_and_a_new_session_and_none_clears_it() {
    let dir = Scratch::new();
    let path = db(&dir);
    let mut journal = Journal::open(&path).unwrap();
    assert_eq!(journal.default_route(SLOW).unwrap(), None);
    journal.store_route(KEY, "deep", SLOW).unwrap();
    journal.store_default_route(Some("opus"), SLOW).unwrap();
    journal.store_default_route(Some("deep"), SLOW).unwrap();
    journal.new_session(KEY).unwrap();
    drop(journal);

    let mut journal = Journal::open(&path).unwrap();
    assert_eq!(
        journal.default_route(SLOW).unwrap().as_deref(),
        Some("deep")
    );
    assert_eq!(journal.route(KEY, SLOW).unwrap(), None);
    journal.store_default_route(None, SLOW).unwrap();
    drop(journal);
    assert_eq!(
        Journal::open(&path).unwrap().default_route(SLOW).unwrap(),
        None
    );
}

#[test]
fn two_sessions_opened_at_once_on_one_key_are_one_session() {
    let dir = Scratch::new();
    drop(Journal::open(&db(&dir)).unwrap());
    for round in 0..50 {
        let key = format!("race-{round}");
        let barrier = Arc::new(Barrier::new(2));
        let openers: Vec<_> = (0..2)
            .map(|_| {
                let path = db(&dir);
                let key = key.clone();
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    let mut journal = Journal::open(&path).unwrap();
                    barrier.wait();
                    journal.session(&key).unwrap().id
                })
            })
            .collect();
        let ids: Vec<u64> = openers.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(ids[0], ids[1], "round {round}: {ids:?}");
    }
}

#[test]
fn new_session_becomes_current_and_the_old_one_stays_readable() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let old = journal.session(KEY).unwrap();
    append_text_turn(&mut journal, old.id, "first", "one");
    let other = journal.session("other").unwrap();

    let new = journal.new_session(KEY).unwrap();
    assert_eq!(journal.session(KEY).unwrap(), new);
    assert_ne!(new.id, old.id);
    assert_eq!(journal.messages(new.id).unwrap(), []);
    assert_eq!(journal.next_turn(new.id).unwrap().number, 1);
    assert_eq!(
        journal.messages(old.id).unwrap(),
        [user("first"), assistant("one")]
    );
    assert_eq!(journal.session("other").unwrap(), other);
    assert!(matches!(journal.session(""), Err(Error::InvalidKey)));
    assert!(matches!(
        journal.new_session(&"k".repeat(129)),
        Err(Error::InvalidKey)
    ));
}

#[test]
fn a_background_session_records_its_parent_and_turn_and_the_owner_stays_current() {
    let dir = Scratch::new();
    let path = db(&dir);
    let mut journal = Journal::open(&path).unwrap();
    let owner = journal.session(KEY).unwrap().id;
    journal
        .store_system_prompt(owner, "You are a test.")
        .unwrap();
    journal.store_route(KEY, "deep", SLOW).unwrap();
    append_text_turn(&mut journal, owner, "first", "one");
    let start = journal.next_turn(owner).unwrap();

    let child = journal.background_session(start, "s1-t2").unwrap();

    assert_eq!(
        child,
        Session {
            id: child.id,
            key: KEY.into(),
            system_prompt: Some("You are a test.".into()),
            route: Some("deep".into()),
            parent: Some(owner),
            detached_turn: Some("s1-t2".into()),
        }
    );
    assert_eq!(journal.session(KEY).unwrap().id, owner);
    assert_eq!(
        journal.messages(child.id).unwrap(),
        journal.messages(owner).unwrap()
    );
    assert!(
        journal
            .records(child.id)
            .unwrap()
            .iter()
            .all(|r| { (r.turn, r.origin) == (1, Some(MessageOrigin::Compaction)) })
    );
    assert_eq!(journal.next_turn(child.id).unwrap().number, 2);
    assert_eq!(journal.next_turn(owner).unwrap(), start);
    drop(journal);

    let mut journal = Journal::open(&path).unwrap();
    assert_eq!(journal.session_by_id(child.id).unwrap(), child);
    assert_eq!(
        journal.last_turn(KEY, SLOW).unwrap(),
        Some(Turn {
            session: owner,
            number: 1
        })
    );
    append_text_turn(&mut journal, owner, "second", "two");
    assert!(matches!(
        journal.background_session(start, "s1-t2"),
        Err(Error::StaleTurn { turn: 2, next: 3 })
    ));
}

#[test]
fn a_home_never_rehomed_writes_what_the_journal_writes() {
    let dir = Scratch::new();
    let write = |name: &str, through_home: bool| {
        let mut journal = Journal::open(&dir.0.join(name)).unwrap();
        let session = journal.session(KEY).unwrap().id;
        let first = journal.next_turn(session).unwrap();
        let out = outcome(vec![assistant("one")], vec![step("s1-t1-0")]);
        journal.append(first, &[user("first")], &out, AT).unwrap();
        let turn = journal.next_turn(session).unwrap();
        let out = outcome(vec![assistant("two")], vec![step("s1-t2-0")]);
        let summary = [user("Summary.")];
        if through_home {
            let home = Home::new(turn);
            home.compact(&mut journal, &summary, AT + 1).unwrap();
            home.append(&mut journal, &[user("second")], &out, AT + 2)
                .unwrap();
        } else {
            journal.compact(session, &summary, AT + 1).unwrap();
            journal
                .append(turn, &[user("second")], &out, AT + 2)
                .unwrap();
        }
        (
            journal.records(session).unwrap(),
            journal.steps(session).unwrap(),
        )
    };

    assert_eq!(write("home.sqlite3", true), write("journal.sqlite3", false));
}

#[test]
fn a_rehomed_append_signs_the_marks_of_its_turn_with_its_background_turn() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let owner = journal.session(KEY).unwrap().id;
    append_text_turn(&mut journal, owner, "Seedlings by the fence.", "Fine.");
    let start = journal.next_turn(owner).unwrap();
    journal
        .mark(&[Target::Message(1)], "Withdrawn.", start, AT)
        .unwrap();
    let home = Home::new(start);

    let child = home.rehome(&mut journal, "s1-t2").unwrap().id;
    let out = outcome(vec![assistant("Forgotten.")], vec![step("s1-t2-0")]);
    home.append(&mut journal, &[user("Forget the fence.")], &out, AT + 1)
        .unwrap();

    let prompt = journal
        .records(child)
        .unwrap()
        .into_iter()
        .find(|r| r.turn == 2)
        .and_then(|r| r.n)
        .unwrap();
    assert_eq!(
        journal.marks(1).unwrap()[0].provenance,
        format!("s{child}-t2-n{prompt}")
    );
    assert_eq!(journal.next_turn(owner).unwrap(), start);
}

/// A journal whose owner session had one turn when its second, "Count the stars.", was detached
/// with the hand-off "It goes on." and ended in its background session with "There are 42.";
/// the owner session's id and the background session's.
fn detached_turn(journal: &mut Journal) -> (u64, u64) {
    let owner = journal.session(KEY).unwrap().id;
    append_text_turn(journal, owner, "Seedlings by the fence.", "Fine.");
    let home = Home::new(journal.next_turn(owner).unwrap());
    let prompt = [user("Count the stars.")];
    let record = Start {
        turn: "s1-t2",
        card: "h_0000002a",
        since: 1.0,
    };
    let child = home
        .detach(journal, record, (&prompt, &assistant("It goes on.")), AT)
        .unwrap()
        .id;
    let out = outcome(vec![assistant("There are 42.")], vec![step("s1-t2-0")]);
    home.append(journal, &prompt, &out, AT + 1).unwrap();
    (owner, child)
}

#[test]
fn a_detached_turn_s_last_append_ends_its_record_with_its_answer_before_the_start_up_sweep() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let (_, child) = detached_turn(&mut journal);

    let record = journal.detached("s1-t2").unwrap().unwrap();
    #[allow(clippy::cast_precision_loss)]
    let ended = Some((AT + 1) as f64);
    assert_eq!(
        (
            record.ended,
            record.outcome,
            record.answer.as_deref(),
            record.step
        ),
        (
            ended,
            Some(DetachedOutcome::Completed),
            Some("There are 42."),
            Some(1)
        )
    );
    assert_eq!(
        journal.lose_detached("Lost.", 2.0, AT + 2).unwrap(),
        Vec::<String>::new()
    );
    assert_eq!(
        journal.messages(child).unwrap().last(),
        Some(&assistant("There are 42."))
    );
}

#[test]
fn the_raw_dialogue_holds_a_detached_turn_once_in_its_background_session_without_the_copy() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let (owner, child) = detached_turn(&mut journal);

    let mut raw = Vec::new();
    journal
        .raw(0, Window::default(), 100, SLOW, |r| {
            raw.push((r.session, r.content));
            true
        })
        .unwrap();

    let said = |session: u64, text: &str| (session, text.to_owned());
    assert_eq!(
        raw,
        [
            said(owner, "Seedlings by the fence."),
            said(owner, "Fine."),
            said(owner, "Count the stars."),
            said(owner, "It goes on."),
            said(child, "Count the stars."),
            said(child, "There are 42."),
        ]
    );
}

#[test]
fn the_recent_sessions_leave_out_a_background_session_and_keep_its_owner_session() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let (owner, child) = detached_turn(&mut journal);
    let other = journal.session("other").unwrap().id;
    append_text_turn(&mut journal, other, "Water the plants.", "Done.");

    let listed: Vec<u64> = journal
        .recent(0, 10)
        .unwrap()
        .iter()
        .map(|s| s.session)
        .collect();

    assert_eq!(listed, [other, owner]);
    assert!(
        journal
            .messages(child)
            .unwrap()
            .contains(&assistant("There are 42."))
    );
}

#[test]
fn turn_two_after_a_restart_sends_the_bytes_of_an_engine_that_never_stopped() {
    let dir = Scratch::new();
    let cwd = Scratch::new();
    let turn_one = || {
        vec![
            tool_step(vec![call(
                "c1",
                "write_file",
                json!({"path": "notes.txt", "content": "alpha\n"}),
            )]),
            text_step("Wrote it."),
        ]
    };
    let turn_two = || {
        vec![
            tool_step(vec![call("c2", "read_file", json!({"path": "notes.txt"}))]),
            text_step("It says alpha."),
        ]
    };

    let restarted = {
        let path = db(&dir);
        let fake = FakeGateway::start(turn_one());
        let out = Engine::start(&path, &fake, &cwd.0).turn("First.", &Interrupt::new());
        assert!(
            matches!(out.ended, Ended::Stopped(StopReason::End)),
            "{out:?}"
        );
        assert_eq!(out.steps.len(), 2);
        drop(fake);

        let fake = FakeGateway::start(turn_two());
        let out = Engine::start(&path, &fake, &cwd.0).turn("Second.", &Interrupt::new());
        assert!(
            matches!(out.ended, Ended::Stopped(StopReason::End)),
            "{out:?}"
        );
        turns(&fake)
    };

    let control = {
        let mut script = turn_one();
        script.extend(turn_two());
        let fake = FakeGateway::start(script);
        let client = Client::new(fake.socket(), SLOW, SLOW);
        let mut journal = Journal::open(&dir.0.join("control.sqlite3")).unwrap();
        let session = journal.session(KEY).unwrap().id;
        let interrupt = Interrupt::new();
        let mut history = vec![user("First.")];
        let turn = journal.next_turn(session).unwrap();
        let out = run(&client, &cwd.0, &history, turn, &interrupt, STEPS);
        journal.append(turn, &[user("First.")], &out, AT).unwrap();
        history.extend(out.messages);
        history.push(user("Second."));
        let turn = journal.next_turn(session).unwrap();
        run(&client, &cwd.0, &history, turn, &interrupt, STEPS);
        turns(&fake).split_off(2)
    };

    assert_eq!(restarted.len(), 2);
    assert_eq!(untagged_bodies(&restarted), untagged_bodies(&control));
    let first = request(&restarted[0]);
    assert_eq!(untagged(&first.request_id), "s1-t2-0");
    assert_eq!(first.messages.len(), 5);
    assert!(tool_uses_answered(&first.messages));
}

#[test]
fn after_new_the_next_request_carries_no_earlier_message() {
    let dir = Scratch::new();
    let path = db(&dir);
    {
        let fake = FakeGateway::start(vec![text_step("Hi.")]);
        let mut engine = Engine::start(&path, &fake, &dir.0);
        engine.turn("First.", &Interrupt::new());
        engine.journal.new_session(KEY).unwrap();
    }

    let fake = FakeGateway::start(vec![text_step("Fresh.")]);
    let mut engine = Engine::start(&path, &fake, &dir.0);
    engine.turn("Again.", &Interrupt::new());

    let sent = turns(&fake);
    assert_eq!(sent.len(), 1);
    let body = request(&sent[0]);
    assert_eq!(body.messages, [user("Again.")]);
    assert_eq!(untagged(&body.request_id), "s2-t1-0");
    assert_eq!(
        engine.journal.messages(1).unwrap(),
        [user("First."), assistant("Hi.")]
    );
}

#[test]
fn an_interrupted_turn_journals_a_history_the_next_turn_sends() {
    let dir = Scratch::new();
    let path = db(&dir);
    let first = {
        let fake = FakeGateway::start(vec![
            search_step("c1"),
            Answer::Hang(vec![route(), text("partial")]),
        ]);
        let interrupt = Interrupt::new();
        let out = thread::scope(|scope| {
            let remote = interrupt.clone();
            let fake = &fake;
            scope.spawn(move || {
                let deadline = Instant::now() + SLOW;
                while turns(fake).len() < 2 && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(5));
                }
                remote.interrupt();
            });
            Engine::start(&path, fake, &dir.0).turn("First.", &interrupt)
        });
        assert!(matches!(out.ended, Ended::Interrupted), "{out:?}");
        assert_eq!(out.messages.len(), 2);
        out.messages
    };

    let fake = FakeGateway::start(vec![text_step("Back.")]);
    let out = Engine::start(&path, &fake, &dir.0).turn("Again.", &Interrupt::new());
    assert!(
        matches!(out.ended, Ended::Stopped(StopReason::End)),
        "{out:?}"
    );

    let sent = turns(&fake);
    assert_eq!(sent.len(), 1);
    let body = request(&sent[0]);
    let mut want = vec![user("First.")];
    want.extend(first);
    want.push(user("Again."));
    assert_eq!(body.messages, want);
    assert!(tool_uses_answered(&body.messages));
    assert_eq!(untagged(&body.request_id), "s1-t2-0");
}

#[test]
fn a_quota_exhausted_turn_journals_a_history_the_next_turn_sends() {
    let dir = Scratch::new();
    let path = db(&dir);
    {
        let quota = GatewayError {
            resets_at: Some(1_794_924_000),
            ..gateway_error(ErrorClass::QuotaExhausted)
        };
        let fake = FakeGateway::start(vec![search_step("c1"), Answer::Reject(429, quota)]);
        let out = Engine::start(&path, &fake, &dir.0).turn("First.", &Interrupt::new());
        assert!(matches!(out.ended, Ended::QuotaExhausted { .. }), "{out:?}");
        assert_eq!(out.steps.len(), 2);
    }

    let fake = FakeGateway::start(vec![text_step("Back.")]);
    let mut engine = Engine::start(&path, &fake, &dir.0);
    let out = engine.turn("Again.", &Interrupt::new());
    assert!(
        matches!(out.ended, Ended::Stopped(StopReason::End)),
        "{out:?}"
    );

    let sent = turns(&fake);
    assert_eq!(sent.len(), 1);
    let body = request(&sent[0]);
    let roles: Vec<Role> = body.messages.iter().map(|m| m.role).collect();
    assert_eq!(roles, [Role::User, Role::Assistant, Role::User, Role::User]);
    assert_eq!(body.messages[0], user("First."));
    assert_eq!(body.messages[3], user("Again."));
    assert!(tool_uses_answered(&body.messages));
    assert_eq!(untagged(&body.request_id), "s1-t2-0");
    assert_eq!(engine.journal.messages(1).unwrap().len(), 5);
}

#[test]
fn a_summary_turn_and_an_empty_turn_replay_their_history_after_a_restart() {
    let dir = Scratch::new();
    let cwd = Scratch::new();
    let path = db(&dir);
    let summary_turn = || vec![search_step("c1"), text_step("Summary.")];
    let empty_turn = || {
        vec![
            search_step("c2"),
            empty_step(vec![thinking("sig-1")]),
            empty_step(vec![usage(0)]),
            empty_step(vec![usage(0)]),
        ]
    };

    let restarted = {
        let fake = FakeGateway::start(summary_turn());
        let mut engine = Engine::start(&path, &fake, &cwd.0);
        engine.max_steps = 1;
        let out = engine.turn("First.", &Interrupt::new());
        assert!(matches!(out.ended, Ended::MaxSteps), "{out:?}");
        drop(fake);

        let fake = FakeGateway::start(empty_turn());
        let out = Engine::start(&path, &fake, &cwd.0).turn("Second.", &Interrupt::new());
        assert!(
            matches!(out.ended, Ended::Stopped(StopReason::End)),
            "{out:?}"
        );
        assert_eq!(turns(&fake).len(), 4);
        drop(fake);

        let fake = FakeGateway::start(vec![text_step("Back.")]);
        Engine::start(&path, &fake, &cwd.0).turn("Third.", &Interrupt::new());
        turns(&fake)
    };

    let control = {
        let mut script = summary_turn();
        script.extend(empty_turn());
        script.push(text_step("Back."));
        let fake = FakeGateway::start(script);
        let client = Client::new(fake.socket(), SLOW, SLOW);
        let mut journal = Journal::open(&dir.0.join("control.sqlite3")).unwrap();
        let session = journal.session(KEY).unwrap().id;
        let interrupt = Interrupt::new();
        let mut history = Vec::new();
        for (prompt, max_steps) in [("First.", 1), ("Second.", STEPS), ("Third.", STEPS)] {
            history.push(user(prompt));
            let turn = journal.next_turn(session).unwrap();
            let out = run(&client, &cwd.0, &history, turn, &interrupt, max_steps);
            journal.append(turn, &[user(prompt)], &out, AT).unwrap();
            history.extend(out.messages);
        }
        turns(&fake).split_off(6)
    };

    assert_eq!(restarted.len(), 1);
    assert_eq!(untagged_bodies(&restarted), untagged_bodies(&control));
    let body = request(&restarted[0]);
    let shapes: Vec<(Role, String)> = body
        .messages
        .iter()
        .map(|m| {
            let kinds: Vec<&str> = m.content.iter().map(|b| b.r#type.as_str()).collect();
            let text: String = m.content.iter().filter_map(|b| b.text.clone()).collect();
            (m.role, format!("{}:{text}", kinds.join(",")))
        })
        .collect();
    assert_eq!(
        shapes,
        [
            (Role::User, "text:First.".to_owned()),
            (Role::Assistant, "tool_use:".to_owned()),
            (Role::User, "tool_result:".to_owned()),
            (Role::User, format!("text:{SUMMARY_REQUEST}")),
            (Role::Assistant, "text:Summary.".to_owned()),
            (Role::User, "text:Second.".to_owned()),
            (Role::Assistant, "tool_use:".to_owned()),
            (Role::User, "tool_result:".to_owned()),
            (Role::Assistant, "text:(empty)".to_owned()),
            (Role::User, "text:Third.".to_owned()),
        ]
    );
    assert!(tool_uses_answered(&body.messages));
    assert_eq!(untagged(&body.request_id), "s1-t3-0");
}

/// `(seq, turn, active, compacted, message)` of every stored message of `session`.
fn records(journal: &Journal, session: u64) -> Vec<(u64, u64, bool, bool, Message)> {
    journal
        .records(session)
        .unwrap()
        .into_iter()
        .map(|r| {
            (
                r.seq,
                r.turn,
                r.active.unwrap(),
                r.compacted.unwrap(),
                serde_json::from_value(serde_json::Value::Object(r.message)).unwrap(),
            )
        })
        .collect()
}

#[test]
fn a_compaction_archives_the_live_set_and_a_turn_loads_only_the_compacted_set_in_order() {
    let dir = Scratch::new();
    let path = db(&dir);
    let mut journal = Journal::open(&path).unwrap();
    let id = journal.session(KEY).unwrap().id;
    append_text_turn(&mut journal, id, "first", "one");
    append_text_turn(&mut journal, id, "second", "two");
    let summary = [user("Summary: first and second."), assistant("Noted.")];

    journal.compact(id, &summary, AT).unwrap();
    assert_eq!(journal.messages(id).unwrap(), summary);
    assert_eq!(journal.next_turn(id).unwrap().number, 3);
    append_text_turn(&mut journal, id, "third", "three");
    drop(journal);

    let mut journal = Journal::open(&path).unwrap();
    assert_eq!(
        journal.messages(id).unwrap(),
        [
            summary[0].clone(),
            summary[1].clone(),
            user("third"),
            assistant("three")
        ]
    );
    assert_eq!(
        records(&journal, id),
        [
            (0, 1, false, true, user("first")),
            (1, 1, false, true, assistant("one")),
            (2, 2, false, true, user("second")),
            (3, 2, false, true, assistant("two")),
            (4, 2, true, false, summary[0].clone()),
            (5, 2, true, false, summary[1].clone()),
            (6, 3, true, false, user("third")),
            (7, 3, true, false, assistant("three")),
        ]
    );

    journal
        .compact(id, &[user("Summary: all three.")], AT)
        .unwrap();
    assert_eq!(journal.messages(id).unwrap(), [user("Summary: all three.")]);
    let flags: Vec<(u64, u64, bool, bool)> = records(&journal, id)
        .into_iter()
        .map(|(seq, turn, active, compacted, _)| (seq, turn, active, compacted))
        .collect();
    assert_eq!(flags.len(), 9);
    assert!(flags[..8].iter().all(|f| !f.2 && f.3));
    assert_eq!(flags[8], (8, 3, true, false));
    assert_eq!(journal.next_turn(id).unwrap().number, 4);
}

#[test]
fn a_failed_compaction_leaves_the_session_unchanged() {
    let dir = Scratch::new();
    let path = db(&dir);
    let mut journal = Journal::open(&path).unwrap();
    let id = journal.session(KEY).unwrap().id;
    append_text_turn(&mut journal, id, "first", "one");
    let before = records(&journal, id);
    drop(journal);
    // The second message of the compacted set fails its insert after the archive update ran.
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON messages WHEN NEW.message LIKE '%refused%'
BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();

    let mut journal = Journal::open(&path).unwrap();
    assert!(matches!(
        journal.compact(id, &[user("Summary."), user("refused")], AT),
        Err(Error::Sqlite(_))
    ));
    drop(journal);

    let mut journal = Journal::open(&path).unwrap();
    assert_eq!(records(&journal, id), before);
    assert_eq!(
        journal.messages(id).unwrap(),
        [user("first"), assistant("one")]
    );
    let empty = journal.new_session("other").unwrap().id;
    assert!(matches!(
        journal.compact(empty, &[user("Summary.")], AT),
        Err(Error::NoTurn(e)) if e == empty
    ));
    assert_eq!(journal.records(empty).unwrap(), []);
    assert!(matches!(
        journal.compact(99, &[user("Summary.")], AT),
        Err(Error::UnknownSession(99))
    ));
}

#[test]
fn a_compaction_to_an_empty_set_is_refused_and_the_session_stays_unchanged() {
    let dir = Scratch::new();
    let path = db(&dir);
    let mut journal = Journal::open(&path).unwrap();
    let id = journal.session(KEY).unwrap().id;
    append_text_turn(&mut journal, id, "first", "one");
    let before = records(&journal, id);

    assert!(matches!(
        journal.compact(id, &[], AT),
        Err(Error::EmptyCompaction(e)) if e == id
    ));
    drop(journal);

    let mut journal = Journal::open(&path).unwrap();
    assert_eq!(records(&journal, id), before);
    assert_eq!(
        journal.messages(id).unwrap(),
        [user("first"), assistant("one")]
    );
    assert_eq!(journal.next_turn(id).unwrap().number, 2);
    journal.compact(id, &[user("Summary.")], AT).unwrap();
    assert_eq!(journal.messages(id).unwrap(), [user("Summary.")]);
}

/// The record of inbox event `event_id` at `attempt` naming `turn`, without a delivery.
fn accepted(event_id: &str, attempt: u64, turn: &str) -> InboxDelivery {
    InboxDelivery {
        event_id: event_id.to_owned(),
        attempt,
        turn: turn.to_owned(),
        delivery: None,
    }
}

#[test]
fn a_delivery_record_is_replaced_by_its_event_settled_once_and_deleted_only_with_its_turn() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    journal
        .record_delivery(&accepted("e1", 1, "t-1"), SLOW)
        .unwrap();
    journal
        .record_delivery(&accepted("e2", 1, "t-2"), SLOW)
        .unwrap();

    let silent = InboxDeliveryDelivery::Silent;
    assert!(
        !journal.settle_delivery("e1", "t-2", silent, SLOW).unwrap(),
        "another turn"
    );
    assert!(journal.settle_delivery("e1", "t-1", silent, SLOW).unwrap());
    assert!(
        !journal
            .settle_delivery("e1", "t-1", InboxDeliveryDelivery::Sent, SLOW)
            .unwrap(),
        "a second delivery"
    );
    assert_eq!(
        journal.delivery("e1", SLOW).unwrap(),
        Some(InboxDelivery {
            delivery: Some(silent),
            ..accepted("e1", 1, "t-1")
        })
    );

    journal
        .record_delivery(&accepted("e1", 2, "t-3"), SLOW)
        .unwrap();
    assert_eq!(
        journal.delivery("e1", SLOW).unwrap(),
        Some(accepted("e1", 2, "t-3"))
    );
    journal.forget_delivery("e1", "t-1", SLOW).unwrap();
    assert_eq!(
        journal.delivery("e1", SLOW).unwrap(),
        Some(accepted("e1", 2, "t-3"))
    );
    journal.forget_delivery("e1", "t-3", SLOW).unwrap();
    assert_eq!(journal.delivery("e1", SLOW).unwrap(), None);
    assert_eq!(
        journal.delivery("e2", SLOW).unwrap(),
        Some(accepted("e2", 1, "t-2"))
    );
}

#[test]
fn a_turn_after_a_compaction_sends_the_same_bytes_after_a_restart_and_no_archived_message() {
    let dir = Scratch::new();
    let cwd = Scratch::new();
    let path = db(&dir);
    let fake = FakeGateway::start(vec![
        tool_step(vec![call(
            "c1",
            "write_file",
            json!({"path": "notes.txt", "content": "alpha\n"}),
        )]),
        text_step("Wrote it."),
        text_step("Still there."),
    ]);
    let mut engine = Engine::start(&path, &fake, &cwd.0);
    engine.turn("First.", &Interrupt::new());
    engine.turn("Second.", &Interrupt::new());
    drop(fake);
    let session = engine.journal.session(KEY).unwrap().id;
    let archived = engine.journal.messages(session).unwrap();
    assert_eq!(archived.len(), 6);
    let compacted = vec![
        user("Summary: notes.txt was written with alpha and is still there."),
        assistant("Understood."),
    ];
    engine.journal.compact(session, &compacted, AT).unwrap();

    let never_stopped = {
        let fake = FakeGateway::start(vec![text_step("Third answer.")]);
        let mut history = compacted.clone();
        history.push(user("Third."));
        let turn = engine.journal.next_turn(session).unwrap();
        let client = Client::new(fake.socket(), SLOW, SLOW);
        run(&client, &cwd.0, &history, turn, &Interrupt::new(), STEPS);
        turns(&fake)
    };
    drop(engine);

    let restarted = {
        let fake = FakeGateway::start(vec![text_step("Third answer.")]);
        Engine::start(&path, &fake, &cwd.0).turn("Third.", &Interrupt::new());
        turns(&fake)
    };

    assert_eq!(restarted.len(), 1);
    assert_eq!(untagged_bodies(&restarted), untagged_bodies(&never_stopped));
    let body = request(&restarted[0]);
    assert_eq!(untagged(&body.request_id), "s1-t3-0");
    let mut want = compacted;
    want.push(user("Third."));
    assert_eq!(body.messages, want);
    assert!(body.messages.iter().all(|m| !archived.contains(m)));
}

fn json(message: &Message) -> String {
    serde_json::to_string(message).unwrap()
}

/// `(seq, n, at, origin)` of every message record of `session`.
fn numbering(journal: &Journal, session: u64) -> Vec<(u64, u64, Option<u64>, MessageOrigin)> {
    journal
        .records(session)
        .unwrap()
        .into_iter()
        .map(|r| (r.seq, r.n.unwrap(), r.at, r.origin.unwrap()))
        .collect()
}

#[test]
fn appends_and_compactions_write_increasing_n_their_time_and_origin() {
    use MessageOrigin::{Compaction, Turn};
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let id = journal.session(KEY).unwrap().id;
    let other = journal.new_session("side").unwrap().id;

    let turn = journal.next_turn(id).unwrap();
    let out = outcome(vec![assistant("One.")], vec![]);
    journal.append(turn, &[user("First.")], &out, AT).unwrap();
    let turn = journal.next_turn(other).unwrap();
    let out = outcome(vec![assistant("Aside.")], vec![]);
    journal
        .append(turn, &[user("Side.")], &out, AT + 1)
        .unwrap();

    let turn = journal.next_turn(id).unwrap();
    let out = Outcome {
        compacted: Some(Compacted {
            live: vec![user("Summary."), user("Second.")],
            after: 1,
            prune_rearm: 0,
        }),
        ..outcome(vec![assistant("Working."), assistant("Two.")], vec![])
    };
    journal
        .append(turn, &[user("Second.")], &out, AT + 2)
        .unwrap();
    journal
        .compact(id, &[user("Summary again.")], AT + 3)
        .unwrap();

    let at = |t: i64| Some(u64::try_from(t).unwrap());
    assert_eq!(
        numbering(&journal, id),
        [
            (0, 1, at(AT), Turn),
            (1, 2, at(AT), Turn),
            (2, 5, at(AT + 2), Turn),
            (3, 6, at(AT + 2), Turn),
            (4, 7, at(AT + 2), Compaction),
            (5, 8, at(AT + 2), Compaction),
            (6, 9, at(AT + 2), Turn),
            (7, 10, at(AT + 3), Compaction),
        ]
    );
    assert_eq!(
        numbering(&journal, other),
        [(0, 3, at(AT + 1), Turn), (1, 4, at(AT + 1), Turn)]
    );
}

/// `n` of every hit, in order.
fn ns(journal: &Journal, search: &Search<'_>) -> Vec<u64> {
    journal
        .search(search)
        .unwrap()
        .into_iter()
        .map(|h| h.n)
        .collect()
}

/// `n` of every hit, ascending.
fn sorted_ns(journal: &Journal, search: &Search<'_>) -> Vec<u64> {
    let mut ns = ns(journal, search);
    ns.sort_unstable();
    ns
}

/// Appends a turn at `at` of `prompt` answered by a `terminal` call whose output is `output`,
/// then by `reply`.
fn append_tool_turn(
    journal: &mut Journal,
    session: u64,
    (prompt, output, reply): (&str, &str, &str),
    at: i64,
) {
    let turn = journal.next_turn(session).unwrap();
    let call = Message {
        role: Role::Assistant,
        content: vec![block(json!({
            "type": "tool_use", "id": "c1", "name": "terminal", "input": {"command": "cargo check"}
        }))],
    };
    let result = Message {
        role: Role::User,
        content: vec![block(
            json!({"type": "tool_result", "id": "c1", "content": output}),
        )],
    };
    let out = outcome(vec![call, result, assistant(reply)], vec![]);
    journal.append(turn, &[user(prompt)], &out, at).unwrap();
}

fn append_at(journal: &mut Journal, session: u64, prompt: &str, reply: &str, at: i64) {
    let turn = journal.next_turn(session).unwrap();
    let out = outcome(vec![assistant(reply)], vec![]);
    journal.append(turn, &[user(prompt)], &out, at).unwrap();
}

fn unix(at: i64) -> u64 {
    u64::try_from(at).unwrap()
}

#[test]
fn each_query_finds_its_own_session_with_id_n_time_and_marked_snippet() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let garden = journal.session(KEY).unwrap().id;
    let rust = journal.new_session("side").unwrap().id;
    append_at(
        &mut journal,
        garden,
        "The garden needs tomato seedlings.",
        "Plant them in May.",
        AT,
    );
    append_at(
        &mut journal,
        rust,
        "A borrow checker question.",
        "Lifetimes explain the borrow checker.",
        AT + 10,
    );

    assert_eq!(
        journal.search(&find("tomato")).unwrap(),
        [Hit {
            session: garden,
            n: 1,
            at: Some(unix(AT)),
            role: MessageRole::User,
            snippet: "The garden needs >>>tomato<<< seedlings.".into(),
        }]
    );
    let mut hits = journal.search(&find("borrow checker")).unwrap();
    hits.sort_by_key(|h| h.n);
    assert_eq!(
        hits,
        [
            Hit {
                session: rust,
                n: 3,
                at: Some(unix(AT + 10)),
                role: MessageRole::User,
                snippet: "A >>>borrow<<< >>>checker<<< question.".into(),
            },
            Hit {
                session: rust,
                n: 4,
                at: Some(unix(AT + 10)),
                role: MessageRole::Assistant,
                snippet: "Lifetimes explain the >>>borrow<<< >>>checker<<<.".into(),
            },
        ]
    );
}

#[test]
fn a_role_filter_keeps_only_its_roles_and_tool_output_is_the_tool_role() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let id = journal.session(KEY).unwrap().id;
    append_tool_turn(
        &mut journal,
        id,
        (
            "Why does the build fail?",
            "error: build failed",
            "The build failed on a typo.",
        ),
        AT,
    );

    assert_eq!(sorted_ns(&journal, &find("build")), [1, 3, 4]);
    let only = |roles: &[MessageRole]| {
        sorted_ns(
            &journal,
            &Search {
                roles,
                ..find("build")
            },
        )
    };
    assert_eq!(only(&[MessageRole::Tool]), [3]);
    assert_eq!(only(&[MessageRole::User, MessageRole::Assistant]), [1, 4]);
    assert_eq!(only(&[MessageRole::Assistant]), [4]);
    assert_eq!(
        sorted_ns(
            &journal,
            &Search {
                roles: &[MessageRole::Tool],
                ..find("terminal")
            }
        ),
        [3]
    );
    assert_eq!(sorted_ns(&journal, &find("terminal")), [2, 3]);
}

#[test]
fn a_session_filter_keeps_only_that_session() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let one = journal.session(KEY).unwrap().id;
    let two = journal.new_session("side").unwrap().id;
    append_text_turn(&mut journal, one, "Water the garden.", "Done.");
    append_text_turn(&mut journal, two, "The garden is dry.", "Noted.");

    assert_eq!(sorted_ns(&journal, &find("garden")), [1, 3]);
    let hits = journal
        .search(&Search {
            session: Some(two),
            ..find("garden")
        })
        .unwrap();
    assert_eq!(
        hits.iter().map(|h| (h.session, h.n)).collect::<Vec<_>>(),
        [(two, 3)]
    );
}

#[test]
fn since_and_until_bound_the_time_of_the_hits_inclusively() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let id = journal.session(KEY).unwrap().id;
    for (prompt, at) in [
        ("First report.", AT),
        ("Second report.", AT + 100),
        ("Third report.", AT + 200),
    ] {
        append_at(&mut journal, id, prompt, "Filed.", at);
    }
    let within = |since, until| {
        sorted_ns(
            &journal,
            &Search {
                since,
                until,
                ..find("report")
            },
        )
    };

    assert_eq!(within(None, None), [1, 3, 5]);
    assert_eq!(within(Some(AT + 100), None), [3, 5]);
    assert_eq!(within(None, Some(AT + 100)), [1, 3]);
    assert_eq!(within(Some(AT + 1), Some(AT + 199)), [3]);
}

#[test]
fn sort_orders_by_time_over_rank() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let id = journal.session(KEY).unwrap().id;
    for (prompt, at) in [
        ("A plan for the week.", AT),
        ("Plan, plan and plan again.", AT + 100),
        ("A plan for the month.", AT + 200),
    ] {
        append_at(&mut journal, id, prompt, "Fine.", at);
    }
    let sorted = |sort| {
        ns(
            &journal,
            &Search {
                sort,
                ..find("plan")
            },
        )
    };

    assert_eq!(sorted(Sort::Rank)[0], 3);
    assert_eq!(sorted(Sort::Newest), [5, 3, 1]);
    assert_eq!(sorted(Sort::Oldest), [1, 3, 5]);
}

#[test]
fn compaction_rows_are_never_found_and_archived_turn_rows_are() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let id = journal.session(KEY).unwrap().id;
    append_text_turn(&mut journal, id, "Alpha first.", "Alpha one.");
    let turn = journal.next_turn(id).unwrap();
    let out = Outcome {
        compacted: Some(Compacted {
            live: vec![user("Alpha summary."), user("Alpha second.")],
            after: 1,
            prune_rearm: 0,
        }),
        ..outcome(
            vec![assistant("Alpha working."), assistant("Alpha two.")],
            vec![],
        )
    };
    journal
        .append(turn, &[user("Alpha second.")], &out, AT + 1)
        .unwrap();
    journal
        .compact(id, &[user("Alpha summary again.")], AT + 2)
        .unwrap();

    let turn_rows: Vec<u64> = journal
        .records(id)
        .unwrap()
        .into_iter()
        .filter(|r| r.origin == Some(MessageOrigin::Turn))
        .map(|r| r.n.unwrap())
        .collect();
    assert_eq!(turn_rows, [1, 2, 3, 4, 7]);
    assert_eq!(sorted_ns(&journal, &find("alpha")), turn_rows);
    assert_eq!(journal.search(&find("summary")).unwrap(), []);
}

#[test]
fn marks_name_existing_messages_and_sessions_or_nothing_is_marked() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let id = journal.session(KEY).unwrap().id;
    append_text_turn(&mut journal, id, "Seedlings by the fence.", "Fine.");
    let by = journal.next_turn(id).unwrap();

    let missing = [Target::Message(1), Target::Message(3)];
    assert!(matches!(
        journal.mark(&missing, "Gone.", by, AT),
        Err(Error::UnknownMessage(3))
    ));
    let missing = [Target::Message(1), Target::Session(id + 1)];
    assert!(matches!(
        journal.lift(&missing, by, AT),
        Err(Error::UnknownSession(_))
    ));
    assert_eq!(journal.marks(1).unwrap(), []);
    assert!(matches!(journal.marks(3), Err(Error::UnknownMessage(3))));
}

#[test]
fn a_current_file_opens_without_reindexing() {
    let dir = Scratch::new();
    let path = db(&dir);
    let mut journal = Journal::open(&path).unwrap();
    let id = journal.session(KEY).unwrap().id;
    append_text_turn(&mut journal, id, "Indexed words.", "Yes.");
    drop(journal);
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "INSERT INTO messages (session, seq, turn, message, n, origin) VALUES (1, 2, 2, ?1, 3, 'turn')",
            [json(&user("Unindexed words."))],
        )
        .unwrap();

    let journal = Journal::open(&path).unwrap();
    assert_eq!(sorted_ns(&journal, &find("words")), [1]);
    assert_eq!(journal.search(&find("unindexed")).unwrap(), []);
}

#[test]
fn queries_with_fts5_syntax_find_as_the_reference_sanitizes_them_and_never_fail() {
    let dir = Scratch::new();
    let mut journal = Journal::open(&db(&dir)).unwrap();
    let id = journal.session(KEY).unwrap().id;
    append_text_turn(
        &mut journal,
        id,
        "Deploy chat-send today.",
        "The lone wolf howls.",
    );
    append_text_turn(
        &mut journal,
        id,
        "Near alpha beta.",
        "Chat about send later.",
    );

    for (query, found) in [
        ("chat-send", vec![1]),
        ("\"lone", vec![2]),
        ("NEAR(alpha beta)", vec![3]),
        ("(alpha", vec![3]),
        ("\"chat send\"", vec![1]),
        ("***deploy", vec![1]),
        ("depl*", vec![1]),
        ("alpha AND", vec![3]),
        ("OR wolf", vec![2]),
        ("wolf's", vec![]),
        ("hello -world", vec![]),
        ("alpha - beta", vec![]),
        ("alpha AND OR beta", vec![]),
        ("\"", vec![]),
        ("*", vec![]),
    ] {
        assert_eq!(sorted_ns(&journal, &find(query)), found, "{query}");
    }
}

/// The sanitizer pairs `crates/memory` also runs against its port.
const FTS5_QUERY_FIXTURE: &str = "tests/fixtures/fts5-query.json";

#[test]
fn the_query_sanitizer_gives_the_reference_output() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(FTS5_QUERY_FIXTURE);
    let fixture: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    for pair in fixture["pairs"].as_array().unwrap() {
        let (query, sanitized) = (pair[0].as_str().unwrap(), pair[1].as_str().unwrap());
        assert_eq!(fts5_query(query), sanitized, "{query:?}");
    }
    let long = &fixture["long"];
    let times = usize::try_from(long["times"].as_u64().unwrap()).unwrap();
    assert_eq!(times, MAX_QUERY_CHARS);
    let query = long["unit"].as_str().unwrap().repeat(times);
    let chars = usize::try_from(long["sanitized_chars"].as_u64().unwrap()).unwrap();
    assert_eq!(fts5_query(&query).chars().count(), chars);
}
