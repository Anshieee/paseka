//! A fact the night's judge has not settled is in the garden for no reader (ADR-0096 section 1):
//! every reader over a waiting, a judged and a hintless fact, for the owner and for a person; the
//! day record that stands in for it; and the hints, the merges and `forget`, which still see it.
//! All people and events are fictional.

#![allow(missing_docs, clippy::unwrap_used, clippy::cast_precision_loss)]

mod support;

use paseka_garden::api::{ApiConfig, Garden, Hybrid};
use paseka_garden::dated::{format_day, parse_day};
use paseka_garden::embed::{Embedder, HashEmbedder};
use paseka_garden::matrix::Matrix;
use paseka_garden::miss::ProducerKey;
use paseka_garden::model::{FactId, GrantTarget, Viewer};
use paseka_garden::rerank::NoReranker;
use paseka_garden::search::{PointerGate, SearchParams, Searcher, index_missing};
use paseka_garden::store::MergeOrigin;
use paseka_garden::wire::c7;
use support::{
    bulk_import, cand, cand_of, current, entity_id, leak_embedder, people_store, person, settle,
};

const DAY: i64 = 86_400;

/// The person the facts of the fair are granted to.
const BOB: &str = "p-bob";

const OPENS: &str = "The spring fair opens on Mill Square.";
const STARTS: &str = "The spring fair starts at Mill Square.";

/// The day of the fair, 00:00 UTC.
fn fair() -> i64 {
    parse_day("2026-12-16").unwrap() * DAY
}

/// When the facts are told and processed, two weeks before the fair.
fn told() -> i64 {
    fair() - 14 * DAY
}

/// When the readers ask: on the day of the fair.
fn read_at() -> i64 {
    fair() + 3_600
}

/// An empty lexical C7 garden that knows Bob and lets every candidate become a pointer.
fn garden() -> Garden {
    let gate = PointerGate {
        min_cosine: 0.0,
        min_lexical: 0.0,
        ..PointerGate::default()
    };
    Garden::new(
        people_store(&[(BOB, "Bob")]),
        Hybrid::new(None, Box::new(NoReranker)),
        ApiConfig {
            pointers: gate,
            ..ApiConfig::default()
        },
        ProducerKey::from_bytes(&[0x5a; 32]).unwrap(),
    )
}

/// The one fact the night writes from `c`, told and processed at `at`.
fn written(g: &mut Garden, c: &c7::ProposeRequest, at: i64) -> String {
    let mut outcomes = bulk_import(g, std::slice::from_ref(c), at);
    let outcome = outcomes.remove(0);
    assert_eq!(outcome.status, c7::ProposalStatus::Accepted, "{outcome:?}");
    outcome.fact_id.unwrap()
}

/// The fact `text` about the fair on its day, pinned and granted to Bob, told before it.
fn announced(g: &mut Garden, text: &str) -> String {
    let c = c7::ProposeRequest {
        valid_from: Some(fair() as f64),
        observed_at: Some(told() as f64),
        pin: Some(true),
        ..cand_of("Spring Fair", c7::EntityKind::Event, text, 1)
    };
    let id = written(g, &c, told());
    let target = GrantTarget::Fact(FactId(id.clone()));
    g.store_mut()
        .grant(&target, &entity_id(BOB), told())
        .unwrap();
    id
}

/// The night's `reconcile_take` at `now`: each fact it lists with its hints.
fn taken(g: &mut Garden, now: i64) -> Vec<(String, Vec<String>)> {
    let request = c7::ReconcileTakeRequest {
        limit: None,
        after: None,
        hint: None,
    };
    let items = g.garden_reconcile_take(&request, now).unwrap().items;
    items
        .into_iter()
        .map(|i| {
            let hints = i.hints.into_iter().filter_map(|h| h.fact_id).collect();
            (i.fact.fact_id.unwrap(), hints)
        })
        .collect()
}

/// The night's `reconcile_done` of `fact` with `verdicts` at `now`.
fn judged(g: &mut Garden, fact: &str, verdicts: Vec<c7::ReconcileVerdict>, now: i64) {
    let request = c7::ReconcileDoneRequest {
        judge: "scripted".into(),
        items: vec![c7::ReconcileJudged {
            fact_id: fact.into(),
            verdicts,
        }],
        stats: None,
    };
    let done = g.garden_reconcile_done(&request, now).unwrap();
    assert!(done.failed.is_none(), "{:?}", done.failed);
}

/// What C7 `search` answers `viewer` for `q` at `now`, as of `as_of`.
fn searched(
    g: &mut Garden,
    q: &str,
    viewer: Option<&str>,
    as_of: Option<i64>,
    now: i64,
) -> Vec<c7::Fact> {
    let request = c7::SearchRequest {
        q: q.into(),
        k: Some(20),
        as_of: as_of.map(|t| t as f64),
        private: None,
        no_miss: Some(true),
        view: viewer.map(|p| c7::View { person: p.into() }),
    };
    g.garden_search(&request, now).unwrap().response.facts
}

/// The ids C7 `pointers` points `viewer` to for `q` at `now`.
fn pointed(g: &Garden, q: &str, viewer: Option<&str>, now: i64) -> Vec<String> {
    let request = c7::PointersRequest {
        q: q.into(),
        k: None,
        as_of: None,
        private: None,
        view: viewer.map(|p| c7::View { person: p.into() }),
    };
    let pointers = g.garden_pointers(&request, now).unwrap().pointers;
    pointers.into_iter().map(|p| p.fact_id).collect()
}

/// The garden of the fair with the resident matrix its worker keeps.
struct Readers {
    garden: Garden,
    embedder: HashEmbedder,
    matrix: Matrix,
}

/// Every reader a person has, in the order of [`Readers::of`]; the owner has two more.
const PERSON_READERS: [&str; 7] = [
    "visible",
    "visible_facts",
    "search",
    "pointers",
    "lexical",
    "stored vectors",
    "resident matrix",
];

impl Readers {
    fn new() -> Self {
        let (garden, embedder) = (garden(), leak_embedder());
        let matrix = Matrix::new();
        matrix
            .rebuild(garden.store(), embedder.model_id(), read_at())
            .unwrap();
        Self {
            garden,
            embedder,
            matrix,
        }
    }

    /// The readers that return the fact `id` of `text` to `viewer` on the day of the fair, once
    /// the worker embedded what the store holds and synced the matrix.
    fn of(&mut self, id: &str, text: &str, viewer: Option<&str>) -> Vec<&'static str> {
        let (g, now) = (&mut self.garden, read_at());
        index_missing(&mut g.store_mut(), &self.embedder, 16).unwrap();
        self.matrix.sync(g.store(), now).unwrap();
        let fact = FactId(id.into());
        let as_viewer = viewer.map_or(Viewer::Owner, person);
        let c7_search = searched(g, text, viewer, None, now)
            .iter()
            .any(|f| f.fact_id.as_deref() == Some(id));
        let params = SearchParams {
            viewer: as_viewer.clone(),
            ..SearchParams::at(now)
        };
        let store = g.store();
        let over_store = Searcher::new(store, Some(&self.embedder), &NoReranker);
        let from_store = over_store.candidates(text, &params).unwrap();
        let over_matrix =
            Searcher::new(store, Some(&self.embedder), &NoReranker).with_matrix(&self.matrix);
        let from_matrix = over_matrix.candidates(text, &params).unwrap();
        let mut found = vec![
            store.visible(&fact, &as_viewer).unwrap(),
            store
                .visible_facts(&as_viewer, now, now)
                .unwrap()
                .contains(&fact),
            c7_search,
            pointed(g, text, viewer, now).contains(&fact.0),
            from_store
                .lexical
                .iter()
                .any(|(hit, _)| hit.as_fact() == Some(&fact)),
            from_store.dense.iter().any(|(hit, _)| *hit == fact),
            from_matrix.dense.iter().any(|(hit, _)| *hit == fact),
        ];
        let mut names = PERSON_READERS.to_vec();
        if viewer.is_none() {
            let day = format_day(fair() / DAY);
            let request = c7::DatedRequest {
                from: day.clone(),
                to: day,
            };
            let dated = g.garden_dated(&request, now).unwrap().items;
            found.push(dated.iter().any(|i| i.fact == id));
            let pinned = store.pinned(now).unwrap();
            found.push(pinned.iter().any(|(_, pin)| pin == text));
            names.extend(["dated", "pinned"]);
        }
        names
            .into_iter()
            .zip(found)
            .filter_map(|(name, returns)| returns.then_some(name))
            .collect()
    }

    /// Asserts that every reader, the owner's and Bob's, returns the fact `id` of `text`, or
    /// that none does.
    fn assert(&mut self, id: &str, text: &str, returned: bool, why: &str) {
        let mut all = PERSON_READERS.to_vec();
        let person = if returned { all.clone() } else { Vec::new() };
        assert_eq!(self.of(id, text, Some(BOB)), person, "Bob: {why}");
        all.extend(["dated", "pinned"]);
        let owner = if returned { all } else { Vec::new() };
        assert_eq!(self.of(id, text, None), owner, "the owner: {why}");
    }
}

#[test]
fn every_reader_returns_a_fact_once_it_has_no_hint_or_the_judge_settled_it_and_none_before() {
    let mut r = Readers::new();
    let opens = announced(&mut r.garden, OPENS);
    r.assert(&opens, OPENS, false, "written, not hinted yet");
    assert_eq!(taken(&mut r.garden, told() + 10), []);
    r.assert(&opens, OPENS, true, "no hint: nothing to compare it with");

    let starts = announced(&mut r.garden, STARTS);
    r.assert(&starts, STARTS, false, "written, not hinted yet");
    assert_eq!(
        taken(&mut r.garden, told() + 20),
        [(starts.clone(), vec![opens.clone()])]
    );
    r.assert(&starts, STARTS, false, "hinted, not judged yet");
    r.assert(&opens, OPENS, true, "its hint stays in the garden");

    judged(&mut r.garden, &starts, Vec::new(), told() + 30);
    r.assert(&starts, STARTS, true, "compatible with its hint");
    r.assert(&opens, OPENS, true, "beside the later fact");
}

#[test]
fn after_a_duplicate_verdict_every_reader_returns_the_earlier_fact_only() {
    let mut r = Readers::new();
    let opens = announced(&mut r.garden, OPENS);
    settle(&mut r.garden.store_mut(), told() + 10);
    let starts = announced(&mut r.garden, STARTS);
    taken(&mut r.garden, told() + 20);
    let duplicate = c7::ReconcileVerdict {
        hint: opens.clone(),
        relation: c7::ReconcileRelation::Duplicate,
        note: None,
    };
    judged(&mut r.garden, &starts, vec![duplicate], told() + 30);
    assert!(!current(r.garden.store(), &starts));
    // `visible` asks who may see a version, whether or not it is current.
    assert_eq!(r.of(&starts, STARTS, None), ["visible"]);
    assert_eq!(r.of(&starts, STARTS, Some(BOB)), ["visible"]);
    r.assert(&opens, OPENS, true, "the earlier fact");
}

#[test]
fn a_fact_whose_hints_all_closed_is_hinted_again_at_the_next_take_and_enters_without_any() {
    let mut r = Readers::new();
    let opens = announced(&mut r.garden, OPENS);
    settle(&mut r.garden.store_mut(), told() + 10);
    let starts = announced(&mut r.garden, STARTS);
    assert_eq!(taken(&mut r.garden, told() + 20).len(), 1);
    r.garden
        .store_mut()
        .supersede(&FactId(opens), told() + 25)
        .unwrap();
    r.assert(&starts, STARTS, false, "still in the queue");
    assert_eq!(taken(&mut r.garden, told() + 30), []);
    r.assert(&starts, STARTS, true, "nothing is left to compare it with");
}

/// When the facts about Ada are told.
const TOLD: i64 = 1_800_000_000;

const CHOIR: &str = "Ada sings in a choir.";

/// The id of a fact or record found, with its `unprocessed` and `passage` marks.
type Marked = (String, Option<bool>, Option<bool>);

/// What C7 `search` answers the owner for the choir at `now`, as of `as_of`, by id.
fn choir(g: &mut Garden, as_of: Option<i64>, now: i64) -> Vec<Marked> {
    let mut found: Vec<Marked> = searched(g, "choir", None, as_of, now)
        .into_iter()
        .map(|f| (f.fact_id.unwrap(), f.unprocessed, f.passage))
        .collect();
    found.sort();
    found
}

#[test]
fn a_day_record_stands_in_for_its_waiting_fact_unless_its_evidence_is_a_history_item() {
    let record = || -> Marked { ("seed:1".to_owned(), Some(true), None) };
    let passage = || -> Marked { ("seed:1".to_owned(), None, Some(true)) };
    for (source, waiting, settled) in [
        ("msg:7", vec![record()], vec![]),
        ("c8:41", vec![record()], vec![]),
        ("notes/choir.md#Members", vec![record()], vec![passage()]),
        ("archive:7", vec![], vec![]),
    ] {
        let mut g = garden();
        let c = c7::ProposeRequest {
            source_ref: source.into(),
            ..cand("Ada Example", CHOIR)
        };
        let fact = written(&mut g, &c, TOLD);
        let ids: Vec<String> = waiting.iter().map(|r| r.0.clone()).collect();
        assert_eq!(choir(&mut g, None, TOLD + 10), waiting, "{source}");
        assert_eq!(pointed(&g, "choir", None, TOLD + 10), ids, "{source}");
        assert_eq!(pointed(&g, "choir", Some(BOB), TOLD + 10), [""; 0]);

        settle(&mut g.store_mut(), TOLD + 20);
        let mut known: Vec<Marked> = vec![(fact.clone(), None, None)];
        known.extend(settled);
        assert_eq!(choir(&mut g, None, TOLD + 30), known, "{source}");
        assert_eq!(
            choir(&mut g, Some(TOLD + 10), TOLD + 30),
            known,
            "{source}: the past is read with the queue of now"
        );
        assert_eq!(pointed(&g, "choir", None, TOLD + 30), [fact], "{source}");
    }
}

#[test]
fn a_merge_of_entities_keeps_a_fact_waiting_and_its_day_record_findable() {
    let mut g = garden();
    written(&mut g, &cand("Ada Example", "Ada keeps bees."), TOLD);
    settle(&mut g.store_mut(), TOLD + 2);
    let fact = written(
        &mut g,
        &cand("A. Sample", "She sings in a choir."),
        TOLD + 3,
    );
    let record = [("seed:2".to_owned(), Some(true), None)];
    assert_eq!(choir(&mut g, None, TOLD + 5), record);

    let copies = g
        .store_mut()
        .merge_entities(
            &entity_id("a-sample"),
            &entity_id("ada-example"),
            &MergeOrigin::new("owner"),
            TOLD + 10,
        )
        .unwrap()
        .copies;
    let [copy] = copies.as_slice() else {
        panic!("{copies:?}");
    };
    assert_ne!(copy.0, fact);
    assert_eq!(choir(&mut g, None, TOLD + 20), record);
    settle(&mut g.store_mut(), TOLD + 30);
    assert_eq!(
        choir(&mut g, None, TOLD + 40),
        [(copy.0.clone(), None, None)]
    );
}

#[test]
fn a_later_fact_of_the_same_night_gets_the_waiting_earlier_one_as_a_hint() {
    let mut g = garden();
    let bees = written(&mut g, &cand("Ada Example", "Ada keeps bees."), TOLD);
    settle(&mut g.store_mut(), TOLD + 2);
    let choir = written(&mut g, &cand("Ada Example", CHOIR), TOLD + 10);
    let sings = "Ada sings in the choir on Mondays.";
    let mondays = written(&mut g, &cand("Ada Example", sings), TOLD + 10);

    let mut listed = taken(&mut g, TOLD + 20);
    listed[1].1.sort();
    let mut both = vec![bees.clone(), choir.clone()];
    both.sort();
    assert_eq!(
        listed,
        [(choir.clone(), vec![bees]), (mondays.clone(), both)]
    );
    for id in [&choir, &mondays] {
        assert!(
            !g.store()
                .visible(&FactId(id.clone()), &Viewer::Owner)
                .unwrap(),
            "{id} waits"
        );
    }
}

#[test]
fn forget_reaches_a_waiting_fact_and_closes_it_with_its_day_record() {
    let mut g = garden();
    let c = c7::ProposeRequest {
        source_ref: "c8:41".into(),
        ..cand("Ada Example", CHOIR)
    };
    let fact = written(&mut g, &c, TOLD);
    let forget = c7::ForgetRequest {
        refs: vec!["c8:41".into()],
        reason: Some("The owner asked.".into()),
        provenance: "s1-t1".into(),
        undo: None,
    };
    let items = g.garden_forget(&forget, TOLD + 10).unwrap().items;
    assert_eq!(items[0].queue, 1);
    let take = c7::ForgetTakeRequest {
        limit: None,
        after: None,
    };
    let rows = g.garden_forget_take(&take).unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].fact_id, fact);

    let done = c7::ForgetDoneRequest {
        ids: vec![rows[0].id],
    };
    let done = g.garden_forget_done(&done, TOLD + 20).unwrap();
    assert!(done.failed.is_none(), "{:?}", done.failed);
    assert!(!current(g.store(), &fact));
    assert_eq!(choir(&mut g, None, TOLD + 30), []);
    settle(&mut g.store_mut(), TOLD + 40);
    assert_eq!(choir(&mut g, None, TOLD + 50), []);
}
