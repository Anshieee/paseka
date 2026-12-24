//! The summaries of people (C7 `summary_take` and `summary_done`, ADR-0199 section 7): who is
//! offered with which facts, which summaries are refused, what hides a stored one and what drops
//! it. All people are fictional.

#![allow(missing_docs, clippy::unwrap_used, clippy::cast_precision_loss)]

mod support;

use paseka_garden::api::{ApiError, Garden};
use paseka_garden::model::{EntityKind, Fact, FactId, Provenance, Sensitivity, SourceKind};
use paseka_garden::people::set_important;
use paseka_garden::store::{MergeOrigin, OWNER, SplitInto, SplitOrder};
use paseka_garden::wire::c7;
use paseka_lasting::STALE_SECONDS;
use support::{
    T0, accept, all_rows, ask_forget, attributed, cand, card, clear_forgotten, due, due_page,
    entity, entity_id, fact, hand, lexical, lexical_garden, lexical_with, merge, open_gate,
    people_store, pointed, searched, statement, summarise, summary_of,
};

const DAY: i64 = 86_400;

/// A fact `id` about `e` said and valid from `at`.
fn said(id: &str, e: &str, at: i64) -> Fact {
    fact(id, e, &format!("Said in {id}."), at, at)
}

/// `f` as `source` said it.
fn from(source: &str, f: Fact) -> Fact {
    Fact {
        provenance: Provenance {
            source_ref: source.into(),
            ..f.provenance
        },
        ..f
    }
}

/// The ids of `facts`, in order.
fn ids(facts: &[c7::Fact]) -> Vec<&str> {
    facts.iter().filter_map(|f| f.fact_id.as_deref()).collect()
}

/// Ada (`p-ada`) with the facts `f-boat` and `f-city`, her `city`, and Bob (`p-bob`) with `f-chess`,
/// all said at [`T0`], and a summary of each from a second later: Ada's cites both her facts.
fn summed() -> Garden {
    let mut g = lexical_garden(
        &[("p-ada", "Ada"), ("p-bob", "Bob")],
        &[
            from("c8:7", said("f-boat", "p-ada", T0)),
            attributed("city", said("f-city", "p-ada", T0)),
            said("f-chess", "p-bob", T0),
        ],
    );
    summarise(&mut g, "p-ada", &["f-boat", "f-city"], T0 + 1);
    summarise(&mut g, "p-bob", &["f-chess"], T0 + 1);
    g
}

#[test]
fn people_are_offered_owner_first_then_important_then_by_facts_until_their_summary_is_stored() {
    let mut store = people_store(&[
        ("p-poor", "Pia"),
        ("p-mid", "Mel"),
        ("p-rich", "Rob"),
        ("p-dear", "Dora"),
        ("p-blank", "Bea"),
        ("p-gone", "Gil"),
    ]);
    store
        .keep_owner("Ada Example", &["Ada".to_owned()])
        .unwrap();
    store
        .upsert_entity(&entity("i-boat", EntityKind::Item, "Boat", &[]))
        .unwrap();
    let mut facts = vec![
        said("f-owner", OWNER, T0),
        said("f-dear", "p-dear", T0),
        said("f-poor", "p-poor", T0),
        said("f-gone", "p-gone", T0),
    ];
    for (e, n) in [("p-mid", 2), ("p-rich", 3), ("i-boat", 4)] {
        facts.extend((0..n).map(|i| said(&format!("f-{e}-{i}"), e, T0 - i)));
    }
    store.insert_facts(&facts).unwrap();
    for id in ["p-dear", "p-blank"] {
        set_important(&mut store, &entity_id(id), true, T0).unwrap();
    }
    let mut g = lexical(store);
    merge(&mut g, "p-gone", "p-mid", T0 + 1);
    let before = all_rows(g.store());
    let offered = |g: &Garden, now: i64| -> Vec<String> {
        let page = due_page(g, 3, None, &[], now);
        assert!(!page.more);
        page.people.into_iter().map(|p| p.entity).collect()
    };
    assert_eq!(offered(&g, T0 + 2), [OWNER, "p-dear", "p-mid", "p-rich"]);
    assert_eq!(all_rows(g.store()), before, "a take only reads");

    let page = due_page(&g, 3, None, &[], T0 + 2);
    let owner = &page.people[0];
    assert_eq!(
        (owner.name.as_str(), owner.owner, owner.aliases.as_slice()),
        ("Ada Example", true, &["Ada".to_owned()][..])
    );
    assert_eq!(ids(&owner.facts), ["f-owner"]);
    let rich = &page.people[3];
    assert!(!rich.owner && !rich.facts_cut && !rich.aliases_cut);
    assert_eq!(ids(&rich.facts), ["f-p-rich-0", "f-p-rich-1", "f-p-rich-2"]);

    summarise(&mut g, "p-rich", &["f-p-rich-1"], T0 + 3);
    assert_eq!(offered(&g, T0 + 4), [OWNER, "p-dear", "p-mid"]);
    let summary = summary_of(&g, "p-rich", T0 + 4);
    let added = said("f-new", "p-rich", T0 + 5);
    g.store_mut().insert_fact(&added).unwrap();
    assert_eq!(offered(&g, T0 + 6), [OWNER, "p-dear", "p-rich", "p-mid"]);
    assert!(summary.is_some());
    assert_eq!(summary_of(&g, "p-rich", T0 + 6), summary);
}

#[test]
fn a_summary_rests_on_the_current_facts_the_owner_sees_none_secret_forgotten_or_unconfirmed() {
    let old = T0 - i64::from(STALE_SECONDS) - 1;
    let ada = |id: &str, at: i64| said(id, "p-ada", at);
    let mut g = lexical_garden(
        &[("p-ada", "Ada Example")],
        &[
            ada("f-plain", T0 - 1),
            Fact {
                sensitivity: Sensitivity::Private,
                ..ada("f-private", T0 - 2)
            },
            attributed("birthday", ada("f-birthday", old)),
            attributed("city", ada("f-city", old)),
            from("c8:7", ada("f-forgotten", T0 - 3)),
            ada("f-retracted", T0 - 4),
            Fact {
                sensitivity: Sensitivity::Secret {
                    vault_ref: "vault:ada-papers".into(),
                },
                ..ada("f-secret", T0 - 5)
            },
            Fact {
                expires_at: Some(T0),
                ..ada("f-expired", T0 - 6)
            },
            Fact {
                valid_to: Some(T0),
                ..ada("f-past", T0 - 7)
            },
            Fact {
                valid_from: T0 + 9,
                ..ada("f-upcoming", T0 - 8)
            },
        ],
    );
    let retracted = FactId("f-retracted".into());
    g.store_mut().supersede(&retracted, T0 - 1).unwrap();
    accept(&mut g, &cand("Ada Example", "Ada keeps bees."), T0 - 1);
    ask_forget(&mut g, "c8:7", false, T0 - 1);
    let offered = due(&g, "p-ada", T0).unwrap();
    assert_eq!(ids(&offered.facts), ["f-plain", "f-private", "f-birthday"]);
}

#[test]
fn no_candidate_of_an_unconfirmed_attribute_is_offered() {
    let city = |id: &str, e: &str, kind: SourceKind, at: i64| {
        let base = attributed("city", said(id, e, at));
        Fact {
            provenance: Provenance {
                kind,
                ..base.provenance
            },
            ..base
        }
    };
    let old = T0 - i64::from(STALE_SECONDS) - DAY;
    let guess = Fact {
        sensitivity: Sensitivity::Private,
        ..city("f-guess", "p-bob", SourceKind::Agent, T0 - DAY)
    };
    let mut g = lexical_garden(
        &[("p-ada", "Ada"), ("p-bob", "Bob")],
        &[
            city("f-told", "p-ada", SourceKind::Raw, old),
            said("f-boat", "p-ada", T0 - DAY),
            guess,
        ],
    );
    merge(&mut g, "p-bob", "p-ada", T0);
    let shown = card(&g, "p-ada", T0).attributes.remove(0);
    assert_eq!((shown.unconfirmed, shown.others.len()), (true, 1));
    let offered = due(&g, "p-ada", T0).unwrap();
    assert_eq!(ids(&offered.facts), ["f-boat"]);
}

#[test]
fn a_forgotten_fact_a_merge_moved_before_the_night_is_not_offered() {
    let mut g = summed();
    ask_forget(&mut g, "c8:7", false, T0 + 2);
    merge(&mut g, "p-ada", "p-bob", T0 + 3);
    let offered = due(&g, "p-bob", T0 + 4).unwrap();
    let mut texts: Vec<&str> = offered.facts.iter().map(|f| f.fact.as_str()).collect();
    texts.sort_unstable();
    assert_eq!(texts, ["Said in f-chess.", "Said in f-city."]);
}

/// The pages of the people due at `now`, at most `limit` each, by a caller that stores no summary
/// and skips everyone it was given.
fn walk(g: &Garden, limit: u64, now: i64) -> Vec<Vec<c7::SummaryPerson>> {
    let (mut pages, mut skip) = (Vec::new(), Vec::new());
    loop {
        let next = due_page(g, 1, Some(limit), &skip, now);
        assert_ne!(next.people, [], "a page before the end has people");
        skip.extend(next.people.iter().map(|p| p.entity.clone()));
        pages.push(next.people);
        if !next.more {
            return pages;
        }
    }
}

#[test]
fn a_caller_that_skips_the_people_it_failed_on_walks_the_rest_within_both_bounds() {
    // Dashes, since the index transliterates every letter, slowly in an unoptimised build.
    let long = "-".repeat(30 * 1024);
    let remark = |e: &str, i: i64| {
        let id = format!("f-{e}-{i:02}");
        fact(&id, e, &format!("{id} {long}"), T0 - i, T0 - i)
    };
    let mut facts = vec![said("f-ada", "p-ada", T0)];
    for (e, n) in [("p-big", 30), ("p-cy", 10), ("p-dee", 9)] {
        facts.extend((0..n).map(|i| remark(e, i)));
    }
    let people = [
        ("p-ada", "Ada"),
        ("p-big", "Bob"),
        ("p-cy", "Cy"),
        ("p-dee", "Dee"),
    ];
    let mut g = lexical_garden(&people, &facts);
    let named = |pages: &[Vec<c7::SummaryPerson>]| -> Vec<Vec<String>> {
        let page = |p: &Vec<c7::SummaryPerson>| p.iter().map(|p| p.entity.clone()).collect();
        pages.iter().map(page).collect()
    };
    let pages = walk(&g, 100, T0);
    assert_eq!(
        named(&pages),
        [vec!["p-big"], vec!["p-cy"], vec!["p-dee", "p-ada"]]
    );
    let cut: Vec<bool> = pages.iter().flatten().map(|p| p.facts_cut).collect();
    assert_eq!(cut, [true, false, false, false]);
    let big = &pages[0][0];
    assert!((10..30).contains(&big.facts.len()), "{}", big.facts.len());
    assert_eq!(big.facts[0].fact_id.as_deref(), Some("f-p-big-00"));
    assert_eq!(
        named(&walk(&g, 1, T0)),
        [vec!["p-big"], vec!["p-cy"], vec!["p-dee"], vec!["p-ada"]]
    );

    summarise_first(&mut g, "f-p-big-29");
    assert!(summary_of(&g, "p-big", T0).is_some());
    let left = due_page(&g, 1, Some(1), &[], T0);
    assert_eq!(left.people[0].entity, "p-cy");
}

/// Stores a summary of the first person due at [`T0`] that rests on `cited`.
fn summarise_first(g: &mut Garden, cited: &str) {
    let first = due_page(g, 1, Some(1), &[], T0).people.remove(0);
    let item = c7::SummaryWritten {
        entity: first.entity,
        basis: first.basis,
        statements: vec![statement("A person of many remarks.", &[cited])],
    };
    let outcome = hand(g, vec![item], T0).remove(0);
    assert_eq!(outcome.outcome, c7::SummaryOutcome::Stored);
}

/// A summary of `entity` from `basis`.
fn written(entity: &str, basis: &str, statements: Vec<c7::SummaryStatement>) -> c7::SummaryWritten {
    c7::SummaryWritten {
        entity: entity.into(),
        basis: basis.into(),
        statements,
    }
}

#[test]
fn a_stored_summary_replaces_the_previous_one_and_says_when_and_by_whom_it_was_written() {
    let mut g = summed();
    let bees = said("f-bees", "p-ada", T0 + 2);
    g.store_mut().insert_fact(&bees).unwrap();
    let basis = due(&g, "p-ada", T0 + 3).unwrap().basis;
    let statements = vec![
        statement("Ada keeps bees.", &["f-bees"]),
        statement("She sails near her town.", &["f-boat", "f-city"]),
    ];
    let item = written("p-ada", &basis, statements.clone());
    let outcome = hand(&mut g, vec![item], T0 + 3).remove(0);
    assert_eq!(outcome.outcome, c7::SummaryOutcome::Stored);
    let shown = summary_of(&g, "p-ada", T0 + 4).unwrap();
    assert_eq!(shown.statements, statements);
    assert_eq!(
        (shown.model.as_str(), shown.prompt_version.as_str()),
        ("sample-model", "summary-v1")
    );
    assert_eq!(shown.written_at, (T0 + 3) as f64);
    assert_eq!(due(&g, "p-ada", T0 + 4), None);
}

#[test]
fn a_summary_that_breaks_a_rule_is_refused_by_itself_and_the_previous_one_stays() {
    use c7::SummaryRefusal as R;
    let mut g = summed();
    let past = Fact {
        valid_to: Some(T0 - 1),
        ..said("f-past", "p-ada", T0 - 9)
    };
    let news = [past, said("f-bees", "p-ada", T0), said("f-go", "p-bob", T0)];
    g.store_mut().insert_facts(&news).unwrap();
    let now = T0 + 2;
    let ada = due(&g, "p-ada", now).unwrap().basis;
    let bob = due(&g, "p-bob", now).unwrap().basis;
    let one = |text: &str, cited: &[&str]| vec![statement(text, cited)];
    let good = || one("Ada keeps bees.", &["f-bees"]);
    let cases = [
        (R::Empty, "p-ada", &ada, Vec::new()),
        (R::Empty, "p-ada", &ada, one(" \n", &["f-bees"])),
        (R::TooLong, "p-ada", &ada, vec![good().remove(0); 11]),
        (
            R::TooLong,
            "p-ada",
            &ada,
            one(&"a".repeat(2_001), &["f-bees"]),
        ),
        (R::TooLong, "p-ada", &ada, one("Bees.", &["f-bees"; 101])),
        (
            R::Uncited,
            "p-ada",
            &ada,
            [good(), one("Ada is kind.", &[])].concat(),
        ),
        (R::UnknownPerson, "p-nobody", &ada, good()),
        (R::OutdatedBasis, "p-ada", &bob, good()),
        (
            R::UnknownFact,
            "p-ada",
            &ada,
            one("Ada keeps bees.", &["f-bees", "f-none"]),
        ),
        (
            R::OtherPerson,
            "p-ada",
            &ada,
            one("Ada plays go.", &["f-go"]),
        ),
        (
            R::ExcludedFact,
            "p-ada",
            &ada,
            one("Ada rowed.", &["f-past"]),
        ),
    ];
    let before = all_rows(g.store());
    let kept = summary_of(&g, "p-ada", now);
    assert!(kept.is_some());
    let mut items = Vec::new();
    for (reason, entity, basis, statements) in cases {
        let item = written(entity, basis, statements);
        let refused = c7::SummaryDoneItem {
            entity: entity.into(),
            outcome: c7::SummaryOutcome::Refused,
            reason: Some(reason),
        };
        assert_eq!(hand(&mut g, vec![item.clone()], now), [refused]);
        items.push(item);
    }
    assert_eq!(all_rows(g.store()), before, "a refusal writes nothing");
    assert_eq!(summary_of(&g, "p-ada", now), kept);

    let longest = one(&"é".repeat(2_000), &["f-go"; 100]);
    items.push(written("p-bob", &bob, longest));
    let outcomes = hand(&mut g, items, now);
    let (last, refused) = outcomes.split_last().unwrap();
    assert_eq!(last.outcome, c7::SummaryOutcome::Stored);
    assert!(refused.iter().all(|o| o.reason.is_some()));
    assert_eq!(summary_of(&g, "p-ada", now), kept);
}

#[test]
fn a_basis_is_outdated_once_the_facts_changed_after_the_take() {
    let mut g = summed();
    let chess = FactId("f-chess".into());
    let go = said("f-go", "p-bob", T0 + 2);
    g.store_mut().insert_fact(&go).unwrap();
    let basis = due(&g, "p-bob", T0 + 3).unwrap().basis;
    g.store_mut().supersede(&chess, T0 + 4).unwrap();
    let item = written("p-bob", &basis, vec![statement("Bob plays go.", &["f-go"])]);
    let outcome = hand(&mut g, vec![item], T0 + 5).remove(0);
    assert_eq!(outcome.reason, Some(c7::SummaryRefusal::OutdatedBasis));
    assert_eq!(summary_of(&g, "p-bob", T0 + 5), None);
}

#[test]
fn a_call_without_summaries_or_without_its_author_is_invalid() {
    let mut g = summed();
    let item = written("p-ada", "any", Vec::new());
    let long = "m".repeat(201);
    for (model, prompt_version, items) in [
        ("m", "v", Vec::new()),
        ("m", "v", vec![item.clone(); 101]),
        (" ", "v", vec![item.clone()]),
        ("m", "", vec![item.clone()]),
        (long.as_str(), "v", vec![item]),
    ] {
        let req = c7::SummaryDoneRequest {
            model: model.into(),
            prompt_version: prompt_version.into(),
            items,
        };
        let answer = g.garden_summary_done(&req, T0 + 2);
        assert!(matches!(answer, Err(ApiError::Invalid(_))), "{answer:?}");
    }
}

/// Ada's summary is shown just before `then` and hidden from then on once `change` ran, and reads
/// write nothing, while Bob's stays.
fn hides(then: i64, change: impl FnOnce(&mut Garden)) -> Garden {
    let mut g = summed();
    assert!(summary_of(&g, "p-ada", then - 1).is_some());
    change(&mut g);
    let before = all_rows(g.store());
    assert_eq!(summary_of(&g, "p-ada", then), None);
    assert!(summary_of(&g, "p-bob", then).is_some());
    assert_eq!(all_rows(g.store()), before);
    g
}

#[test]
fn a_forget_hides_the_summary_from_when_it_is_asked_until_its_undo_or_for_good_once_cleared() {
    let ask = |g: &mut Garden| ask_forget(g, "c8:7", false, T0 + 9);
    let mut g = hides(T0 + 10, ask);
    ask_forget(&mut g, "c8:7", true, T0 + 11);
    assert!(summary_of(&g, "p-ada", T0 + 11).is_some());

    let mut g = hides(T0 + 10, ask);
    clear_forgotten(&mut g, T0 + 11);
    assert_eq!(summary_of(&g, "p-ada", T0 + 11), None);
}

#[test]
fn a_closed_fact_hides_the_summary() {
    hides(T0 + 10, |g| {
        let boat = FactId("f-boat".into());
        g.store_mut().supersede(&boat, T0 + 10).unwrap();
    });
}

/// Runs `sql` on the fact `f-boat` of `g`.
fn alter(g: &mut Garden, sql: &str) {
    let sql = format!("UPDATE facts SET {sql} WHERE id = 'f-boat'");
    assert_eq!(g.store_mut().conn().execute(&sql, []).unwrap(), 1);
}

#[test]
fn an_expired_an_ended_and_a_secret_fact_each_hide_the_summary() {
    let then = T0 + 10;
    for change in [
        format!("expires_at = {then}"),
        format!("valid_to = {then}"),
        "sensitivity = 'secret', vault_ref = 'vault:ada-boat'".to_owned(),
    ] {
        hides(then, |g| alter(g, &change));
    }
}

#[test]
fn a_value_that_became_unconfirmed_hides_the_summary() {
    hides(T0 + i64::from(STALE_SECONDS) + 1, |_| {});
}

#[test]
fn a_new_fact_that_is_not_cited_leaves_the_summary_shown_and_makes_it_due() {
    let mut g = summed();
    let kept = summary_of(&g, "p-ada", T0 + 2);
    assert_eq!(due(&g, "p-ada", T0 + 2), None);
    let bees = said("f-bees", "p-ada", T0 + 3);
    g.store_mut().insert_fact(&bees).unwrap();
    assert!(kept.is_some());
    assert_eq!(summary_of(&g, "p-ada", T0 + 3), kept);
    assert!(due(&g, "p-ada", T0 + 3).is_some());
}

/// None of `people` has a summary at `now`, stored or shown, and each is due one.
fn dropped(g: &Garden, people: &[&str], now: i64) {
    let rows = all_rows(g.store());
    let stored = rows.iter().filter(|r| r.starts_with("person_summaries:"));
    assert_eq!(stored.count(), 0);
    for id in people {
        assert_eq!(summary_of(g, id, now), None, "{id}");
        assert!(due(g, id, now).is_some(), "{id}");
    }
}

#[test]
fn a_merge_and_its_undo_each_drop_the_summaries_of_both_sides() {
    let mut g = summed();
    let id = merge(&mut g, "p-bob", "p-ada", T0 + 10);
    dropped(&g, &["p-ada"], T0 + 10);
    summarise(&mut g, "p-ada", &["f-boat"], T0 + 11);
    g.store_mut().unmerge(id, "owner", T0 + 12).unwrap();
    dropped(&g, &["p-ada", "p-bob"], T0 + 12);
}

#[test]
fn a_merge_across_kinds_and_its_undo_each_drop_the_summary_of_the_person() {
    let mut g = summed();
    let mut store = g.store_mut();
    let clear = "DELETE FROM person_summaries WHERE entity = 'p-bob'";
    store.conn().execute(clear, []).unwrap();
    store
        .upsert_entity(&entity("i-ada", EntityKind::Item, "Ada's boat", &[]))
        .unwrap();
    store.insert_fact(&said("f-hull", "i-ada", T0)).unwrap();
    let (item, person) = (entity_id("i-ada"), entity_id("p-ada"));
    let merged = store
        .merge_across_kinds(&item, &person, &MergeOrigin::new("night"), T0 + 10)
        .unwrap();
    drop(store);
    dropped(&g, &["p-ada"], T0 + 10);
    summarise(&mut g, "p-ada", &["f-boat"], T0 + 11);
    g.store_mut().unmerge(merged.id, "owner", T0 + 12).unwrap();
    dropped(&g, &["p-ada"], T0 + 12);
}

#[test]
fn a_split_and_its_undo_each_drop_the_summaries_of_both_sides() {
    let mut g = lexical_garden(
        &[("p-ada", "Ada"), ("p-bob", "Bob")],
        &[
            said("f-boat", "p-ada", T0),
            said("f-rye", "p-ada", T0),
            said("f-chess", "p-bob", T0),
        ],
    );
    let write = |g: &mut Garden, now: i64| {
        summarise(g, "p-ada", &["f-boat"], now);
        summarise(g, "p-bob", &["f-chess"], now);
    };
    write(&mut g, T0 + 1);
    let order = SplitOrder {
        entity: entity_id("p-ada"),
        facts: vec![FactId("f-rye".into())],
        into: SplitInto::Existing(entity_id("p-bob")),
        by: "owner".into(),
        reason: None,
    };
    let split = g.store_mut().split(&order, T0 + 10).unwrap();
    dropped(&g, &["p-ada", "p-bob"], T0 + 10);
    write(&mut g, T0 + 11);
    g.store_mut().unsplit(split.id, "owner", T0 + 12).unwrap();
    dropped(&g, &["p-ada", "p-bob"], T0 + 12);
}

#[test]
fn a_summary_writes_its_own_row_alone_and_no_search_or_pointer_returns_it() {
    let people = people_store(&[("p-ada", "Ada")]);
    let mut g = lexical_with(people, open_gate());
    let boat = said("f-boat", "p-ada", T0);
    g.store_mut().insert_fact(&boat).unwrap();
    let before = all_rows(g.store());
    let basis = due(&g, "p-ada", T0).unwrap().basis;
    let text = "Zanzibar is where she sails.";
    let item = written("p-ada", &basis, vec![statement(text, &["f-boat"])]);
    let outcome = hand(&mut g, vec![item], T0).remove(0);
    assert_eq!(outcome.outcome, c7::SummaryOutcome::Stored);

    let mut after = all_rows(g.store());
    after.retain(|r| !r.starts_with("person_summaries:"));
    assert_eq!(after, before);
    let found = searched(&mut g, None, "Zanzibar", None, Some(true), None, T0);
    assert_eq!(found, []);
    let pointers = pointed(&g, None, "Zanzibar sails", None, Some(true), T0);
    assert_eq!(pointers, Vec::<String>::new());
}
