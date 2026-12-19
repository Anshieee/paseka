//! Merges reversed through the store's public API: names, facts, references, records and search
//! come back as before the merge, the journal and the verdicts remember it, and a judged pair is
//! not offered again. All people and places are fictional.

#![allow(missing_docs, clippy::unwrap_used)]

mod support;

use std::collections::HashSet;

use paseka_garden::merge::{Candidate, CandidateOptions, candidates};
use paseka_garden::model::{Attrs, Entity, EntityId, EntityKind, Fact, FactId};
use paseka_garden::store::{
    Indexed, MergeOrigin, MergeVerdict, Merged, Sameness, Store, StoreError,
};
use paseka_garden::wire::c7;
use support::{candidate, entity, entity_id, fact, visit_with};

const T: i64 = 1_800_000_000;
const MERGED: i64 = T + 100;
const LATER: i64 = T + 150;
const UNMERGED: i64 = T + 200;
const READ: i64 = T + 300;

/// Tarn Holm (`p-tarn`, two aliases) with a cello fact that has a vector, an address and the
/// bike fact of Holmie (`p-holmie`), merged into him earlier; Oskar Brun (`p-oskar`) with his
/// own alias, a fact and a job; a visit of Cafe Lumen with both; a record resolved to Tarn.
fn garden() -> Store {
    let mut s = Store::open_in_memory().unwrap();
    for e in [
        entity(
            "p-tarn",
            EntityKind::Person,
            "Tarn Holm",
            &["Tarnie", "T. Holm"],
        ),
        entity("p-oskar", EntityKind::Person, "Oskar Brun", &["Ossi"]),
        entity("p-holmie", EntityKind::Person, "Holmie", &[]),
        entity("pl-cafe", EntityKind::Place, "Cafe Lumen", &[]),
    ] {
        s.upsert_entity(&e).unwrap();
    }
    s.upsert_entity(&visit_with("pl-cafe", &["p-oskar", "p-tarn"]))
        .unwrap();
    s.insert_facts(&[
        fact("f-cello", "p-tarn", "Plays the cello.", T, T),
        Fact {
            attribute: Some("address".into()),
            ..fact("f-home", "p-tarn", "Lives at 3 Linden Lane.", T, T)
        },
        fact("f-bike", "p-holmie", "Rides a red bike.", T, T),
        fact("f-rain", "p-oskar", "Likes rain.", T, T),
        Fact {
            attribute: Some("job".into()),
            ..fact("f-job", "p-oskar", "Works at the mill.", T, T)
        },
    ])
    .unwrap();
    s.put_vector(&FactId("f-cello".into()), "m", &[1.0, 0.0], T)
        .unwrap();
    s.merge_entities(
        &entity_id("p-holmie"),
        &entity_id("p-tarn"),
        &MergeOrigin::new("night"),
        T + 50,
    )
    .unwrap();
    s.write_seed(
        &candidate("Tarn bakes rye bread.", c7::SourceKind::Owner),
        Some(&entity_id("p-tarn")),
        None,
        T + 60,
    )
    .unwrap();
    s
}

/// Tarn merged into Oskar at `MERGED`.
fn merge(s: &mut Store) -> Merged {
    s.merge_entities(
        &entity_id("p-tarn"),
        &entity_id("p-oskar"),
        &MergeOrigin::new("night"),
        MERGED,
    )
    .unwrap()
}

/// A current fact as compared across an unmerge: text, attribute, valid interval and whether
/// it has a vector.
type Seen = (String, Option<String>, i64, Option<i64>, bool);

/// Name, aliases and current facts of `e` at `known_at`.
fn person(s: &Store, e: &str, known_at: i64) -> (String, Vec<String>, Vec<Seen>) {
    let e = entity_id(e);
    let stored = s.entity(&e).unwrap().unwrap();
    let vectors: HashSet<FactId> = s
        .vectors_of(&e, "m", READ, known_at)
        .unwrap()
        .into_iter()
        .map(|(f, _)| f)
        .collect();
    let mut facts: Vec<Seen> = s
        .facts_of(&e, READ, known_at)
        .unwrap()
        .into_iter()
        .map(|f| {
            let vector = vectors.contains(&f.id);
            (f.text, f.attribute, f.valid_from, f.valid_to, vector)
        })
        .collect();
    facts.sort();
    (stored.name, stored.aliases, facts)
}

fn texts(s: &Store, e: &str) -> Vec<String> {
    person(s, e, READ).2.into_iter().map(|f| f.0).collect()
}

/// The texts a search for `q` finds at `known_at`, a record's as `seed: <text>`.
fn found(s: &Store, q: &str, known_at: i64) -> Vec<String> {
    let mut hits: Vec<String> = s
        .lexical(q, 20, READ, known_at, false)
        .unwrap()
        .into_iter()
        .map(|(hit, _)| match hit {
            Indexed::Fact(version) => s.fact(&version).unwrap().unwrap().text,
            Indexed::Seed(seq) => format!("seed: {}", s.seed(seq).unwrap().unwrap().candidate.fact),
        })
        .collect();
    hits.sort();
    hits
}

/// Every row of every table outside the lexical index, as text, sorted.
fn all_rows(store: &Store) -> Vec<String> {
    let conn = store.conn();
    let tables: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'table' AND name NOT LIKE 'fact_fts%'",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut rows = Vec::new();
    for table in tables {
        let mut select = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let columns = select.column_count();
        let mut found = select.query([]).unwrap();
        while let Some(row) = found.next().unwrap() {
            let cells: Vec<String> = (0..columns)
                .map(|col| format!("{:?}", row.get_ref(col).unwrap()))
                .collect();
            rows.push(format!("{table}: {}", cells.join(" | ")));
        }
    }
    rows.sort();
    rows
}

#[test]
fn an_unmerge_brings_back_both_people_their_facts_references_records_and_search() {
    let mut s = garden();
    let before = (person(&s, "p-tarn", T + 70), person(&s, "p-oskar", T + 70));
    assert_eq!(before.0.1, ["Tarnie", "T. Holm", "Holmie"]);
    assert!(before.0.2.iter().any(|f| f.4), "{before:?}");
    let visit = s.entity(&entity_id("v-1")).unwrap().unwrap().attrs;
    let search = found(&s, "Tarn Holm", T + 70);
    assert_eq!(search.len(), 4, "{search:?}");

    let origin = MergeOrigin {
        by: "night".into(),
        judge: Some("judge-model".into()),
        reason: Some("one man under two names".into()),
    };
    let merged = s
        .merge_entities(&entity_id("p-tarn"), &entity_id("p-oskar"), &origin, MERGED)
        .unwrap();
    assert_eq!(merged.copies.len(), 3);
    assert_eq!(
        s.survivor(&entity_id("p-holmie")).unwrap().unwrap().id,
        entity_id("p-oskar")
    );
    assert_ne!(s.entity(&entity_id("v-1")).unwrap().unwrap().attrs, visit);

    s.unmerge(merged.id, "owner", UNMERGED).unwrap();
    assert_eq!(
        (person(&s, "p-tarn", READ), person(&s, "p-oskar", READ)),
        before
    );
    assert_eq!(
        s.survivor(&entity_id("p-holmie")).unwrap().unwrap().id,
        entity_id("p-tarn")
    );
    assert_eq!(s.entity(&entity_id("v-1")).unwrap().unwrap().attrs, visit);
    assert_eq!(found(&s, "Tarn Holm", READ), search);
    let named: Vec<EntityId> = s
        .find_entities("Tarn Holm")
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .collect();
    assert_eq!(named, [entity_id("p-tarn")]);

    let journal = s.merges(None, 10).unwrap();
    assert_eq!(journal.len(), 2);
    assert_eq!(
        (journal[0].id, journal[0].undone_at),
        (merged.id, Some(UNMERGED))
    );
    assert_eq!(journal[0].origin, origin);
    assert_eq!(journal[1].undone_at, None);
    assert_eq!(s.merges(Some(merged.id), 10).unwrap()[..], journal[1..]);
    assert!(
        s.judged_pairs()
            .unwrap()
            .contains(&(entity_id("p-oskar"), entity_id("p-tarn")))
    );
}

#[test]
fn a_copy_superseded_on_into_since_stays_in_its_history() {
    let mut s = garden();
    let merged = merge(&mut s);
    s.insert_fact(&Fact {
        attribute: Some("address".into()),
        ..fact("f-moved", "p-oskar", "Lives at 9 Mill Road.", T, LATER)
    })
    .unwrap();
    s.unmerge(merged.id, "owner", UNMERGED).unwrap();

    assert_eq!(
        texts(&s, "p-tarn"),
        ["Plays the cello.", "Rides a red bike."]
    );
    assert!(texts(&s, "p-oskar").contains(&"Lives at 9 Mill Road.".to_owned()));
    let home: Vec<Fact> = s
        .history(&entity_id("p-oskar"))
        .unwrap()
        .into_iter()
        .filter(|f| f.text == "Lives at 3 Linden Lane.")
        .collect();
    assert_eq!(home.len(), 1, "{home:?}");
    assert_eq!(home[0].superseded_by, Some(FactId("f-moved".into())));
}

#[test]
fn a_fact_added_to_into_since_stays_on_into() {
    let mut s = garden();
    let merged = merge(&mut s);
    s.insert_fact(&fact("f-late", "p-oskar", "Sings in a choir.", T, LATER))
        .unwrap();
    s.unmerge(merged.id, "owner", UNMERGED).unwrap();

    assert_eq!(
        texts(&s, "p-tarn"),
        [
            "Lives at 3 Linden Lane.",
            "Plays the cello.",
            "Rides a red bike."
        ]
    );
    assert_eq!(
        texts(&s, "p-oskar"),
        ["Likes rain.", "Sings in a choir.", "Works at the mill."]
    );
}

#[test]
fn an_unmerge_twice_of_an_unknown_merge_or_after_into_merged_away_is_refused_and_writes_nothing() {
    let mut s = garden();
    let merged = merge(&mut s);
    s.unmerge(merged.id, "owner", UNMERGED).unwrap();
    let rows = all_rows(&s);
    let twice = s.unmerge(merged.id, "owner", READ);
    assert!(matches!(twice, Err(StoreError::Invalid(_))), "{twice:?}");
    let unknown = s.unmerge(merged.id + 100, "owner", READ);
    assert!(
        matches!(unknown, Err(StoreError::NotFound(_))),
        "{unknown:?}"
    );
    assert_eq!(all_rows(&s), rows);

    let again = s
        .merge_entities(
            &entity_id("p-tarn"),
            &entity_id("p-oskar"),
            &MergeOrigin::new("owner"),
            READ,
        )
        .unwrap();
    s.upsert_entity(&entity("p-ana", EntityKind::Person, "Ana Lind", &[]))
        .unwrap();
    s.merge_entities(
        &entity_id("p-oskar"),
        &entity_id("p-ana"),
        &MergeOrigin::new("owner"),
        READ + 10,
    )
    .unwrap();
    let rows = all_rows(&s);
    let away = s.unmerge(again.id, "owner", READ + 20);
    assert!(matches!(away, Err(StoreError::Invalid(_))), "{away:?}");
    assert_eq!(all_rows(&s), rows);
}

#[test]
fn a_judged_pair_is_listed_and_not_offered_as_a_candidate_again() {
    let mut s = Store::open_in_memory().unwrap();
    for e in [
        entity("p-1", EntityKind::Person, "Oskar Brunberg", &[]),
        entity("p-2", EntityKind::Person, "Oskar Brunberk", &[]),
    ] {
        s.upsert_entity(&e).unwrap();
    }
    let opts = CandidateOptions::new(10, T);
    assert_eq!(candidates(&s, &opts).unwrap().len(), 1);

    s.record_merge_verdict(&MergeVerdict {
        a: entity_id("p-2"),
        b: entity_id("p-1"),
        verdict: Sameness::Unsure,
        reason: Some("one letter apart".into()),
        judge: "judge-model".into(),
        prompt_version: Some("v1".into()),
        by: "night".into(),
        at: T,
        merge: None,
    })
    .unwrap();
    let judged = s.judged_pairs().unwrap();
    assert_eq!(
        judged,
        HashSet::from([(entity_id("p-1"), entity_id("p-2"))])
    );
    let excluded = CandidateOptions {
        exclude: judged,
        ..opts
    };
    assert_eq!(candidates(&s, &excluded).unwrap(), Vec::<Candidate>::new());
}

#[test]
fn an_unmerge_keeps_a_reference_to_into_that_predates_the_merge_when_attrs_changed() {
    let mut s = garden();
    // `garden()` made the visit name both people before the merge.
    let merged = merge(&mut s);
    // The merge left only `into` in the visit; change its attrs after the merge.
    let Attrs::Visit(mut v) = s.entity(&entity_id("v-1")).unwrap().unwrap().attrs else {
        panic!("v-1 is not a visit");
    };
    assert_eq!(v.with, [entity_id("p-oskar")]);
    v.rating = Some(5);
    s.upsert_entity(&Entity {
        attrs: Attrs::Visit(v),
        ..entity("v-1", EntityKind::Visit, "Lunch at Lumen", &[])
    })
    .unwrap();

    s.unmerge(merged.id, "owner", UNMERGED).unwrap();

    let Attrs::Visit(v) = s.entity(&entity_id("v-1")).unwrap().unwrap().attrs else {
        panic!("v-1 is not a visit");
    };
    assert_eq!(v.with, [entity_id("p-oskar"), entity_id("p-tarn")]);
    assert_eq!(v.rating, Some(5));
}
