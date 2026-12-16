//! The visibility of a fact to the owner and to people by its sources, their membership
//! intervals and the owner's grants, through the store API on the synthetic garden of
//! `support::visibility_garden`; the read leak test of C7 `search` and `pointers` made for a
//! person's view on `support::leak_garden`, and the refusal of a view by every other method; the
//! merge rule on `support::links_garden`: the judge, a duplicate proposal and an entity merge
//! link facts of different visibility instead of joining them, and the read leak test after
//! them. All people and chats are fictional.

#![allow(missing_docs, clippy::unwrap_used, clippy::cast_precision_loss)]

mod support;

use std::collections::BTreeSet;
use std::sync::Arc;

use paseka_garden::api::Garden;
use paseka_garden::edge::proof_count;
use paseka_garden::embed::Embedder;
use paseka_garden::matrix::Matrix;
use paseka_garden::model::{FactId, GrantTarget, Source, Viewer};
use paseka_garden::rerank::NoReranker;
use paseka_garden::search::{SearchParams, Searcher};
use paseka_garden::serve::{Server, TIMEOUT};
use paseka_garden::store::{Indexed, LinkReason, Store};
use paseka_garden::wire::c7;
use paseka_garden::worker::{SystemClock, Wake};
use serde_json::{Value, json};
use support::{
    ADMIN_FACT, LEAK_NOW, LINKED_AT, POSTED, Scratch, T0, bulk_import, cand_of, current, entity_id,
    judge_hints, leak_embedder, leak_garden, lexical, link, links_garden, person, posted, request,
    served, space, visibility_garden,
};

const PEOPLE: [&str; 3] = ["p-alice", "p-bob", "p-carol"];

/// The people of the garden who may see `fact`, the owner aside.
fn seen_by(store: &Store, fact: &str) -> Vec<&'static str> {
    let id = FactId(fact.into());
    assert!(store.visible(&id, &Viewer::Owner).unwrap(), "{fact}");
    PEOPLE
        .into_iter()
        .filter(|p| store.visible(&id, &person(p)).unwrap())
        .collect()
}

#[test]
fn a_group_fact_posted_while_bob_is_a_member_is_visible_to_him() {
    assert_eq!(seen_by(&visibility_garden(), "back"), ["p-alice", "p-bob"]);
}

#[test]
fn a_group_fact_posted_before_bob_joined_is_not_visible_to_him() {
    assert_eq!(seen_by(&visibility_garden(), "before"), ["p-alice"]);
}

#[test]
fn a_group_fact_posted_while_bob_was_a_member_stays_visible_after_he_left() {
    assert_eq!(
        seen_by(&visibility_garden(), "while-in"),
        ["p-alice", "p-bob"]
    );
}

#[test]
fn a_group_fact_posted_between_bob_leaving_and_rejoining_is_not_visible_to_him() {
    assert_eq!(seen_by(&visibility_garden(), "gap"), ["p-alice"]);
}

#[test]
fn a_fact_with_sources_in_two_spaces_is_visible_only_to_who_saw_both() {
    assert_eq!(seen_by(&visibility_garden(), "both"), ["p-alice"]);
}

#[test]
fn private_and_secret_facts_are_visible_only_to_the_owner() {
    let store = visibility_garden();
    for fact in ["private", "secret"] {
        assert_eq!(seen_by(&store, fact), [] as [&str; 0], "{fact}");
    }
}

#[test]
fn a_fact_grant_shows_an_owner_only_fact_to_exactly_its_person() {
    let mut store = visibility_garden();
    assert_eq!(seen_by(&store, "owner-said"), [] as [&str; 0]);
    let target = GrantTarget::Fact(FactId("owner-said".into()));
    store.grant(&target, &entity_id("p-bob"), T0).unwrap();
    assert_eq!(seen_by(&store, "owner-said"), ["p-bob"]);
    assert_eq!(seen_by(&store, "cake"), [] as [&str; 0]);
}

#[test]
fn an_entity_grant_shows_the_facts_of_its_entity_to_exactly_its_person() {
    let mut store = visibility_garden();
    assert_eq!(seen_by(&store, "cake"), [] as [&str; 0]);
    let target = GrantTarget::Entity(entity_id("i-cake"));
    store.grant(&target, &entity_id("p-carol"), T0).unwrap();
    assert_eq!(seen_by(&store, "cake"), ["p-carol"]);
    assert_eq!(seen_by(&store, "owner-said"), [] as [&str; 0]);
}

#[test]
fn a_fact_written_without_a_space_has_its_one_source_and_is_owner_only() {
    let store = visibility_garden();
    let id = FactId("owner-said".into());
    assert_eq!(
        store.sources(&id).unwrap(),
        [Source {
            source_ref: "msg:owner-said".into(),
            observed_at: T0,
            posted: None,
        }]
    );
    assert_eq!(seen_by(&store, "owner-said"), [] as [&str; 0]);
}

/// Queries that between them match every fact and record of [`leak_garden`] by text.
const LEAK_QUERIES: [&str; 8] = [
    "Alice plans a trip to Lisbon",
    "Alice moves to Porto",
    "Alice likes jazz",
    "The lemon cake needs two lemons",
    "Bob adopts a beagle",
    "Bob sings in a choir",
    "admin.example.org",
    "Ada runs the admin panel",
];

/// The people of the read leak test, one the garden does not know among them.
const VIEWERS: [&str; 4] = ["p-alice", "p-bob", "p-carol", "p-nobody"];

/// The facts of [`leak_garden`] a person may see, by id.
const NAMED: [&str; 10] = [
    "before",
    "while-in",
    "gap",
    "back",
    "both",
    "private",
    "secret",
    "owner-said",
    "cake",
    "bob-said",
];

/// A past time of [`leak_garden`]: Bob is back in `group`, Carol is in it again, no record is
/// written yet.
const PAST: i64 = T0 + 32 * 3_600;

/// The C7 view of the person `p`, the owner's without one.
fn view(p: Option<&str>) -> Option<c7::View> {
    p.map(|p| c7::View { person: p.into() })
}

/// The fact ids C7 `search` answers `p` (the owner without one) for `q`, at most `k`.
fn searched(
    g: &mut Garden,
    p: Option<&str>,
    q: &str,
    as_of: Option<i64>,
    private: bool,
    k: u64,
) -> Vec<String> {
    let req = c7::SearchRequest {
        q: q.into(),
        k: Some(k),
        as_of: as_of.map(|t| t as f64),
        private: Some(private),
        no_miss: Some(true),
        view: view(p),
    };
    let facts = g.garden_search(&req, LEAK_NOW).unwrap().response.facts;
    facts.into_iter().map(|f| f.fact_id.unwrap()).collect()
}

/// The fact ids of the pointers C7 `pointers` answers `p` (the owner without one) for `q`.
fn pointed(g: &Garden, p: Option<&str>, q: &str, as_of: Option<i64>, private: bool) -> Vec<String> {
    let req = c7::PointersRequest {
        q: q.into(),
        k: Some(3),
        as_of: as_of.map(|t| t as f64),
        private: Some(private),
        view: view(p),
    };
    let pointers = g.garden_pointers(&req, LEAK_NOW).unwrap().pointers;
    pointers
        .into_iter()
        .map(|pointer| pointer.fact_id)
        .collect()
}

/// Every fact id `search` (at most 50) and `pointers` answer `p` for `queries`, now and as of
/// `past`, with and without private facts.
fn read_by(g: &mut Garden, p: Option<&str>, queries: &[&str], past: i64) -> BTreeSet<String> {
    let mut read = BTreeSet::new();
    for &q in queries {
        for as_of in [None, Some(past)] {
            for private in [false, true] {
                read.extend(searched(g, p, q, as_of, private, 50));
                read.extend(pointed(g, p, q, as_of, private));
            }
        }
    }
    read
}

/// Every fact id `search` answers `p` now for the [`LEAK_QUERIES`], private ones with
/// `private`.
fn found_now(g: &mut Garden, p: Option<&str>, private: bool) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for q in LEAK_QUERIES {
        found.extend(searched(g, p, q, None, private, 50));
    }
    found
}

/// The ids of [`NAMED`] that `viewer` sees.
fn seen(store: &Store, viewer: &Viewer) -> BTreeSet<String> {
    NAMED
        .into_iter()
        .filter(|f| store.visible(&FactId((*f).into()), viewer).unwrap())
        .map(String::from)
        .collect()
}

#[test]
fn no_search_or_pointers_made_for_a_person_returns_a_fact_they_cannot_see_or_a_record() {
    let mut g = leak_garden();
    for p in VIEWERS {
        let viewer = person(p);
        for id in read_by(&mut g, Some(p), &LEAK_QUERIES, PAST) {
            assert!(!id.starts_with("seed:"), "{p}: {id}");
            let visible = g.store().visible(&FactId(id.clone()), &viewer).unwrap();
            assert!(visible, "{p}: {id}");
        }
    }
}

#[test]
fn a_person_search_finds_every_fact_they_see_and_nothing_else() {
    let mut g = leak_garden();
    for p in VIEWERS {
        let seen = seen(g.store(), &person(p));
        for private in [false, true] {
            assert_eq!(
                found_now(&mut g, Some(p), private),
                seen,
                "{p}, private {private}"
            );
        }
    }
}

#[test]
fn the_owner_search_finds_every_fact_the_passage_and_the_record_private_ones_only_when_asked() {
    let mut g = leak_garden();
    let admin = g
        .garden_search(
            &c7::SearchRequest {
                q: ADMIN_FACT.into(),
                k: Some(50),
                as_of: None,
                private: None,
                no_miss: Some(true),
                view: None,
            },
            LEAK_NOW,
        )
        .unwrap()
        .response
        .facts
        .into_iter()
        .find(|f| f.fact == ADMIN_FACT)
        .unwrap()
        .fact_id
        .unwrap();
    let mut all = seen(g.store(), &Viewer::Owner);
    all.remove("secret");
    all.extend([admin, "seed:1".to_owned(), "seed:2".to_owned()]);
    assert_eq!(found_now(&mut g, None, true), all);
    all.remove("private");
    assert_eq!(found_now(&mut g, None, false), all);
}

#[test]
fn a_person_search_for_one_result_returns_their_best_visible_match_not_nothing() {
    let mut g = leak_garden();
    let q = "Alice moves to Porto";
    assert_eq!(searched(&mut g, None, q, None, false, 1), ["both"]);
    let bob = searched(&mut g, Some("p-bob"), q, None, false, 1);
    assert_eq!(bob.len(), 1, "{bob:?}");
    assert!(
        seen(g.store(), &person("p-bob")).contains(&bob[0]),
        "{bob:?}"
    );

    let lexical_side = Searcher::new(g.store(), None, &NoReranker);
    let top = |viewer: Viewer| {
        let p = SearchParams {
            k: 1,
            viewer,
            ..SearchParams::at(LEAK_NOW)
        };
        let hits = lexical_side.search(q, &p).unwrap();
        hits.into_iter().map(|h| h.id).collect::<Vec<_>>()
    };
    assert_eq!(top(Viewer::Owner), [Indexed::Fact(FactId("both".into()))]);
    let bob = top(person("p-bob"));
    assert_eq!(bob.len(), 1, "{bob:?}");
    let Indexed::Fact(id) = &bob[0] else {
        panic!("a record for Bob: {bob:?}");
    };
    assert!(g.store().visible(id, &person("p-bob")).unwrap(), "{id:?}");
}

#[test]
fn a_person_dense_search_over_the_resident_matrix_scores_only_the_facts_they_see() {
    let g = leak_garden();
    let e = leak_embedder();
    let matrix = Matrix::new();
    matrix.rebuild(g.store(), e.model_id(), LEAK_NOW).unwrap();
    let embedder: &dyn Embedder = &e;
    let resident = Searcher::new(g.store(), Some(embedder), &NoReranker).with_matrix(&matrix);
    let stored = Searcher::new(g.store(), Some(embedder), &NoReranker);
    let dense_top = |viewer: Viewer| {
        let p = SearchParams {
            k: 1,
            lexical_weight: 0.0,
            viewer,
            ..SearchParams::at(LEAK_NOW)
        };
        let hits = resident.search("Alice moves to Porto", &p).unwrap();
        hits.into_iter().map(|h| h.id).collect::<Vec<_>>()
    };
    assert_eq!(
        dense_top(Viewer::Owner),
        [Indexed::Fact(FactId("both".into()))]
    );
    let bob = dense_top(person("p-bob"));
    assert_eq!(bob.len(), 1, "{bob:?}");
    let Indexed::Fact(id) = &bob[0] else {
        panic!("a record for Bob: {bob:?}");
    };
    assert!(g.store().visible(id, &person("p-bob")).unwrap(), "{id:?}");

    for p in VIEWERS {
        let seen = seen(g.store(), &person(p));
        for private in [false, true] {
            let params = SearchParams {
                include_private: private,
                viewer: person(p),
                ..SearchParams::at(LEAK_NOW)
            };
            for q in LEAK_QUERIES {
                let dense = resident.candidates(q, &params).unwrap().dense;
                assert_eq!(
                    dense,
                    stored.candidates(q, &params).unwrap().dense,
                    "{p} {q}"
                );
                let ids: BTreeSet<String> = dense.into_iter().map(|(id, _)| id.0).collect();
                assert_eq!(ids, seen, "{p} {q}");
            }
        }
    }
}

/// Every C7 method but `search` and `pointers`, each with an input it decodes.
fn owner_only_methods() -> [(&'static str, Value); 21] {
    [
        (
            "propose",
            json!({"fact": "Bob sails on weekends", "entity": "Bob", "source_ref": "msg:9"}),
        ),
        ("digest", json!({})),
        ("resolve", json!({"proposal_id": "p-1", "action": "reject"})),
        ("health", json!({})),
        ("seedbed_take", json!({})),
        ("seedbed_done", json!({"items": [{"ref": "seed:1"}]})),
        ("forget", json!({"refs": ["seed:1"], "provenance": "s1-t1"})),
        ("forget_take", json!({})),
        ("forget_done", json!({"ids": [1]})),
        ("places_search", json!({})),
        ("places_write", json!({"places": []})),
        (
            "places_verdict",
            json!({"place": "Sample Cafe", "verdict": 1, "said_at": 1.0, "source_ref": "chat:1"}),
        ),
        (
            "places_profile",
            json!({"key": "currency", "value": "EUR", "source_ref": "chat:1", "set_at": 1.0}),
        ),
        ("reconcile_take", json!({})),
        (
            "reconcile_done",
            json!({"judge": "judge-model", "items": []}),
        ),
        ("reconcile_review", json!({})),
        ("reconcile_undo", json!({"change_id": 1})),
        ("merge_take", json!({})),
        ("merge_done", json!({"judge": "judge-model", "items": []})),
        ("merge_review", json!({})),
        ("merge_undo", json!({"merge_id": 1})),
    ]
}

/// The message of the daemon's answer to a body its method does not decode.
const UNDECODED: &str = "body is not the method input";

#[test]
fn every_other_method_refuses_a_view_as_invalid_request_and_writes_nothing() {
    let scratch = Scratch::new();
    let garden = lexical(Store::open(&scratch.store()).unwrap());
    let uid = rustix::process::geteuid().as_raw();
    let wake = Arc::new(Wake::default());
    let mut server = Server::new(garden, uid, TIMEOUT, wake, SystemClock);
    let watcher = Store::open(&scratch.store()).unwrap();
    let before = watcher.revision().unwrap().0;
    let answer = |server: &mut Server, method: &str, body: &Value| {
        let sent = request(&format!("/v1/{method}"), body.to_string().as_bytes());
        let (status, out) = served(server, &sent);
        (status, serde_json::from_slice::<c7::Error>(&out).ok())
    };
    for (method, body) in owner_only_methods() {
        let mut viewed = body;
        viewed["view"] = json!({"person": "p-bob"});
        let (status, error) = answer(&mut server, method, &viewed);
        let error = error.unwrap_or_else(|| panic!("{method}: answered {status}"));
        assert_eq!(
            (status, error.code, error.message.as_str()),
            (400, c7::ErrorCode::InvalidRequest, UNDECODED),
            "{method}"
        );
    }
    assert_eq!(watcher.revision().unwrap().0, before, "nothing was written");
    for (method, body) in owner_only_methods() {
        let (status, error) = answer(&mut server, method, &body);
        let message = error.map(|e| e.message);
        assert_ne!(message.as_deref(), Some(UNDECODED), "{method}: {status}");
    }
}

/// What the judge applies at [`LINKED_AT`] on its verdict `relation` of the fact `new` of
/// [`links_garden`], queued with the one hint `hint`.
fn judged(
    g: &mut Garden,
    new: &str,
    hint: &str,
    relation: c7::ReconcileRelation,
) -> c7::ReconcileOutcome {
    assert_eq!(judge_hints(g, new, LINKED_AT), [hint]);
    let req = c7::ReconcileDoneRequest {
        judge: "scripted judge-v1".into(),
        items: vec![c7::ReconcileJudged {
            fact_id: new.into(),
            verdicts: vec![c7::ReconcileVerdict {
                hint: hint.into(),
                relation,
                note: Some("one statement".into()),
            }],
        }],
        stats: None,
    };
    let done = g.garden_reconcile_done(&req, LINKED_AT).unwrap();
    assert!(done.failed.is_none(), "{:?}", done.failed);
    done.items[0].outcomes[0].clone()
}

/// The current version of what the fact version `id` says: itself, or the copy a merge wrote.
fn version(store: &Store, id: &str) -> String {
    let f = store.fact(&FactId(id.into())).unwrap().unwrap();
    f.superseded_by.map_or_else(|| id.to_owned(), |c| c.0)
}

/// The ids of the fact versions `id` is linked to.
fn linked(store: &Store, id: &str) -> Vec<String> {
    let links = store.links(&FactId(id.into())).unwrap();
    links.into_iter().map(|l| l.other.0).collect()
}

#[test]
fn a_duplicate_verdict_across_visibility_links_the_facts_and_its_undo_removes_the_link() {
    let mut g = links_garden();
    let duplicate = c7::ReconcileRelation::Duplicate;
    let outcome = judged(&mut g, "boat-owner", "boat-group", duplicate);
    assert_eq!(outcome.applied, c7::ReconcileApplied::NotApplied);
    assert!(current(g.store(), "boat-owner"));
    assert!(current(g.store(), "boat-group"));
    assert_eq!(
        g.store().links(&FactId("boat-owner".into())).unwrap(),
        [link("boat-group", LinkReason::Duplicate, LINKED_AT)]
    );
    assert_eq!(linked(g.store(), "boat-group"), ["boat-owner"]);
    assert_eq!(seen_by(g.store(), "boat-group"), ["p-alice", "p-bob"]);
    assert_eq!(seen_by(g.store(), "boat-owner"), [] as [&str; 0]);

    let undo = c7::ReconcileUndoRequest {
        change_id: outcome.change_id.unwrap(),
    };
    let undone = g
        .garden_reconcile_undo(&undo, LINKED_AT + 1)
        .unwrap()
        .change;
    assert_eq!(undone.state, c7::ChangeState::Undone);
    assert_eq!(g.store().links(&FactId("boat-owner".into())).unwrap(), []);
    assert_eq!(g.store().links(&FactId("boat-group".into())).unwrap(), []);
    assert!(current(g.store(), "boat-owner"));
    assert!(current(g.store(), "boat-group"));
}

#[test]
fn a_supersede_verdict_across_visibility_retracts_nothing_and_links_the_facts() {
    let mut g = links_garden();
    let supersedes = c7::ReconcileRelation::Supersedes;
    let outcome = judged(&mut g, "bike-owner", "bike-group", supersedes);
    assert_eq!(outcome.applied, c7::ReconcileApplied::NotApplied);
    assert!(outcome.change_id.is_some());
    assert!(current(g.store(), "bike-owner"));
    assert!(current(g.store(), "bike-group"));
    assert_eq!(
        g.store().links(&FactId("bike-group".into())).unwrap(),
        [link("bike-owner", LinkReason::Supersedes, LINKED_AT)]
    );
    assert_eq!(seen_by(g.store(), "bike-group"), ["p-alice", "p-bob"]);
    assert_eq!(seen_by(g.store(), "bike-owner"), [] as [&str; 0]);
}

#[test]
fn a_duplicate_verdict_on_two_facts_of_one_group_keeps_one_with_the_sources_of_both() {
    let mut g = links_garden();
    let duplicate = c7::ReconcileRelation::Duplicate;
    let outcome = judged(&mut g, "tent-again", "tent-group", duplicate);
    assert_eq!(outcome.applied, c7::ReconcileApplied::Merged);
    assert!(!current(g.store(), "tent-again"));
    assert!(current(g.store(), "tent-group"));
    let (group, kept) = (space("group"), FactId("tent-group".into()));
    assert_eq!(
        g.store().sources(&kept).unwrap(),
        [
            posted("msg:tent-group", &group, POSTED),
            posted("msg:tent-again", &group, POSTED + 3_600),
        ]
    );
    assert_eq!(seen_by(g.store(), "tent-group"), ["p-alice", "p-bob"]);
    assert_eq!(g.store().links(&kept).unwrap(), []);
}

/// Proposes the text of `kite-group` of [`links_garden`] from the owner at [`LINKED_AT`]; the
/// fact written.
fn propose_kite(g: &mut Garden) -> String {
    let said = cand_of("Kite", c7::EntityKind::Item, "The kite is yellow", 41);
    let outcomes = bulk_import(g, std::slice::from_ref(&said), LINKED_AT);
    assert_eq!(
        outcomes[0].status,
        c7::ProposalStatus::Accepted,
        "{outcomes:?}"
    );
    outcomes[0].fact_id.clone().unwrap()
}

#[test]
fn proposing_a_group_fact_from_an_owner_only_source_writes_a_linked_fact_not_a_proof() {
    let mut g = links_garden();
    let kite = FactId("kite-group".into());
    let new = propose_kite(&mut g);
    assert_eq!(
        g.store().links(&kite).unwrap(),
        [link(&new, LinkReason::Duplicate, LINKED_AT + 1)]
    );
    assert_eq!(proof_count(g.store(), &kite).unwrap(), 1);
    assert!(current(g.store(), "kite-group"));
    assert!(current(g.store(), &new));
    assert_eq!(seen_by(g.store(), "kite-group"), ["p-alice", "p-bob"]);
    assert_eq!(seen_by(g.store(), &new), [] as [&str; 0]);
}

/// The facts of Dana and Dee in [`links_garden`].
const DANA_AND_DEE: [&str; 5] = [
    "dana-city",
    "dana-chess",
    "dee-city",
    "dee-sings",
    "dee-reads",
];

/// Merges Dana and Dee of [`links_garden`] at [`LINKED_AT`] as the night's judge does.
fn merge_dana_and_dee(g: &mut Garden) {
    let req = c7::MergeDoneRequest {
        judge: "scripted merge-v1".into(),
        items: vec![c7::MergeJudged {
            a: "p-dana".into(),
            b: "p-dee".into(),
            decision: c7::MergeDecision::Same,
            reason: "one person under two names".into(),
        }],
    };
    let done = g.garden_merge_done(&req, LINKED_AT).unwrap();
    assert!(done.failed.is_none(), "{:?}", done.failed);
    let item = &done.items[0];
    assert_eq!(item.outcome, c7::MergeOutcome::Merged, "{:?}", item.why);
    assert!(item.superseded.is_empty(), "{:?}", item.superseded);
}

#[test]
fn an_entity_merge_links_clashing_facts_of_different_visibility_and_moves_facts_as_seen() {
    let mut g = links_garden();
    let before: Vec<_> = DANA_AND_DEE
        .into_iter()
        .map(|f| {
            let sources = g.store().sources(&FactId(f.into())).unwrap();
            (sources, seen_by(g.store(), f))
        })
        .collect();
    merge_dana_and_dee(&mut g);
    for (f, (sources, seen)) in DANA_AND_DEE.into_iter().zip(before) {
        let now = version(g.store(), f);
        assert!(current(g.store(), &now), "{f}: {now}");
        assert_eq!(
            g.store().sources(&FactId(now.clone())).unwrap(),
            sources,
            "{f}"
        );
        assert_eq!(seen_by(g.store(), &now), seen, "{f}");
    }
    let (dana, dee) = (
        version(g.store(), "dana-city"),
        version(g.store(), "dee-city"),
    );
    assert_eq!(linked(g.store(), &dee), std::slice::from_ref(&dana));
    assert_eq!(seen_by(g.store(), &dana), ["p-alice", "p-bob"]);
    assert_eq!(seen_by(g.store(), &dee), [] as [&str; 0]);
}

/// Queries that between them match every fact of [`links_garden`] by text.
const LINK_QUERIES: [&str; 9] = [
    "The sailboat is moored in Porto",
    "The bicycle is red",
    "The tent sleeps four",
    "The kite is yellow",
    "Dana lives in Porto",
    "Dana plays chess",
    "Dee lives in Lisbon",
    "Dee sings in a choir",
    "Dee reads poetry",
];

/// The people of the read leak test on [`links_garden`], one the garden does not know among
/// them.
const LINK_VIEWERS: [&str; 6] = ["p-alice", "p-bob", "p-carol", "p-dana", "p-dee", "p-nobody"];

#[test]
fn after_links_a_merged_duplicate_and_an_entity_merge_no_person_reads_a_fact_they_cannot_see() {
    let mut g = links_garden();
    let (duplicate, supersedes) = (
        c7::ReconcileRelation::Duplicate,
        c7::ReconcileRelation::Supersedes,
    );
    judged(&mut g, "boat-owner", "boat-group", duplicate);
    judged(&mut g, "bike-owner", "bike-group", supersedes);
    judged(&mut g, "tent-again", "tent-group", duplicate);
    let kite = propose_kite(&mut g);
    merge_dana_and_dee(&mut g);
    for p in LINK_VIEWERS {
        let viewer = person(p);
        for id in read_by(&mut g, Some(p), &LINK_QUERIES, POSTED) {
            assert!(!id.starts_with("seed:"), "{p}: {id}");
            let visible = g.store().visible(&FactId(id.clone()), &viewer).unwrap();
            assert!(visible, "{p}: {id}");
        }
    }
    let bob = read_by(&mut g, Some("p-bob"), &LINK_QUERIES, POSTED);
    for f in ["boat-group", "bike-group", "tent-group", "kite-group"] {
        assert!(bob.contains(f), "{f}: {bob:?}");
    }
    assert!(!bob.contains(&kite), "{bob:?}");
    let carol = read_by(&mut g, Some("p-carol"), &LINK_QUERIES, POSTED);
    assert!(
        carol.contains(&version(g.store(), "dee-sings")),
        "{carol:?}"
    );
}
