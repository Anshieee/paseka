//! The fake C10 archive of the goals' sources on the shared `fake_archive`, the connectors'
//! synthetic run records and runner state files, the sources on them and readers of their items
//! and states. A test crate uses it with `mod fake_gateway; mod fake_archive; mod
//! aim_sources_setup;`.

#![allow(dead_code, reason = "each test crate uses its own part of the helpers")]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use paseka_engine::aim_sources::{Chat, Connector, Cursor, Item, Ledger, Source, Status};
use paseka_engine::journal::Journal;
use paseka_engine::night::client;
use paseka_engine::wire::{c10, c11};
use serde_json::json;

use crate::fake_archive::{self, Entries};
use crate::fake_gateway::{FakeGateway, Scratch, json_bytes};

/// The owner's session key of the synthetic dialogue.
pub(crate) const OWNER: &str = "owner:main";
/// The synthetic connector's name.
pub(crate) const NOTES: &str = "notes";

/// A fake archive answering C10 `sync`, `sources` and `list` from the entries put into it.
pub(crate) struct Archive {
    fake: FakeGateway,
    entries: Entries,
    pulls_fail: Arc<AtomicBool>,
}

impl Archive {
    /// An archive holding no entry, whose `sync` answers `synced: true`.
    pub(crate) fn start() -> Self {
        let fake = FakeGateway::start(vec![]);
        let entries = Entries::default();
        let pulls_fail = Arc::new(AtomicBool::new(false));
        let failing = Arc::clone(&pulls_fail);
        fake.respond(
            "POST /v1/sync",
            Box::new(move |_| {
                let answer = c10::SyncResponse {
                    put: 0,
                    synced: !failing.load(Ordering::SeqCst),
                };
                json_bytes(200, &serde_json::to_vec(&answer).unwrap())
            }),
        );
        fake_archive::serve(&fake, &entries);
        Self {
            fake,
            entries,
            pulls_fail,
        }
    }

    /// Stores `entry` under `source`.
    pub(crate) fn put(&self, source: &str, entry: c10::Listed) {
        self.entries
            .lock()
            .unwrap()
            .push((source.to_owned(), entry));
    }

    /// The archive's socket.
    pub(crate) fn socket(&self) -> &Path {
        self.fake.socket()
    }

    /// The engine's client of this archive.
    pub(crate) fn client(&self) -> client::Archive {
        client::Archive::new(self.fake.socket().to_owned())
    }

    /// Answers the next request of `target` with a C10 `500 store_failed`.
    pub(crate) fn refuse_next(&self, target: &str) {
        let error = c10::Error {
            code: c10::ErrorCode::StoreFailed,
            message: "synthetic store failure".to_owned(),
        };
        self.fake.answer_once(
            target,
            json_bytes(500, &serde_json::to_vec(&error).unwrap()),
        );
    }

    /// Answers every later `sync` with `synced: false`.
    pub(crate) fn fail_pulls(&self) {
        self.pulls_fail.store(true, Ordering::SeqCst);
    }
}

/// The chat of [`OWNER`] in an archive at a socket in `scratch` nobody listens on, after its
/// pull.
pub(crate) fn unreachable_chat(scratch: &Scratch) -> Chat {
    synced(client::Archive::new(scratch.path("absent.sock")), scratch)
}

/// The dialogue's `external_id` of message `seq` of `session` under the session key `key`.
pub(crate) fn message_id(key: &str, session: u64, seq: u64) -> String {
    format!("{key}/{session}/{seq}")
}

/// The record of a run of `connector` started at `at` that ended `outcome` with `code`.
pub(crate) fn run_record(
    connector: &str,
    at: f64,
    outcome: c11::RunOutcome,
    code: Option<&str>,
) -> c11::RunRecord {
    c11::RunRecord {
        at,
        connector: connector.to_owned(),
        unit: Some(format!("paseka-connector-{connector}-1.service")),
        outcome,
        code: code.map(str::to_owned),
        stored: 0,
        duplicate: 0,
        conflict: 0,
        too_large: 0,
        too_large_ids: Vec::new(),
        conflict_ids: Vec::new(),
        cursor_moved: false,
        landlock_abi: None,
        connect_ports: None,
        grants: c11::Grants {
            allow: None,
            read: None,
            write: None,
            network: None,
            landlock: None,
        },
        duration_ms: 10,
        stderr: String::new(),
    }
}

/// Writes `records` as the lines of the runner's log `log`, a line that is not JSON first.
pub(crate) fn write_log(log: &Path, records: &[c11::RunRecord]) {
    let mut text = String::from("{\"at\": 1, \"connec\n");
    for record in records {
        text.push_str(&serde_json::to_string(record).unwrap());
        text.push('\n');
    }
    fs::write(log, text).unwrap();
}

/// Writes the runner's state of `connector` under `state` with its last start `last_start`.
pub(crate) fn write_runner(state: &Path, connector: &str, last_start: f64) {
    let dir = state.join(connector);
    fs::create_dir_all(&dir).unwrap();
    let runner = json!({"cursor": "page-2", "last_start": last_start});
    fs::write(dir.join("runner.json"), runner.to_string()).unwrap();
}

/// The chat of the owner's session [`OWNER`] in `archive`, after its pull, with the journal
/// [`journal`] of `scratch`.
pub(crate) fn chat(archive: &Archive, scratch: &Scratch) -> Chat {
    synced(archive.client(), scratch)
}

fn synced(archive: client::Archive, scratch: &Scratch) -> Chat {
    let path = journal(scratch);
    Journal::open(&path).unwrap();
    let mut chat = Chat::new(archive, OWNER.to_owned(), path);
    chat.sync();
    chat
}

/// The engine's journal `journal.sqlite3` in `scratch`.
pub(crate) fn journal(scratch: &Scratch) -> PathBuf {
    scratch.path("journal.sqlite3")
}

/// Collects `source` for the run started at `start` and, on success, commits its cursor as a
/// run does after its writes; the items collected.
pub(crate) fn collect(
    ledger: &mut Ledger,
    source: &dyn Source,
    start: f64,
) -> Result<Vec<Item>, String> {
    let collected = ledger.collect(source, start)?;
    ledger.commit(start, &[(source.name(), collected.seq)])?;
    Ok(collected.items)
}

/// The connector [`NOTES`] in `archive`, with its log [`log`] and its runner state under
/// `connectors` in `scratch`.
pub(crate) fn connector(archive: &Archive, scratch: &Scratch) -> Connector {
    Connector::new(
        archive.client(),
        NOTES.to_owned(),
        log(scratch),
        runner_state(scratch),
    )
}

/// The runner's log `connectors.log` in `scratch`.
pub(crate) fn log(scratch: &Scratch) -> PathBuf {
    scratch.path("connectors.log")
}

/// The runner's state directory `connectors` in `scratch`.
pub(crate) fn runner_state(scratch: &Scratch) -> PathBuf {
    scratch.path("connectors")
}

/// An item of `source` made at `at` by `who`, the user's own word when `owner`, from the archive
/// entry `seq`.
pub(crate) fn item(source: &str, at: f64, who: &str, owner: bool, text: &str, seq: u64) -> Item {
    Item {
        source: source.to_owned(),
        at,
        who: Some(who.to_owned()),
        owner,
        text: text.to_owned(),
        seq,
    }
}

/// The sources of `items`, in order.
pub(crate) fn sources(items: &[Item]) -> Vec<&str> {
    items.iter().map(|i| i.source.as_str()).collect()
}

/// The status of source `name` in `ledger`.
pub(crate) fn status(ledger: &Ledger, name: &str) -> Status {
    ledger
        .states()
        .iter()
        .find(|s| s.name == name)
        .unwrap()
        .status
        .clone()
}

/// The cursor of source `name` in `ledger`.
pub(crate) fn cursor(ledger: &Ledger, name: &str) -> Cursor {
    ledger
        .states()
        .iter()
        .find(|s| s.name == name)
        .unwrap()
        .cursor
}
