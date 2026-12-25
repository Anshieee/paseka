//! The core's goals' store at its public API: goals created and edited with their history, the
//! sources and the limit of a journal, `cleanup`, a goal's people, reopening the file, its schema
//! version and the upgrade of a file of version 1 (`tests/fixtures/aims-v1.sql`).
//! Synthetic data only.

#![allow(missing_docs, clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};

use common::{AIM_AT, Scratch, aim, aim_store, cause, chat, entry, mail};
use paseka_core::plugins::aims::{
    Actor, Aims, By, Change, Edit, Error, JOURNAL_LIMIT, MAX_JOURNAL_LIMIT, MAX_SOURCE, NewAim,
    SCHEMA_VERSION, State, Step, Who,
};
use rusqlite::types::Value as Cell;
use serde_json::{Value, json};

/// A new goals' store file of version 1 in `dir`.
fn version_1_file(dir: &Scratch) -> PathBuf {
    let sql = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/aims-v1.sql"),
    )
    .unwrap();
    let path = dir.0.join("aims.sqlite");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(&sql).unwrap();
    path
}

/// The rows of the file at `path` in the tables and columns of version 1, in key order.
fn version_1_rows(path: &Path) -> Vec<Vec<Cell>> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut rows = Vec::new();
    for sql in [
        "SELECT id, gist, done_when, step, step_owner, due, links, state, revision, created_at
         FROM aim ORDER BY id",
        "SELECT id, aim_id, at, text, source FROM entry ORDER BY id",
        "SELECT aim_id, revision, at, change, previous, reason, source, actor FROM revision
         ORDER BY aim_id, revision",
    ] {
        let mut stmt = conn.prepare(sql).unwrap();
        let columns = stmt.column_count();
        let read = stmt.query_map([], |r| {
            (0..columns)
                .map(|i| r.get(i))
                .collect::<rusqlite::Result<Vec<Cell>>>()
        });
        rows.extend(read.unwrap().map(Result::unwrap));
    }
    rows
}

#[test]
fn a_goal_keeps_a_revision_of_its_creation_each_edit_and_each_change_of_state_in_order() {
    let mut s = aim_store(JOURNAL_LIMIT);
    let word = chat(1);
    let letter = mail(7);
    let step = Step {
        text: "book a synthetic appointment".to_owned(),
        who: Who::Owner,
    };
    let new = NewAim {
        next_step: Some(&step),
        links: std::slice::from_ref(&word),
        state: State::Draft,
        ..aim("a synthetic account is open")
    };
    let asked = cause(By::Source(&word), "the user asked for it", 0);
    let created = s.store.create(&new, &asked, None).unwrap();
    assert_eq!(
        (created.revision, created.state, created.created_at),
        (1, State::Draft, AIM_AT)
    );
    let id = created.id;
    let links = [word.clone(), letter.clone()];
    let owner = By::Actor(Actor::Owner);
    let agent = By::Actor(Actor::Agent);
    let gist = Edit::Gist("a synthetic account is open and funded");
    s.store
        .edit(id, gist, &cause(owner, "the user rephrased it", 1))
        .unwrap();
    let due = Edit::Due(Some("2030-03-01"));
    s.store
        .edit(
            id,
            due,
            &cause(By::Source(&letter), "the letter names a day", 2),
        )
        .unwrap();
    s.store
        .edit(
            id,
            Edit::Links(&links),
            &cause(agent, "the letter is primary", 3),
        )
        .unwrap();
    let booked = cause(By::Source(&letter), "the appointment is booked", 4);
    s.store.edit(id, Edit::NextStep(None), &booked).unwrap();
    let confirmed = cause(By::Source(&word), "the user confirmed it", 5);
    let last = s.store.set_state(id, State::Open, &confirmed).unwrap();

    assert_eq!(last, s.store.get(id).unwrap());
    assert_eq!(last.gist, "a synthetic account is open and funded");
    assert_eq!(last.done_when, "a synthetic confirmation arrives");
    assert_eq!(last.due.as_deref(), Some("2030-03-01"));
    assert_eq!(last.links, links);
    assert_eq!(last.next_step, None);
    assert_eq!((last.revision, last.state), (6, State::Open));
    let history = s.store.history(id).unwrap();
    let changes: Vec<_> = history
        .iter()
        .map(|r| (r.revision, r.at, r.change))
        .collect();
    assert_eq!(
        changes,
        [
            (1, AIM_AT, Change::Created),
            (2, AIM_AT + 60, Change::Gist),
            (3, AIM_AT + 120, Change::Due),
            (4, AIM_AT + 180, Change::Links),
            (5, AIM_AT + 240, Change::NextStep),
            (6, AIM_AT + 300, Change::State),
        ]
    );
    let previous: Vec<Value> = history.iter().map(|r| r.previous.clone()).collect();
    assert_eq!(
        previous,
        [
            Value::Null,
            json!("a synthetic account is open"),
            Value::Null,
            json!([word]),
            json!({"text": "book a synthetic appointment", "who": "owner"}),
            json!("draft"),
        ]
    );
    let causes: Vec<_> = history
        .iter()
        .map(|r| (r.reason.as_str(), r.source.as_deref(), r.actor))
        .collect();
    assert_eq!(
        causes,
        [
            ("the user asked for it", Some(word.as_str()), None),
            ("the user rephrased it", None, Some(Actor::Owner)),
            ("the letter names a day", Some(letter.as_str()), None),
            ("the letter is primary", None, Some(Actor::Agent)),
            ("the appointment is booked", Some(letter.as_str()), None),
            ("the user confirmed it", Some(word.as_str()), None),
        ]
    );
}

#[test]
fn a_refused_creation_edit_or_change_of_state_writes_nothing() {
    let mut s = aim_store(JOURNAL_LIMIT);
    let by = cause(By::Actor(Actor::Owner), "the user set it", 0);
    let id = s
        .store
        .create(&aim("a synthetic form is sent"), &by, None)
        .unwrap()
        .id;
    let before = s.bytes();
    let bad_link = ["mail-7".to_owned()];
    let done = NewAim {
        state: State::Done,
        ..aim("a synthetic parcel arrives")
    };
    let refused = [
        s.store.create(&done, &by, None),
        s.store.create(
            &aim("a synthetic parcel arrives"),
            &cause(By::Source(" "), "a letter", 1),
            None,
        ),
        s.store.edit(id, Edit::Gist(" "), &by),
        s.store
            .edit(id, Edit::Gist("a synthetic form is sent"), &by),
        s.store.edit(id, Edit::Due(Some("2030-13-01")), &by),
        s.store.edit(id, Edit::Links(&bad_link), &by),
        s.store.set_state(id, State::Open, &by),
        s.store.set_state(
            id,
            State::Done,
            &cause(By::Source("mail:message"), "a letter", 1),
        ),
        s.store
            .set_state(id, State::Done, &cause(By::Actor(Actor::Agent), " ", 1)),
        s.store.set_state(id + 1, State::Done, &by),
    ]
    .map(Result::unwrap_err);
    assert_eq!(
        refused,
        [
            Error::Invalid("a goal is created open or draft".to_owned()),
            Error::EmptySource,
            Error::Invalid("gist is 1 to 1000 characters".to_owned()),
            Error::Invalid("gist is already that".to_owned()),
            Error::Invalid("due is a day YYYY-MM-DD".to_owned()),
            Error::MalformedSource,
            Error::Invalid("state is already that".to_owned()),
            Error::MalformedSource,
            Error::Invalid("reason is 1 to 1000 characters".to_owned()),
            Error::NotFound(id + 1),
        ]
    );
    assert_eq!(s.bytes(), before);
    assert_eq!(s.store.list(None).unwrap().len(), 1);
    assert_eq!(s.store.get(id).unwrap().revision, 1);
    assert_eq!(s.store.history(id).unwrap().len(), 1);
}

#[test]
fn a_journal_entry_names_its_source_and_the_users_word_in_the_chat_is_one() {
    let mut s = aim_store(JOURNAL_LIMIT);
    let by = cause(By::Actor(Actor::Agent), "found in a letter", 0);
    let id = s
        .store
        .create(&aim("a synthetic contract is signed"), &by, None)
        .unwrap()
        .id;
    let word = chat(3);
    let letter = mail(4);
    let event = "calendar:event:2030-03-01:uid-9";
    let appended = s
        .store
        .append(id, &entry("the user said it is urgent", Some(&word), 1))
        .unwrap();
    assert_eq!(appended.entry.aim, id);
    assert_eq!(appended.entry.at, AIM_AT + 60);
    assert_eq!(appended.entry.text, "the user said it is urgent");
    assert_eq!(appended.entry.source, word);
    assert_eq!(appended.removed, []);
    s.store
        .append(id, &entry("the draft arrived", Some(&letter), 2))
        .unwrap();
    s.store
        .append(id, &entry("the signing is booked", Some(event), 3))
        .unwrap();

    let goal = s.store.get(id).unwrap();
    let sources: Vec<&str> = goal.journal.iter().map(|e| e.source.as_str()).collect();
    assert_eq!(sources, [word.as_str(), letter.as_str(), event]);
    assert_eq!(goal.journal[0], appended.entry);
    assert_eq!(goal.revision, 1);
    assert_eq!(s.store.history(id).unwrap().len(), 1);
}

#[test]
fn a_journal_entry_without_a_source_of_the_form_is_refused_and_leaves_the_file_unchanged() {
    let mut s = aim_store(JOURNAL_LIMIT);
    let by = cause(By::Actor(Actor::Agent), "found in a letter", 0);
    let id = s
        .store
        .create(&aim("a synthetic tax form is filed"), &by, None)
        .unwrap()
        .id;
    let first = mail(1);
    s.store
        .append(id, &entry("a synthetic letter arrived", Some(&first), 1))
        .unwrap();
    let before = s.bytes();
    let long = format!("mail:message:{}", "x".repeat(MAX_SOURCE));
    let cases = [
        (None, Error::NoSource),
        (Some(""), Error::EmptySource),
        (Some(" \t "), Error::EmptySource),
        (Some("mail-message-1"), Error::MalformedSource),
        (Some("mail:message"), Error::MalformedSource),
        (Some("mail::1"), Error::MalformedSource),
        (Some(":message:1"), Error::MalformedSource),
        (Some("mail:message:"), Error::MalformedSource),
        (Some("Mail:message:1"), Error::MalformedSource),
        (Some("mail:message:a b"), Error::MalformedSource),
        (Some(long.as_str()), Error::MalformedSource),
    ];
    for (source, expected) in cases {
        let refused = s
            .store
            .append(id, &entry("a synthetic reply", source, 2))
            .unwrap_err();
        assert_eq!(refused, expected, "{source:?}");
    }
    let unknown = s
        .store
        .append(id + 1, &entry("a synthetic reply", Some(&first), 2))
        .unwrap_err();
    assert_eq!(unknown, Error::NotFound(id + 1));

    assert_eq!(s.bytes(), before);
    let goal = s.store.get(id).unwrap();
    let sources: Vec<&str> = goal.journal.iter().map(|e| e.source.as_str()).collect();
    assert_eq!(sources, [first.as_str()]);
    assert_eq!(s.store.history(id).unwrap().len(), 1);
}

#[test]
fn an_append_to_a_full_journal_removes_its_oldest_entries() {
    let mut s = aim_store(3);
    let by = cause(By::Actor(Actor::Owner), "the user set it", 0);
    let id = s
        .store
        .create(&aim("a synthetic flat is rented"), &by, None)
        .unwrap()
        .id;
    let sources: Vec<String> = (1..=5).map(mail).collect();
    let mut removed = Vec::new();
    for (minute, source) in (1..).zip(&sources) {
        let appended = s
            .store
            .append(id, &entry("a synthetic offer", Some(source), minute))
            .unwrap();
        removed.extend(appended.removed.into_iter().map(|e| e.source));
    }
    assert_eq!(removed, [mail(1), mail(2)]);
    let kept: Vec<String> = s
        .store
        .get(id)
        .unwrap()
        .journal
        .into_iter()
        .map(|e| e.source)
        .collect();
    assert_eq!(kept, &sources[2..]);
}

#[test]
fn cleanup_trims_every_journal_to_the_limit_and_answers_what_it_removed() {
    let mut s = aim_store(5);
    let by = cause(By::Actor(Actor::Owner), "the user set it", 0);
    let visa = s
        .store
        .create(&aim("a synthetic visa is issued"), &by, None)
        .unwrap()
        .id;
    let parcel = s
        .store
        .create(&aim("a synthetic parcel arrives"), &by, None)
        .unwrap()
        .id;
    for n in 1..=4 {
        let source = mail(n);
        s.store
            .append(visa, &entry("a synthetic visa letter", Some(&source), 1))
            .unwrap();
    }
    for n in 11..=15 {
        let source = mail(n);
        s.store
            .append(
                parcel,
                &entry("a synthetic parcel notice", Some(&source), 1),
            )
            .unwrap();
    }
    assert_eq!(s.store.cleanup().unwrap(), []);

    let mut s = s.reopen(2);
    let removed: Vec<(i64, String)> = s
        .store
        .cleanup()
        .unwrap()
        .into_iter()
        .map(|e| (e.aim, e.source))
        .collect();
    assert_eq!(
        removed,
        [
            (visa, mail(1)),
            (visa, mail(2)),
            (parcel, mail(11)),
            (parcel, mail(12)),
            (parcel, mail(13)),
        ]
    );
    assert_eq!(s.store.cleanup().unwrap(), []);
    let kept: Vec<(i64, String)> = s
        .store
        .list(None)
        .unwrap()
        .into_iter()
        .flat_map(|goal| goal.journal)
        .map(|e| (e.aim, e.source))
        .collect();
    assert_eq!(
        kept,
        [
            (visa, mail(3)),
            (visa, mail(4)),
            (parcel, mail(14)),
            (parcel, mail(15)),
        ]
    );
}

#[test]
fn reopening_the_file_keeps_goals_states_journals_and_history() {
    let mut s = aim_store(JOURNAL_LIMIT);
    let by = cause(By::Actor(Actor::Agent), "found in a letter", 0);
    let draft = NewAim {
        state: State::Draft,
        ..aim("a synthetic insurance is renewed")
    };
    let first = s.store.create(&draft, &by, None).unwrap().id;
    let second = s
        .store
        .create(&aim("a synthetic car is repaired"), &by, None)
        .unwrap()
        .id;
    let letter = mail(21);
    s.store
        .append(first, &entry("a synthetic renewal offer", Some(&letter), 1))
        .unwrap();
    s.store
        .set_state(
            second,
            State::LooksDone,
            &cause(By::Source(&letter), "an invoice", 2),
        )
        .unwrap();
    let goals = s.store.list(None).unwrap();
    let drafts = s.store.list(Some(State::Draft)).unwrap();
    let histories = [first, second].map(|id| s.store.history(id).unwrap());
    assert_eq!(goals.len(), 2);
    assert_eq!(drafts, [goals[0].clone()]);

    let s = s.reopen(JOURNAL_LIMIT);
    assert_eq!(s.store.list(None).unwrap(), goals);
    assert_eq!(s.store.list(Some(State::Draft)).unwrap(), drafts);
    assert_eq!(s.store.list(Some(State::Done)).unwrap(), []);
    assert_eq!(
        [first, second].map(|id| s.store.history(id).unwrap()),
        histories
    );
}

#[test]
fn a_file_of_another_schema_version_is_refused_and_left_alone() {
    let dir = Scratch::new();
    let path = dir.0.join("aims.sqlite");
    let version = SCHEMA_VERSION + 1;
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(&format!(
        "CREATE TABLE aim (id INTEGER PRIMARY KEY); PRAGMA user_version = {version};"
    ))
    .unwrap();
    drop(conn);
    let before = std::fs::read(&path).unwrap();

    let refused = Aims::open(&path, JOURNAL_LIMIT).unwrap_err();
    let Error::Store(text) = &refused else {
        panic!("{refused:?}");
    };
    let head = format!("{}: schema version {version}, ", path.display());
    assert!(text.starts_with(&head), "{text}");
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn a_journal_limit_outside_its_range_is_refused() {
    let dir = Scratch::new();
    let path = dir.0.join("aims.sqlite");
    for limit in [0, MAX_JOURNAL_LIMIT + 1] {
        let refused = Aims::open(&path, limit).unwrap_err();
        assert_eq!(
            refused,
            Error::Invalid(format!("the journal limit is 1 to {MAX_JOURNAL_LIMIT}"))
        );
    }
    assert!(!path.exists());
}

#[test]
fn a_file_of_version_1_is_upgraded_with_every_goal_revision_and_journal_entry_as_it_was() {
    let dir = Scratch::new();
    let path = version_1_file(&dir);
    let before = version_1_rows(&path);
    assert_eq!(before.len(), 19);

    let mut store = Aims::open(&path, JOURNAL_LIMIT).unwrap();
    assert_eq!(version_1_rows(&path), before);
    let goals = store.list(None).unwrap();
    let read: Vec<(i64, State, Vec<i64>)> = goals
        .iter()
        .map(|g| (g.id, g.state, g.journal.iter().map(|e| e.id).collect()))
        .collect();
    assert_eq!(
        read,
        [
            (1, State::Open, vec![1, 5]),
            (2, State::Draft, vec![]),
            (3, State::LooksDone, vec![6]),
            (4, State::Done, vec![2, 7]),
            (5, State::Rejected, vec![]),
        ]
    );
    let histories: Vec<usize> = goals
        .iter()
        .map(|g| store.history(g.id).unwrap().len())
        .collect();
    assert_eq!(histories, [2, 1, 2, 2, 2]);
    let pending = store.people_pending(None, 10).unwrap();
    let never_looked: Vec<i64> = pending.iter().map(|g| g.id).collect();
    assert_eq!(never_looked, [5, 4, 3, 2, 1]);

    let people = ["synthetic-person".to_owned()];
    store.set_people(4, &people).unwrap();
    drop(store);
    let again = Aims::open(&path, JOURNAL_LIMIT).unwrap();
    assert_eq!(again.get(4).unwrap().people.as_deref(), Some(&people[..]));
    assert_eq!(version_1_rows(&path), before);
}

#[test]
fn an_upgrade_that_fails_leaves_the_file_of_version_1_as_it_was() {
    let dir = Scratch::new();
    let path = version_1_file(&dir);
    // The upgrade's own table is in the way, after its first statement passed.
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE person (name TEXT)")
        .unwrap();
    let before = std::fs::read(&path).unwrap();
    let refused = Aims::open(&path, JOURNAL_LIMIT).unwrap_err();
    assert!(matches!(refused, Error::Store(_)), "{refused:?}");
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn a_goals_people_outlive_its_edits_its_change_of_state_and_a_reopening() {
    let mut s = aim_store(JOURNAL_LIMIT);
    let by = cause(By::Actor(Actor::Owner), "the user set it", 0);
    let created = s
        .store
        .create(&aim("a synthetic flat is let"), &by, None)
        .unwrap();
    assert_eq!(created.people, None);
    let id = created.id;
    let given = ["synthetic-person-2", "synthetic-person"].map(str::to_owned);
    let kept = Some(vec![given[1].clone(), given[0].clone()]);
    assert_eq!(s.store.set_people(id, &given).unwrap().people, kept);
    let edited = s.store.edit(id, Edit::Due(Some("2030-03-01")), &by);
    assert_eq!(edited.unwrap().people, kept);
    let closed = s.store.set_state(id, State::Done, &by).unwrap();
    assert_eq!((closed.revision, &closed.people), (3, &kept));

    let s = s.reopen(JOURNAL_LIMIT);
    assert_eq!(s.store.get(id).unwrap(), closed);
}
