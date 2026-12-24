//! The memory a past search, a fact's hints and the night's merge candidates take over a garden of
//! thousands of vectors: their peak grows by less than the vectors they read. One test, for the
//! peak is the process's. All people and texts are fictional.

#![cfg(target_os = "linux")]
#![allow(missing_docs, clippy::unwrap_used)]

mod support;

use std::fs;

use paseka_garden::embed::{Embedder, HashEmbedder};
use paseka_garden::merge::{CandidateOptions, candidates};
use paseka_garden::model::{Entity, EntityId, EntityKind, FactId};
use paseka_garden::rerank::NoReranker;
use paseka_garden::search::{Basis, SearchParams, Searcher, nearest};
use paseka_garden::store::Store;

const NOW: i64 = 1_800_000_000;
/// Values of a vector, as many as the garden's model gives.
const DIM: usize = 384;
const VECTORS: usize = 10_000;
/// The facts of the one person with a large part of the garden.
const OF_ONE: usize = 6_000;
const PEOPLE: usize = 201;
/// What a pass over the vectors may add to the peak. All of them are 15,000 kB, those of the one
/// person 9,000 kB.
const LIMIT_KB: usize = 3_072;

/// The field `name` of this process's status in kB.
fn status(name: &str) -> usize {
    let text = fs::read_to_string("/proc/self/status").unwrap();
    let line = text.lines().find(|l| l.starts_with(name)).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// What `run` returned; fails when it raised the peak by [`LIMIT_KB`] or more.
fn bounded<T>(what: &str, run: impl FnOnce() -> T) -> T {
    // The peak starts again from what is resident now.
    fs::write("/proc/self/clear_refs", "5").unwrap();
    let before = status("VmHWM:");
    let done = run();
    let grown = status("VmHWM:").saturating_sub(before);
    eprintln!("{what}: the peak grew by {grown} kB");
    assert!(grown < LIMIT_KB, "{what}: the peak grew by {grown} kB");
    done
}

fn person(n: usize) -> String {
    format!("p-{n:03}")
}

/// [`VECTORS`] facts with vectors over [`PEOPLE`] people, the first with [`OF_ONE`] of them.
fn garden(e: &HashEmbedder) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    let people: Vec<Entity> = (0..PEOPLE)
        .map(|n| {
            support::entity(
                &person(n),
                EntityKind::Person,
                &format!("Person{n:03}"),
                &[],
            )
        })
        .collect();
    for p in &people {
        store.upsert_entity(p).unwrap();
    }
    let facts: Vec<_> = (0..VECTORS)
        .map(|n| {
            let of = if n < OF_ONE { 0 } else { 1 + n % (PEOPLE - 1) };
            let text = format!("Noted synthetic thing {n}.");
            support::fact(
                &format!("f-{n:05}"),
                &person(of),
                &text,
                NOW - 100,
                NOW - 100,
            )
        })
        .collect();
    store.insert_facts(&facts).unwrap();
    for f in &facts {
        let v = e.embed_query(&f.text).unwrap();
        store.put_vector(&f.id, e.model_id(), &v, NOW - 50).unwrap();
    }
    store
}

#[test]
fn a_pass_over_the_vectors_holds_few_of_them() {
    let e = HashEmbedder::new(DIM);
    let store = garden(&e);
    let searcher = Searcher::new(&store, Some(&e), &NoReranker);
    let past = SearchParams::at(NOW - 10);

    let found = bounded("a past search", || {
        searcher.candidates("synthetic thing 9500", &past).unwrap()
    });
    assert_eq!(found.dense.len(), past.candidates);

    let fact = store.fact(&FactId("f-00007".into())).unwrap().unwrap();
    assert_eq!(fact.entity, EntityId(person(0)));
    let (near, basis) = bounded("the hints of a fact", || {
        nearest(&store, &fact, Some(e.model_id()), 5, NOW, NOW, &|_| false).unwrap()
    });
    assert_eq!((near.len(), basis), (5, Basis::Dense));

    let options = CandidateOptions {
        model: Some(e.model_id().to_owned()),
        ..CandidateOptions::new(10, NOW)
    };
    let pairs = bounded("the merge candidates", || {
        candidates(&store, &options).unwrap()
    });
    assert_eq!(pairs.len(), 10);
}
