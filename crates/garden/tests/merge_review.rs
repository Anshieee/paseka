//! The owner's view of the entity merges through the C7 API: `merge_review` lists them newest
//! first and pages them, `merge_undo` reverses one and refuses what it cannot reverse. All
//! people and facts are fictional.

#![allow(missing_docs, clippy::unwrap_used, clippy::cast_precision_loss)]

mod support;

use paseka_garden::api::{ApiError, Garden};
use paseka_garden::store::MergeOrigin;
use paseka_garden::wire::c7;
use support::{entity_id, fact, lexical_garden, merge_party};

const T: i64 = 1_800_000_000;
const PASS: i64 = T + 100;
const NIGHT: i64 = T + 1_000;
const UNDO: i64 = NIGHT + 100;
const JUDGE: &str = "scripted merge-v1";

/// Mikhail Holm merged into Misha Holm by `pass`, then Sasha into Alexander Kern by the night's
/// judge.
fn merged() -> Garden {
    let mut g = lexical_garden(
        &[
            ("p-alex", "Alexander Kern"),
            ("p-sasha", "Sasha"),
            ("p-misha", "Misha Holm"),
            ("p-mikhail", "Mikhail Holm"),
        ],
        &[
            fact("f-mill", "p-alex", "Works at the mill.", T + 10, T + 10),
            fact("f-boat", "p-alex", "Owns a small boat.", T + 20, T + 20),
            fact("f-cello", "p-sasha", "Plays the cello.", T + 30, T + 30),
            fact("f-kite", "p-mikhail", "Flies kites.", T + 40, T + 40),
        ],
    );
    g.store_mut()
        .merge_entities(
            &entity_id("p-mikhail"),
            &entity_id("p-misha"),
            &MergeOrigin::new("pass"),
            PASS,
        )
        .unwrap();
    let request = c7::MergeDoneRequest {
        judge: JUDGE.into(),
        items: vec![c7::MergeJudged {
            a: "p-sasha".into(),
            b: "p-alex".into(),
            decision: c7::MergeDecision::Same,
            reason: "Sasha is short for Alexander".into(),
            into_kind: None,
        }],
    };
    let done = g.garden_merge_done(&request, NIGHT).unwrap();
    assert!(done.failed.is_none(), "{:?}", done.failed);
    assert_eq!(done.items[0].outcome, c7::MergeOutcome::Merged);
    g
}

fn review(g: &Garden, limit: Option<u64>, before: Option<u64>) -> c7::MergeReviewResponse {
    g.garden_merge_review(&c7::MergeReviewRequest { limit, before })
        .unwrap()
}

fn found(g: &Garden, name: &str) -> Vec<String> {
    g.store()
        .find_entities(name)
        .unwrap()
        .into_iter()
        .map(|e| e.id.0)
        .collect()
}

#[test]
fn review_lists_both_merges_newest_first_with_their_parties_and_origin() {
    let g = merged();
    let page = review(&g, None, None);
    assert_eq!(page.next, None);
    assert_eq!(
        page.merges,
        [
            c7::MergeChange {
                merge_id: 2,
                at: NIGHT as f64,
                kind: c7::EntityKind::Person,
                into_kind: None,
                from: merge_party("p-sasha", "Sasha"),
                into: merge_party("p-alex", "Alexander Kern"),
                by: "night".into(),
                judge: Some(JUDGE.into()),
                reason: Some("Sasha is short for Alexander".into()),
                state: c7::MergeState::Applied,
                undone_at: None,
            },
            c7::MergeChange {
                merge_id: 1,
                at: PASS as f64,
                kind: c7::EntityKind::Person,
                into_kind: None,
                from: merge_party("p-mikhail", "Mikhail Holm"),
                into: merge_party("p-misha", "Misha Holm"),
                by: "pass".into(),
                judge: None,
                reason: None,
                state: c7::MergeState::Applied,
                undone_at: None,
            },
        ]
    );
}

#[test]
fn review_pages_one_merge_at_a_time_by_next_and_before() {
    let g = merged();
    let page = |before| {
        let answer = review(&g, Some(1), before);
        let ids: Vec<u64> = answer.merges.iter().map(|m| m.merge_id).collect();
        (ids, answer.next)
    };
    assert_eq!(page(None), (vec![2], Some(2)));
    assert_eq!(page(Some(2)), (vec![1], None));
}

#[test]
fn undo_restores_the_merged_away_entity_and_review_shows_it_undone() {
    let mut g = merged();
    assert_eq!(found(&g, "Sasha"), ["p-alex"]);
    let answer = g
        .garden_merge_undo(&c7::MergeUndoRequest { merge_id: 2 }, UNDO)
        .unwrap();
    assert_eq!(answer.change.state, c7::MergeState::Undone);
    assert_eq!(answer.change.undone_at, Some(UNDO as f64));
    assert_eq!(answer.change.from, merge_party("p-sasha", "Sasha"));

    assert_eq!(found(&g, "Sasha"), ["p-sasha"]);
    let facts: Vec<String> = g
        .store()
        .facts_of(&entity_id("p-sasha"), UNDO, UNDO)
        .unwrap()
        .into_iter()
        .map(|f| f.text)
        .collect();
    assert_eq!(facts, ["Plays the cello."]);

    let page = review(&g, None, None);
    assert_eq!(page.merges[0], answer.change);
    assert_eq!(page.merges[1].state, c7::MergeState::Applied);
}

#[test]
fn a_second_undo_and_an_unknown_merge_are_refused_and_change_nothing() {
    let mut g = merged();
    g.garden_merge_undo(&c7::MergeUndoRequest { merge_id: 2 }, UNDO)
        .unwrap();
    let before = review(&g, None, None);

    let again = g.garden_merge_undo(&c7::MergeUndoRequest { merge_id: 2 }, UNDO + 10);
    assert!(matches!(again, Err(ApiError::Invalid(_))), "{again:?}");
    let unknown = g.garden_merge_undo(&c7::MergeUndoRequest { merge_id: 99 }, UNDO + 10);
    assert!(matches!(unknown, Err(ApiError::Unknown(_))), "{unknown:?}");

    assert_eq!(review(&g, None, None), before);
    assert_eq!(found(&g, "Sasha"), ["p-sasha"]);
    assert_eq!(found(&g, "Alexander Kern"), ["p-alex"]);
}

#[test]
fn an_undone_pair_is_not_offered_by_merge_take_again() {
    let mut g = merged();
    g.garden_merge_undo(&c7::MergeUndoRequest { merge_id: 2 }, UNDO)
        .unwrap();
    let offered: Vec<(String, String)> = g
        .garden_merge_take(&c7::MergeTakeRequest { limit: None }, UNDO + 10)
        .unwrap()
        .items
        .into_iter()
        .map(|i| (i.a.entity, i.b.entity))
        .collect();
    assert!(
        !offered.contains(&("p-alex".to_owned(), "p-sasha".to_owned())),
        "{offered:?}"
    );
}
