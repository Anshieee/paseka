//! One writer per journal file and WAL (ADR-0108, issue #290): a reader never fails a turn's
//! append, lanes of one process write through one connection, and a file of the rollback journal
//! converts on open.

#![allow(missing_docs, clippy::unwrap_used)]

mod fake_gateway;

use std::fs;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use fake_gateway::{Scratch, route_info, text_block};
use paseka_engine::agent::{Ended, Outcome, Step};
use paseka_engine::journal::{Error, Journal, SCHEMA_VERSION, Turn, Writer};
use paseka_engine::wire::c4g::{Message, Role, StopReason};
use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags};

const AT: i64 = 1_700_000_000;

fn message(role: Role, text: &str) -> Message {
    Message {
        role,
        content: vec![text_block(text)],
    }
}

fn outcome(turn: Turn, reply: &str) -> Outcome {
    Outcome {
        messages: vec![message(Role::Assistant, reply)],
        steps: vec![Step {
            request_id: turn.request_ids().unwrap().step(0),
            model: None,
            refusal_category: None,
            route: Some(route_info()),
            usage: None,
        }],
        ended: Ended::Stopped(StopReason::End),
        compacted: None,
    }
}

/// Appends one turn of `prompt` to `session`.
fn append(journal: &mut Journal, session: u64, prompt: &str) -> Result<Turn, Error> {
    let turn = journal.next_turn(session)?;
    let out = outcome(turn, &format!("re: {prompt}"));
    journal.append(turn, &[message(Role::User, prompt)], &out, AT)?;
    Ok(turn)
}

/// The answer of `PRAGMA name` on a connection of its own, as text.
fn pragma(path: &Path, name: &str) -> String {
    let value: Value = Connection::open(path)
        .unwrap()
        .query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))
        .unwrap();
    match value {
        Value::Integer(n) => n.to_string(),
        Value::Text(text) => text,
        other => panic!("PRAGMA {name}: {other:?}"),
    }
}

/// The file format's read and write versions, header bytes 18 and 19: 1 for the rollback
/// journal, 2 for WAL.
fn header_versions(path: &Path) -> (u8, u8) {
    let bytes = fs::read(path).unwrap();
    (bytes[18], bytes[19])
}

/// The reproduction of #290: a reader holds a read transaction longer than the writer's busy
/// timeout while a turn is appended. Under the rollback journal the append's commit waits for
/// the reader and fails with "database is locked"; under WAL it commits at once.
#[test]
fn append_commits_while_a_reader_holds_a_read_transaction() {
    let dir = Scratch::new();
    let path = dir.path("journal.sqlite3");
    let busy = Duration::from_millis(200);
    let mut journal = Journal::open_waiting(&path, busy).unwrap();
    let session = journal.session("main").unwrap().id;
    append(&mut journal, session, "first").unwrap();

    let (snapshot, snapshot_taken) = mpsc::channel();
    let (done, release) = mpsc::channel::<()>();
    let reader = {
        let path = path.clone();
        thread::spawn(move || {
            let conn =
                Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            conn.execute_batch("BEGIN").unwrap();
            let count: i64 = conn
                .query_row("SELECT count(*) FROM messages", [], |r| r.get(0))
                .unwrap();
            snapshot.send(count).unwrap();
            // Holds the read transaction for five busy timeouts, or until the append is done.
            let _ = release.recv_timeout(busy * 5);
            let still: i64 = conn
                .query_row("SELECT count(*) FROM messages", [], |r| r.get(0))
                .unwrap();
            conn.execute_batch("COMMIT").unwrap();
            (count, still)
        })
    };
    let before = snapshot_taken.recv().unwrap();
    let appended = append(&mut journal, session, "second");
    done.send(()).unwrap();
    let (count, still) = reader.join().unwrap();
    appended.unwrap();
    assert_eq!(before, 2);
    // The reader's snapshot is the one it began with.
    assert_eq!((count, still), (2, 2));
    assert_eq!(journal.messages(session).unwrap().len(), 4);
}

/// Four lanes of one process append turns to their own sessions through the process's writer
/// while a status reader loops on read-only connections; nothing fails.
#[test]
fn lanes_append_through_one_writer_beside_a_status_reader() {
    const LANES: usize = 4;
    const TURNS: usize = 25;
    let dir = Scratch::new();
    let path = dir.path("journal.sqlite3");
    let writer = Writer::open(&path).unwrap();
    // A second open in the process is the same writer.
    let again = Writer::open(&path).unwrap();
    let sessions: Vec<u64> = (0..LANES)
        .map(|lane| {
            again
                .write(format_args!("session"), |j| {
                    j.session(&format!("lane-{lane}"))
                })
                .unwrap()
                .id
        })
        .collect();
    let (stop, stopped) = mpsc::channel::<()>();
    let status = {
        let path = path.clone();
        thread::spawn(move || {
            let mut reads = 0u64;
            while stopped.try_recv().is_err() {
                let journal = Journal::open_read_only(&path).unwrap();
                for lane in 0..LANES {
                    let key = format!("lane-{lane}");
                    assert!(journal.has_session(&key, Duration::ZERO).unwrap());
                    journal.last_turn(&key, Duration::ZERO).unwrap();
                    journal.route(&key, Duration::ZERO).unwrap();
                }
                reads += 1;
            }
            reads
        })
    };
    let lanes: Vec<_> = sessions
        .iter()
        .map(|&session| {
            let path = path.clone();
            thread::spawn(move || {
                let writer = Writer::open(&path).unwrap();
                for n in 0..TURNS {
                    writer
                        .write(format_args!("append session={session}"), |j| {
                            append(j, session, &format!("turn {n}"))
                        })
                        .unwrap();
                }
            })
        })
        .collect();
    for lane in lanes {
        lane.join().unwrap();
    }
    stop.send(()).unwrap();
    assert!(status.join().unwrap() > 0);
    let journal = Journal::open_read_only(&path).unwrap();
    for &session in &sessions {
        assert_eq!(journal.messages(session).unwrap().len(), TURNS * 2);
    }
    drop(writer);
}

/// A journal of the rollback journal becomes WAL on its writer's open and keeps its rows.
#[test]
fn rollback_journal_file_converts_to_wal_on_open() {
    let dir = Scratch::new();
    let path = dir.path("journal.sqlite3");
    let session = {
        let mut journal = Journal::open(&path).unwrap();
        let session = journal.session("main").unwrap().id;
        append(&mut journal, session, "kept").unwrap();
        session
    };
    // The file as an engine before ADR-0108 left it.
    assert_eq!(pragma(&path, "journal_mode=DELETE"), "delete");
    assert_eq!(header_versions(&path), (1, 1));

    let journal = Journal::open(&path).unwrap();
    assert_eq!(pragma(&path, "journal_mode"), "wal");
    assert_eq!(pragma(&path, "user_version"), SCHEMA_VERSION.to_string());
    let texts: Vec<_> = journal
        .messages(session)
        .unwrap()
        .into_iter()
        .map(|m| m.content[0].text.clone().unwrap())
        .collect();
    assert_eq!(texts, ["kept", "re: kept"]);
    drop(journal);
    // Persistent: the closed file stays WAL.
    assert_eq!(header_versions(&path), (2, 2));
}

/// A read-only connection reads, without waiting, while another connection holds an open write
/// transaction, and sees only committed rows.
#[test]
fn read_only_reads_during_an_open_write_transaction() {
    let dir = Scratch::new();
    let path = dir.path("journal.sqlite3");
    let mut journal = Journal::open(&path).unwrap();
    journal.session("main").unwrap();
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("BEGIN IMMEDIATE; INSERT INTO sessions (key) VALUES ('pending');")
        .unwrap();

    let reader = Journal::open_read_only(&path).unwrap();
    assert!(reader.has_session("main", Duration::ZERO).unwrap());
    assert!(!reader.has_session("pending", Duration::ZERO).unwrap());
    conn.execute_batch("COMMIT").unwrap();
    assert!(reader.has_session("pending", Duration::ZERO).unwrap());
}

/// A read-only open never creates: a missing file and a file without the schema are errors, and
/// the file is left as it was.
#[test]
fn read_only_open_never_creates() {
    let dir = Scratch::new();
    let missing = dir.path("missing.sqlite3");
    assert!(matches!(
        Journal::open_read_only(&missing),
        Err(Error::Sqlite(_))
    ));
    assert!(!missing.exists());

    let empty = dir.path("empty.sqlite3");
    Connection::open(&empty)
        .unwrap()
        .execute_batch("CREATE TABLE t (x)")
        .unwrap();
    assert!(matches!(
        Journal::open_read_only(&empty),
        Err(Error::SchemaVersion(_, 0))
    ));
    assert_eq!(pragma(&empty, "user_version"), "0");
    assert_eq!(pragma(&empty, "journal_mode"), "delete");
}

/// The bundled SQLite carries the fix of the WAL-reset bug (3.46.0, backported to 3.44.2 and
/// 3.45.3).
#[test]
fn bundled_sqlite_has_the_wal_reset_fix() {
    assert!(
        rusqlite::version_number() >= 3_046_000,
        "SQLite {}",
        rusqlite::version()
    );
}
