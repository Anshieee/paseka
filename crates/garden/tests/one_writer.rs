//! One writer per store file and WAL in `paseka-garden serve` (ADR-0108), through the garden
//! `serve::open` returns: a read-only connection holding a read transaction never blocks its
//! write, and the worker writes through the same connection as the requests. All people and
//! texts are fictional.

#![allow(missing_docs, clippy::unwrap_used)]

mod support;

use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use paseka_garden::api::{ApiConfig, Garden};
use paseka_garden::miss::{KEY_LEN, ProducerKey};
use paseka_garden::model::TtlTable;
use paseka_garden::rerank;
use paseka_garden::second::Provider;
use paseka_garden::serve::{Settings, open};
use paseka_garden::store::{Store, starting_domains};
use paseka_garden::wire::c7;
use paseka_garden::worker::Schedule;
use support::{Scratch, cand};

const AT: i64 = 1_700_000_000;

/// How long the other side holds its transaction open.
const HOLD: Duration = Duration::from_millis(200);

/// The daemon's garden of the store at `path`, its writer failing at once on a lock another
/// connection holds instead of waiting for it.
fn garden(path: &Path) -> Garden {
    let mut garden = open(
        &Settings {
            store: path.to_owned(),
            socket: path.with_extension("sock"),
            producer_key: ProducerKey::from_bytes(&[7; KEY_LEN]).unwrap(),
            inbox_socket: path.with_extension("inbox"),
            domains: starting_domains().unwrap(),
            ttl: TtlTable::default(),
            api: ApiConfig::default(),
            schedule: Schedule::default(),
            second_level: Provider::None,
            reranker: rerank::Choice::None,
            embedder: None,
            core: None,
            owner: None,
        },
        None,
    )
    .unwrap();
    garden
        .store_mut()
        .conn()
        .busy_timeout(Duration::ZERO)
        .unwrap();
    garden
}

fn seedbed_rows(store: &Store) -> i64 {
    store
        .conn()
        .query_row("SELECT count(*) FROM seedbed", [], |r| r.get(0))
        .unwrap()
}

fn records(garden: &Garden) -> usize {
    let all = c7::SeedbedTakeRequest {
        limit: None,
        until: None,
        after: None,
    };
    garden.garden_seedbed_take(&all, AT).unwrap().records.len()
}

#[test]
fn a_reader_holding_a_read_transaction_does_not_block_a_write_and_sees_it_after_the_commit() {
    let scratch = Scratch::new();
    let path = scratch.store();
    let mut garden = garden(&path);

    let (snapshot, snapshot_taken) = mpsc::channel();
    let (written, release) = mpsc::channel::<()>();
    let reader = {
        let path = path.clone();
        thread::spawn(move || {
            let store = Store::open_read_only(&path).unwrap();
            store.conn().execute_batch("BEGIN").unwrap();
            let before = seedbed_rows(&store);
            snapshot.send(before).unwrap();
            let _ = release.recv_timeout(HOLD * 10);
            let still = seedbed_rows(&store);
            store.conn().execute_batch("COMMIT").unwrap();
            (before, still, seedbed_rows(&store))
        })
    };
    snapshot_taken.recv().unwrap();
    let proposed = garden.garden_propose(&cand("Ada Example", "Ada keeps bees."), AT);
    written.send(()).unwrap();
    let (before, still, after) = reader.join().unwrap();

    assert_eq!(
        proposed.unwrap().status,
        c7::ProposalStatus::Seeded,
        "the write did not wait for the reader"
    );
    assert_eq!((before, still), (0, 0), "the reader keeps its snapshot");
    assert_eq!(after, 1, "a read after the commit sees the write");
    assert_eq!(records(&garden), 1, "the garden's own reads see it too");
}

#[test]
fn a_request_and_the_worker_write_through_one_connection() {
    let scratch = Scratch::new();
    let mut garden = garden(&scratch.store());
    let writer = garden.writer().unwrap().clone();

    let (started, unit_open) = mpsc::channel();
    let worker = thread::spawn(move || {
        writer.lock().atomically(|store| {
            started.send(()).unwrap();
            thread::sleep(HOLD);
            store.maintain(AT)
        })
    });
    unit_open.recv().unwrap();
    let proposed = garden.garden_propose(&cand("Bram Sample", "Bram rows on Sundays."), AT);
    worker.join().unwrap().unwrap();

    assert_eq!(
        proposed.unwrap().status,
        c7::ProposalStatus::Seeded,
        "the request waited for the worker's unit instead of meeting its lock"
    );
    assert_eq!(garden.store().last_maintenance().unwrap(), Some(AT));
    assert_eq!(records(&garden), 1);
}
