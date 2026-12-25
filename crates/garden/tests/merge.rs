//! Merge candidate selection over a hand-built store: the name rules, kinds, merged and
//! excluded pairs, the bound and order, and the dense signal. All people and places are
//! fictional.

#![allow(missing_docs, clippy::unwrap_used)]

mod support;

use paseka_garden::merge::{CandidateOptions, Signal, candidates};
use paseka_garden::model::{Entity, EntityId, EntityKind, FactId};
use paseka_garden::store::{MergeOrigin, Store};
use support::{entity, fact};

const NOW: i64 = 1_800_000_000;
const MODEL: &str = "fake-model";

/// A returned pair as `(a, b, signals)`.
type Pair = (String, String, Vec<Signal>);

fn store_of(entities: &[Entity]) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    for e in entities {
        store.upsert_entity(e).unwrap();
    }
    store
}

fn pairs(store: &Store, opts: &CandidateOptions) -> Vec<Pair> {
    candidates(store, opts)
        .unwrap()
        .into_iter()
        .map(|c| (c.a.0, c.b.0, c.signals))
        .collect()
}

fn pair(a: &str, b: &str, signals: &[Signal]) -> Pair {
    (a.to_owned(), b.to_owned(), signals.to_vec())
}

fn opts() -> CandidateOptions {
    CandidateOptions::new(10, NOW)
}

#[test]
fn a_diminutive_meets_its_full_name() {
    let store = store_of(&[
        entity("p-1", EntityKind::Person, "Саша", &[]),
        entity("p-2", EntityKind::Person, "Александр Петров", &[]),
    ]);
    assert_eq!(
        pairs(&store, &opts()),
        [pair("p-1", "p-2", &[Signal::Diminutive])]
    );
}

#[test]
fn an_inflected_form_meets_its_name() {
    let store = store_of(&[
        entity("p-1", EntityKind::Person, "Маша", &[]),
        entity("p-2", EntityKind::Person, "Машей", &[]),
    ]);
    assert_eq!(
        pairs(&store, &opts()),
        [pair("p-1", "p-2", &[Signal::Inflection])]
    );
}

#[test]
fn a_latin_spelling_meets_the_cyrillic_one() {
    let store = store_of(&[
        entity("p-1", EntityKind::Person, "Aleksandr", &[]),
        entity("p-2", EntityKind::Person, "Александр", &[]),
    ]);
    assert_eq!(
        pairs(&store, &opts()),
        [pair("p-1", "p-2", &[Signal::Translit])]
    );
}

#[test]
fn namesakes_with_other_surnames_are_not_paired_but_a_reordered_name_is() {
    let store = store_of(&[
        entity("p-1", EntityKind::Person, "Александр Петров", &[]),
        entity("p-2", EntityKind::Person, "Александр Иванов", &[]),
        entity("p-3", EntityKind::Person, "Петров Александр", &[]),
    ]);
    assert_eq!(
        pairs(&store, &opts()),
        [pair("p-1", "p-3", &[Signal::SameName])]
    );
}

#[test]
fn a_person_and_a_place_of_one_name_are_not_paired() {
    let store = store_of(&[
        entity("p-1", EntityKind::Person, "Mira Velde", &[]),
        entity("pl-1", EntityKind::Place, "Mira Velde", &[]),
    ]);
    assert_eq!(pairs(&store, &opts()), Vec::<Pair>::new());
}

#[test]
fn a_merged_entity_and_an_excluded_pair_never_come_back() {
    let mut store = store_of(&[
        entity("p-1", EntityKind::Person, "Саша", &[]),
        entity("p-2", EntityKind::Person, "Александр", &[]),
        entity("p-3", EntityKind::Person, "Шура", &[]),
    ]);
    store
        .merge_entities(
            &EntityId("p-3".into()),
            &EntityId("p-2".into()),
            &MergeOrigin::new("night"),
            NOW,
        )
        .unwrap();
    assert_eq!(
        pairs(&store, &opts()),
        [pair("p-1", "p-2", &[Signal::Diminutive])]
    );

    let mut excluded = opts();
    excluded
        .exclude
        .insert((EntityId("p-2".into()), EntityId("p-1".into())));
    assert_eq!(pairs(&store, &excluded), Vec::<Pair>::new());
}

#[test]
fn people_come_first_and_the_limit_holds() {
    let mut store = store_of(&[
        entity("e1", EntityKind::Place, "Lipa Garden", &[]),
        entity("e2", EntityKind::Place, "Lipa Gardens", &[]),
        entity("e3", EntityKind::Person, "Tarn", &[]),
        entity("e4", EntityKind::Person, "Tarn Holm", &[]),
        entity("e5", EntityKind::Person, "Oskar Brunberg", &[]),
        entity("e6", EntityKind::Person, "Oskar Brunberk", &[]),
    ]);
    store
        .insert_fact(&fact("f1", "e5", "Plays the cello.", NOW - 10, NOW - 10))
        .unwrap();
    let all = pairs(&store, &opts());
    assert_eq!(
        all,
        [
            pair("e5", "e6", &[Signal::SameName, Signal::NearName]),
            pair("e3", "e4", &[Signal::SameName]),
            pair("e1", "e2", &[Signal::SameName, Signal::NearName]),
        ]
    );

    let two = CandidateOptions { limit: 2, ..opts() };
    assert_eq!(pairs(&store, &two), all[..2]);
}

#[test]
fn close_vectors_without_a_common_name_are_a_dense_pair_only_with_a_model() {
    let mut store = store_of(&[
        entity("p-1", EntityKind::Person, "Mira Velde", &[]),
        entity("p-2", EntityKind::Person, "Tarn Holm", &[]),
        entity("p-3", EntityKind::Person, "Oskar Brun", &[]),
    ]);
    for (id, e) in [("f1", "p-1"), ("f2", "p-2"), ("f3", "p-3")] {
        store
            .insert_fact(&fact(id, e, "Plays the cello.", NOW - 10, NOW - 10))
            .unwrap();
    }
    store
        .put_vector(&FactId("f1".into()), MODEL, &[1.0, 0.0, 0.1], NOW)
        .unwrap();
    store
        .put_vector(&FactId("f2".into()), MODEL, &[0.9, 0.0, 0.1], NOW)
        .unwrap();

    let dense = CandidateOptions {
        model: Some(MODEL.into()),
        ..opts()
    };
    let found = candidates(&store, &dense).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        (found[0].a.0.as_str(), found[0].b.0.as_str()),
        ("p-1", "p-2")
    );
    assert_eq!(found[0].kind, EntityKind::Person);
    let [Signal::Dense { cosine }] = found[0].signals[..] else {
        panic!("{:?}", found[0].signals);
    };
    assert!(cosine > 0.99, "{cosine}");

    assert_eq!(pairs(&store, &opts()), Vec::<Pair>::new());
}

/// How many people of [`crowd`] have no pair.
const CROWD: usize = 4_000;
/// Given names of the crowd, about as frequent as in an address book of thousands.
const GIVEN: [&str; 40] = [
    "Александр",
    "Алексей",
    "Анатолий",
    "Андрей",
    "Антон",
    "Аркадий",
    "Борис",
    "Вадим",
    "Валентин",
    "Валерий",
    "Василий",
    "Виктор",
    "Виталий",
    "Владимир",
    "Геннадий",
    "Георгий",
    "Григорий",
    "Денис",
    "Дмитрий",
    "Евгений",
    "Mirela",
    "Tobias",
    "Henrik",
    "Ingrid",
    "Joaquin",
    "Katrine",
    "Lorenzo",
    "Matilda",
    "Nathaniel",
    "Ottavio",
    "Pernilla",
    "Quentin",
    "Rosalind",
    "Sebastian",
    "Theodora",
    "Ulrika",
    "Valdemar",
    "Wilhelm",
    "Yolanda",
    "Zacharias",
];

/// A surname of its own for each `n`, more than one edit from every other: each of its four
/// syllables also stands for the digit it repeats.
fn surname(n: usize) -> String {
    const SYLLABLES: [&str; 20] = [
        "ba", "ke", "di", "fo", "gu", "ha", "je", "li", "mo", "nu", "pa", "re", "si", "to", "vu",
        "za", "be", "ki", "do", "fu",
    ];
    let digits = [n % 20, n / 20 % 20, n / 400];
    digits
        .iter()
        .chain(&digits)
        .map(|d| SYLLABLES[*d])
        .collect()
}

/// People of a garden of thousands, and among them pairs for each name rule.
fn crowd() -> (Store, Vec<Pair>) {
    let mut people: Vec<Entity> = (0..CROWD)
        .map(|n| {
            let name = format!("{} {}", GIVEN[n % GIVEN.len()], surname(n));
            entity(&format!("p-{n:04}"), EntityKind::Person, &name, &[])
        })
        .collect();
    let planted = [
        ("Тихон Лесовой", "Лесовой Тихон", Signal::SameName),
        ("Лавр Песков", "Lavr Peskov", Signal::Translit),
        ("Марфа", "Марфой", Signal::Inflection),
        ("Николай", "Коля", Signal::Diminutive),
        (
            "Fennimore Quillsworth",
            "Fennimore Quilsworth",
            Signal::SameName,
        ),
    ];
    let mut expected = Vec::new();
    for (n, (first, second, signal)) in planted.into_iter().enumerate() {
        let (a, b) = (format!("p-{:04}", n * 700), format!("q-{n}"));
        people[n * 700] = entity(&a, EntityKind::Person, first, &[]);
        people.push(entity(&b, EntityKind::Person, second, &[]));
        let mut signals = vec![signal];
        if first.starts_with("Fennimore") {
            signals.push(Signal::NearName);
        }
        expected.push(pair(&a, &b, &signals));
    }
    (store_of(&people), expected)
}

#[test]
fn a_crowd_of_thousands_gives_its_planted_pairs_and_no_other() {
    let (store, expected) = crowd();
    let all = CandidateOptions::new(usize::MAX, NOW);
    assert_eq!(pairs(&store, &all), expected);
}
