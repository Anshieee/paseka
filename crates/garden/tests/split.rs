//! Splits of an entity that mixes two people, and their undo, through the C7 API, the store and
//! the `paseka-garden decisions` commands: what moves and what stays, what every reader answers
//! before, between and after, each refusal, later splits and merges, and a garden rebuilt from
//! the archive that takes them again. All people are fictional.

#![allow(missing_docs, clippy::unwrap_used, clippy::cast_precision_loss)]

mod support;

use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

use paseka_garden::api::{ApiError, Garden, MAX_SPLIT_FACTS};
use paseka_garden::decisions::{Decision, DecisionKind};
use paseka_garden::model::{EntityKind, FactId};
use paseka_garden::people::set_important;
use paseka_garden::store::{SplitInto, SplitOrder, Store};
use paseka_garden::wire::c7;
use serde_json::{Value, json};
use support::{
    DECIDED, Scratch, accept, all_rows, apply, attributed, before_the_journal, bulk_import,
    cand_of, card, done, entity, entity_id, entity_named, fact, facts_page, fed, hint, hits,
    lexical_garden, merge, observed, people_page, place, repeat, searched, verdict, visit_with,
};

const GARDEN: &str = env!("CARGO_BIN_EXE_paseka-garden");

const T: i64 = 1_800_000_000;
const SPLIT: i64 = T + 1_000;
const READ: i64 = SPLIT + 50;
const UNDO: i64 = SPLIT + 100;

/// When a rebuilt garden takes the old journal.
const APPLIED: i64 = DECIDED + 100;

/// Sasha Reed (`p-sasha`), marked important, who has the facts of two people: the boat and the
/// knots of one, the rye bread, with a vector, and the city, pinned, of the other; Boris Vale
/// (`p-boris`) with a fact; and a visit with Sasha.
fn mixed() -> Garden {
    let said = |id: &str, text: &str, at: i64| fact(id, "p-sasha", text, at, at);
    let mut g = lexical_garden(
        &[("p-sasha", "Sasha Reed"), ("p-boris", "Boris Vale")],
        &[
            said("f-boat", "Owns a small boat.", T + 10),
            attributed("job", said("f-knots", "Teaches knots.", T + 20)),
            said("f-rye", "Bakes rye bread.", T + 30),
            attributed("city", said("f-city", "Lives in Sampleton.", T + 40)),
            fact("f-chess", "p-boris", "Plays chess.", T + 50, T + 50),
        ],
    );
    let mut s = g.store_mut();
    s.upsert_entity(&entity("pl-cafe", EntityKind::Place, "Cafe Lumen", &[]))
        .unwrap();
    s.upsert_entity(&visit_with("pl-cafe", &["p-sasha"]))
        .unwrap();
    s.put_vector(&FactId("f-rye".into()), "m", &[1.0, 0.0], T + 60)
        .unwrap();
    s.pin(&FactId("f-city".into()), T + 60).unwrap();
    set_important(&mut s, &entity_id("p-sasha"), true, T + 60).unwrap();
    drop(s);
    g
}

/// A new entity `name`.
fn new(name: &str) -> c7::SplitInto {
    c7::SplitInto {
        entity: None,
        name: Some(name.into()),
        aliases: None,
    }
}

/// The stored entity `id`.
fn existing(id: &str) -> c7::SplitInto {
    c7::SplitInto {
        entity: Some(id.into()),
        name: None,
        aliases: None,
    }
}

/// The owner's order to move `facts` off `entity`.
fn order(entity: &str, facts: &[&str], into: c7::SplitInto) -> c7::SplitRequest {
    c7::SplitRequest {
        entity: entity.into(),
        facts: facts.iter().map(|f| (*f).to_owned()).collect(),
        into,
        asked_by: "owner".into(),
        reason: Some("two people of one first name".into()),
    }
}

/// Moves `facts` off Sasha Reed at `at`.
fn split(g: &mut Garden, facts: &[&str], into: c7::SplitInto, at: i64) -> c7::SplitResponse {
    g.garden_split(&order("p-sasha", facts, into), at).unwrap()
}

fn undo(g: &mut Garden, split_id: u64, at: i64) -> Result<c7::SplitUndoResponse, ApiError> {
    g.garden_split_undo(&c7::SplitUndoRequest { split_id }, at)
}

/// The entity and the text of each fact C7 `search` finds for `q` at `now`, by text.
fn found(g: &mut Garden, q: &str, now: i64) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = hits(g, q, now)
        .into_iter()
        .map(|(entity, _, text)| (entity, text))
        .collect();
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

/// `texts`, each about `entity`, as [`found`] answers them.
fn about(entity: &str, texts: &[&str]) -> Vec<(String, String)> {
    texts
        .iter()
        .map(|t| (entity.to_owned(), (*t).to_owned()))
        .collect()
}

/// The current facts of `id` at `now` as C7 `person_facts` answers them, sorted.
fn texts(g: &Garden, id: &str, now: i64) -> Vec<String> {
    let page = facts_page(g, id, c7::FactsPart::Current, (200, 0), now);
    let mut out: Vec<String> = page.facts.into_iter().map(|f| f.fact).collect();
    out.sort();
    out
}

/// Drops the scores of `v` and what names a copy of a fact in its ids.
fn plain(v: &mut Value) {
    match v {
        Value::Object(fields) => {
            fields.remove("score");
            fields.values_mut().for_each(plain);
        }
        Value::Array(items) => items.iter_mut().for_each(plain),
        Value::String(s) => s.truncate(s.find('~').unwrap_or(s.len())),
        _ => {}
    }
}

/// What C7 `people`, `person`, `person_facts` and `search` answer at `now` about Sasha Reed and
/// Boris Vale, [`plain`]; the facts a search finds by text.
fn readers(g: &mut Garden, now: i64) -> Value {
    let mut out = vec![json!(people_page(g, None, 50, 0, now))];
    for id in ["p-sasha", "p-boris"] {
        out.push(json!(card(g, id, now)));
        for part in [
            c7::FactsPart::Current,
            c7::FactsPart::Past,
            c7::FactsPart::Upcoming,
        ] {
            out.push(json!(facts_page(g, id, part, (200, 0), now)));
        }
    }
    for q in ["Reed", "Moss", "Vale", "boat", "bread", "Sampleton"] {
        let mut facts = searched(g, None, q, None, None, None, now);
        facts.sort_by(|a, b| a.fact.cmp(&b.fact));
        out.push(json!(facts));
    }
    let mut out = Value::Array(out);
    plain(&mut out);
    out
}

#[test]
fn a_split_moves_two_of_four_facts_whole_and_its_undo_gives_every_reader_its_answer_back() {
    let mut g = mixed();
    let before = readers(&mut g, SPLIT - 1);
    let rye = g.store().sources(&FactId("f-rye".into())).unwrap();
    let into = c7::SplitInto {
        aliases: Some(vec!["Alik".into()]),
        ..new("Alexander Moss")
    };
    let answer = split(&mut g, &["f-rye", "f-city"], into, SPLIT);
    let copies = [format!("f-rye~{SPLIT}"), format!("f-city~{SPLIT}")];
    assert_eq!(answer.facts, copies);
    assert_eq!(answer.referring, ["v-1"]);

    let moss = answer.into.as_str();
    let (his, hers) = (
        ["Bakes rye bread.", "Lives in Sampleton."],
        ["Owns a small boat.", "Teaches knots."],
    );
    assert_eq!(found(&mut g, "Moss", READ), about(moss, &his));
    assert_eq!(found(&mut g, "Alik", READ), about(moss, &his));
    assert_eq!(found(&mut g, "Reed", READ), about("p-sasha", &hers));
    assert_eq!(found(&mut g, "bread", READ), about(moss, &his[..1]));
    let copy = |n: usize| FactId(copies[n].clone());
    assert_eq!(g.store().sources(&copy(0)).unwrap(), rye);
    let vectors = g.store().vectors_of(&entity_id(moss), "m", READ, READ);
    assert_eq!(vectors.unwrap(), [(copy(0), vec![1.0, 0.0])]);
    assert_eq!(g.store().pinned_at(&copy(1)).unwrap(), Some(T + 60));
    assert!(card(&g, "p-sasha", READ).important);
    assert!(!card(&g, moss, READ).important);

    let undone = undo(&mut g, answer.split_id, UNDO).unwrap();
    assert_eq!(
        undone,
        c7::SplitUndoResponse {
            split_id: answer.split_id,
            entity: "p-sasha".into(),
            into: moss.into(),
            gone: true,
            facts: vec![format!("f-rye~{UNDO}"), format!("f-city~{UNDO}")],
        }
    );
    assert_eq!(readers(&mut g, UNDO), before);
    let back = |n: usize| FactId(undone.facts[n].clone());
    assert_eq!(g.store().sources(&back(0)).unwrap(), rye);
    let vectors = g.store().vectors_of(&entity_id("p-sasha"), "m", UNDO, UNDO);
    assert_eq!(vectors.unwrap(), [(back(0), vec![1.0, 0.0])]);
    assert_eq!(g.store().pinned_at(&back(1)).unwrap(), Some(T + 60));
}

#[test]
fn a_split_to_an_existing_person_and_its_undo_leave_that_persons_own_facts() {
    let mut g = mixed();
    let before = readers(&mut g, SPLIT - 1);
    let answer = split(&mut g, &["f-rye"], existing("p-boris"), SPLIT);
    assert_eq!(answer.into, "p-boris");
    assert_eq!(
        found(&mut g, "Vale", READ),
        about("p-boris", &["Bakes rye bread.", "Plays chess."])
    );
    assert_eq!(
        found(&mut g, "bread", READ),
        about("p-boris", &["Bakes rye bread."])
    );
    assert!(!undo(&mut g, answer.split_id, UNDO).unwrap().gone);
    assert_eq!(readers(&mut g, UNDO), before);
}

#[test]
fn an_undo_leaves_a_fact_superseded_since_and_the_new_persons_own_one_where_they_are() {
    let mut g = mixed();
    let answer = split(&mut g, &["f-rye", "f-city"], new("Alexander Moss"), SPLIT);
    let moved = attributed(
        "city",
        fact(
            "f-fog",
            &answer.into,
            "Lives in Fogtown.",
            T + 40,
            SPLIT + 10,
        ),
    );
    g.store_mut().insert_fact(&moved).unwrap();

    let undone = undo(&mut g, answer.split_id, UNDO).unwrap();
    assert!(!undone.gone);
    assert_eq!(undone.facts, [format!("f-rye~{UNDO}")]);
    assert_eq!(texts(&g, &answer.into, UNDO), ["Lives in Fogtown."]);
    assert_eq!(
        texts(&g, "p-sasha", UNDO),
        ["Bakes rye bread.", "Owns a small boat.", "Teaches knots."]
    );
    assert_eq!(people_page(&g, None, 50, 0, UNDO).total, 3);
}

/// Refuses each of `cases` in `g`, as unknown when it says so, with its words in the reason and
/// every row as it was.
fn refuses(g: &mut Garden, cases: Vec<(c7::SplitRequest, bool, &str)>) {
    let rows = all_rows(g.store());
    for (req, unknown, why) in cases {
        let said = match g.garden_split(&req, SPLIT) {
            Err(ApiError::Unknown(said)) if unknown => said,
            Err(ApiError::Invalid(said)) if !unknown => said,
            other => panic!("{why}: {other:?}"),
        };
        assert!(said.contains(why), "{why}: {said}");
        assert_eq!(all_rows(g.store()), rows, "{why}");
    }
}

#[test]
fn a_split_the_store_refuses_says_why_and_changes_no_row() {
    let mut g = mixed();
    let mut s = g.store_mut();
    for e in [
        entity("p-tess", EntityKind::Person, "Tess Lane", &[]),
        entity("p-old", EntityKind::Person, "Old Boris", &[]),
        entity("i-tent", EntityKind::Item, "Tent", &[]),
    ] {
        s.upsert_entity(&e).unwrap();
    }
    let bakery = place(&mut s, "Sample Bakery", T).0;
    let set = |id: &str, attribute: &str, text: &str| {
        attributed(attribute, fact(id, "p-tess", text, T, T))
    };
    s.insert_facts(&[
        set("t-city", "city", "Lives in Fogtown."),
        set("t-job", "job", "Works at the mill."),
        fact("f-oven", &bakery, "Has a stone oven.", T, T),
        fact("f-view", "pl-cafe", "Has a view of the pier.", T, T),
    ])
    .unwrap();
    drop(s);
    merge(&mut g, "p-old", "p-boris", T + 70);
    split(&mut g, &["f-rye"], existing("p-boris"), T + 80);

    let boris = || existing("p-boris");
    let sasha = |facts: &[&str], into: c7::SplitInto| order("p-sasha", facts, into);
    let both = "f-knots and t-job set job, f-city and t-city set city";
    refuses(
        &mut g,
        vec![
            (order("p-none", &["f-boat"], boris()), true, "p-none"),
            (order("p-old", &["f-boat"], boris()), false, "merged into"),
            (sasha(&["f-boat", "f-none"], boris()), true, "f-none"),
            (sasha(&["f-boat", "f-chess"], boris()), false, "f-chess"),
            (sasha(&["f-boat", "f-rye"], boris()), false, "f-rye"),
            (sasha(&["f-boat", "f-boat"], boris()), false, "twice"),
            (sasha(&["f-boat"], existing("p-none")), true, "p-none"),
            (sasha(&["f-boat"], existing("p-sasha")), false, "itself"),
            (sasha(&["f-boat"], existing("p-old")), false, "merged into"),
            (sasha(&["f-boat"], existing("i-tent")), false, "the kind"),
            (sasha(&["f-boat"], new(" ")), false, "empty name"),
            (
                order(&bakery, &["f-oven"], existing("pl-cafe")),
                false,
                "of the bed",
            ),
            (
                order(&bakery, &["f-oven"], new("Old Oven")),
                false,
                "of the bed",
            ),
            (
                order("pl-cafe", &["f-view"], existing(&bakery)),
                false,
                "of the bed",
            ),
            (
                sasha(&["f-boat", "f-knots", "f-city"], existing("p-tess")),
                false,
                both,
            ),
        ],
    );
}

#[test]
fn a_split_request_that_breaks_a_bound_of_the_contract_is_refused() {
    let mut g = mixed();
    let boat = |into: c7::SplitInto| order("p-sasha", &["f-boat"], into);
    let many = ["f-boat"; MAX_SPLIT_FACTS + 1];
    let anonymous = c7::SplitRequest {
        asked_by: " ".into(),
        ..boat(existing("p-boris"))
    };
    let target = |entity: Option<&str>, name: Option<&str>, aliases: Option<&str>| c7::SplitInto {
        entity: entity.map(Into::into),
        name: name.map(Into::into),
        aliases: aliases.map(|a| vec![a.into()]),
    };
    let (boris, moss) = (Some("p-boris"), Some("Moss"));
    refuses(
        &mut g,
        vec![
            (order("p-sasha", &[], new("Moss")), false, "`facts`"),
            (order("p-sasha", &many, new("Moss")), false, "`facts`"),
            (anonymous, false, "`asked_by`"),
            (boat(target(None, None, None)), false, "`into`"),
            (boat(target(boris, moss, None)), false, "`into`"),
            (boat(target(boris, None, Some("Al"))), false, "`into`"),
        ],
    );
}

#[test]
fn an_undo_that_cannot_reverse_its_split_is_refused_and_changes_no_row() {
    let mut g = mixed();
    g.store_mut()
        .upsert_entity(&entity("p-tess", EntityKind::Person, "Tess Lane", &[]))
        .unwrap();
    let refused = |g: &mut Garden, split_id: u64, why: &str| {
        let rows = all_rows(g.store());
        match undo(g, split_id, UNDO + 50) {
            Err(ApiError::Invalid(said)) => assert!(said.contains(why), "{why}: {said}"),
            other => panic!("{why}: {other:?}"),
        }
        assert_eq!(all_rows(g.store()), rows, "{why}");
    };
    let twice = split(&mut g, &["f-boat"], existing("p-boris"), SPLIT).split_id;
    undo(&mut g, twice, UNDO).unwrap();
    refused(&mut g, twice, "undone at");
    let rows = all_rows(g.store());
    let unknown = undo(&mut g, twice + 9, UNDO + 50);
    assert!(matches!(unknown, Err(ApiError::Unknown(_))), "{unknown:?}");
    assert_eq!(all_rows(g.store()), rows);

    let city = split(&mut g, &["f-city"], existing("p-boris"), UNDO + 1).split_id;
    let since = attributed(
        "city",
        fact("f-fog", "p-sasha", "Lives in Fogtown.", T + 40, UNDO + 2),
    );
    g.store_mut().insert_fact(&since).unwrap();
    refused(&mut g, city, "f-fog set city");

    let target = split(&mut g, &["f-rye"], new("Alexander Moss"), UNDO + 3);
    merge(&mut g, &target.into, "p-boris", UNDO + 4);
    refused(&mut g, target.split_id, "merged into p-boris");
    let source = split(&mut g, &["f-knots"], existing("p-boris"), UNDO + 5).split_id;
    merge(&mut g, "p-sasha", "p-tess", UNDO + 6);
    refused(&mut g, source, "merged into p-tess");
}

#[test]
fn an_entity_is_split_again_also_into_a_namesake_and_each_undo_takes_back_its_own_facts() {
    let mut g = mixed();
    let before = readers(&mut g, SPLIT - 1);
    let first = split(&mut g, &["f-boat"], new("Alexander Moss"), SPLIT);
    let second = split(&mut g, &["f-rye"], new("Sasha Reed"), SPLIT + 1);
    let third = split(&mut g, &["f-city"], existing(&first.into), SPLIT + 2);
    let named = g.store().find_entities("Sasha Reed").unwrap();
    let named: Vec<&str> = named.iter().map(|e| e.id.0.as_str()).collect();
    assert_eq!(named, ["p-sasha", second.into.as_str()]);
    assert_eq!(
        texts(&g, &first.into, READ),
        ["Lives in Sampleton.", "Owns a small boat."]
    );
    assert_eq!(texts(&g, &second.into, READ), ["Bakes rye bread."]);
    assert_eq!(texts(&g, "p-sasha", READ), ["Teaches knots."]);

    assert!(!undo(&mut g, first.split_id, UNDO).unwrap().gone);
    assert_eq!(texts(&g, &first.into, UNDO), ["Lives in Sampleton."]);
    assert!(undo(&mut g, third.split_id, UNDO + 1).unwrap().gone);
    assert!(undo(&mut g, second.split_id, UNDO + 2).unwrap().gone);
    assert_eq!(readers(&mut g, UNDO + 2), before);
}

#[test]
fn the_night_is_offered_no_pair_of_a_split_until_the_split_is_undone() {
    let mut g = lexical_garden(
        &[("p-1", "Oskar Brunberg"), ("p-2", "Oskar Brunberk")],
        &[
            fact("f-rain", "p-1", "Likes rain.", T, T),
            fact("f-kite", "p-1", "Flies kites.", T, T),
            fact("f-mill", "p-2", "Works at the mill.", T, T),
        ],
    );
    let offered = |g: &Garden, now: i64| {
        let take = c7::MergeTakeRequest { limit: None };
        g.garden_merge_take(&take, now).unwrap().items.len()
    };
    assert_eq!(offered(&g, SPLIT), 1);
    let req = order("p-1", &["f-kite"], existing("p-2"));
    let id = g.garden_split(&req, SPLIT).unwrap().split_id;
    assert_eq!(offered(&g, READ), 0);
    let pair = (entity_id("p-1"), entity_id("p-2"));
    assert_eq!(g.store().judged_pairs().unwrap(), HashSet::from([pair]));
    undo(&mut g, id, UNDO).unwrap();
    assert_eq!(offered(&g, UNDO), 1);
}

#[test]
fn a_merge_after_a_split_holds_every_fact_and_once_undone_the_split_can_be_undone() {
    let mut g = mixed();
    let before = readers(&mut g, SPLIT - 1);
    let answer = split(&mut g, &["f-rye", "f-city"], new("Alexander Moss"), SPLIT);
    let id = merge(&mut g, &answer.into, "p-sasha", SPLIT + 10);
    let all = [
        "Bakes rye bread.",
        "Lives in Sampleton.",
        "Owns a small boat.",
        "Teaches knots.",
    ];
    assert_eq!(texts(&g, "p-sasha", READ), all);
    assert_eq!(found(&mut g, "Reed", READ), about("p-sasha", &all));
    g.store_mut().unmerge(id, "owner", SPLIT + 60).unwrap();
    assert_eq!(texts(&g, &answer.into, SPLIT + 60), all[..2]);
    let undone = undo(&mut g, answer.split_id, UNDO).unwrap();
    assert!(undone.gone);
    assert_eq!(undone.facts.len(), 2);
    assert_eq!(readers(&mut g, UNDO), before);
}

#[test]
fn a_moved_fact_keeps_its_time_of_statement_its_contradiction_and_its_wait_for_the_judge() {
    let mut g = lexical_garden(&[("p-sasha", "Sasha Reed")], &[]);
    let said = |text: &str, n: usize| cand_of("Sasha Reed", c7::EntityKind::Person, text, n);
    let tea = accept(&mut g, &said("Sasha drinks only tea.", 1), T);
    let coffee = accept(&mut g, &said("Sasha now drinks coffee.", 2), T + 1);
    assert_eq!(hint(&mut g, &coffee, T + 2), std::slice::from_ref(&tea));
    let clash = verdict(&tea, c7::ReconcileRelation::Contradiction, "tea or coffee");
    done(&mut g, vec![(coffee.clone(), vec![clash])], T + 3);
    let city = |n: usize, at: i64| c7::ProposeRequest {
        attribute: Some("city".into()),
        ..observed(said("Sasha lives in Sampleton.", n), at)
    };
    let home = accept(&mut g, &city(3, T + 4), T + 4);
    repeat(&mut g, &city(4, T + 50), T + 60);
    let milk = accept(&mut g, &said("Sasha drinks oat milk.", 5), T + 70);
    let digest = c7::DigestRequest { limit: None };
    let open = g.garden_digest(&digest).unwrap().items;
    assert_eq!(open.len(), 1);

    let stated = |g: &Garden, id: &str, now: i64| -> Vec<f64> {
        let attributes = card(g, id, now).attributes;
        attributes.iter().map(|a| a.stated_at).collect()
    };
    let newest = [(T + 50) as f64];
    assert_eq!(stated(&g, "p-sasha", T + 80), newest);
    let answer = split(&mut g, &[&coffee, &home, &milk], new("Sasha Reed"), SPLIT);
    assert_eq!(card(&g, &answer.into, READ).contradictions, open);
    assert_eq!(stated(&g, &answer.into, READ), newest);
    assert_eq!(stated(&g, "p-sasha", READ), [] as [f64; 0]);
    let hints = hint(&mut g, &answer.facts[2], READ);
    assert!(hints.contains(&tea), "{hints:?}");

    let undone = undo(&mut g, answer.split_id, UNDO).unwrap();
    assert_eq!(card(&g, "p-sasha", UNDO).contradictions, open);
    assert_eq!(stated(&g, "p-sasha", UNDO), newest);
    let hints = hint(&mut g, &undone.facts[2], UNDO);
    assert!(hints.contains(&tea), "{hints:?}");
}

/// The id an import gives Sasha Reed.
const SASHA: &str = "sasha-reed";

/// The records of the archive about Sasha Reed, who mixes two people, and Boris Vale; `msg:14`
/// says something of both people of Sasha Reed.
fn records() -> Vec<c7::ProposeRequest> {
    let person = c7::EntityKind::Person;
    let said = |text: &str, n: usize| cand_of("Sasha Reed", person, text, n);
    vec![
        said("Sasha Reed owns a small boat.", 11),
        said("Sasha Reed teaches knots.", 12),
        said("Sasha Reed bakes rye bread.", 13),
        said("Sasha Reed sings bass.", 14),
        said("Sasha Reed rows daily.", 14),
        cand_of("Boris Vale", person, "Boris Vale plays chess.", 15),
    ]
}

/// The current fact of `g` that says `text`.
fn fact_saying(g: &Garden, text: &str) -> String {
    g.store()
        .conn()
        .query_row(
            "SELECT id FROM facts WHERE text = ?1 AND superseded_at IS NULL",
            [text],
            |r| r.get(0),
        )
        .unwrap()
}

/// A garden fed [`records`] where the night's judge moved the bread and the bass off Sasha Reed to
/// the new Alexander Moss, and the owner the knots to Boris Vale and back.
fn decided() -> Garden {
    let mut g = fed(false, &records());
    let sasha = entity_named(g.store(), "Sasha Reed").0;
    let bread = fact_saying(&g, "Sasha Reed bakes rye bread.");
    let bass = fact_saying(&g, "Sasha Reed sings bass.");
    let into = c7::SplitInto {
        aliases: Some(vec!["A. Moss".into()]),
        ..new("Alexander Moss")
    };
    let night = c7::SplitRequest {
        asked_by: "night".into(),
        ..order(&sasha, &[&bread, &bass], into)
    };
    g.garden_split(&night, DECIDED + 1).unwrap();
    let knots = fact_saying(&g, "Sasha Reed teaches knots.");
    let boris = entity_named(g.store(), "Boris Vale").0;
    let owner = order(&sasha, &[&knots], existing(&boris));
    let id = g.garden_split(&owner, DECIDED + 2).unwrap().split_id;
    undo(&mut g, id, DECIDED + 3).unwrap();
    g
}

/// The current facts of the one entity named `name`, sorted.
fn held(g: &Garden, name: &str) -> Vec<String> {
    held_by(g, &entity_named(g.store(), name).0)
}

/// The current facts of the entity `id`, sorted.
fn held_by(g: &Garden, id: &str) -> Vec<String> {
    let now = APPLIED + 1_000;
    let mut out: Vec<String> = g
        .store()
        .facts_of(&entity_id(id), now, now)
        .unwrap()
        .into_iter()
        .map(|f| f.text)
        .collect();
    out.sort();
    out
}

/// Moves the facts of `g` that say `texts` off the entity `from` at `at`.
fn moved(
    g: &mut Garden,
    from: &str,
    texts: &[&str],
    into: c7::SplitInto,
    at: i64,
) -> c7::SplitResponse {
    let ids: Vec<String> = texts.iter().map(|t| fact_saying(g, t)).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    g.garden_split(&order(from, &ids, into), at).unwrap()
}

/// What the apply says of the split `entry`, which left the fact `id` of `msg:14` with Sasha Reed.
fn left_by_split(entry: u8, id: &str) -> String {
    format!(
        "{entry} split applied: source msg:14 moved in part: facts [{id}] stay on {SASHA}, 0 moved \
         texts not found"
    )
}

/// Applies the journal of `old`, `entries` long, once more to `rebuilt`, which holds the effect of
/// each: every one is present and no row changes.
fn takes_nothing_more(rebuilt: &mut Garden, old: &mut Garden, entries: usize) {
    let rows = all_rows(rebuilt.store());
    assert_eq!(
        apply(rebuilt, old, APPLIED + 100),
        [format!("applied 0 present {entries} pending 0 refused 0")]
    );
    assert_eq!(all_rows(rebuilt.store()), rows);
}

fn payloads(decisions: &[Decision]) -> Vec<(DecisionKind, &str, &Value)> {
    decisions
        .iter()
        .map(|d| (d.kind, d.by.as_str(), &d.payload))
        .collect()
}

#[test]
fn a_split_and_an_undo_write_an_entry_each_of_stable_keys_whoever_asked() {
    let journal = decided().store().decisions().unwrap();
    let person =
        |name: &str, aliases: &[&str]| json!({"kind": "person", "name": name, "aliases": aliases});
    let reason = "two people of one first name";
    let night = json!({
        "from": person("Sasha Reed", &[]),
        "into": person("Alexander Moss", &["a. moss"]),
        "created": {"aliases": ["A. Moss"], "namesakes": 0},
        "facts": [
            {"text": "Sasha Reed bakes rye bread.", "sources": [{"ref": "msg:13", "all": true}]},
            {"text": "Sasha Reed sings bass.", "sources": [{"ref": "msg:14", "all": false}]},
        ],
        "reason": reason,
    });
    let owner = json!({
        "from": person("Sasha Reed", &[]),
        "into": person("Boris Vale", &[]),
        "created": null,
        "facts": [
            {"text": "Sasha Reed teaches knots.", "sources": [{"ref": "msg:12", "all": true}]},
        ],
        "reason": reason,
    });
    assert_eq!(
        payloads(&journal),
        [
            (DecisionKind::Split, "night", &night),
            (DecisionKind::Split, "owner", &owner),
            (DecisionKind::Unsplit, "owner", &owner),
        ]
    );
}

#[test]
fn a_rebuilt_garden_takes_a_split_and_an_undo_once_and_names_what_stays_of_a_shared_source() {
    let mut old = decided();
    let mut reworded = records();
    reworded[2].fact = "Sasha Reed bakes dark bread.".into();
    reworded.push(c7::ProposeRequest {
        fact: "Sasha Reed sells loaves.".into(),
        ..reworded[2].clone()
    });
    let mut new = fed(false, &reworded);
    let stays = fact_saying(&new, "Sasha Reed rows daily.");
    assert_eq!(
        apply(&mut new, &mut old, APPLIED),
        [
            "applied 3 present 0 pending 0 refused 0".to_owned(),
            left_by_split(1, &stays),
        ]
    );
    let moss = [
        "Sasha Reed bakes dark bread.",
        "Sasha Reed sells loaves.",
        "Sasha Reed sings bass.",
    ];
    assert_eq!(held(&new, "Alexander Moss"), moss);
    assert_eq!(entity_named(new.store(), "A. Moss").0, "alexander-moss");
    let reed = [
        "Sasha Reed owns a small boat.",
        "Sasha Reed rows daily.",
        "Sasha Reed teaches knots.",
    ];
    assert_eq!(held(&new, "Sasha Reed"), reed);
    assert_eq!(held(&new, "Boris Vale"), ["Boris Vale plays chess."]);
    assert_eq!(
        payloads(&new.store().decisions().unwrap()),
        payloads(&old.store().decisions().unwrap())
    );
    takes_nothing_more(&mut new, &mut old, 3);
}

#[test]
fn two_splits_of_a_shared_source_into_one_namesake_are_both_taken_again() {
    let mut old = fed(false, &records());
    let bass = ["Sasha Reed sings bass."];
    let twin = moved(&mut old, SASHA, &bass, new("Sasha Reed"), DECIDED + 1).into;
    let daily = ["Sasha Reed rows daily."];
    moved(&mut old, SASHA, &daily, existing(&twin), DECIDED + 2);

    let mut rebuilt = fed(false, &records());
    let stays = fact_saying(&rebuilt, "Sasha Reed rows daily.");
    assert_eq!(
        apply(&mut rebuilt, &mut old, APPLIED),
        [
            "applied 2 present 0 pending 0 refused 0".to_owned(),
            left_by_split(1, &stays),
        ]
    );
    assert_eq!(held_by(&rebuilt, &twin), [daily[0], bass[0]]);
    let hers = [
        "Sasha Reed bakes rye bread.",
        "Sasha Reed owns a small boat.",
        "Sasha Reed teaches knots.",
    ];
    assert_eq!(held_by(&rebuilt, SASHA), hers);
    takes_nothing_more(&mut rebuilt, &mut old, 2);
}

#[test]
fn a_split_leaves_the_fact_of_a_shared_source_to_the_split_that_waits_for_an_import() {
    let mut old = fed(false, &records());
    let his = ["Sasha Reed bakes rye bread.", "Sasha Reed sings bass."];
    moved(&mut old, SASHA, &his, new("Alexander Moss"), DECIDED + 1);
    let daily = ["Sasha Reed rows daily."];
    moved(&mut old, SASHA, &daily, existing("boris-vale"), DECIDED + 2);

    let (late, others): (Vec<_>, Vec<_>) = records()
        .into_iter()
        .partition(|r| r.source_ref == "msg:13");
    let mut rebuilt = fed(false, &others);
    let bass = fact_saying(&rebuilt, his[1]);
    assert_eq!(
        apply(&mut rebuilt, &mut old, APPLIED),
        [
            "applied 1 present 0 pending 1 refused 0".to_owned(),
            "1 split pending: source msg:13: no match".to_owned(),
            left_by_split(2, &bass),
        ]
    );
    let vale = ["Boris Vale plays chess.", daily[0]];
    assert_eq!(held(&rebuilt, "Boris Vale"), vale);

    bulk_import(&mut rebuilt, &late, APPLIED + 10);
    assert_eq!(
        apply(&mut rebuilt, &mut old, APPLIED + 20),
        ["applied 1 present 1 pending 0 refused 0"]
    );
    assert_eq!(held(&rebuilt, "Alexander Moss"), his);
    assert_eq!(held(&rebuilt, "Boris Vale"), vale);
    let hers = ["Sasha Reed owns a small boat.", "Sasha Reed teaches knots."];
    assert_eq!(held(&rebuilt, "Sasha Reed"), hers);
    takes_nothing_more(&mut rebuilt, &mut old, 2);
}

#[test]
fn a_fact_split_on_from_a_namesake_takes_no_other_fact_of_its_source_along() {
    let mut old = fed(false, &records());
    let bass = ["Sasha Reed sings bass."];
    let twin = moved(&mut old, SASHA, &bass, new("Sasha Reed"), DECIDED + 1).into;
    moved(&mut old, &twin, &bass, existing("boris-vale"), DECIDED + 2);

    let mut rebuilt = fed(false, &records());
    let stays = fact_saying(&rebuilt, "Sasha Reed rows daily.");
    assert_eq!(
        apply(&mut rebuilt, &mut old, APPLIED),
        [
            "applied 2 present 0 pending 0 refused 0".to_owned(),
            left_by_split(1, &stays),
        ]
    );
    let vale = ["Boris Vale plays chess.", bass[0]];
    assert_eq!(held(&rebuilt, "Boris Vale"), vale);
    takes_nothing_more(&mut rebuilt, &mut old, 2);

    let mut reworded = records();
    reworded[3].fact = "Sasha Reed sings low.".into();
    let mut rebuilt = fed(false, &reworded);
    let report = apply(&mut rebuilt, &mut old, APPLIED);
    assert_eq!(report[0], "applied 0 present 0 pending 2 refused 0");
    assert_eq!(held(&rebuilt, "Boris Vale"), vale[..1]);
}

#[test]
fn a_split_made_again_after_its_undo_still_moves_a_reworded_source_whole() {
    let mut old = fed(false, &records());
    let knots = ["Sasha Reed teaches knots."];
    let first = moved(&mut old, SASHA, &knots, existing("boris-vale"), DECIDED + 1);
    undo(&mut old, first.split_id, DECIDED + 2).unwrap();
    moved(&mut old, SASHA, &knots, existing("boris-vale"), DECIDED + 3);

    let mut reworded = records();
    reworded[1].fact = "Sasha Reed ties knots.".into();
    let mut rebuilt = fed(false, &reworded);
    assert_eq!(
        apply(&mut rebuilt, &mut old, APPLIED),
        ["applied 3 present 0 pending 0 refused 0"]
    );
    let vale = ["Boris Vale plays chess.", "Sasha Reed ties knots."];
    assert_eq!(held(&rebuilt, "Boris Vale"), vale);
}

#[test]
fn a_split_waits_for_its_entity_and_its_sources_until_an_import_brings_them() {
    let mut old = decided();
    let renamed: Vec<c7::ProposeRequest> = records()
        .into_iter()
        .map(|r| c7::ProposeRequest {
            entity: Some("Kim Stone".into()),
            ..r
        })
        .collect();
    let mut nameless = fed(false, &renamed);
    assert_eq!(
        apply(&mut nameless, &mut old, APPLIED),
        [
            "applied 0 present 0 pending 3 refused 0",
            "1 split pending: from: no match",
            "2 split pending: from: no match",
            "3 unsplit pending: split to undo: no match",
        ]
    );

    let (late, others): (Vec<_>, Vec<_>) = records()
        .into_iter()
        .partition(|r| r.source_ref == "msg:13");
    let mut new = fed(false, &others);
    assert_eq!(
        apply(&mut new, &mut old, APPLIED),
        [
            "applied 2 present 0 pending 1 refused 0",
            "1 split pending: source msg:13: no match",
        ]
    );
    assert_eq!(new.store().find_entities("Alexander Moss").unwrap(), []);
    bulk_import(&mut new, &late, APPLIED + 10);
    let later = apply(&mut new, &mut old, APPLIED + 20);
    assert_eq!(later[0], "applied 1 present 2 pending 0 refused 0");
    assert_eq!(held(&new, "Alexander Moss"), held(&old, "Alexander Moss"));
    assert_eq!(held(&new, "Sasha Reed"), held(&old, "Sasha Reed"));
}

/// When the facts of [`stored`] were said: in the past of the clock the commands read.
const SAID: i64 = 1_700_000_000;

/// The store at `path` with Sasha Reed's boat and rye bread.
fn stored(path: &Path) -> Store {
    let mut s = Store::open(path).unwrap();
    s.upsert_entity(&entity("p-sasha", EntityKind::Person, "Sasha Reed", &[]))
        .unwrap();
    s.insert_facts(&[
        fact("f-boat", "p-sasha", "Owns a small boat.", SAID, SAID),
        fact("f-rye", "p-sasha", "Bakes rye bread.", SAID, SAID),
    ])
    .unwrap();
    s
}

#[test]
fn the_commands_export_a_split_made_without_an_entry_and_apply_it_once() {
    let dir = Scratch::new();
    let (old, new) = (dir.store(), dir.0.join("new.sqlite3"));
    let mut s = stored(&old);
    let order = SplitOrder {
        entity: entity_id("p-sasha"),
        facts: vec![FactId("f-rye".into())],
        into: SplitInto::New {
            name: "Sasha Reed".into(),
            aliases: Vec::new(),
        },
        by: "owner".into(),
        reason: None,
    };
    let id = s.split(&order, SAID + 1).unwrap().id;
    s.unsplit(id, "owner", SAID + 2).unwrap();
    s.split(
        &SplitOrder {
            facts: vec![FactId(format!("f-rye~{}", SAID + 2))],
            ..order
        },
        SAID + 3,
    )
    .unwrap();
    let live = s.decisions().unwrap();
    drop(s);
    before_the_journal(&old, "");
    drop(stored(&new));
    let run = |args: &[&str], stores: &[&Path]| -> String {
        let out = Command::new(GARDEN)
            .arg("decisions")
            .args(args)
            .args(stores)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };

    let exported = |out: &str| -> Value { serde_json::from_slice(out.as_bytes()).unwrap() };
    let counts = json!({"split": 2, "unsplit": 1});
    let first = exported(&run(&["export"], &[&old]));
    assert_eq!(
        (&first["written"], &first["present"]),
        (&counts, &json!({}))
    );
    let again = exported(&run(&["export"], &[&old]));
    assert_eq!(
        (&again["written"], &again["present"]),
        (&json!({}), &counts)
    );
    let journal = Store::open(&old).unwrap().decisions().unwrap();
    assert_eq!(payloads(&journal), payloads(&live));

    let applies = || run(&["apply", "--from"], &[&old, &new]);
    assert_eq!(applies(), "applied 3 present 0 pending 0 refused 0\n");
    assert_eq!(applies(), "applied 0 present 3 pending 0 refused 0\n");
    let s = Store::open(&new).unwrap();
    let facts: Vec<Vec<String>> = s
        .find_entities("Sasha Reed")
        .unwrap()
        .iter()
        .map(|e| {
            let versions = s.history(&e.id).unwrap().into_iter();
            versions
                .filter(|f| f.superseded_at.is_none())
                .map(|f| f.text)
                .collect()
        })
        .collect();
    assert_eq!(facts, [["Owns a small boat."], ["Bakes rye bread."]]);
}
