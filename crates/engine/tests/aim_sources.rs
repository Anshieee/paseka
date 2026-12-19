//! The goals' sources (ADR-0189 section 10) on a fake C10 archive of synthetic entries and
//! synthetic `connectors.log` and `runner.json` files: the cursor moves to the run's start only
//! when the run commits a success, a source the run meets for the first time starts at the
//! archive's end and never reads an item older than that, a state kept with no cursor time reads
//! 14 days back, an entry stored during
//! a run comes with the next, a failure is an error with its reason and never an empty list, the
//! state survives a reload, and the dialogue less its forgotten messages and a connector's
//! archive source map to ADR-0189 section 6's sources.

#![allow(missing_docs, clippy::unwrap_used)]

mod aim_sources_setup;
mod fake_archive;
mod fake_gateway;
mod journal_turns;

use aim_sources_setup::{
    Archive, NOTES, OWNER, chat, collect, connector, cursor, item, log, message_id, run_record,
    runner_state, sources, status, unreachable_chat, write_log, write_runner,
};
use fake_archive::stored;
use fake_gateway::Scratch;
use journal_turns::append_turn;
use paseka_engine::aim_sources::{Cursor, FIRST_WINDOW, Item, Ledger, Source, State, Status};
use paseka_engine::journal::Journal;
use paseka_engine::journal::marks::Target;
use paseka_engine::wire::c11::RunOutcome;

#[test]
fn a_success_moves_the_cursor_to_the_run_start() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    archive.put(
        "dialogue",
        stored(1, &message_id(OWNER, 3, 1), "user", 100.0, "plan the move"),
    );
    let source = chat(&archive, &scratch);
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    let items = collect(&mut ledger, &source, 200.0).unwrap();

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
    let empty = collect(&mut ledger, &source, 300.0).unwrap();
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
fn a_collection_leaves_the_cursor_until_the_run_commits_it() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    archive.put(
        "dialogue",
        stored(1, &message_id(OWNER, 3, 1), "user", 100.0, "plan the move"),
    );
    let source = chat(&archive, &scratch);
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    let collected = ledger.collect(&source, 200.0).unwrap();
    let again = ledger.collect(&source, 200.0).unwrap();

    assert_eq!(collected, again);
    assert_eq!(collected.seq, 1);
    assert_eq!(ledger.states(), [] as [State; 0]);
    assert_eq!(Ledger::load(&scratch.0).unwrap().states(), [] as [State; 0]);
    ledger
        .commit(200.0, &[("dialogue", collected.seq)])
        .unwrap();
    assert_eq!(
        cursor(&Ledger::load(&scratch.0).unwrap(), "dialogue"),
        Cursor {
            at: Some(200.0),
            seq: 1
        }
    );
}

#[test]
fn a_first_collection_reads_only_the_window_before_the_start() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    let start = 3.0 * FIRST_WINDOW;
    let old = start - FIRST_WINDOW - 1.0;
    let recent = start - FIRST_WINDOW + 1.0;
    archive.put(
        "dialogue",
        stored(1, &message_id(OWNER, 3, 1), "user", old, "an old plan"),
    );
    archive.put(
        "dialogue",
        stored(2, &message_id(OWNER, 3, 2), "user", recent, "a recent plan"),
    );
    let source = chat(&archive, &scratch);
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    let first = ledger.collect(&source, start).unwrap();

    assert_eq!(sources(&first.items), ["chat:owner:3/2"]);
    assert_eq!(first.seq, 2, "the cursor passes the old entry too");
}

#[test]
fn a_message_the_journal_marks_forgotten_is_not_an_item() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    let mut journal = Journal::open(&aim_sources_setup::journal(&scratch)).unwrap();
    let session = journal.session(OWNER).unwrap().id;
    let turn = append_turn(&mut journal, session, "my bank code", "noted", 100);
    let records = journal.records(session).unwrap();
    let said = &records[0];
    journal
        .mark(&[Target::Message(said.n.unwrap())], "Gone.", turn, 150)
        .unwrap();
    for message in &records {
        archive.put(
            "dialogue",
            stored(
                message.seq,
                &message_id(OWNER, session, message.seq),
                "user",
                100.0,
                "a message",
            ),
        );
    }
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    let items = collect(&mut ledger, &chat(&archive, &scratch), 200.0).unwrap();

    let kept: Vec<String> = records
        .iter()
        .filter(|m| m.seq != said.seq)
        .map(|m| format!("chat:owner:{session}/{}", m.seq))
        .collect();
    assert_eq!(sources(&items), kept);
}

#[test]
fn an_archive_error_keeps_the_cursor_and_the_items_come_again() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    archive.put(
        "dialogue",
        stored(1, &message_id(OWNER, 3, 1), "user", 100.0, "first"),
    );
    let source = chat(&archive, &scratch);
    let mut ledger = Ledger::load(&scratch.0).unwrap();
    collect(&mut ledger, &source, 200.0).unwrap();
    archive.put(
        "dialogue",
        stored(2, &message_id(OWNER, 3, 2), "user", 250.0, "second"),
    );
    archive.refuse_next("POST /v1/list");

    let failed = collect(&mut ledger, &source, 300.0).unwrap_err();

    assert!(failed.contains("store_failed"), "{failed}");
    assert_eq!(status(&ledger, "dialogue"), Status::Error(failed));
    assert_eq!(
        cursor(&ledger, "dialogue"),
        Cursor {
            at: Some(200.0),
            seq: 1
        }
    );
    let again = collect(&mut ledger, &source, 400.0).unwrap();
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

    let failed = collect(&mut ledger, &source, 200.0).unwrap_err();

    assert!(failed.contains("ended error rate_limited"), "{failed}");
    assert_eq!(status(&ledger, NOTES), Status::Error(failed));
    assert_eq!(cursor(&ledger, NOTES), Cursor::default());
    write_log(
        &log(&scratch),
        &[run_record(NOTES, 250.0, RunOutcome::Ok, None)],
    );
    let items = collect(&mut ledger, &source, 300.0).unwrap();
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
    let source = chat(&archive, &scratch);
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    let first = collect(&mut ledger, &source, 200.0).unwrap();
    let next = collect(&mut ledger, &source, 300.0).unwrap();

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

    let failed = collect(&mut ledger, &source, 200.0).unwrap_err();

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

    let failed = collect(&mut ledger, &chat(&archive, &scratch), 200.0).unwrap_err();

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

    let failed = collect(&mut ledger, &connector(&archive, &scratch), 200.0).unwrap_err();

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

    let no_log = collect(&mut ledger, &source, 200.0).unwrap_err();
    write_log(
        &log(&scratch),
        &[run_record("other", 90.0, RunOutcome::Ok, None)],
    );
    let no_record = collect(&mut ledger, &source, 200.0).unwrap_err();
    write_log(
        &log(&scratch),
        &[run_record(NOTES, 90.0, RunOutcome::Ok, None)],
    );
    write_runner(&runner_state(&scratch), NOTES, 150.0);
    let unrecorded = collect(&mut ledger, &source, 200.0).unwrap_err();
    write_runner(&runner_state(&scratch), NOTES, 90.0);
    let items = collect(&mut ledger, &source, 200.0).unwrap();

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
    collect(&mut ledger, &chat(&archive, &scratch), 200.0).unwrap();
    let failed = collect(&mut ledger, &connector(&archive, &scratch), 200.0).unwrap_err();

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

    let items = collect(&mut ledger, &chat(&archive, &scratch), 200.0).unwrap();

    let user = item("chat:owner:7/1", 100.0, "user", true, "book the hall", 2);
    let assistant = item("chat:assistant:7/2", 101.0, "assistant", false, "booked", 3);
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

    let items = collect(&mut ledger, &source, 200.0).unwrap();

    let note = item(
        "notes:item:box%201/100%25",
        99.0,
        "someone",
        false,
        "a note",
        1,
    );
    assert_eq!(source.name(), NOTES);
    assert_eq!(items, [note]);
}

#[test]
fn a_source_met_for_the_first_time_starts_at_the_archives_end_and_never_reads_older_items() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    archive.put(
        "dialogue",
        stored(1, &message_id(OWNER, 3, 1), "user", 100.0, "old history"),
    );
    let source = chat(&archive, &scratch);
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    ledger.begin(&source, 500.0).unwrap();
    ledger.begin(&source, 900.0).unwrap();

    let met = Cursor {
        at: Some(500.0),
        seq: 1,
    };
    assert_eq!(
        cursor(&ledger, "dialogue"),
        met,
        "a known source is left as it is"
    );
    let kept = Ledger::load(&scratch.0).unwrap();
    assert_eq!(cursor(&kept, "dialogue"), met);
    assert_eq!(kept.states()[0].since, Some(500.0));
    assert_eq!(kept.states()[0].window, None);
    archive.put(
        "dialogue",
        stored(2, &message_id(OWNER, 3, 2), "user", 600.0, "a new plan"),
    );
    archive.put(
        "dialogue",
        fake_archive::entry(
            3,
            &message_id(OWNER, 3, 3),
            "user",
            50.0,
            "an old message stored late",
        ),
    );

    let items = collect(&mut ledger, &source, 700.0).unwrap();

    assert_eq!(sources(&items), ["chat:owner:3/2"]);
    assert_eq!(cursor(&ledger, "dialogue").seq, 3);
    assert_eq!(ledger.states()[0].since, Some(500.0), "the commit keeps it");
}

#[test]
fn a_connector_not_yet_in_the_archive_starts_at_zero_and_skips_its_imported_history() {
    let scratch = Scratch::new();
    let archive = Archive::start();
    write_log(
        &log(&scratch),
        &[run_record(NOTES, 1.0, RunOutcome::Ok, None)],
    );
    let source = connector(&archive, &scratch);
    let mut ledger = Ledger::load(&scratch.0).unwrap();

    ledger.begin(&source, 500.0).unwrap();

    assert_eq!(cursor(&ledger, NOTES).seq, 0);
    archive.put(
        NOTES,
        stored(1, "n-old", "someone", 100.0, "imported history"),
    );
    archive.put(NOTES, stored(2, "n-new", "someone", 600.0, "a new note"));
    let items = collect(&mut ledger, &source, 700.0).unwrap();
    assert_eq!(sources(&items), ["notes:item:n-new"]);
}
