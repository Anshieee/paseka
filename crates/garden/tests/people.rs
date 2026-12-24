//! C7 `people` and `person_important` (ADR-0178 section 10): the page of people, its order, search
//! and bounds, which facts it counts, and the owner's mark over merges, their undo and a garden
//! rebuilt from the archive. All people are fictional.

#![allow(missing_docs, clippy::unwrap_used, clippy::cast_precision_loss)]

mod support;

use paseka_garden::api::{ApiError, Garden};
use paseka_garden::decisions::{Decision, DecisionKind};
use paseka_garden::model::{EntityKind, Fact, Sensitivity};
use paseka_garden::people::MAX_PAGE_BYTES;
use paseka_garden::store::{MergeOrigin, OWNER, Store, StoreError};
use paseka_garden::wire::c7;
use serde_json::json;
use support::{
    DECIDED, accept, archive_decisions, archive_records, attributed, bulk_import, cand, entity,
    entity_id, entity_named, fact, fed, lexical, lexical_garden, settle, unresolved_garden,
};

/// When the tests read and mark, after every fact but those a test writes later.
const NOW: i64 = DECIDED;

/// When a rebuilt garden takes the old journal.
const APPLIED: i64 = DECIDED + 100;

/// The page of at most `limit` people matching `q` after `offset` others at `now`, within its
/// bound of bytes.
fn page(g: &Garden, q: Option<&str>, limit: u64, offset: u64, now: i64) -> c7::PeopleResponse {
    let req = c7::PeopleRequest {
        q: q.map(Into::into),
        limit: Some(limit),
        offset: Some(offset),
    };
    let answer = g.garden_people(&req, now).unwrap();
    assert!(serde_json::to_vec(&answer).unwrap().len() <= MAX_PAGE_BYTES);
    answer
}

/// Everyone in pages of at most `limit`, each page starting where the last one ended.
fn walk(g: &Garden, limit: u64) -> Vec<c7::PeopleResponse> {
    let (mut pages, mut offset) = (Vec::new(), 0);
    loop {
        let next = page(g, None, limit, offset, NOW);
        assert_ne!(next.people, [], "a page before the end has people");
        offset += u64::try_from(next.people.len()).unwrap();
        let more = next.more;
        pages.push(next);
        if !more {
            return pages;
        }
    }
}

fn ids(people: &[c7::Person]) -> Vec<&str> {
    people.iter().map(|p| p.entity.as_str()).collect()
}

/// Sets or clears the mark of `id` at `at`; the answer's entity.
fn mark(g: &mut Garden, id: &str, important: bool, at: i64) -> String {
    let req = c7::PersonImportantRequest {
        entity: id.into(),
        important,
    };
    let answer = g.garden_person_important(&req, at).unwrap();
    assert_eq!(answer.important, important);
    answer.entity
}

/// The names of the people that are important.
fn important(g: &Garden) -> Vec<String> {
    let everyone = page(g, None, 200, 0, NOW).people;
    everyone
        .into_iter()
        .filter(|p| p.important)
        .map(|p| p.name)
        .collect()
}

/// Merges `from` into `into` at `at` for the night; the merge's id.
fn merge(g: &mut Garden, from: &str, into: &str, at: i64) -> i64 {
    let night = MergeOrigin::new("night");
    g.store_mut()
        .merge_entities(&entity_id(from), &entity_id(into), &night, at)
        .unwrap()
        .id
}

/// Performs the decisions of `old` in `new` at `at`; the report's lines.
fn apply(new: &mut Garden, old: &mut Garden, at: i64) -> Vec<String> {
    new.store_mut()
        .apply_decisions(&mut old.store_mut(), at)
        .unwrap()
        .lines()
}

/// Ada, Bob and Cy, without facts.
fn three() -> Garden {
    lexical_garden(&[("p-ada", "Ada"), ("p-bob", "Bob"), ("p-cy", "Cy")], &[])
}

#[test]
fn people_come_important_first_then_by_facts_last_fact_name_and_id_page_by_page() {
    let mut store = Store::open_in_memory().unwrap();
    store
        .keep_owner("Ada Example", &["Ada".to_owned()])
        .unwrap();
    for (id, kind, name) in [
        ("p-gil", EntityKind::Person, "Gil"),
        ("p-eve-2", EntityKind::Person, "Eve"),
        ("p-eve-1", EntityKind::Person, "Eve"),
        ("p-dee", EntityKind::Person, "Dee"),
        ("p-cy", EntityKind::Person, "Cy"),
        ("p-bob", EntityKind::Person, "Bob"),
        ("p-fay", EntityKind::Person, "Fay"),
        ("p-hal", EntityKind::Person, "Hal"),
        ("i-boat", EntityKind::Item, "Boat"),
    ] {
        store
            .upsert_entity_unresolved(&entity(id, kind, name, &[]))
            .unwrap();
    }
    let said = |id: &str, e: &str, at: i64| fact(id, e, &format!("Said in {id}."), at, at);
    store
        .insert_facts(&[
            said("f-1", "p-bob", NOW - 90),
            said("f-2", "p-bob", NOW - 80),
            said("f-3", "p-cy", NOW - 20),
            said("f-4", "p-dee", NOW - 50),
            said("f-5", "p-eve-1", NOW - 50),
            said("f-6", "p-eve-2", NOW - 50),
            said("f-7", "p-hal", NOW - 95),
            said("f-8", "i-boat", NOW - 10),
        ])
        .unwrap();
    let mut g = lexical(store);
    mark(&mut g, "p-gil", true, NOW);
    mark(&mut g, "p-hal", true, NOW);

    let everyone = page(&g, None, 200, 0, NOW);
    assert_eq!(
        ids(&everyone.people),
        [
            "p-hal", "p-gil", "p-bob", "p-cy", "p-dee", "p-eve-1", "p-eve-2", OWNER, "p-fay"
        ]
    );
    assert_eq!((everyone.total, everyone.more), (9, false));
    let bob = c7::Person {
        entity: "p-bob".into(),
        name: "Bob".into(),
        aliases: Vec::new(),
        facts: 2,
        last_fact_at: Some((NOW - 80) as f64),
        important: false,
        owner: false,
    };
    assert_eq!(everyone.people[2], bob);
    let owner = c7::Person {
        entity: OWNER.into(),
        name: "Ada Example".into(),
        aliases: vec!["Ada".into()],
        facts: 0,
        last_fact_at: None,
        important: false,
        owner: true,
    };
    assert_eq!(everyone.people[7], owner);

    let pages = walk(&g, 2);
    assert_eq!(pages.len(), 5);
    assert!(pages.iter().all(|p| p.total == 9));
    let walked: Vec<c7::Person> = pages.into_iter().flat_map(|p| p.people).collect();
    assert_eq!(walked, everyone.people);
    let past = page(&g, None, 2, 9, NOW);
    assert_eq!((past.people, past.total, past.more), (vec![], 9, false));
}

#[test]
fn q_matches_part_of_a_name_or_an_alias_as_plain_text() {
    let mut store = Store::open_in_memory().unwrap();
    let people: [(&str, &str, &[&str]); 4] = [
        ("p-ada", "100% Ada", &[]),
        ("p-bo", "Ada_Bo", &["Boat Keeper"]),
        ("p-cy", "Cy", &["Five% Cy", "Old  Cy"]),
        ("p-kit", "O\"Neil 'Kit'", &[]),
    ];
    for (id, name, aliases) in people {
        store
            .upsert_entity(&entity(id, EntityKind::Person, name, aliases))
            .unwrap();
    }
    let g = lexical(store);
    let cases: [(&str, &[&str]); 9] = [
        ("%", &["p-ada", "p-cy"]),
        ("0%", &["p-ada"]),
        ("_", &["p-bo"]),
        ("NEIL 'k", &["p-kit"]),
        ("l\" OR", &[]),
        (" ada ", &["p-ada", "p-bo"]),
        ("oat  keep", &["p-bo"]),
        ("old cy", &["p-cy"]),
        ("  ", &["p-ada", "p-bo", "p-cy", "p-kit"]),
    ];
    for (q, found) in cases {
        let answer = page(&g, Some(q), 200, 0, NOW);
        assert_eq!(ids(&answer.people), found, "{q:?}");
        assert_eq!(usize::try_from(answer.total).unwrap(), found.len(), "{q:?}");
    }
    let second = page(&g, Some("ada"), 1, 1, NOW);
    assert_eq!(ids(&second.people), ["p-bo"]);
    assert_eq!((second.total, second.more), (2, false));
}

#[test]
fn a_crowd_with_long_names_is_paged_whole_within_the_bound_of_bytes() {
    let mut store = Store::open_in_memory().unwrap();
    let long = "x".repeat(3_000);
    store
        .atomically(|s| -> Result<(), StoreError> {
            for i in 0..2_000 {
                let name = format!("Person {i:04} {long}");
                let id = format!("p-{i:04}");
                s.upsert_entity_unresolved(&entity(&id, EntityKind::Person, &name, &[]))?;
            }
            s.upsert_entity_unresolved(&entity("p-zed", EntityKind::Person, "Zed", &[]))
        })
        .unwrap();
    let said: Vec<Fact> = (0..3_000)
        .map(|i| {
            let at = NOW - 3_000 + i;
            fact(&format!("f-{i}"), "p-zed", &format!("Remark {i}."), at, at)
        })
        .collect();
    store.insert_facts(&said).unwrap();
    let g = lexical(store);

    let pages = walk(&g, 200);
    assert!(pages[0].people.len() < 200, "the bytes end the page");
    let zed = &pages[0].people[0];
    assert_eq!((zed.entity.as_str(), zed.facts), ("p-zed", 3_000));
    assert!(pages.iter().all(|p| p.total == 2_001));
    let walked: Vec<&str> = pages.iter().flat_map(|p| ids(&p.people)).collect();
    let mut want = vec!["p-zed".to_owned()];
    want.extend((0..2_000).map(|i| format!("p-{i:04}")));
    assert_eq!(walked, want);
}

#[test]
fn a_person_larger_than_a_page_is_cut_and_the_walk_goes_on() {
    let mut store = Store::open_in_memory().unwrap();
    let huge = |c: &str| c.repeat(200 * 1024);
    let (first, second, third) = (huge("a"), huge("b"), huge("c"));
    let named = "z".repeat(600 * 1024);
    let people: [(&str, &str, &[&str]); 3] = [
        ("p-many", "Many", &[&first, &second, &third]),
        ("p-next", "Next", &["Nex"]),
        ("p-named", &named, &["Zed"]),
    ];
    for (id, name, aliases) in people {
        store
            .upsert_entity(&entity(id, EntityKind::Person, name, aliases))
            .unwrap();
    }
    let pages = walk(&lexical(store), 200);
    let shown: Vec<Vec<&str>> = pages.iter().map(|p| ids(&p.people)).collect();
    assert_eq!(shown, [vec!["p-many"], vec!["p-next", "p-named"]]);
    assert_eq!(pages[0].people[0].aliases, [first, second]);
    let cut = &pages[1].people[1];
    assert_eq!(cut.name.chars().count(), 240);
    assert_eq!(cut.aliases, ["Zed"]);
}

#[test]
fn only_the_facts_the_owners_readers_see_are_counted_and_a_merged_away_person_is_not_listed() {
    let said = |id: &str, at: i64| fact(id, "p-ada", &format!("Said in {id}."), at, at);
    let mut g = lexical_garden(
        &[("p-ada", "Ada Example"), ("p-bob", "Bob")],
        &[
            said("f-plain", NOW - 900),
            attributed("city", said("f-old-city", NOW - 800)),
            attributed("city", said("f-new-city", NOW - 500)),
            Fact {
                sensitivity: Sensitivity::Private,
                ..said("f-private", NOW - 400)
            },
            Fact {
                sensitivity: Sensitivity::Secret {
                    vault_ref: "vault:ada-passport".into(),
                },
                ..said("f-secret", NOW - 300)
            },
            Fact {
                expires_at: Some(NOW - 10),
                ..said("f-expired", NOW - 200)
            },
        ],
    );
    let counted = |g: &Garden, n: u64, last: i64, now: i64| {
        let ada = &page(g, Some("ada example"), 50, 0, now).people[0];
        assert_eq!((ada.facts, ada.last_fact_at), (n, Some(last as f64)));
    };
    counted(&g, 3, NOW - 400, NOW);

    accept(&mut g, &cand("Ada Example", "Ada Example keeps bees."), NOW);
    counted(&g, 3, NOW - 400, NOW + 1);
    settle(&mut g.store_mut(), NOW + 1);
    counted(&g, 4, NOW, NOW + 1);

    merge(&mut g, "p-ada", "p-bob", NOW + 10);
    let everyone = page(&g, None, 50, 0, NOW + 10);
    assert_eq!(ids(&everyone.people), ["p-bob"]);
    assert_eq!(everyone.total, 1);
    assert_eq!(everyone.people[0].aliases, ["Ada Example"]);
    counted(&g, 4, NOW, NOW + 10);
}

#[test]
fn a_mark_follows_a_merge_either_way_and_an_undo_gives_it_back_to_its_side() {
    let mut g = three();
    assert_eq!(mark(&mut g, "p-ada", true, NOW), "p-ada");
    for (from, into, merged) in [("p-ada", "p-bob", "Bob"), ("p-bob", "p-ada", "Ada")] {
        let id = merge(&mut g, from, into, NOW);
        assert_eq!(important(&g), [merged]);
        g.store_mut().unmerge(id, "owner", NOW).unwrap();
        assert_eq!(
            important(&g),
            ["Ada"],
            "after the undo of {from} into {into}"
        );
    }
}

#[test]
fn a_mark_follows_a_merge_of_a_merge_and_each_undo() {
    let mut g = three();
    mark(&mut g, "p-ada", true, NOW);
    let first = merge(&mut g, "p-ada", "p-bob", NOW);
    let second = merge(&mut g, "p-bob", "p-cy", NOW + 1);
    assert_eq!(important(&g), ["Cy"]);
    g.store_mut().unmerge(second, "owner", NOW + 2).unwrap();
    assert_eq!(important(&g), ["Bob"]);
    g.store_mut().unmerge(first, "owner", NOW + 3).unwrap();
    assert_eq!(important(&g), ["Ada"]);
}

#[test]
fn a_clear_after_a_merge_clears_both_sides_for_good() {
    let mut g = three();
    mark(&mut g, "p-ada", true, NOW);
    mark(&mut g, "p-bob", true, NOW);
    let id = merge(&mut g, "p-ada", "p-bob", NOW);
    assert_eq!(mark(&mut g, "p-ada", false, NOW + 1), "p-bob");
    assert_eq!(important(&g), Vec::<String>::new());
    g.store_mut().unmerge(id, "owner", NOW + 2).unwrap();
    assert_eq!(important(&g), Vec::<String>::new());
}

#[test]
fn a_change_of_a_mark_is_one_journal_entry_and_a_repeat_or_a_refusal_writes_nothing() {
    let mut g = three();
    g.store_mut()
        .upsert_entity(&entity("i-boat", EntityKind::Item, "Boat", &[]))
        .unwrap();
    mark(&mut g, "p-ada", true, NOW);
    let set = Decision {
        id: 1,
        at: NOW,
        by: "owner".into(),
        kind: DecisionKind::PersonImportant,
        payload: json!({
            "person": {"kind": "person", "name": "Ada", "aliases": []},
            "important": true,
        }),
    };
    assert_eq!(g.store().decisions().unwrap(), [set]);

    let before = g.store().revision().unwrap();
    mark(&mut g, "p-ada", true, NOW + 1);
    mark(&mut g, "p-bob", false, NOW + 1);
    let asked = |entity: &str| c7::PersonImportantRequest {
        entity: entity.into(),
        important: true,
    };
    let unknown = g.garden_person_important(&asked("p-nobody"), NOW + 1);
    assert!(matches!(unknown, Err(ApiError::Unknown(_))), "{unknown:?}");
    let item = g.garden_person_important(&asked("i-boat"), NOW + 1);
    assert!(matches!(item, Err(ApiError::Invalid(_))), "{item:?}");
    assert_eq!(g.store().revision().unwrap(), before);
    assert_eq!(important(&g), ["Ada"]);
}

#[test]
fn a_rebuilt_garden_takes_each_set_and_clear_of_the_old_journal_once() {
    let mut old = fed(false, &archive_records());
    let ada = entity_named(old.store(), "Ada Example").0;
    for set in [true, false, true] {
        mark(&mut old, &ada, set, DECIDED);
    }
    archive_decisions(&mut old.store_mut());
    mark(&mut old, &ada, false, DECIDED + 10);
    let bobby = entity_named(old.store(), "Bobby").0;
    for set in [true, false, true] {
        mark(&mut old, &bobby, set, DECIDED + 11);
    }
    assert_eq!(important(&old), ["Bobby"]);

    let mut new = fed(false, &archive_records());
    assert_eq!(
        apply(&mut new, &mut old, APPLIED),
        ["applied 13 present 0 pending 0 refused 0"]
    );
    assert_eq!(important(&new), ["Bobby"]);
    assert_eq!(
        apply(&mut new, &mut old, APPLIED + 1),
        ["applied 0 present 13 pending 0 refused 0"]
    );
    assert_eq!(important(&new), ["Bobby"]);
}

/// The night of the new garden merged the pair before the owner's decisions are applied.
#[test]
fn a_mark_applied_after_the_nights_merge_stays_on_its_side_when_the_merge_is_undone() {
    let (mut old, mut new) = (three(), three());
    mark(&mut old, "p-ada", true, DECIDED);
    let id = merge(&mut old, "p-ada", "p-bob", DECIDED + 1);
    old.store_mut().unmerge(id, "owner", DECIDED + 2).unwrap();
    assert_eq!(important(&old), ["Ada"]);

    merge(&mut new, "p-ada", "p-bob", DECIDED + 1);
    assert_eq!(
        apply(&mut new, &mut old, APPLIED),
        ["applied 2 present 0 pending 0 refused 0"]
    );
    assert_eq!(important(&new), ["Ada"]);
    assert_eq!(
        apply(&mut new, &mut old, APPLIED + 1),
        ["applied 0 present 2 pending 0 refused 0"]
    );
    assert_eq!(important(&new), ["Ada"]);
}

/// Two marked people of the old garden are the one owner of the new one, under another name.
#[test]
fn a_second_apply_keeps_a_cleared_mark_cleared_where_two_people_became_one() {
    let mut old = fed(false, &archive_records());
    let ada = entity_named(old.store(), "Ada").0;
    let ada_example = entity_named(old.store(), "Ada Example").0;
    mark(&mut old, &ada, true, DECIDED);
    mark(&mut old, &ada_example, true, DECIDED);
    old.store_mut()
        .merge_entities(
            &entity_id(&ada_example),
            &entity_id(&ada),
            &MergeOrigin::new("owner"),
            DECIDED + 1,
        )
        .unwrap();
    mark(&mut old, &ada, false, DECIDED + 2);

    let mut new = fed(true, &archive_records());
    assert_eq!(
        apply(&mut new, &mut old, APPLIED),
        ["applied 3 present 1 pending 0 refused 0"]
    );
    assert_eq!(
        apply(&mut new, &mut old, APPLIED + 1),
        ["applied 0 present 4 pending 0 refused 0"]
    );
    assert_eq!(important(&new), Vec::<String>::new());
}

#[test]
fn a_mark_waits_for_its_person_and_its_clear_waits_for_the_mark() {
    let mut old = fed(false, &archive_records());
    let bobby = entity_named(old.store(), "Bobby");
    let bob = entity_named(old.store(), "Bob");
    mark(&mut old, &bobby.0, true, DECIDED);
    old.store_mut()
        .merge_entities(&bobby, &bob, &MergeOrigin::new("owner"), DECIDED + 1)
        .unwrap();
    mark(&mut old, &bob.0, false, DECIDED + 2);

    let (late, others): (Vec<_>, Vec<_>) = archive_records()
        .into_iter()
        .partition(|r| r.entity.as_deref() == Some("Bobby"));
    let mut new = fed(false, &others);
    assert_eq!(
        apply(&mut new, &mut old, APPLIED),
        [
            "applied 0 present 0 pending 3 refused 0",
            "1 person_important pending: person: no match",
            "2 merge pending: from: no match",
            "3 person_important pending: no mark to clear",
        ]
    );
    bulk_import(&mut new, &late, APPLIED + 10);
    assert_eq!(
        apply(&mut new, &mut old, APPLIED + 20),
        ["applied 3 present 0 pending 0 refused 0"]
    );
    assert_eq!(important(&new), Vec::<String>::new());
}

#[test]
fn a_mark_whose_key_names_two_people_is_refused() {
    let mut old = three();
    mark(&mut old, "p-bob", true, DECIDED);
    let mut new = unresolved_garden(&[("p-1", "Bob"), ("p-2", "Bob")], &[]);
    assert_eq!(
        apply(&mut new, &mut old, APPLIED),
        [
            "applied 0 present 0 pending 0 refused 1",
            "1 person_important refused: person: 2 matches",
        ]
    );
    assert_eq!(important(&new), Vec::<String>::new());
}
