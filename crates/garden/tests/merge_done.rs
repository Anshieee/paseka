//! The night's entity merges through the C7 API: `merge_take` offers candidate pairs with both
//! sides, `merge_done` merges, records, settles clashing facts by the supersede rule, refuses and
//! answers stale pairs; a page of pairs with long facts stays under the night client's body
//! limit. All people and facts are fictional.

#![allow(missing_docs, clippy::unwrap_used)]

mod support;

use std::collections::HashSet;

use paseka_garden::api::{ApiError, Garden, MAX_MERGE_ITEM_BYTES};
use paseka_garden::merge::{CandidateOptions, candidates};
use paseka_garden::model::{EntityId, EntityKind, Fact, FactId, Sensitivity, SourceKind};
use paseka_garden::store::{MergeOrigin, MergeRecord, MergeVerdict, Sameness};
use paseka_garden::wire::c7;
use support::{
    OWNER_ALIASES, OWNER_NAME, attributed, entity, entity_id, fact, lexical_garden, owner_garden,
    unresolved_garden,
};

const T: i64 = 1_800_000_000;
const NOW: i64 = T + 1_000;
const UNDO: i64 = NOW + 100;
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
