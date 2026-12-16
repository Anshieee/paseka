//! The edge through its public API: every decision and every resolution. All people, places and texts
//! are fictional.

#![allow(missing_docs, clippy::unwrap_used, clippy::cast_precision_loss)]

mod support;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

use paseka_garden::api::Garden;
use paseka_garden::edge::{Edge, EdgeConfig, EdgeError, HINT_WAIT, Hinted, Outcome, Rejection};
use paseka_garden::judge;
use paseka_garden::model::{EntityId, EntityKind, FactId, Sensitivity, SourceKind};
use paseka_garden::search::Basis;
use paseka_garden::store::{MergeOrigin, OWNER, Store};
use paseka_garden::wire::c7;
use support::{
    OWNER_ALIASES, OWNER_NAME, Scratch, address, bulk_import, cand, cand_of, entity, fact,
    lexical_garden, observed, owner_garden, people_store, seed_record,
};

fn accepted(o: &Outcome) -> FactId {
    match o {
        Outcome::Accepted { fact, .. } => fact.clone(),
        other => panic!("expected accepted, got {other:?}"),
    }
}

fn queued(o: &Outcome) -> (String, c7::DigestReason, Option<FactId>) {
    match o {
        Outcome::Queued {
            proposal,
            reason,
            conflicts_with,
        } => (proposal.clone(), *reason, conflicts_with.clone()),
        other => panic!("expected queued, got {other:?}"),
    }
}

fn current(store: &Store, now: i64) -> Vec<String> {
    let mut v: Vec<String> = store
        .facts_of(&EntityId("ada-example".into()), now, now)
        .unwrap()
        .into_iter()
        .map(|f| f.text)
        .collect();
    v.sort();
    v
}

#[test]
fn accepts_a_new_fact_with_provenance_and_creates_the_entity() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let o = edge
        .propose(&cand("Ada Example", "Ada Example likes green tea."), 100)
        .unwrap();
    let id = accepted(&o);
    assert_eq!(o.to_wire().status, c7::ProposalStatus::Accepted);
    let f = store.fact(&id).unwrap().unwrap();
    assert_eq!(f.provenance.kind, SourceKind::Owner);
    assert_eq!(f.provenance.source_ref, "msg:1");
    assert_eq!(
        (f.valid_from, f.recorded_at, f.expires_at),
        (100, 100, None)
    );
    let e = store.entity(&f.entity).unwrap().unwrap();
    assert_eq!(e.name, "Ada Example");
    assert_eq!(e.kind.as_str(), "person");
}

#[test]
fn equal_text_of_a_current_fact_is_a_duplicate() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let id = accepted(
        &edge
            .propose(&cand("Ada Example", "Ada likes tea."), 100)
            .unwrap(),
    );
    let o = edge
        .propose(&cand("ada-example", "  ADA likes   tea "), 200)
        .unwrap();
    assert_eq!(
        o,
        Outcome::Duplicate {
            proposal: "p2".into(),
            fact: id
        }
    );
    assert_eq!(current(&store, 300).len(), 1);
}

#[test]
fn a_weaker_source_contradicting_a_current_fact_goes_to_the_digest() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let old = accepted(
        &edge
            .propose(
                &address("Ada lives at 3 Old Road.", c7::SourceKind::Owner, 100.0),
                100,
            )
            .unwrap(),
    );
    let o = edge
        .propose(
            &address("Ada lives at 7 Sample Lane.", c7::SourceKind::Agent, 500.0),
            500,
        )
        .unwrap();
    let (pid, reason, with) = queued(&o);
    assert_eq!(reason, c7::DigestReason::Contradiction);
    assert_eq!(with, Some(old.clone()));
    let wire = o.to_wire();
    assert_eq!(wire.reason, Some(c7::ProposalReason::Contradiction));
    assert_eq!(wire.conflicts_with.as_deref(), Some(old.0.as_str()));

    let digest = edge.digest(10).unwrap();
    assert_eq!(digest.len(), 1);
    assert_eq!(digest[0].proposal_id, pid);
    assert_eq!(digest[0].candidate.fact, "Ada lives at 7 Sample Lane.");
    assert_eq!(
        digest[0].conflicting_fact.as_deref(),
        Some("Ada lives at 3 Old Road.")
    );
    assert_eq!(digest[0].queued_at, 500.0);
    assert_eq!(current(&store, 600), ["Ada lives at 3 Old Road."]);
}

fn texts_at(store: &Store, valid_at: i64, known_at: i64) -> Vec<String> {
    store
        .facts_of(&EntityId("ada-example".into()), valid_at, known_at)
        .unwrap()
        .into_iter()
        .map(|f| f.text)
        .collect()
}

#[test]
fn an_equal_source_with_an_older_overlapping_version_is_a_contradiction() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let old = accepted(
        &edge
            .propose(
                &address("Ada lives at 3 Old Road.", c7::SourceKind::Raw, 300.0),
                300,
            )
            .unwrap(),
    );
    let c = c7::ProposeRequest {
        valid_to: Some(400.0),
        ..address("Ada lives at 7 Sample Lane.", c7::SourceKind::Raw, 200.0)
    };
    let (_, reason, with) = queued(&edge.propose(&c, 400).unwrap());
    assert_eq!((reason, with), (c7::DigestReason::Contradiction, Some(old)));
}

#[test]
fn an_older_open_ended_version_fills_in_history_and_keeps_the_present() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    edge.propose(
        &address("Ada lives at 3 Old Road.", c7::SourceKind::Raw, 300.0),
        300,
    )
    .unwrap();
    let id = accepted(
        &edge
            .propose(
                &address("Ada lives at 7 Sample Lane.", c7::SourceKind::Raw, 200.0),
                400,
            )
            .unwrap(),
    );
    assert_eq!(store.fact(&id).unwrap().unwrap().valid_to, Some(300));
    assert_eq!(current(&store, 600), ["Ada lives at 3 Old Road."]);
    assert_eq!(texts_at(&store, 250, 600), ["Ada lives at 7 Sample Lane."]);
}

#[test]
fn a_seeded_candidate_starts_at_its_observed_at_not_at_the_records_write() {
    let mut store = Store::open_in_memory().unwrap();
    let said = observed(cand("Ada Example", "Ada sings in a choir."), 100);
    let seq = seed_record(&mut store, &said, 300);
    let answers = Edge::new(&mut store, EdgeConfig::default())
        .process_seed(seq, None, 400)
        .unwrap();
    let [answer] = answers.as_slice() else {
        panic!("{answers:?}");
    };
    assert_eq!(answer.status, c7::ProposalStatus::Accepted);
    let id = FactId(answer.fact_id.clone().unwrap());
    let fact = store.fact(&id).unwrap().unwrap();
    assert_eq!((fact.valid_from, fact.recorded_at), (100, 400));
}

/// Ada's addresses observed at `100` and `200`, both recorded in the seedbed at `300` and
/// processed at `400` in `order`; her versions of the address the garden then holds current.
fn dated_moves_processed_in(order: [usize; 2]) -> Vec<(String, i64, Option<i64>)> {
    let mut store = Store::open_in_memory().unwrap();
    let moves = [
        ("Ada lives at 3 Old Road.", 100),
        ("Ada lives at 7 Sample Lane.", 200),
    ];
    let seqs = moves.map(|(text, at)| {
        let said = observed(address(text, c7::SourceKind::Owner, 0.0), at);
        seed_record(&mut store, &said, 300)
    });
    for i in order {
        let answers = Edge::new(&mut store, EdgeConfig::default())
            .process_seed(seqs[i], None, 400)
            .unwrap();
        assert_eq!(
            answers[0].status,
            c7::ProposalStatus::Accepted,
            "{answers:?}"
        );
    }
    let mut kept: Vec<_> = store
        .history(&EntityId("ada-example".into()))
        .unwrap()
        .into_iter()
        .filter(|f| f.superseded_at.is_none())
        .map(|f| (f.text, f.valid_from, f.valid_to))
        .collect();
    kept.sort();
    kept
}

#[test]
fn dated_values_of_one_attribute_decided_in_one_night_leave_the_later_one_current() {
    let expected = [
        ("Ada lives at 3 Old Road.".to_owned(), 100, Some(200)),
        ("Ada lives at 7 Sample Lane.".to_owned(), 200, None),
    ];
    assert_eq!(
        dated_moves_processed_in([0, 1]),
        expected,
        "the earlier first"
    );
    assert_eq!(
        dated_moves_processed_in([1, 0]),
        expected,
        "the later first"
    );
}

/// A state of Ada's slot `slot` as the night proposes it (gardener v1.3, card `h_fe89537b`): raw
/// material observed at `at`.
fn slot_state(slot: &str, fact: &str, at: i64) -> c7::ProposeRequest {
    observed(
        c7::ProposeRequest {
            attribute: Some(slot.into()),
            source_kind: Some(c7::SourceKind::Raw),
            ..cand("Ada Example", fact)
        },
        at,
    )
}

#[test]
fn a_newer_state_of_a_slot_closes_the_older_one_and_leaves_another_slot_current() {
    for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0]] {
        let mut store = Store::open_in_memory().unwrap();
        let states = [
            slot_state("residence", "Ada lives in Turin.", 100),
            slot_state("study", "Ada writes her diploma in Turin.", 110),
            slot_state("residence", "Ada moved to Berlin.", 200),
        ];
        let mut edge = Edge::new(&mut store, EdgeConfig::default());
        for i in order {
            accepted(&edge.propose(&states[i], 300).unwrap());
        }
        assert_eq!(
            current(&store, 400),
            ["Ada moved to Berlin.", "Ada writes her diploma in Turin."],
            "{order:?}"
        );
        let mut then = texts_at(&store, 150, 400);
        then.sort();
        assert_eq!(
            then,
            ["Ada lives in Turin.", "Ada writes her diploma in Turin."],
            "{order:?}: the old state stays in history"
        );
    }
}

#[test]
fn a_weaker_source_cannot_rewrite_stronger_history() {
    // The owner's past address, a newer address from the internet, then raw material that
    // contradicts the owner's past while outranking the present.
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let owners = accepted(
        &edge
            .propose(
                &c7::ProposeRequest {
                    valid_to: Some(500.0),
                    ..address("Ada lives at 1 Old Road.", c7::SourceKind::Owner, 100.0)
                },
                100,
            )
            .unwrap(),
    );
    accepted(
        &edge
            .propose(
                &address("Ada lives at 2 New Road.", c7::SourceKind::Internet, 500.0),
                600,
            )
            .unwrap(),
    );
    let wrong = c7::ProposeRequest {
        valid_to: Some(400.0),
        ..address("Ada lives at 9 Wrong Road.", c7::SourceKind::Raw, 200.0)
    };
    let (_, reason, with) = queued(&edge.propose(&wrong, 700).unwrap());
    assert_eq!(
        (reason, with),
        (c7::DigestReason::Contradiction, Some(owners))
    );
    assert_eq!(texts_at(&store, 300, 800), ["Ada lives at 1 Old Road."]);
    assert_eq!(current(&store, 800), ["Ada lives at 2 New Road."]);
}

#[test]
fn past_history_that_overlaps_nothing_is_no_contradiction() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    accepted(
        &edge
            .propose(
                &address("Ada lives at 3 Old Road.", c7::SourceKind::Owner, 500.0),
                500,
            )
            .unwrap(),
    );
    let past = c7::ProposeRequest {
        valid_to: Some(100.0),
        ..address("Ada lived at 5 First Street.", c7::SourceKind::Owner, 10.0)
    };
    accepted(&edge.propose(&past, 600).unwrap());
    assert_eq!(edge.digest(10).unwrap().len(), 0);
    assert_eq!(texts_at(&store, 50, 700), ["Ada lived at 5 First Street."]);
    assert_eq!(current(&store, 700), ["Ada lives at 3 Old Road."]);
}

#[test]
fn equal_text_with_a_new_interval_is_an_update() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let first = accepted(
        &edge
            .propose(&cand("Ada Example", "Ada works at Sample Works."), 100)
            .unwrap(),
    );
    let ended = c7::ProposeRequest {
        valid_to: Some(500.0),
        ..cand("Ada Example", "Ada works at Sample Works.")
    };
    let id = accepted(&edge.propose(&ended, 400).unwrap());
    // Saying it again is a duplicate.
    assert!(matches!(
        edge.propose(&ended, 700).unwrap(),
        Outcome::Duplicate { .. }
    ));
    let f = store.fact(&id).unwrap().unwrap();
    assert_eq!((f.valid_from, f.valid_to), (100, Some(500)));
    assert_eq!(
        store.fact(&first).unwrap().unwrap().superseded_at,
        Some(400)
    );
    assert_eq!(current(&store, 300), ["Ada works at Sample Works."]);
    assert_eq!(current(&store, 600), Vec::<String>::new());
}

#[test]
fn low_confidence_wins_over_contradiction_and_keeps_the_conflict() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let old = accepted(
        &edge
            .propose(
                &address("Ada lives at 3 Old Road.", c7::SourceKind::Owner, 100.0),
                100,
            )
            .unwrap(),
    );
    let c = c7::ProposeRequest {
        confidence: Some(0.2),
        ..address("Ada lives at 7 Sample Lane.", c7::SourceKind::Agent, 500.0)
    };
    let o = edge.propose(&c, 500).unwrap();
    let (_, reason, with) = queued(&o);
    assert_eq!(
        (reason, with),
        (c7::DigestReason::LowConfidence, Some(old.clone()))
    );
    let wire = o.to_wire();
    assert_eq!(wire.reason, Some(c7::ProposalReason::LowConfidence));
    assert_eq!(wire.conflicts_with, Some(old.0));
}

#[test]
fn resolving_a_doubt_without_a_conflict_writes_it() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let c = c7::ProposeRequest {
        confidence: Some(0.1),
        ..cand("Ada Example", "Ada might play the cello.")
    };
    let (pid, ..) = queued(&edge.propose(&c, 100).unwrap());
    let item = &edge.digest(10).unwrap()[0];
    assert_eq!(
        (
            item.conflicts_with.as_deref(),
            item.conflicting_fact.as_deref()
        ),
        (None, None)
    );
    accepted(
        &edge
            .resolve(&pid, c7::ResolveAction::Accept, None, None, 200)
            .unwrap(),
    );
    assert_eq!(current(&store, 300), ["Ada might play the cello."]);
}

#[test]
fn low_confidence_goes_to_the_digest() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(
        &mut store,
        EdgeConfig {
            min_confidence: 0.7,
        },
    );
    let c = c7::ProposeRequest {
        confidence: Some(0.5),
        ..cand("Ada Example", "Ada might be vegetarian.")
    };
    let (_, reason, with) = queued(&edge.propose(&c, 100).unwrap());
    assert_eq!((reason, with), (c7::DigestReason::LowConfidence, None));
    let c = c7::ProposeRequest {
        confidence: Some(0.7),
        ..cand("Ada Example", "Ada plays chess.")
    };
    let id = accepted(&edge.propose(&c, 100).unwrap());
    assert!((edge.store().fact(&id).unwrap().unwrap().confidence - 0.7).abs() < 1e-6);
    assert_eq!(edge.digest(10).unwrap().len(), 1);
    assert_eq!(current(&store, 200), ["Ada plays chess."]);
}

#[test]
fn a_newer_or_stronger_source_replaces_without_asking_and_keeps_history() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let old = accepted(
        &edge
            .propose(
                &address("Ada lives at 3 Old Road.", c7::SourceKind::Raw, 100.0),
                100,
            )
            .unwrap(),
    );
    accepted(
        &edge
            .propose(
                &address("Ada lives at 7 Sample Lane.", c7::SourceKind::Raw, 1000.0),
                1000,
            )
            .unwrap(),
    );
    assert_eq!(edge.digest(10).unwrap().len(), 0);
    assert_eq!(current(&store, 2000), ["Ada lives at 7 Sample Lane."]);
    // The old address is still the answer for a time before the move, as known now.
    assert_eq!(
        store
            .facts_of(&EntityId("ada-example".into()), 500, 2000)
            .unwrap()
            .iter()
            .map(|f| f.text.as_str())
            .collect::<Vec<_>>(),
        ["Ada lives at 3 Old Road."]
    );
    assert_eq!(store.fact(&old).unwrap().unwrap().superseded_at, Some(1000));

    // The owner outranks raw material even with an older valid_from; the open-ended
    // version ends where the newer one begins.
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    accepted(
        &edge
            .propose(
                &address("Ada lives at 9 Owner Way.", c7::SourceKind::Owner, 500.0),
                3000,
            )
            .unwrap(),
    );
    assert_eq!(texts_at(&store, 700, 3000), ["Ada lives at 9 Owner Way."]);
    assert_eq!(current(&store, 3000), ["Ada lives at 7 Sample Lane."]);
}

fn with_contradiction() -> (Store, String, FactId) {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let old = accepted(
        &edge
            .propose(
                &address("Ada lives at 3 Old Road.", c7::SourceKind::Owner, 100.0),
                100,
            )
            .unwrap(),
    );
    let (pid, ..) = queued(
        &edge
            .propose(
                &address("Ada lives at 7 Sample Lane.", c7::SourceKind::Agent, 500.0),
                500,
            )
            .unwrap(),
    );
    (store, pid, old)
}

#[test]
fn resolve_accept_writes_the_candidate_and_closes_the_conflict() {
    let (mut store, pid, old) = with_contradiction();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let o = edge
        .resolve(&pid, c7::ResolveAction::Accept, None, None, 900)
        .unwrap();
    accepted(&o);
    assert_eq!(edge.digest(10).unwrap().len(), 0);
    assert!(matches!(
        edge.resolve(&pid, c7::ResolveAction::Accept, None, None, 901),
        Err(EdgeError::NotOpen(_))
    ));
    assert_eq!(current(&store, 1000), ["Ada lives at 7 Sample Lane."]);
    assert_eq!(store.fact(&old).unwrap().unwrap().superseded_at, Some(900));
}

#[test]
fn resolve_reject_drops_the_candidate() {
    let (mut store, pid, _) = with_contradiction();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let o = edge
        .resolve(&pid, c7::ResolveAction::Reject, None, None, 900)
        .unwrap();
    assert_eq!(o.to_wire().reason, Some(c7::ProposalReason::OwnerRejected));
    assert_eq!(edge.digest(10).unwrap().len(), 0);
    assert_eq!(current(&store, 1000), ["Ada lives at 3 Old Road."]);
}

#[test]
fn resolve_replace_writes_the_replacement() {
    let (mut store, pid, _) = with_contradiction();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    assert!(matches!(
        edge.resolve(&pid, c7::ResolveAction::Replace, None, None, 900),
        Err(EdgeError::MissingReplacement)
    ));
    let blank = address("   ", c7::SourceKind::Owner, 800.0);
    assert!(matches!(
        edge.resolve(&pid, c7::ResolveAction::Replace, Some(&blank), None, 900),
        Err(EdgeError::ReplacementRefused(Rejection::Invalid))
    ));
    assert_eq!(edge.digest(10).unwrap().len(), 1, "still open");
    let fix = address("Ada lives at 8 Sample Lane.", c7::SourceKind::Owner, 800.0);
    accepted(
        &edge
            .resolve(&pid, c7::ResolveAction::Replace, Some(&fix), None, 900)
            .unwrap(),
    );
    assert_eq!(current(&store, 1000), ["Ada lives at 8 Sample Lane."]);
}

#[test]
fn values_that_look_secret_are_stored_as_text() {
    // The garden screens no text for secrets (ADR-0156 section 0.1): phones, codes, cards and
    // keys are facts like any other.
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let mut ids = Vec::new();
    for text in [
        "Ada's card number is 4111-1111-1111-1111.",
        "Ada's IBAN is GB82 WEST 1234 5698 7654 32.",
        "Ada's wifi password: Sunflower77",
        "Ada's wifi password for the cottage: Sunflower77",
        "пароль от почты: qwerty12",
        "PIN 4821",
        "door code 4821",
        "код подъезда 4821",
        "the code is 4821",
        "wifi password - Sunflower77",
        "my password, by the way, is hunter2",
        "pass: hunter2x",
        "pw hunter2x",
        "CVV 123",
        "PIN: 482",
        "door code: 123",
        "seed phrase: apple banana cherry",
        "password: vaultkeeper77",
        &["Ada's api key is sk-", "proj-abcdefghijklmnopqrstuvwx"].concat(),
        "Ada's phone is +357 99 000 123.",
    ] {
        let id = accepted(&edge.propose(&cand("Ada Example", text), 100).unwrap());
        ids.push((id, text.to_owned()));
    }
    for (id, text) in ids {
        assert_eq!(store.fact(&id).unwrap().unwrap().text, text);
    }
}

#[test]
fn a_pointer_whose_text_holds_digits_is_accepted_and_a_value_in_place_of_the_reference_is_invalid()
{
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let mut ids = Vec::new();
    for (entity, text, vault_ref) in [
        (
            "Ada Example",
            "Ada's card is 4111 1111 1111 1111.",
            "vault:ada-card",
        ),
        (
            "Bo Sample",
            "Bo's passport from 2019 is in the vault.",
            "vault:bo-passport",
        ),
    ] {
        let c = c7::ProposeRequest {
            secret_ref: Some(vault_ref.into()),
            ..cand(entity, text)
        };
        ids.push((accepted(&edge.propose(&c, 100).unwrap()), text));
    }
    // `secret_ref` holds only a vault reference.
    let c = c7::ProposeRequest {
        secret_ref: Some("hunter2".into()),
        ..cand("Cy Sample", "Cy's mail password exists.")
    };
    assert!(matches!(
        edge.propose(&c, 100).unwrap(),
        Outcome::Rejected {
            reason: Rejection::Invalid,
            ..
        }
    ));
    for (id, text) in ids {
        assert_eq!(store.fact(&id).unwrap().unwrap().text, text);
    }
    assert!(
        store.find_entities("Cy Sample").unwrap().is_empty(),
        "nothing written"
    );
}

#[test]
fn a_duplicate_keeps_its_source() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    edge.propose(&cand("Ada Example", "Ada likes tea."), 100)
        .unwrap();
    let again = c7::ProposeRequest {
        source_ref: "msg:2".into(),
        ..cand("Ada Example", "Ada likes tea.")
    };
    let Outcome::Duplicate { proposal, .. } = edge.propose(&again, 200).unwrap() else {
        panic!("expected a duplicate");
    };
    let source: String = store
        .conn()
        .query_row(
            "SELECT source_ref FROM edge_proposal WHERE 'p' || id = ?1",
            [proposal],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(source, "msg:2");
}

#[test]
fn a_pointer_to_a_secret_is_accepted_as_secret() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let c = c7::ProposeRequest {
        secret_ref: Some("vault:ada-passport".into()),
        ..cand("Ada Example", "Ada's passport number is in the vault.")
    };
    let id = accepted(&edge.propose(&c, 100).unwrap());
    assert_eq!(
        store.fact(&id).unwrap().unwrap().sensitivity,
        Sensitivity::Secret {
            vault_ref: "vault:ada-passport".into()
        }
    );
}

#[test]
fn internet_facts_expire_by_ttl_kind_and_live_data_is_refused() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let c = c7::ProposeRequest {
        kind: Some(c7::EntityKind::Place),
        source_kind: Some(c7::SourceKind::Internet),
        ttl_kind: Some(c7::TtlKind::Weather),
        observed_at: Some(1000.0),
        ..cand("Sample Town", "Sample Town: light rain, 12 degrees.")
    };
    let id = accepted(&edge.propose(&c, 1100).unwrap());
    assert_eq!(
        edge.store().fact(&id).unwrap().unwrap().expires_at,
        Some(1000 + 3 * 3600)
    );
    let live = c7::ProposeRequest {
        ttl_kind: Some(c7::TtlKind::NeverCache),
        ..c
    };
    assert!(matches!(
        edge.propose(&live, 1100).unwrap(),
        Outcome::Rejected {
            reason: Rejection::LiveData,
            ..
        }
    ));
}

#[test]
fn malformed_candidates_are_invalid() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let c = c7::ProposeRequest {
        valid_from: Some(200.0),
        valid_to: Some(100.0),
        ..cand("Ada Example", "Ada was in Sample Town.")
    };
    assert!(matches!(
        edge.propose(&c, 300).unwrap(),
        Outcome::Rejected {
            reason: Rejection::Invalid,
            ..
        }
    ));
    let no_source = c7::ProposeRequest {
        source_ref: " ".into(),
        ..cand("Ada Example", "Ada was in Sample Town.")
    };
    for c in [
        cand("Ada Example", "   "),
        no_source,
        cand("  ", "Ada was in Sample Town."),
    ] {
        assert!(matches!(
            edge.propose(&c, 300).unwrap(),
            Outcome::Rejected {
                reason: Rejection::Invalid,
                ..
            }
        ));
    }
    let rows: i64 = store
        .conn()
        .query_row(
            "SELECT (SELECT count(*) FROM entities) + (SELECT count(*) FROM facts)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 0, "nothing written");
}

#[test]
fn names_resolve_within_the_candidates_kind_and_two_matches_are_ambiguous() {
    let mut store = Store::open_in_memory().unwrap();
    for e in [
        entity("p-ada", EntityKind::Person, "Ada Example", &["Ada"]),
        entity("pl-ada", EntityKind::Place, "Ada", &[]),
        entity("p-ae", EntityKind::Person, "A. Example", &[]),
    ] {
        store.upsert_entity(&e).unwrap();
    }
    store
        .merge_entities(
            &EntityId("p-ae".into()),
            &EntityId("p-ada".into()),
            &MergeOrigin::new("owner"),
            50,
        )
        .unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let place = c7::ProposeRequest {
        kind: Some(c7::EntityKind::Place),
        ..cand("ADA", "Ada serves soup.")
    };
    let cases = [
        (cand("  ada   EXAMPLE ", "Ada likes tea."), "p-ada"),
        (cand("ADA", "Ada likes rain."), "p-ada"),
        (cand("p-ae", "Ada likes snow."), "p-ada"),
        (place, "pl-ada"),
    ];
    let mut facts = Vec::new();
    for (c, want) in cases {
        facts.push((accepted(&edge.propose(&c, 100).unwrap()), want));
    }
    let any_kind = c7::ProposeRequest {
        kind: None,
        ..cand("Ada", "Ada is busy.")
    };
    let (_, reason, _) = queued(&edge.propose(&any_kind, 100).unwrap());
    assert_eq!(reason, c7::DigestReason::AmbiguousEntity);
    assert_eq!(
        candidate_ids(&edge.digest(10).unwrap()[0]),
        ["p-ada", "pl-ada"]
    );
    for (f, want) in facts {
        assert_eq!(store.fact(&f).unwrap().unwrap().entity.0, want);
    }
    assert_eq!(
        store.find_entities("ada").unwrap().len(),
        2,
        "no entity created"
    );
}

fn entity_of(store: &Store, fact: &FactId) -> String {
    store.fact(fact).unwrap().unwrap().entity.0
}

fn candidate_ids(item: &c7::DigestItem) -> Vec<String> {
    item.entity_candidates
        .iter()
        .flatten()
        .map(|c| c.entity.clone())
        .collect()
}

#[test]
fn a_latin_spelling_resolves_to_the_cyrillic_entity() {
    let mut store = people_store(&[("p-mira", "Мира Вельде")]);
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let fact = accepted(
        &edge
            .propose(&cand("Mira Velde", "Mira plays the cello."), 100)
            .unwrap(),
    );
    // The last letter of this spelling is Cyrillic.
    let mixed = accepted(
        &edge
            .propose(&cand("Mira Veld\u{435}", "Mira tunes pianos."), 100)
            .unwrap(),
    );
    assert_eq!(entity_of(&store, &fact), "p-mira");
    assert_eq!(entity_of(&store, &mixed), "p-mira");
    assert_eq!(rows(&store, "entities"), 1);
}

#[test]
fn one_typo_resolves_a_name_of_five_characters_or_more_but_not_a_shorter_one() {
    let mut store = people_store(&[("p-mira", "Мира Вельде"), ("p-lena", "Lena")]);
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let typo = accepted(
        &edge
            .propose(&cand("Mira Veldo", "Mira tunes pianos."), 100)
            .unwrap(),
    );
    let short = accepted(
        &edge
            .propose(&cand("Lina", "Lina keeps bees."), 100)
            .unwrap(),
    );
    assert_eq!(entity_of(&store, &typo), "p-mira");
    assert_eq!(entity_of(&store, &short), "lina");
    assert_eq!(rows(&store, "entities"), 3);
}

#[test]
fn the_first_level_that_finds_a_name_decides() {
    let mut store = people_store(&[("p-latin", "Mira Velde"), ("p-cyr", "Мира Вельде")]);
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let exact = accepted(
        &edge
            .propose(&cand("mira velde", "Mira sings."), 100)
            .unwrap(),
    );
    assert_eq!(entity_of(&store, &exact), "p-latin");
}

#[test]
fn two_near_names_queue_the_candidate_as_ambiguous_and_write_nothing() {
    let mut store = people_store(&[("p-velde", "Mira Velde"), ("p-valde", "Мира Вальде")]);
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let o = edge
        .propose(&cand("Mira Vilde", "Mira rows on Sundays."), 100)
        .unwrap();
    let wire = o.to_wire();
    assert_eq!(
        (wire.status, wire.reason),
        (
            c7::ProposalStatus::Queued,
            Some(c7::ProposalReason::AmbiguousEntity)
        )
    );
    let digest = edge.digest(10).unwrap();
    assert_eq!(digest.len(), 1);
    assert_eq!(digest[0].reason, c7::DigestReason::AmbiguousEntity);
    assert_eq!(digest[0].candidate.entity.as_deref(), Some("Mira Vilde"));
    let person = |id: &str, name: &str| c7::EntityCandidate {
        entity: id.into(),
        name: name.into(),
        kind: c7::EntityKind::Person,
    };
    assert_eq!(
        digest[0].entity_candidates,
        Some(vec![
            person("p-valde", "Мира Вальде"),
            person("p-velde", "Mira Velde")
        ])
    );
    assert_eq!(rows(&store, "facts"), 0);
    assert_eq!(rows(&store, "entities"), 2);
}

#[test]
fn resolve_accepts_an_ambiguous_item_for_the_chosen_candidate_only() {
    let mut store = people_store(&[("p-velde", "Mira Velde"), ("p-valde", "Мира Вальде")]);
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let (pid, ..) = queued(
        &edge
            .propose(&cand("Mira Vilde", "Mira rows on Sundays."), 100)
            .unwrap(),
    );
    let accept = c7::ResolveAction::Accept;
    assert!(matches!(
        edge.resolve(&pid, accept, None, None, 200),
        Err(EdgeError::MissingEntity)
    ));
    for (action, chosen) in [(accept, "p-other"), (c7::ResolveAction::Reject, "p-velde")] {
        assert!(matches!(
            edge.resolve(&pid, action, None, Some(chosen), 200),
            Err(EdgeError::NotACandidate(e)) if e == chosen
        ));
    }
    assert_eq!(edge.digest(10).unwrap().len(), 1, "the item stays open");
    let fact = accepted(
        &edge
            .resolve(&pid, accept, None, Some("p-velde"), 200)
            .unwrap(),
    );
    assert_eq!(entity_of(&store, &fact), "p-velde");
    assert_eq!(rows(&store, "entities"), 2);
}

#[test]
fn reject_closes_an_ambiguous_item_without_a_write() {
    let mut store = people_store(&[("p-velde", "Mira Velde"), ("p-valde", "Мира Вальде")]);
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let (pid, ..) = queued(
        &edge
            .propose(&cand("Mira Vilde", "Mira rows on Sundays."), 100)
            .unwrap(),
    );
    assert!(matches!(
        edge.resolve(&pid, c7::ResolveAction::Reject, None, None, 200)
            .unwrap(),
        Outcome::Rejected {
            reason: Rejection::OwnerRejected,
            ..
        }
    ));
    assert_eq!(edge.digest(10).unwrap().len(), 0);
    assert_eq!(rows(&store, "facts"), 0);
}

#[test]
fn a_candidate_without_a_kind_never_lands_on_a_visit_of_its_name() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let visit = c7::ProposeRequest {
        kind: Some(c7::EntityKind::Visit),
        ..cand("Lunch at Lumen", "The owner rated the lunch 4.")
    };
    let kindless = c7::ProposeRequest {
        kind: None,
        ..cand("Lunch at Lumen", "Lunch at Lumen costs twelve.")
    };
    let visit = accepted(&edge.propose(&visit, 100).unwrap());
    let other = accepted(&edge.propose(&kindless, 100).unwrap());
    let (visit, other) = (entity_of(&store, &visit), entity_of(&store, &other));
    assert_ne!(visit, other);
    let kind = |id: String| store.entity(&EntityId(id)).unwrap().unwrap().kind;
    assert_eq!(
        (kind(visit), kind(other)),
        (EntityKind::Visit, EntityKind::Item)
    );
}

/// Proposes `text` from 100 (open-ended), then the same text over `later`, both by the owner.
fn restate(
    attribute: Option<&str>,
    text: &str,
    later: (f64, Option<f64>),
) -> (Store, FactId, FactId) {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let first = c7::ProposeRequest {
        attribute: attribute.map(Into::into),
        valid_from: Some(100.0),
        ..cand("Ada Example", text)
    };
    let old = accepted(&edge.propose(&first, 100).unwrap());
    let again = c7::ProposeRequest {
        valid_from: Some(later.0),
        valid_to: later.1,
        ..first
    };
    let new = accepted(&edge.propose(&again, 400).unwrap());
    (store, old, new)
}

#[test]
fn a_bounded_restatement_keeps_the_rest_of_the_statement() {
    for (attribute, text) in [
        (Some("address"), "Ada lives at 3 Old Road."),
        (None, "Ada works at Sample Works."),
    ] {
        let (store, old, new) = restate(attribute, text, (200.0, Some(300.0)));
        for at in [150, 250, 500] {
            assert_eq!(texts_at(&store, at, 400), [text], "{attribute:?} at {at}");
        }
        assert_eq!(store.fact(&old).unwrap().unwrap().superseded_by, Some(new));
    }
}

#[test]
fn a_later_open_restatement_is_a_duplicate_and_keeps_history() {
    for (attribute, text) in [
        (Some("address"), "Ada lives at 3 Old Road."),
        (None, "Ada works at Sample Works."),
    ] {
        let mut store = Store::open_in_memory().unwrap();
        let mut edge = Edge::new(&mut store, EdgeConfig::default());
        let first = c7::ProposeRequest {
            attribute: attribute.map(Into::into),
            valid_from: Some(100.0),
            ..cand("Ada Example", text)
        };
        let old = accepted(&edge.propose(&first, 100).unwrap());
        let later = c7::ProposeRequest {
            valid_from: Some(200.0),
            ..first
        };
        match edge.propose(&later, 400).unwrap() {
            Outcome::Duplicate { fact, .. } => assert_eq!(fact, old),
            other => panic!("expected duplicate, got {other:?}"),
        }
        for at in [150, 250, 500] {
            assert_eq!(texts_at(&store, at, 400), [text], "{attribute:?} at {at}");
        }
    }
}

#[test]
fn resolve_accept_over_a_restated_fact_leaves_one_copy() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let text = "Ada works at Sample Works.";
    let owner = c7::ProposeRequest {
        valid_from: Some(300.0),
        ..cand("Ada Example", text)
    };
    let old = accepted(&edge.propose(&owner, 300).unwrap());
    let wider = c7::ProposeRequest {
        valid_from: Some(100.0),
        source_kind: Some(c7::SourceKind::Agent),
        ..cand("Ada Example", text)
    };
    let (pid, reason, with) = queued(&edge.propose(&wider, 400).unwrap());
    assert_eq!(
        (reason, with),
        (c7::DigestReason::Contradiction, Some(old.clone()))
    );
    let new = accepted(
        &edge
            .resolve(&pid, c7::ResolveAction::Accept, None, None, 500)
            .unwrap(),
    );
    assert_eq!(texts_at(&store, 600, 600), [text]);
    assert_eq!(texts_at(&store, 200, 600), [text]);
    assert_eq!(store.fact(&old).unwrap().unwrap().superseded_by, Some(new));
}

#[test]
fn a_store_refusal_of_a_pointer_fact_is_invalid_not_a_secret() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    accepted(
        &edge
            .propose(
                &address("Ada lives at 3 Old Road.", c7::SourceKind::Agent, 100.0),
                500,
            )
            .unwrap(),
    );
    // Proposed at a transaction time before the agent's version was recorded.
    let c = c7::ProposeRequest {
        secret_ref: Some("vault:ada/addr".into()),
        ..address(
            "Ada's address is in the vault.",
            c7::SourceKind::Owner,
            100.0,
        )
    };
    match edge.propose(&c, 400).unwrap() {
        Outcome::Rejected { reason, .. } => assert_eq!(reason, Rejection::Invalid),
        other => panic!("expected rejected, got {other:?}"),
    }
}

#[test]
fn visit_and_preference_candidates_sharing_a_name_are_new_entities() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let of = |kind, fact: &str| c7::ProposeRequest {
        kind: Some(kind),
        ..cand("Lunch at Lumen", fact)
    };
    let facts = [
        of(c7::EntityKind::Visit, "The owner rated the lunch 4."),
        of(c7::EntityKind::Visit, "The owner rated the lunch 2."),
        of(c7::EntityKind::Preference, "The owner likes the lunch."),
        of(c7::EntityKind::Preference, "Jo dislikes the lunch."),
    ]
    .map(|c| accepted(&edge.propose(&c, 100).unwrap()));
    let entities: Vec<EntityId> = facts
        .iter()
        .map(|f| store.fact(f).unwrap().unwrap().entity)
        .collect();
    for (i, e) in entities.iter().enumerate() {
        assert!(!entities[..i].contains(e), "{e:?} reused");
        assert_eq!(store.facts_of(e, 100, 100).unwrap().len(), 1);
    }
}

/// Makes every later insert into `facts` fail, after the proposal row and a new entity.
fn refuse_facts(store: &Store) {
    store
        .conn()
        .execute_batch(
            "CREATE TRIGGER refuse_facts BEFORE INSERT ON facts
             BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
        )
        .unwrap();
}

fn rows(store: &Store, table: &str) -> i64 {
    store
        .conn()
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

#[test]
fn a_store_failure_mid_propose_leaves_no_proposal_entity_or_fact() {
    let mut store = Store::open_in_memory().unwrap();
    refuse_facts(&store);
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let c = cand("Ada Example", "Ada likes tea.");
    let e = edge.propose(&c, 100).unwrap_err();
    assert!(matches!(e, EdgeError::Store(_)), "{e:?}");
    assert_eq!(e.class(), "sqlite_constraint");
    for table in ["edge_proposal", "entities", "facts"] {
        assert_eq!(rows(&store, table), 0, "{table}");
    }
    store
        .conn()
        .execute_batch("DROP TRIGGER refuse_facts")
        .unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    assert_eq!(
        edge.propose(&c, 200).unwrap(),
        Outcome::Accepted {
            proposal: "p1".into(),
            fact: FactId("f1".into())
        }
    );
}

#[test]
fn a_store_failure_mid_restatement_keeps_the_rival_current() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let old = accepted(
        &edge
            .propose(&cand("Ada Example", "Ada works at Sample Works."), 100)
            .unwrap(),
    );
    refuse_facts(edge.store());
    let ended = c7::ProposeRequest {
        valid_to: Some(300.0),
        ..cand("Ada Example", "Ada works at Sample Works.")
    };
    assert!(matches!(
        edge.propose(&ended, 200).unwrap_err(),
        EdgeError::Store(_)
    ));
    let f = store.fact(&old).unwrap().unwrap();
    assert_eq!((f.superseded_at, f.superseded_by), (None, None));
    assert_eq!(rows(&store, "facts"), 1);
    assert_eq!(rows(&store, "edge_proposal"), 1);
}

#[test]
fn a_store_failure_in_resolve_leaves_the_item_open() {
    let mut store = Store::open_in_memory().unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    edge.propose(
        &address("Ada lives at 3 Old Road.", c7::SourceKind::Owner, 100.0),
        100,
    )
    .unwrap();
    let (proposal, ..) = queued(
        &edge
            .propose(
                &address("Ada lives at 7 Sample Lane.", c7::SourceKind::Agent, 200.0),
                200,
            )
            .unwrap(),
    );
    // The fact is written; closing the digest item fails.
    edge.store()
        .conn()
        .execute_batch(
            "CREATE TRIGGER refuse_close BEFORE UPDATE ON edge_proposal
             BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
        )
        .unwrap();
    assert!(matches!(
        edge.resolve(&proposal, c7::ResolveAction::Accept, None, None, 300)
            .unwrap_err(),
        EdgeError::Sqlite(_)
    ));
    assert_eq!(current(&store, 300), ["Ada lives at 3 Old Road."]);
    assert_eq!(rows(&store, "facts"), 1);
    let edge = Edge::new(&mut store, EdgeConfig::default());
    let open = edge.digest(10).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].proposal_id, proposal);
}

/// The hints stored for `id`, best first, with the entity of each, their basis and model.
fn hints_of(store: &Store, id: &FactId) -> Vec<(String, String, String, Option<String>)> {
    store
        .conn()
        .prepare(
            "SELECT h.hint, f.entity, h.basis, h.model FROM reconcile_hint h
             JOIN facts f ON f.id = h.hint WHERE h.fact = ?1 ORDER BY h.rank",
        )
        .unwrap()
        .query_map([&id.0], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The queue state of `id`, `None` once it left the queue.
fn state_of(store: &Store, id: &FactId) -> Option<String> {
    store
        .conn()
        .query_row(
            "SELECT state FROM reconcile_queue WHERE fact = ?1",
            [&id.0],
            |r| r.get(0),
        )
        .ok()
}

fn stat(store: &Store, name: &str) -> i64 {
    store
        .conn()
        .query_row(
            "SELECT n FROM reconcile_stats WHERE name = ?1",
            [name],
            |r| r.get(0),
        )
        .unwrap_or(0)
}

fn unit(angle: f32) -> [f32; 2] {
    [angle.cos(), angle.sin()]
}

/// Seven earlier facts of one entity at known angles from a new one, and the new one, all
/// queued by the edge in that order.
fn seven_and_one(store: &mut Store) -> (Vec<FactId>, FactId) {
    let mut edge = Edge::new(store, EdgeConfig::default());
    let earlier: Vec<FactId> = (0..7)
        .map(|i| {
            accepted(
                &edge
                    .propose(&cand("Ada Example", &format!("Ada fact {i}.")), 10 + i)
                    .unwrap(),
            )
        })
        .collect();
    let new = accepted(
        &edge
            .propose(&cand("Ada Example", "Ada fact new."), 20)
            .unwrap(),
    );
    (earlier, new)
}

/// Hints rank by cosine of the stored vectors with no threshold: vectors scaled so that every
/// cosine lies near 0.3, or scaled up, give the same hints in the same order, best first, ties
/// by id; nothing is decided and no digest item is written (ADR-0096 section 1).
#[test]
fn hints_are_the_nearest_five_by_cosine_whatever_the_scale_of_the_model() {
    for scale in [0.55_f32, 1.0, 2.7] {
        let mut store = Store::open_in_memory().unwrap();
        let (earlier, new) = seven_and_one(&mut store);
        // Angles from the new fact: 0.9, 0.1, 0.5, 0.1 (a tie), 1.4, 0.3, 1.2.
        let angles = [0.9_f32, 0.1, 0.5, 0.1, 1.4, 0.3, 1.2];
        for (id, a) in earlier.iter().zip(angles) {
            let v = unit(a).map(|x| x * scale);
            store.put_vector(id, "m", &v, 30).unwrap();
        }
        store
            .put_vector(&new, "m", &unit(0.0).map(|x| x * scale), 30)
            .unwrap();
        let mut edge = Edge::new(&mut store, EdgeConfig::default());
        let hinted = edge.hint(&new, Some("m"), 40).unwrap();
        let want: Vec<FactId> = [1, 3, 5, 2, 0]
            .iter()
            .map(|&i| earlier[i].clone())
            .collect();
        assert_eq!(
            hinted,
            Hinted::Hints(want.clone(), Basis::Dense),
            "scale {scale}"
        );
        assert_eq!(
            hints_of(&store, &new),
            want.iter()
                .map(|id| (
                    id.0.clone(),
                    "ada-example".to_owned(),
                    "dense".to_owned(),
                    Some("m".to_owned())
                ))
                .collect::<Vec<_>>()
        );
        assert_eq!(state_of(&store, &new).as_deref(), Some("hinted"));
        let edge = Edge::new(&mut store, EdgeConfig::default());
        assert_eq!(edge.digest(10).unwrap(), []);
        assert_eq!(stat(&store, "hinted_dense"), 1);
        assert_eq!(stat(&store, "hints_offered"), 5);
    }
}

/// A fact queued after the one being hinted is weighed when it is hinted itself; one queued
/// before is a hint. A closed fact is none, and a closed waiting fact only leaves the queue.
#[test]
fn facts_queued_later_and_closed_ones_are_no_hints() {
    let mut store = Store::open_in_memory().unwrap();
    let (earlier, new) = seven_and_one(&mut store);
    let later = {
        let mut edge = Edge::new(&mut store, EdgeConfig::default());
        accepted(
            &edge
                .propose(&cand("Ada Example", "Ada fact later."), 21)
                .unwrap(),
        )
    };
    store.supersede(&earlier[0], 25).unwrap();
    for id in &earlier {
        store.put_vector(id, "m", &unit(0.5), 30).unwrap();
    }
    for id in [&new, &later] {
        store.put_vector(id, "m", &unit(0.0), 30).unwrap();
    }
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let Hinted::Hints(hints, Basis::Dense) = edge.hint(&new, Some("m"), 40).unwrap() else {
        panic!("dense hints expected");
    };
    assert_eq!(
        hints,
        earlier[1..6].to_vec(),
        "ties by id, no closed, no later fact"
    );
    let Hinted::Hints(hints, _) = edge.hint(&later, Some("m"), 40).unwrap() else {
        panic!("dense hints expected");
    };
    assert_eq!(
        hints.first(),
        Some(&new),
        "the fact queued before it is a hint"
    );
    assert_eq!(edge.hint(&earlier[0], Some("m"), 40).unwrap(), Hinted::Gone);
    assert_eq!(state_of(&store, &earlier[0]), None);
}

/// Without a vector of the model (or without a model) the hints are the entity's lexical
/// ranking, recorded with basis `lexical`; a fact alone in its entity leaves the queue without
/// hints and is counted.
#[test]
fn without_a_vector_hints_are_lexical_and_a_fact_alone_gets_none() {
    let mut store = Store::open_in_memory().unwrap();
    let (new, alone, cello) = {
        let mut edge = Edge::new(&mut store, EdgeConfig::default());
        let cello = accepted(
            &edge
                .propose(&cand("Ada Example", "Ada plays the cello."), 10)
                .unwrap(),
        );
        accepted(
            &edge
                .propose(&cand("Ada Example", "Ada keeps bees."), 11)
                .unwrap(),
        );
        let new = accepted(
            &edge
                .propose(&cand("Ada Example", "Ada plays the cello in a band."), 12)
                .unwrap(),
        );
        let alone = accepted(
            &edge
                .propose(&cand("Cy Example", "Cy plays chess."), 13)
                .unwrap(),
        );
        (new, alone, cello)
    };
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    let Hinted::Hints(hints, Basis::Lexical) = edge.hint(&new, Some("m"), 40).unwrap() else {
        panic!("lexical hints expected");
    };
    assert_eq!(hints.first(), Some(&cello));
    assert!(
        hints_of(&store, &new)
            .iter()
            .all(|(_, _, b, m)| b == "lexical" && m.is_none())
    );
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    assert_eq!(edge.hint(&alone, None, 40).unwrap(), Hinted::Alone);
    assert_eq!(state_of(&store, &alone), None);
    assert_eq!(stat(&store, "without_hints"), 1);
    assert_eq!(stat(&store, "hinted_lexical"), 1);
}

/// Earlier facts about three entities that share the name "Ada Example" (a person, an item of
/// a forked kind, and "A. Example" with it as an alias) and one about "Bob Sample", each with a
/// vector at the given angle from the new fact, then the new fact about the person queued by the
/// edge with its vector; the new fact.
fn siblings_and_bob(store: &mut Store) -> FactId {
    for e in [
        entity("ada-person", EntityKind::Person, "Ada Example", &[]),
        entity("ada-item", EntityKind::Item, "Ada Example", &[]),
        entity(
            "a-example",
            EntityKind::Person,
            "A. Example",
            &["Ada Example"],
        ),
        entity("bob-sample", EntityKind::Person, "Bob Sample", &[]),
    ] {
        store.upsert_entity_unresolved(&e).unwrap();
    }
    for (id, e, text, angle) in [
        (
            "f-person",
            "ada-person",
            "Ada keeps bees on the roof.",
            0.3_f32,
        ),
        ("f-item", "ada-item", "Ada Example bees: a hive kit.", 0.2),
        (
            "f-alias",
            "a-example",
            "Ada sells honey from her bees.",
            0.1,
        ),
        ("f-bob", "bob-sample", "Bob keeps bees too.", 0.0),
    ] {
        store.insert_fact(&fact(id, e, text, 10, 10)).unwrap();
        store
            .put_vector(&FactId(id.into()), "m", &unit(angle), 30)
            .unwrap();
    }
    let new = {
        let mut edge = Edge::new(store, EdgeConfig::default());
        accepted(
            &edge
                .propose(&cand("ada-person", "Ada keeps bees."), 20)
                .unwrap(),
        )
    };
    store.put_vector(&new, "m", &unit(0.0), 30).unwrap();
    new
}

/// Hints span the entities that share a name or an alias with the fact's entity, whatever
/// their kind, densely and lexically; a nearer fact of an entity with another name is none.
#[test]
fn hints_come_from_every_entity_sharing_the_name_and_from_no_other() {
    for model in [Some("m"), None] {
        let mut store = Store::open_in_memory().unwrap();
        let new = siblings_and_bob(&mut store);
        let mut edge = Edge::new(&mut store, EdgeConfig::default());
        let Hinted::Hints(mut hints, basis) = edge.hint(&new, model, 40).unwrap() else {
            panic!("hints expected under {model:?}");
        };
        let by_entity = hints_of(&store, &new)
            .into_iter()
            .map(|(hint, entity, ..)| (hint, entity))
            .collect::<Vec<_>>();
        if model.is_some() {
            assert_eq!(basis, Basis::Dense);
            assert_eq!(
                by_entity,
                [
                    ("f-alias".to_owned(), "a-example".to_owned()),
                    ("f-item".to_owned(), "ada-item".to_owned()),
                    ("f-person".to_owned(), "ada-person".to_owned()),
                ],
                "nearest first, Bob's nearer fact left out"
            );
        } else {
            assert_eq!(basis, Basis::Lexical);
            hints.sort();
            assert_eq!(
                hints,
                [
                    FactId("f-alias".into()),
                    FactId("f-item".into()),
                    FactId("f-person".into())
                ],
                "every sibling's fact, none of Bob's"
            );
        }
    }
}

/// What is hinted how: dense by the worker once a fact has a vector; lexical, by the night's
/// take, at once without an embedder, and otherwise only an hour after the fact was recorded,
/// while no helper is ready or the passage is skipped under its model.
#[test]
fn lexical_hints_wait_an_hour_unless_the_garden_has_no_embedder() {
    let mut store = Store::open_in_memory().unwrap();
    let (earlier, new) = seven_and_one(&mut store);
    let edge = Edge::new(&mut store, EdgeConfig::default());
    assert_eq!(edge.dense_waiting("m").unwrap(), None);
    assert_eq!(
        edge.lexical_waiting(true, None, 20).unwrap(),
        Some(earlier[0].clone())
    );
    assert_eq!(
        edge.lexical_waiting(false, None, 20 + HINT_WAIT - 11)
            .unwrap(),
        None
    );
    assert_eq!(
        edge.lexical_waiting(false, None, 10 + HINT_WAIT).unwrap(),
        Some(earlier[0].clone())
    );
    assert_eq!(
        edge.lexical_waiting(false, Some("m"), 10 + HINT_WAIT)
            .unwrap(),
        None,
        "a ready helper is waited for"
    );
    store.put_vector(&new, "m", &unit(0.0), 30).unwrap();
    let edge = Edge::new(&mut store, EdgeConfig::default());
    assert_eq!(edge.dense_waiting("m").unwrap(), Some(new.clone()));
    store
        .conn()
        .execute(
            "INSERT INTO passage_failures (model, fact, failures)
             SELECT 'm', seq, 3 FROM facts WHERE id = ?1",
            [&earlier[2].0],
        )
        .unwrap();
    let edge = Edge::new(&mut store, EdgeConfig::default());
    assert_eq!(
        edge.lexical_waiting(false, Some("m"), 10 + HINT_WAIT)
            .unwrap(),
        None,
        "not an hour yet"
    );
    assert_eq!(
        edge.lexical_waiting(false, Some("m"), 12 + HINT_WAIT)
            .unwrap(),
        Some(earlier[2].clone()),
        "a skipped passage"
    );
}

/// A failed content check drops the vectors computed since the last passed one, and with them
/// the dense hints computed since: those facts wait for their hints again, in the same unit of
/// work, and get them anew once the vectors are back. Hints from before the window stay; no
/// judged fact is judged again (ADR-0096 section 6).
#[test]
fn a_failed_model_check_puts_the_facts_hinted_since_back_to_waiting() {
    let mut store = Store::open_in_memory().unwrap();
    let [meat, early, coffee, late] = {
        let mut edge = Edge::new(&mut store, EdgeConfig::default());
        [
            ("Ada Example", "Ada eats meat.", 50),
            ("Ada Example", "Ada is vegetarian.", 51),
            ("Bob Example", "Bob drinks coffee.", 110),
            ("Bob Example", "Bob never drinks coffee.", 111),
        ]
        .map(|(e, text, at)| accepted(&edge.propose(&cand(e, text), at).unwrap()))
    };
    for id in [&meat, &early] {
        store.put_vector(id, "m", &unit(0.0), 60).unwrap();
    }
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    assert!(matches!(
        edge.hint(&early, Some("m"), 70).unwrap(),
        Hinted::Hints(..)
    ));
    store.model_check_passed("ab", 100).unwrap();
    for id in [&coffee, &late] {
        store.put_vector(id, "m", &unit(0.0), 130).unwrap();
    }
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    assert!(matches!(
        edge.hint(&late, Some("m"), 140).unwrap(),
        Hinted::Hints(..)
    ));
    assert_eq!(
        store
            .model_check_failed("model file corrupted", 200)
            .unwrap(),
        2
    );
    assert_eq!(state_of(&store, &early).as_deref(), Some("hinted"));
    assert_eq!(hints_of(&store, &early).len(), 1);
    assert_eq!(state_of(&store, &late).as_deref(), Some("waiting"));
    assert_eq!(hints_of(&store, &late), []);
    let edge = Edge::new(&mut store, EdgeConfig::default());
    assert_eq!(edge.digest(10).unwrap(), []);
}

/// One-fact entities sharing the name of the new fact's entity in [`namesakes`].
const NAMESAKES: usize = 400;

/// A file store at `path` with [`NAMESAKES`] person entities named "Dana Sample", one fact
/// each, then a new fact about the first one queued by the edge; the new fact.
fn namesakes(path: &Path) -> FactId {
    let mut store = Store::open(path).unwrap();
    store
        .atomically(|s| {
            for i in 0..NAMESAKES {
                let id = format!("dana-{i}");
                s.upsert_entity_unresolved(&entity(&id, EntityKind::Person, "Dana Sample", &[]))?;
                s.insert_fact(&fact(
                    &format!("f-dana-{i}"),
                    &id,
                    &format!("Dana Sample keeps bees in hive {i}."),
                    10,
                    10,
                ))?;
            }
            Ok::<_, paseka_garden::store::StoreError>(())
        })
        .unwrap();
    let mut edge = Edge::new(&mut store, EdgeConfig::default());
    accepted(
        &edge
            .propose(&cand("dana-0", "Dana Sample keeps bees."), 20)
            .unwrap(),
    )
}

/// A second connection to the store at `path` that never waits for the write lock.
fn impatient(path: &Path) -> Store {
    let other = Store::open(path).unwrap();
    other.conn().busy_timeout(Duration::ZERO).unwrap();
    other
}

/// Runs the lexical hint of `id` on the store at `path` on its own thread and, once the hint
/// has been under way for a moment, `meanwhile` on this one; what `meanwhile` answered, whether
/// the hint was still running after it, and what the hint answered.
fn during_hint<T>(path: &Path, id: &FactId, meanwhile: impl FnOnce() -> T) -> (T, bool, Hinted) {
    let mut store = Store::open(path).unwrap();
    let id = id.clone();
    let start = Arc::new(Barrier::new(2));
    let hinting = thread::spawn({
        let start = Arc::clone(&start);
        move || {
            let mut edge = Edge::new(&mut store, EdgeConfig::default());
            start.wait();
            edge.hint(&id, None, 40).unwrap()
        }
    });
    start.wait();
    thread::sleep(Duration::from_millis(5));
    let answered = meanwhile();
    let running = !hinting.is_finished();
    (answered, running, hinting.join().unwrap())
}

/// While a hint's retrieval reads the facts of many entities sharing a name, a write through a
/// second connection to the store's file takes the lock at once, and the hint still gets its
/// hints afterwards.
#[test]
fn a_hint_retrieval_leaves_the_store_open_to_another_writer() {
    let scratch = Scratch::new();
    let new = namesakes(&scratch.store());
    let other = impatient(&scratch.store());
    other
        .conn()
        .execute_batch("CREATE TABLE probe (n INTEGER)")
        .unwrap();
    let (wrote, running, hinted) = during_hint(&scratch.store(), &new, || {
        other.conn().execute("INSERT INTO probe (n) VALUES (1)", [])
    });
    assert_eq!(wrote.unwrap(), 1, "the write did not wait for the hint");
    assert!(running, "the write landed while the hint was retrieving");
    let Hinted::Hints(hints, Basis::Lexical) = hinted else {
        panic!("lexical hints expected, got {hinted:?}");
    };
    assert_eq!(hints.len(), 5);
    assert_eq!(hints_of(&other, &new).len(), 5);
    assert_eq!(state_of(&other, &new).as_deref(), Some("hinted"));
}

/// A queue row resolved by another connection while the hint retrieves leaves the hint with
/// nothing to write: it answers `Gone` and stores no hints.
#[test]
fn a_row_resolved_during_the_retrieval_gets_no_hints() {
    let scratch = Scratch::new();
    let new = namesakes(&scratch.store());
    let other = impatient(&scratch.store());
    let (resolved, running, hinted) = during_hint(&scratch.store(), &new, || {
        other.conn().execute(
            "DELETE FROM reconcile_queue WHERE fact = ?1 AND state = 'waiting'",
            [&new.0],
        )
    });
    assert_eq!(resolved.unwrap(), 1, "the row was resolved while it waited");
    assert!(
        running,
        "the row was resolved while the hint was retrieving"
    );
    assert_eq!(hinted, Hinted::Gone);
    assert_eq!(hints_of(&other, &new), []);
    assert_eq!(state_of(&other, &new), None);
    assert_eq!(stat(&other, "hints_offered"), 0);
}

/// When the bulk imports below are written; the night processes them a second later.
const IMPORTED: i64 = 1_800_000_000;

/// Records naming the owner in [`import`].
const OWNER_RECORDS: usize = 280;

/// The owner's name and aliases in several letter cases.
const OWNER_SPELLINGS: [&str; 9] = [
    "Ada Example",
    "ADA EXAMPLE",
    "ada example",
    "Ada",
    "ADA",
    "ada",
    "A. Example",
    "a. example",
    "A. EXAMPLE",
];

/// 300 records: [`OWNER_RECORDS`] naming the owner by every spelling as a person, an item, a
/// place and a preference, then Bob Sample ten times as a person and ten times as an item.
fn import() -> Vec<c7::ProposeRequest> {
    use c7::EntityKind::{Item, Person, Place, Preference};
    let kinds = [Person, Item, Place, Preference];
    let mut records: Vec<c7::ProposeRequest> = (0..OWNER_RECORDS)
        .map(|n| {
            let name = OWNER_SPELLINGS[n % OWNER_SPELLINGS.len()];
            let fact = format!("{name} noted detail number {n}.");
            cand_of(name, kinds[n % kinds.len()], &fact, n)
        })
        .collect();
    records.extend((OWNER_RECORDS..300).map(|n| {
        let kind = if n % 2 == 0 { Person } else { Item };
        let fact = format!("Bob Sample noted detail number {n}.");
        cand_of("Bob Sample", kind, &fact, n)
    }));
    records
}

/// The kind and the number of current facts of each entity named `name`, by id.
fn named(g: &Garden, name: &str) -> Vec<(EntityId, EntityKind, usize)> {
    let at = IMPORTED + 1;
    g.store()
        .find_entities(name)
        .unwrap()
        .into_iter()
        .map(|e| {
            let facts = g.store().facts_of(&e.id, at, at).unwrap().len();
            (e.id, e.kind, facts)
        })
        .collect()
}

#[test]
fn a_bulk_import_puts_the_owner_named_any_way_as_any_kind_on_the_one_owner_entity() {
    let mut g = owner_garden();
    let outcomes = bulk_import(&mut g, &import(), IMPORTED);
    let owner = EntityId(OWNER.into());
    for o in &outcomes[..OWNER_RECORDS] {
        assert_eq!(o.status, c7::ProposalStatus::Accepted, "{o:?}");
        let id = FactId(o.fact_id.clone().unwrap());
        assert_eq!(entity_of(g.store(), &id), OWNER, "{o:?}");
    }
    for name in std::iter::once(OWNER_NAME).chain(OWNER_ALIASES) {
        assert_eq!(
            named(&g, name),
            [(owner.clone(), EntityKind::Person, OWNER_RECORDS)],
            "{name}"
        );
    }
    assert_eq!(
        named(&g, "Bob Sample"),
        [
            (EntityId("bob-sample".into()), EntityKind::Person, 10),
            (EntityId("bob-sample-2".into()), EntityKind::Item, 10),
        ],
        "other names resolve per kind"
    );
}

#[test]
fn a_transliteration_or_one_edit_of_an_owner_name_lands_on_the_owner() {
    let mut g = owner_garden();
    let records = [
        cand_of(
            "\u{c0}da Example",
            c7::EntityKind::Place,
            "It rained on Ada.",
            1,
        ),
        cand_of("Ada Exmple", c7::EntityKind::Item, "Ada bought a kite.", 2),
    ];
    for o in bulk_import(&mut g, &records, IMPORTED) {
        assert_eq!(o.status, c7::ProposalStatus::Accepted, "{o:?}");
        let id = FactId(o.fact_id.clone().unwrap());
        assert_eq!(entity_of(g.store(), &id), OWNER, "{o:?}");
    }
}

/// A fact about the owner as the night proposes it: on entity `owner`, a person.
fn about_owner(n: usize) -> c7::ProposeRequest {
    let fact = format!("The owner noted detail number {n}.");
    cand_of(OWNER, c7::EntityKind::Person, &fact, n)
}

/// One night of `n` facts about the owner from number `from`, then one about another person
/// who shares the owner's first name.
fn owner_night(from: usize, n: usize) -> Vec<c7::ProposeRequest> {
    let mut records: Vec<c7::ProposeRequest> = (from..from + n).map(about_owner).collect();
    let fact = format!("Ada Quill plays the cello, take {from}.");
    records.push(cand_of(
        "Ada Quill",
        c7::EntityKind::Person,
        &fact,
        from + n,
    ));
    records
}

/// The ids of the live entities.
fn live_ids(store: &Store) -> BTreeSet<String> {
    store
        .entity_names()
        .unwrap()
        .into_iter()
        .map(|(id, _, _)| id.0)
        .collect()
}

/// Imports `records` at `at` and checks that every fact but the last landed on `owner` and the
/// last on `ada-quill`; the ids of the entities the import created.
fn import_owner_night(g: &mut Garden, records: &[c7::ProposeRequest], at: i64) -> Vec<String> {
    let before = live_ids(g.store());
    let outcomes = bulk_import(g, records, at);
    let entities: Vec<String> = outcomes
        .iter()
        .map(|o| {
            assert_eq!(o.status, c7::ProposalStatus::Accepted, "{o:?}");
            entity_of(g.store(), &FactId(o.fact_id.clone().unwrap()))
        })
        .collect();
    let (last, owner_facts) = entities.split_last().unwrap();
    assert!(owner_facts.iter().all(|e| e == OWNER), "{entities:?}");
    assert_eq!(last, "ada-quill");
    live_ids(g.store()).difference(&before).cloned().collect()
}

#[test]
fn the_night_s_facts_about_the_owner_create_no_entity_but_the_owner_with_or_without_one_kept() {
    const N: usize = 24;
    let mut kept = owner_garden();
    assert_eq!(
        import_owner_night(&mut kept, &owner_night(0, N), IMPORTED),
        ["ada-quill"]
    );

    let mut bare = lexical_garden(&[], &[]);
    assert_eq!(
        import_owner_night(&mut bare, &owner_night(0, N), IMPORTED),
        ["ada-quill", OWNER]
    );
    let owner = bare
        .store()
        .entity(&EntityId(OWNER.into()))
        .unwrap()
        .unwrap();
    assert_eq!(owner.kind, EntityKind::Person);
    assert_eq!(
        import_owner_night(&mut bare, &owner_night(N + 1, N), IMPORTED + 10),
        Vec::<String>::new(),
        "a later night creates none"
    );
}

#[test]
fn every_accepted_fact_of_a_bulk_import_waits_for_the_judge_with_hints_of_the_owner() {
    let mut g = owner_garden();
    let outcomes = bulk_import(&mut g, &import(), IMPORTED);
    assert!(
        outcomes
            .iter()
            .all(|o| o.status == c7::ProposalStatus::Accepted)
    );
    let waiting = judge::stats(g.store()).unwrap().waiting;
    assert_eq!(waiting, u64::try_from(outcomes.len()).unwrap());
    let mut after = None;
    let mut owner_items = 0;
    loop {
        let take = c7::ReconcileTakeRequest {
            limit: None,
            after,
            hint: None,
        };
        let items = g.garden_reconcile_take(&take, IMPORTED + 2).unwrap().items;
        let Some(last) = items.last() else { break };
        after = Some(last.seq);
        for item in items.iter().filter(|i| i.entity == OWNER) {
            assert!(!item.hints.is_empty(), "{}", item.fact.fact);
            assert!(item.hints.iter().all(|h| h.entity == OWNER), "{item:?}");
            owner_items += 1;
        }
    }
    assert_eq!(
        owner_items,
        OWNER_RECORDS - 1,
        "every owner fact but the first, alone when it was hinted"
    );
}

#[test]
fn without_an_owner_a_name_resolves_per_kind_and_every_fact_waits() {
    let mut g = lexical_garden(&[], &[]);
    let records = [
        cand_of("Ada Example", c7::EntityKind::Person, "Ada plays chess.", 1),
        cand_of("ADA EXAMPLE", c7::EntityKind::Item, "Ada is a boat.", 2),
        cand_of("Ada", c7::EntityKind::Person, "Ada sings.", 3),
    ];
    let outcomes = bulk_import(&mut g, &records, IMPORTED);
    let entities: Vec<String> = outcomes
        .iter()
        .map(|o| {
            assert_eq!(o.status, c7::ProposalStatus::Accepted, "{o:?}");
            entity_of(g.store(), &FactId(o.fact_id.clone().unwrap()))
        })
        .collect();
    assert_eq!(entities, ["ada-example", "ada-example-2", "ada"]);
    assert_eq!(g.store().owner().unwrap(), None);
    assert_eq!(judge::stats(g.store()).unwrap().waiting, 3);
}
