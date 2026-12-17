//! The goals' sources (ADR-0189 section 10) on a fake C10 archive of synthetic entries and
//! synthetic `connectors.log` and `runner.json` files: the cursor moves to the run's start only
//! on success, an entry stored during a run comes with the next, a failure is an error with its
//! reason and never an empty list, the state survives a reload, and the dialogue and a
//! connector's archive source map to ADR-0189 section 6's sources.

#![allow(missing_docs, clippy::unwrap_used)]

mod aim_sources_setup;
mod fake_archive;
mod fake_gateway;

use aim_sources_setup::{
    Archive, NOTES, OWNER, chat, connector, cursor, item, log, message_id, run_record,
    runner_state, sources, status, unreachable_chat, write_log, write_runner,
};
use fake_archive::stored;
use fake_gateway::Scratch;
use paseka_engine::aim_sources::{Cursor, Item, Ledger, Source, Status};
use paseka_engine::wire::c11::RunOutcome;

#[test]
fn a_success_moves_the_cursor_to_the_run_start() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    archive.put(
        "dialogue",
        stored(1, &message_id(OWNER, 3, 1), "user", 100.0, "plan the move"),
    );
    let source = chat(&archive);
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    let items = ledger.collect(&source, 200.0).unwrap();

    assert_eq!(sources(&items), ["chat:owner:3/1"]);
    assert_eq!(
        cursor(&ledger, "dialogue"),
        Cursor {
            at: Some(200.0),
            seq: 1
        }
    );
    assert_eq!(status(&ledger, "dialogue"), Status::Ok);
    assert!(ledger.states()[0].succeeded_at.is_some());
    let empty = ledger.collect(&source, 300.0).unwrap();
    assert_eq!(empty, [] as [Item; 0]);
    assert_eq!(
        cursor(&ledger, "dialogue"),
        Cursor {
            at: Some(300.0),
            seq: 1
        }
    );
}

#[test]
fn an_archive_error_keeps_the_cursor_and_the_items_come_again() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    archive.put(
        "dialogue",
        stored(1, &message_id(OWNER, 3, 1), "user", 100.0, "first"),
    );
    let source = chat(&archive);
    let mut ledger = Ledger::load(&scratch.0).unwrap();
    ledger.collect(&source, 200.0).unwrap();
    archive.put(
        "dialogue",
        stored(2, &message_id(OWNER, 3, 2), "user", 250.0, "second"),
    );
    archive.refuse_next("POST /v1/list");

    let failed = ledger.collect(&source, 300.0).unwrap_err();

    assert!(failed.contains("store_failed"), "{failed}");
    assert_eq!(status(&ledger, "dialogue"), Status::Error(failed));
    assert_eq!(
        cursor(&ledger, "dialogue"),
        Cursor {
            at: Some(200.0),
            seq: 1
        }
    );
    let again = ledger.collect(&source, 400.0).unwrap();
    assert_eq!(sources(&again), ["chat:owner:3/2"]);
    assert_eq!(status(&ledger, "dialogue"), Status::Ok);
}

#[test]
fn a_failed_connector_run_keeps_the_cursor_and_its_items_come_after_an_ok_run() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    archive.put(NOTES, stored(1, "n-1", "someone", 100.0, "a note"));
    write_log(
        &log(&scratch),
        &[
            run_record(NOTES, 90.0, RunOutcome::Ok, None),
            run_record(NOTES, 150.0, RunOutcome::Error, Some("rate_limited")),
            run_record("other", 160.0, RunOutcome::Ok, None),
        ],
    );
    let source = connector(&archive, &scratch);
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    let failed = ledger.collect(&source, 200.0).unwrap_err();

    assert!(failed.contains("ended error rate_limited"), "{failed}");
    assert_eq!(status(&ledger, NOTES), Status::Error(failed));
    assert_eq!(cursor(&ledger, NOTES), Cursor::default());
    write_log(
        &log(&scratch),
        &[run_record(NOTES, 250.0, RunOutcome::Ok, None)],
    );
    let items = ledger.collect(&source, 300.0).unwrap();
    assert_eq!(sources(&items), ["notes:item:n-1"]);
}

#[test]
fn an_entry_stored_during_a_run_comes_with_the_next_run() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    archive.put(
        "dialogue",
        stored(1, &message_id(OWNER, 3, 1), "user", 100.0, "before"),
    );
    archive.put(
        "dialogue",
        stored(2, &message_id(OWNER, 3, 2), "user", 200.0, "at the start"),
    );
    archive.put(
        "dialogue",
        stored(3, &message_id(OWNER, 3, 3), "user", 250.0, "after"),
    );
    let source = chat(&archive);
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    let first = ledger.collect(&source, 200.0).unwrap();
    let next = ledger.collect(&source, 300.0).unwrap();

    assert_eq!(sources(&first), ["chat:owner:3/1"]);
    assert_eq!(sources(&next), ["chat:owner:3/2", "chat:owner:3/3"]);
    assert_eq!(
        cursor(&ledger, "dialogue"),
        Cursor {
            at: Some(300.0),
            seq: 3
        }
    );
}

#[test]
fn an_unreachable_archive_is_an_error_not_an_empty_list() {
    let scratch = Scratch::new();
    let source = unreachable_chat(&scratch);
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    let failed = ledger.collect(&source, 200.0).unwrap_err();

    assert!(failed.contains("archive"), "{failed}");
    assert_eq!(status(&ledger, "dialogue"), Status::Error(failed));
    assert_eq!(cursor(&ledger, "dialogue"), Cursor::default());
}

#[test]
fn a_failed_pull_of_the_dialogue_is_an_error_not_an_empty_list() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    archive.put(
        "dialogue",
        stored(1, &message_id(OWNER, 3, 1), "user", 100.0, "hello"),
    );
    archive.fail_pulls();
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    let failed = ledger.collect(&chat(&archive), 200.0).unwrap_err();

    assert!(failed.contains("could not pull"), "{failed}");
    assert_eq!(cursor(&ledger, "dialogue"), Cursor::default());
}

#[test]
fn a_source_missing_from_the_archive_is_an_error_not_an_empty_list() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    archive.put(
        "dialogue",
        stored(1, &message_id(OWNER, 3, 1), "user", 100.0, "hello"),
    );
    write_log(
        &log(&scratch),
        &[run_record(NOTES, 90.0, RunOutcome::Ok, None)],
    );
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    let failed = ledger
        .collect(&connector(&archive, &scratch), 200.0)
        .unwrap_err();

    assert_eq!(failed, "notes is not among the archive's sources");
    assert_eq!(status(&ledger, NOTES), Status::Error(failed));
}

#[test]
fn a_connector_without_an_outcome_of_its_last_run_is_an_error_not_an_empty_list() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    archive.put(NOTES, stored(1, "n-1", "someone", 100.0, "a note"));
    let source = connector(&archive, &scratch);
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    let no_log = ledger.collect(&source, 200.0).unwrap_err();
    write_log(
        &log(&scratch),
        &[run_record("other", 90.0, RunOutcome::Ok, None)],
    );
    let no_record = ledger.collect(&source, 200.0).unwrap_err();
    write_log(
        &log(&scratch),
        &[run_record(NOTES, 90.0, RunOutcome::Ok, None)],
    );
    write_runner(&runner_state(&scratch), NOTES, 150.0);
    let unrecorded = ledger.collect(&source, 200.0).unwrap_err();
    write_runner(&runner_state(&scratch), NOTES, 90.0);
    let items = ledger.collect(&source, 200.0).unwrap();

    assert!(no_log.contains("connectors.log"), "{no_log}");
    assert!(
        no_record.contains("no run of notes is recorded"),
        "{no_record}"
    );
    assert!(
        unrecorded.contains("started at 150 has no record"),
        "{unrecorded}"
    );
    assert_eq!(sources(&items), ["notes:item:n-1"]);
}

#[test]
fn every_status_is_answered_in_one_call_and_survives_a_reload() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    archive.put(
        "dialogue",
        stored(1, &message_id(OWNER, 3, 1), "user", 100.0, "hello"),
    );
    write_log(
        &log(&scratch),
        &[run_record(NOTES, 90.0, RunOutcome::Timeout, None)],
    );
    let mut ledger = Ledger::load(&scratch.0).unwrap();
    ledger.collect(&chat(&archive), 200.0).unwrap();
    let failed = ledger
        .collect(&connector(&archive, &scratch), 200.0)
        .unwrap_err();

    let states = ledger.states();

    let names: Vec<&str> = states.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["dialogue", NOTES]);
    assert_eq!(states[0].status, Status::Ok);
    assert_eq!(states[1].status, Status::Error(failed));
    assert_eq!(Ledger::load(&scratch.0).unwrap().states(), states);
}

#[test]
fn the_users_and_the_assistants_messages_map_to_chat_sources() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    let entries = [
        stored(1, "owner:main/7", "system", 100.0, "session row"),
        stored(2, &message_id(OWNER, 7, 1), "user", 101.0, "book the hall"),
        stored(3, &message_id(OWNER, 7, 2), "assistant", 102.0, "booked"),
        stored(4, &message_id(OWNER, 7, 3), "tool", 103.0, "tool output"),
        stored(
            5,
            &message_id("cron:daily", 8, 1),
            "user",
            104.0,
            "scheduled prompt",
        ),
    ];
    for entry in entries {
        archive.put("dialogue", entry);
    }
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    let items = ledger.collect(&chat(&archive), 200.0).unwrap();

    let user = item("chat:owner:7/1", 100.0, "user", true, "book the hall");
    let assistant = item("chat:assistant:7/2", 101.0, "assistant", false, "booked");
    assert_eq!(items, [user, assistant]);
    assert_eq!(cursor(&ledger, "dialogue").seq, 5);
}

#[test]
fn a_connectors_items_carry_its_name_as_the_writer() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    archive.put(NOTES, stored(1, "box 1/100%", "someone", 100.0, "a note"));
    write_log(
        &log(&scratch),
        &[run_record(NOTES, 90.0, RunOutcome::Ok, None)],
    );
    let source = connector(&archive, &scratch);
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    let items = ledger.collect(&source, 200.0).unwrap();

    let note = item(
        "notes:item:box%201/100%25",
        99.0,
        "someone",
        false,
        "a note",
    );
    assert_eq!(source.name(), NOTES);
    assert_eq!(items, [note]);
}
