//! The night's entity merges through the C7 API: `merge_take` offers candidate pairs with both
//! sides, `merge_done` merges, records, settles clashing facts by the supersede rule, refuses and
//! answers stale pairs; a pair of two kinds merges into the kind the judge names, is undone and
//! taken by a rebuilt garden, or is refused; a page of pairs with long facts stays under the night
//! client's body limit. All people and facts are fictional.

#![allow(missing_docs, clippy::unwrap_used)]

mod support;

use std::collections::HashSet;

use paseka_garden::api::{ApiError, Garden, MAX_MERGE_ITEM_BYTES};
use paseka_garden::decisions::DecisionKind;
use paseka_garden::merge::{CandidateOptions, candidates};
use paseka_garden::model::{
    Entity, EntityId, EntityKind, Fact, FactId, Sensitivity, Source, SourceKind,
};
use paseka_garden::store::{MergeOrigin, MergeRecord, MergeVerdict, Sameness};
use paseka_garden::wire::c7;
use support::{
    OWNER_ALIASES, OWNER_NAME, all_rows, apply, attributed, entity, entity_id, fact,
    lexical_garden, owner_garden, place, preference, searched, unresolved_garden, visit_with,
};

const T: i64 = 1_800_000_000;
const NOW: i64 = T + 1_000;
const UNDO: i64 = NOW + 100;
/// When a rebuilt garden takes the old journal.
const APPLIED: i64 = UNDO + 100;
const JUDGE: &str = "scripted merge-v1";
/// Facts of each person of [`crowd`].
const CROWD_FACTS: usize = 200;

fn take(g: &Garden) -> Vec<c7::MergeItem> {
    g.garden_merge_take(&c7::MergeTakeRequest { limit: None }, NOW)
        .unwrap()
        .items
}

fn ids(items: &[c7::MergeItem]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|i| (i.a.entity.clone(), i.b.entity.clone()))
        .collect()
}

fn judged(a: &str, b: &str, decision: c7::MergeDecision) -> c7::MergeJudged {
    c7::MergeJudged {
        a: a.into(),
        b: b.into(),
        decision,
        reason: "scripted reason".into(),
        into_kind: None,
    }
}

/// The verdict that `a` and `b` are one entity of the kind `into_kind`.
fn same_into(a: &str, b: &str, into_kind: c7::EntityKind) -> c7::MergeJudged {
    c7::MergeJudged {
        into_kind: Some(into_kind),
        ..judged(a, b, c7::MergeDecision::Same)
    }
}

fn request(items: Vec<c7::MergeJudged>) -> c7::MergeDoneRequest {
    c7::MergeDoneRequest {
        judge: JUDGE.into(),
        items,
    }
}

fn done(g: &mut Garden, items: Vec<c7::MergeJudged>) -> Vec<c7::MergeDoneItem> {
    let answer = g.garden_merge_done(&request(items), NOW).unwrap();
    assert!(answer.failed.is_none(), "{:?}", answer.failed);
    answer.items
}

fn live(g: &Garden, key: &str) -> bool {
    g.store().survivor(&entity_id(key)).unwrap().unwrap().id == entity_id(key)
}

fn current(g: &Garden, key: &str) -> Option<Fact> {
    g.store()
        .fact(&FactId(key.into()))
        .unwrap()
        .filter(|f| f.superseded_at.is_none())
}

/// Alexander Kern with two facts and a secret, Sasha with one, Alexander Tamm with none, and
/// Misha and Mikhail Holm, a pair already judged.
fn people() -> Garden {
    let mut g = lexical_garden(
        &[
            ("p-alex", "Alexander Kern"),
            ("p-sasha", "Sasha"),
            ("p-tamm", "Alexander Tamm"),
            ("p-misha", "Misha"),
            ("p-mikhail", "Mikhail Holm"),
        ],
        &[
            fact("f-mill", "p-alex", "Works at the mill.", T + 10, T + 10),
            fact("f-boat", "p-alex", "Owns a small boat.", T + 20, T + 20),
            Fact {
                sensitivity: Sensitivity::Secret {
                    vault_ref: "vault:entry-3".into(),
                },
                ..fact(
                    "f-code",
                    "p-alex",
                    "The gate code is kept in the vault.",
                    T,
                    T,
                )
            },
            fact("f-cello", "p-sasha", "Plays the cello.", T + 30, T + 30),
        ],
    );
    g.store_mut()
        .record_merge_verdict(&MergeVerdict {
            a: entity_id("p-mikhail"),
            b: entity_id("p-misha"),
            verdict: Sameness::Different,
            reason: None,
            judge: "owner".into(),
            prompt_version: None,
            by: "owner".into(),
            at: T,
            merge: None,
        })
        .unwrap();
    g
}

#[test]
fn take_offers_a_diminutive_pair_with_both_sides_but_no_namesake_or_judged_pair() {
    let g = people();
    let items = take(&g);
    assert_eq!(
        ids(&items),
        [
            ("p-alex".to_owned(), "p-sasha".to_owned()),
            ("p-sasha".to_owned(), "p-tamm".to_owned()),
        ]
    );
    let first = &items[0];
    assert_eq!(first.kind, c7::EntityKind::Person);
    assert_eq!(first.signals, [c7::MergeSignal::Diminutive]);
    assert_eq!(first.cosine, None);
    assert_eq!(first.a.name, "Alexander Kern");
    let facts = |side: &c7::MergeSide| -> Vec<String> {
        side.facts
            .iter()
            .map(|f| f.fact_id.clone().unwrap())
            .collect()
    };
    assert_eq!(facts(&first.a), ["f-boat", "f-mill"]);
    assert_eq!(facts(&first.b), ["f-cello"]);
}

#[test]
fn same_merges_into_the_entity_with_more_facts_and_is_not_offered_again() {
    let mut g = people();
    let answer = done(
        &mut g,
        vec![judged("p-sasha", "p-alex", c7::MergeDecision::Same)],
    );
    assert_eq!(answer.len(), 1);
    assert_eq!(answer[0].outcome, c7::MergeOutcome::Merged);
    assert_eq!(answer[0].into.as_deref(), Some("p-alex"));
    assert_eq!(answer[0].superseded, Vec::<String>::new());
    assert!(!live(&g, "p-sasha"));

    let merges = g.store().merges(None, 10).unwrap();
    assert_eq!(merges.len(), 1);
    assert_eq!(answer[0].merge_id, Some(merges[0].id.unsigned_abs()));
    assert_eq!(
        (merges[0].from.clone(), merges[0].into.clone()),
        (entity_id("p-sasha"), entity_id("p-alex"))
    );
    assert_eq!(merges[0].origin.by, "night");
    assert_eq!(merges[0].origin.judge.as_deref(), Some(JUDGE));
    assert_eq!(merges[0].origin.reason.as_deref(), Some("scripted reason"));
    let offered = ids(&take(&g));
    assert!(
        offered
            .iter()
            .all(|(a, b)| a != "p-sasha" && b != "p-sasha"),
        "{offered:?}"
    );
}

#[test]
fn same_keeps_the_owner_as_the_survivor_even_with_fewer_current_facts() {
    let mut g = owner_garden();
    let mut s = g.store_mut();
    s.upsert_entity(&entity("p-bob", EntityKind::Person, "Bob", &[]))
        .unwrap();
    s.insert_facts(&[
        fact("f-sail", "owner", "Sails on weekends.", T, T),
        fact("f-mill", "p-bob", "Works at the mill.", T + 10, T + 10),
        fact("f-boat", "p-bob", "Owns a small boat.", T + 20, T + 20),
    ])
    .unwrap();
    drop(s);
    let answer = done(
        &mut g,
        vec![judged("p-bob", "owner", c7::MergeDecision::Same)],
    );
    assert_eq!(answer[0].outcome, c7::MergeOutcome::Merged);
    assert_eq!(answer[0].into.as_deref(), Some("owner"));
    assert!(live(&g, "owner"));
    assert!(!live(&g, "p-bob"));
    let held: Vec<String> = g
        .store()
        .facts_of(&entity_id("owner"), NOW, NOW)
        .unwrap()
        .into_iter()
        .map(|f| f.text)
        .collect();
    assert_eq!(
        held,
        [
            "Sails on weekends.",
            "Works at the mill.",
            "Owns a small boat."
        ]
    );
    g.store_mut()
        .keep_owner(OWNER_NAME, &OWNER_ALIASES.map(String::from))
        .unwrap();
}

#[test]
fn different_and_unsure_are_recorded_and_not_offered_again() {
    let mut g = people();
    let answer = done(
        &mut g,
        vec![
            judged("p-alex", "p-sasha", c7::MergeDecision::Different),
            judged("p-tamm", "p-sasha", c7::MergeDecision::Unsure),
        ],
    );
    let outcomes: Vec<c7::MergeOutcome> = answer.iter().map(|i| i.outcome).collect();
    assert_eq!(
        outcomes,
        [c7::MergeOutcome::Recorded, c7::MergeOutcome::Recorded]
    );
    assert!(live(&g, "p-sasha") && live(&g, "p-alex") && live(&g, "p-tamm"));
    assert_eq!(
        g.store().merges(None, 10).unwrap(),
        Vec::<MergeRecord>::new()
    );
    assert_eq!(ids(&take(&g)), Vec::<(String, String)>::new());
}

/// Kern lives at one address, Sasha, said by an agent, at another over overlapping validity.
fn two_addresses() -> Garden {
    let mut said = attributed(
        "address",
        fact(
            "f-home-s",
            "p-sasha",
            "Lives at 9 Birch Road.",
            T + 50,
            T + 50,
        ),
    );
    said.provenance.kind = SourceKind::Agent;
    lexical_garden(
        &[("p-alex", "Alexander Kern"), ("p-sasha", "Sasha")],
        &[
            fact("f-mill", "p-alex", "Works at the mill.", T, T),
            attributed(
                "address",
                fact("f-home-a", "p-alex", "Lives at 3 Linden Lane.", T, T),
            ),
            said,
        ],
    )
}

#[test]
fn a_clashing_fact_is_superseded_by_rank_before_the_merge_and_can_be_undone() {
    let mut g = two_addresses();
    let answer = done(
        &mut g,
        vec![judged("p-alex", "p-sasha", c7::MergeDecision::Same)],
    );
    assert_eq!(answer[0].outcome, c7::MergeOutcome::Merged);
    assert_eq!(answer[0].into.as_deref(), Some("p-alex"));
    assert_eq!(answer[0].superseded, ["f-home-s"]);
    assert!(!live(&g, "p-sasha"));
    assert_eq!(current(&g, "f-home-s"), None);
    assert!(current(&g, "f-home-a").is_some());

    let changes = g
        .garden_reconcile_review(&c7::ReconcileReviewRequest {
            limit: None,
            before: None,
            entity: None,
            relation: None,
            open: None,
        })
        .unwrap()
        .changes;
    assert_eq!(changes.len(), 1);
    let change = &changes[0];
    assert_eq!(change.relation, c7::ReconcileRelation::Supersedes);
    assert_eq!(change.applied, c7::ReconcileApplied::Superseded);
    assert_eq!(change.state, c7::ChangeState::Applied);
    assert_eq!(change.new.fact_id, "f-home-a");
    assert_eq!(change.earlier.fact_id, "f-home-s");
    assert_eq!(change.judge, JUDGE);

    let undone = g
        .garden_reconcile_undo(
            &c7::ReconcileUndoRequest {
                change_id: change.change_id,
            },
            UNDO,
        )
        .unwrap()
        .change;
    assert_eq!(undone.state, c7::ChangeState::Undone);
    let restored = current(&g, &undone.restored.unwrap()).unwrap();
    assert_eq!(restored.text, "Lives at 9 Birch Road.");
    assert_eq!(restored.entity, entity_id("p-alex"));
}

#[test]
fn a_pair_still_clashing_after_the_retry_is_refused_with_its_retraction_kept() {
    let mut g = lexical_garden(
        &[("p-mikhail", "Mikhail Holm"), ("p-misha", "Misha")],
        &[
            fact("f-tea", "p-mikhail", "Drinks green tea.", T, T),
            attributed(
                "address",
                fact("f-flat", "p-mikhail", "Lives in a flat downtown.", T, T),
            ),
            Fact {
                valid_to: Some(T + 100),
                ..attributed(
                    "address",
                    fact("f-dorm", "p-misha", "Lived in the dorm.", T + 50, T + 50),
                )
            },
            attributed(
                "address",
                fact("f-house", "p-misha", "Lives in a house.", T + 100, T + 100),
            ),
        ],
    );
    let answer = done(
        &mut g,
        vec![judged("p-misha", "p-mikhail", c7::MergeDecision::Same)],
    );
    assert_eq!(answer[0].outcome, c7::MergeOutcome::Refused);
    assert_eq!(answer[0].superseded, ["f-flat"]);
    assert_eq!((answer[0].merge_id, answer[0].into.clone()), (None, None));
    assert!(
        answer[0]
            .why
            .as_deref()
            .unwrap()
            .contains("overlapping validity"),
        "{:?}",
        answer[0].why
    );
    assert!(live(&g, "p-misha") && live(&g, "p-mikhail"));
    assert_eq!(current(&g, "f-flat"), None);
    assert_eq!(
        g.store().merges(None, 10).unwrap(),
        Vec::<MergeRecord>::new()
    );
    assert_eq!(ids(&take(&g)), Vec::<(String, String)>::new());
}

#[test]
fn a_pair_with_an_entity_merged_away_is_stale_and_records_nothing() {
    let mut g = lexical_garden(
        &[
            ("p-alex", "Alexander Kern"),
            ("p-sasha", "Sasha"),
            ("p-shura", "Shura"),
        ],
        &[],
    );
    g.store_mut()
        .merge_entities(
            &entity_id("p-shura"),
            &entity_id("p-alex"),
            &MergeOrigin::new("owner"),
            T,
        )
        .unwrap();
    let answer = done(
        &mut g,
        vec![judged("p-shura", "p-sasha", c7::MergeDecision::Same)],
    );
    assert_eq!(answer[0].outcome, c7::MergeOutcome::Stale);
    assert_eq!(g.store().merges(None, 10).unwrap().len(), 1);
    assert_eq!(g.store().judged_pairs().unwrap(), HashSet::new());
    assert!(live(&g, "p-sasha"));
}

#[test]
fn an_unknown_entity_or_a_pair_of_two_kinds_refuses_the_whole_request() {
    let mut g = people();
    g.store_mut()
        .upsert_entity(&entity("pl-mill", EntityKind::Place, "Kern Mill", &[]))
        .unwrap();
    let before = g.store().judged_pairs().unwrap();

    let unknown = g.garden_merge_done(
        &request(vec![
            judged("p-alex", "p-sasha", c7::MergeDecision::Same),
            judged("p-alex", "p-nobody", c7::MergeDecision::Different),
        ]),
        NOW,
    );
    assert!(matches!(unknown, Err(ApiError::Unknown(_))), "{unknown:?}");

    let kinds = g.garden_merge_done(
        &request(vec![
            judged("p-alex", "p-sasha", c7::MergeDecision::Same),
            judged("p-alex", "pl-mill", c7::MergeDecision::Different),
        ]),
        NOW,
    );
    assert!(matches!(kinds, Err(ApiError::Invalid(_))), "{kinds:?}");

    assert!(live(&g, "p-sasha"));
    assert_eq!(
        g.store().merges(None, 10).unwrap(),
        Vec::<MergeRecord>::new()
    );
    assert_eq!(g.store().judged_pairs().unwrap(), before);
}

/// The entities of [`two_kinds`].
const TWO_KINDS: [&str; 4] = ["i-flat", "pl-house", "p-mira", "pr-1"];

/// The item Linden Flat (`i-flat`) with an alias and three facts, one with a vector; the place
/// Linden House (`pl-house`) with one; Mira (`p-mira`) with one, and her preference `pr-1` for
/// the item with one.
fn two_kinds() -> Garden {
    let mut g = lexical_garden(&[("p-mira", "Mira")], &[]);
    let mut s = g.store_mut();
    for e in [
        entity("i-flat", EntityKind::Item, "Linden Flat", &["The loft"]),
        entity("pl-house", EntityKind::Place, "Linden House", &[]),
        preference("p-mira", "i-flat", 0.5),
    ] {
        s.upsert_entity(&e).unwrap();
    }
    s.insert_facts(&[
        fact("f-boiler", "i-flat", "The boiler was replaced.", T, T),
        fact("f-keys", "i-flat", "Oskar holds the spare keys.", T, T),
        fact("f-lease", "i-flat", "The lease ends in spring.", T, T),
        fact("f-yard", "pl-house", "Has a shared yard.", T, T),
        fact("f-rain", "p-mira", "Likes rain.", T, T),
        fact("f-cake", "pr-1", "Orders the lemon cake there.", T, T),
    ])
    .unwrap();
    s.put_vector(&FactId("f-boiler".into()), "m", &[1.0, 0.0], T)
        .unwrap();
    drop(s);
    g
}

/// A current fact as compared across an undo and a rebuild: its text, its sources and whether it
/// has a vector.
type Held = (String, Vec<Source>, bool);

/// The entity `key` stands for and its current facts at `now` by text.
fn standing(g: &Garden, key: &str, now: i64) -> (Entity, Vec<Held>) {
    let store = g.store();
    let e = store.survivor(&entity_id(key)).unwrap().unwrap();
    let vectors: Vec<FactId> = store
        .vectors_of(&e.id, "m", now, now)
        .unwrap()
        .into_iter()
        .map(|(f, _)| f)
        .collect();
    let mut facts: Vec<Held> = store
        .facts_of(&e.id, now, now)
        .unwrap()
        .into_iter()
        .map(|f| {
            let sources = store.sources(&f.id).unwrap();
            (f.text, sources, vectors.contains(&f.id))
        })
        .collect();
    facts.sort_by_key(|f| f.0.clone());
    (e, facts)
}

/// The entity, its kind and the text of each fact C7 `search` finds for `q` at `now`.
fn hits(g: &mut Garden, q: &str, now: i64) -> Vec<(String, Option<c7::EntityKind>, String)> {
    searched(g, None, q, None, None, None, now)
        .into_iter()
        .map(|f| (f.entity, f.kind, f.fact))
        .collect()
}

/// Merges `from` of [`two_kinds`] into `into` of `into_kind`, finds the one fact of `from` that
/// `q` names under `into`, then undoes the merge and finds everything as before.
fn merges_and_comes_back(from: &str, into: &str, into_kind: c7::EntityKind, q: &str) {
    let mut g = two_kinds();
    let before = TWO_KINDS.map(|e| standing(&g, e, NOW));
    let hit = hits(&mut g, q, NOW);
    let [(entity, Some(kind), text)] = hit.as_slice() else {
        panic!("{hit:?}");
    };
    assert_eq!(entity, from);

    let item = done(&mut g, vec![same_into(from, into, into_kind)]).remove(0);
    assert_eq!(item.outcome, c7::MergeOutcome::Merged, "{:?}", item.why);
    assert_eq!(item.into.as_deref(), Some(into));
    assert!(!live(&g, from));
    assert_eq!(
        hits(&mut g, q, NOW),
        [(into.to_owned(), Some(into_kind), text.clone())]
    );
    let listed = g
        .garden_merge_review(&c7::MergeReviewRequest {
            limit: None,
            before: None,
        })
        .unwrap()
        .merges;
    assert_eq!(
        (listed[0].kind, listed[0].into_kind),
        (*kind, Some(into_kind))
    );

    let undo = c7::MergeUndoRequest {
        merge_id: item.merge_id.unwrap(),
    };
    let change = g.garden_merge_undo(&undo, UNDO).unwrap().change;
    assert_eq!(change.state, c7::MergeState::Undone);
    assert_eq!(TWO_KINDS.map(|e| standing(&g, e, UNDO)), before);
    assert_eq!(hits(&mut g, q, UNDO), hit);
}

#[test]
fn an_item_with_more_facts_merges_into_the_place_of_into_kind_and_comes_back_on_undo() {
    merges_and_comes_back("i-flat", "pl-house", c7::EntityKind::Place, "boiler");
}

#[test]
fn a_preference_merges_into_the_person_of_into_kind_and_comes_back_on_undo() {
    merges_and_comes_back("pr-1", "p-mira", c7::EntityKind::Person, "lemon");
}

#[test]
fn an_into_kind_of_neither_entity_or_that_ends_the_owner_refuses_the_whole_request() {
    let mut g = owner_garden();
    let mut s = g.store_mut();
    for e in [
        entity("p-bob", EntityKind::Person, "Bob", &[]),
        entity("p-carl", EntityKind::Person, "Carl", &[]),
        entity("i-boat", EntityKind::Item, "Boat", &[]),
        entity("pl-mill", EntityKind::Place, "Mill", &[]),
    ] {
        s.upsert_entity(&e).unwrap();
    }
    drop(s);
    let rows = all_rows(g.store());
    for refused in [
        same_into("i-boat", "pl-mill", c7::EntityKind::Person),
        same_into("p-bob", "p-carl", c7::EntityKind::Item),
        same_into("i-boat", "owner", c7::EntityKind::Item),
        same_into("owner", "i-boat", c7::EntityKind::Item),
    ] {
        let valid = same_into("i-boat", "pl-mill", c7::EntityKind::Place);
        let answer = g.garden_merge_done(&request(vec![valid, refused]), NOW);
        assert!(matches!(answer, Err(ApiError::Invalid(_))), "{answer:?}");
        assert_eq!(all_rows(g.store()), rows);
    }
}

#[test]
fn the_into_kind_of_a_pair_of_one_kind_leaves_the_survivor_to_the_fact_counts() {
    let mut g = people();
    let answer = done(
        &mut g,
        vec![same_into("p-sasha", "p-alex", c7::EntityKind::Person)],
    );
    assert_eq!(answer[0].outcome, c7::MergeOutcome::Merged);
    assert_eq!(answer[0].into.as_deref(), Some("p-alex"));
}

/// The rows of the store of `g` but the verdicts on pairs.
fn rows_but_verdicts(g: &Garden) -> Vec<String> {
    let mut rows = all_rows(g.store());
    rows.retain(|r| !r.starts_with("merge_verdicts:"));
    rows
}

#[test]
fn a_merge_that_breaks_a_reference_or_the_bed_is_refused_and_settles_no_clash() {
    let mut g = two_kinds();
    let mut s = g.store_mut();
    for e in [
        entity("p-oskar", EntityKind::Person, "Oskar", &[]),
        entity("pl-cafe", EntityKind::Place, "Cafe Lumen", &[]),
        entity("pl-pier", EntityKind::Place, "Old Pier", &[]),
        entity("i-tent", EntityKind::Item, "Tent", &[]),
        visit_with("pl-cafe", &["p-oskar"]),
    ] {
        s.upsert_entity(&e).unwrap();
    }
    let bakery = place(&mut s, "Sample Bakery", T);
    let kiosk = place(&mut s, "Sample Kiosk", T);
    s.merge_entities(
        &kiosk,
        &entity_id("pl-pier"),
        &MergeOrigin::new("owner"),
        T + 1,
    )
    .unwrap();
    let refusals = [
        ("p-mira", "holder p-mira"),
        ("p-oskar", "with p-oskar"),
        ("pl-cafe", "place pl-cafe"),
        (bakery.0.as_str(), "a place of the bed"),
        ("pl-pier", "a place of the bed"),
    ];
    for key in refusals.iter().map(|r| r.0).chain(["i-tent"]) {
        let home = fact(&format!("f-{key}"), key, "Is on Birch Road.", T, T);
        s.insert_fact(&attributed("address", home)).unwrap();
    }
    drop(s);

    let rows = rows_but_verdicts(&g);
    for (from, why) in refusals {
        let item = done(
            &mut g,
            vec![same_into(from, "i-tent", c7::EntityKind::Item)],
        )
        .remove(0);
        assert_eq!(item.outcome, c7::MergeOutcome::Refused, "{from}");
        assert!(item.why.as_deref().unwrap().contains(why), "{:?}", item.why);
        assert_eq!(item.superseded, Vec::<String>::new());
        assert_eq!(rows_but_verdicts(&g), rows, "{from}");
    }
}

/// [`two_kinds`] with an address of the item later than that of the place.
fn two_kinds_with_addresses() -> Garden {
    let mut g = two_kinds();
    let set =
        |id: &str, e: &str, text: &str, at: i64| attributed("address", fact(id, e, text, at, at));
    g.store_mut()
        .insert_facts(&[
            set("f-old", "pl-house", "Is on Mill Road.", T),
            set("f-new", "i-flat", "Is on Birch Road.", T + 50),
        ])
        .unwrap();
    g
}

#[test]
fn a_rebuilt_garden_takes_the_judges_merges_of_two_kinds_and_an_undo_once() {
    let (mut old, mut new) = (two_kinds_with_addresses(), two_kinds_with_addresses());
    let answer = done(
        &mut old,
        vec![
            same_into("i-flat", "pl-house", c7::EntityKind::Place),
            same_into("pr-1", "p-mira", c7::EntityKind::Person),
        ],
    );
    assert_eq!(answer[0].superseded, ["f-old"]);
    let undo = c7::MergeUndoRequest {
        merge_id: answer[1].merge_id.unwrap(),
    };
    old.garden_merge_undo(&undo, UNDO).unwrap();
    let kinds: Vec<DecisionKind> = old
        .store()
        .decisions()
        .unwrap()
        .into_iter()
        .map(|d| d.kind)
        .collect();
    assert_eq!(
        kinds,
        [
            DecisionKind::Merge,
            DecisionKind::Merge,
            DecisionKind::Unmerge
        ]
    );

    assert_eq!(
        apply(&mut new, &mut old, APPLIED),
        ["applied 3 present 0 pending 0 refused 0"]
    );
    assert!(!live(&new, "i-flat") && live(&new, "pr-1"));
    let read = APPLIED + 10;
    for key in TWO_KINDS {
        assert_eq!(standing(&new, key, read), standing(&old, key, read));
    }
    let merges = |g: &Garden| -> Vec<(EntityId, EntityId, MergeOrigin, bool)> {
        g.store()
            .merges(None, 10)
            .unwrap()
            .into_iter()
            .map(|r| (r.from, r.into, r.origin, r.undone_at.is_some()))
            .collect()
    };
    assert_eq!(merges(&new), merges(&old));

    let rows = all_rows(new.store());
    assert_eq!(
        apply(&mut new, &mut old, read),
        ["applied 0 present 3 pending 0 refused 0"]
    );
    assert_eq!(all_rows(new.store()), rows);
}

/// The night of the new garden merged the two items before the old decisions are applied.
#[test]
fn a_merge_of_an_item_that_already_stands_for_the_place_is_present() {
    let two_items = || {
        let mut g = two_kinds();
        g.store_mut()
            .upsert_entity(&entity("i-attic", EntityKind::Item, "Garret", &[]))
            .unwrap();
        g
    };
    let (mut old, mut new) = (two_items(), two_items());
    done(
        &mut old,
        vec![
            same_into("i-flat", "pl-house", c7::EntityKind::Place),
            same_into("i-attic", "pl-house", c7::EntityKind::Place),
        ],
    );
    new.store_mut()
        .merge_entities(
            &entity_id("i-attic"),
            &entity_id("i-flat"),
            &MergeOrigin::new("night"),
            NOW,
        )
        .unwrap();
    assert_eq!(
        apply(&mut new, &mut old, APPLIED),
        ["applied 1 present 1 pending 0 refused 0"]
    );
    assert_eq!(
        apply(&mut new, &mut old, APPLIED + 1),
        ["applied 0 present 2 pending 0 refused 0"]
    );
}

/// Fifteen people of one name, every two of them a pair (105 in all), each with
/// [`CROWD_FACTS`] facts of long text and quote, one a minute up to `T`.
fn crowd() -> Garden {
    let ids: Vec<String> = (0..15).map(|p| format!("p-crowd-{p:02}")).collect();
    let people: Vec<(&str, &str)> = ids
        .iter()
        .map(|id| (id.as_str(), "Halvard Brennick"))
        .collect();
    let words = "Walks the long harbour road at dawn with a lantern. ";
    let mut facts = Vec::new();
    for id in &ids {
        for n in 0..CROWD_FACTS {
            let at = T - i64::try_from((CROWD_FACTS - n) * 60).unwrap();
            let text = format!("{n} {}", words.repeat(30));
            let mut f = fact(&format!("{id}-f{n:03}"), id, &text, at, at);
            f.provenance.quote = Some(words.repeat(60));
            facts.push(f);
        }
    }
    unresolved_garden(&people, &facts)
}

#[test]
fn a_full_page_of_long_facts_stays_under_the_night_body_limit_with_the_newest_facts() {
    let g = crowd();
    let page = g
        .garden_merge_take(&c7::MergeTakeRequest { limit: Some(100) }, NOW)
        .unwrap();
    let bytes = serde_json::to_vec(&page).unwrap().len();
    assert!(bytes < 1024 * 1024, "{bytes} bytes");
    let offered = ids(&page.items);
    assert!((5..100).contains(&offered.len()), "{}", offered.len());
    let first: Vec<(String, String)> = (1..=offered.len())
        .map(|b| ("p-crowd-00".to_owned(), format!("p-crowd-{b:02}")))
        .collect();
    assert_eq!(offered, first, "the page ends early and skips no pair");
    for item in &page.items {
        assert!(serde_json::to_vec(item).unwrap().len() <= MAX_MERGE_ITEM_BYTES);
        let mut kept = Vec::new();
        for side in [&item.a, &item.b] {
            let facts: Vec<String> = side
                .facts
                .iter()
                .map(|f| f.fact_id.clone().unwrap())
                .collect();
            let newest: Vec<String> = (0..facts.len())
                .map(|k| format!("{}-f{:03}", side.entity, CROWD_FACTS - 1 - k))
                .collect();
            assert_eq!(facts, newest, "each side keeps its newest facts first");
            kept.push(facts.len());
        }
        assert!(kept[0] >= 10 && kept[0].abs_diff(kept[1]) <= 1, "{kept:?}");
    }
}

#[test]
fn a_pair_over_the_item_limit_without_facts_is_left_out_and_the_next_pair_is_offered() {
    let long = format!("Halvard Brennick {}", "Ab ".repeat(50_000));
    let g = unresolved_garden(
        &[
            ("p-halvard", "Halvard Brennick"),
            ("p-long", long.as_str()),
            ("p-ilse", "Ilse Varga"),
            ("p-varga", "Ilse Varga"),
        ],
        &[
            fact("f-nets", "p-halvard", "Mends nets.", T, T),
            fact("f-sails", "p-long", "Mends sails.", T, T),
        ],
    );
    let pairs: Vec<(EntityId, EntityId)> = candidates(g.store(), &CandidateOptions::new(20, NOW))
        .unwrap()
        .into_iter()
        .map(|c| (c.a, c.b))
        .collect();
    assert_eq!(
        pairs,
        [
            (entity_id("p-halvard"), entity_id("p-long")),
            (entity_id("p-ilse"), entity_id("p-varga")),
        ]
    );
    assert_eq!(
        ids(&take(&g)),
        [("p-ilse".to_owned(), "p-varga".to_owned())]
    );
}
