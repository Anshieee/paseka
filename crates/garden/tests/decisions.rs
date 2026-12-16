//! The owner's decision journal: the entry each decision writes, what the export of a store
//! writes, and how a garden rebuilt from the archive takes the old journal again, read back
//! through `Store::decisions`, the store and the `paseka-garden decisions export` and
//! `decisions apply` commands. Every name, place and ref is invented.

#![allow(missing_docs, clippy::unwrap_used)]

mod support;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Output};

use paseka_garden::decisions::{
    Applied, Decision, DecisionKind, Exported, Outcome, Replayed, Unkeyed,
};
use paseka_garden::model::EntityKind;
use paseka_garden::places::{Bed, Observation, VerdictWrite};
use paseka_garden::store::{ForgetRef, MergeOrigin, Store};
use paseka_garden::wire::c7;
use serde_json::{Value, json};
use support::{
    DECIDED, OWNER_ALIASES, OWNER_NAME, Scratch, archive_decisions, archive_records,
    before_the_journal, bulk_import, cand, decide, entity, entity_id, entity_named, fact, fed,
    journal_garden, seed_record,
};

const GARDEN: &str = env!("CARGO_BIN_EXE_paseka-garden");

/// When a rebuilt garden takes the old journal.
const APPLIED: i64 = DECIDED + 100;

/// When the projections read the facts: after every write of the tests.
const LATER: i64 = DECIDED + 10_000;

/// The keys of the owner's merge of Ada into Ada Example, and of its unmerge.
fn ada_merge() -> Value {
    json!({
        "from": {"kind": "person", "name": "Ada", "aliases": []},
        "into": {"kind": "person", "name": "Ada Example", "aliases": ["ada e."]},
    })
}

/// The ref `seed:1` of `support::journal_garden` with the key a rebuilt garden finds it by.
fn seed_one() -> Value {
    json!({
        "ref": "seed:1",
        "seed": {"source_ref": "msg:1", "text": "Ada Example moved to Porto"},
    })
}

/// The entries `support::decide` writes: kind, `by`, `at` and payload.
fn decided() -> Vec<(DecisionKind, String, i64, Value)> {
    let place = |name: &str, osm_id: Value| {
        json!({
            "kind": "place",
            "name": name,
            "aliases": [],
            "osm_id": osm_id,
            "location": null,
        })
    };
    vec![
        (
            DecisionKind::Merge,
            "owner".into(),
            DECIDED + 1,
            ada_merge(),
        ),
        (
            DecisionKind::PlaceVerdict,
            "owner".into(),
            DECIDED + 2,
            json!({
                "place": place("Sample Cafe", json!("node/9000001")),
                "verdict": 1,
                "note": "good soup",
                "said_at": DECIDED - 60,
                "source_ref": "chat:msg-1",
                "better_than": place("Sample Bakery", Value::Null),
            }),
        ),
        (
            DecisionKind::Forget,
            "s1-t2".into(),
            DECIDED + 3,
            json!({"refs": [{"ref": "archive:7"}], "reason": "not about Ada", "undo": false}),
        ),
        (
            DecisionKind::Forget,
            "s1-t3".into(),
            DECIDED + 4,
            json!({"refs": [seed_one()], "reason": "a wrong move", "undo": false}),
        ),
    ]
}

fn entries(decisions: Vec<Decision>) -> Vec<(DecisionKind, String, i64, Value)> {
    decisions
        .into_iter()
        .map(|d| (d.kind, d.by, d.at, d.payload))
        .collect()
}

fn keyed(decisions: &[Decision]) -> Vec<(DecisionKind, Value)> {
    decisions
        .iter()
        .map(|d| (d.kind, d.payload.clone()))
        .collect()
}

/// What of `support::archive_decisions` holds in `s`: the current facts, sorted, of each entity
/// named Ada Example, Ada, Bob and Bobby, whether Ada Example and Ada name the same entities,
/// the refs queued to forget, and each verdict with the names of its places.
fn held(s: &Store) -> Value {
    let ids = |name: &str| -> Vec<String> {
        s.find_entities(name)
            .unwrap()
            .into_iter()
            .map(|e| e.id.0)
            .collect()
    };
    let facts = |name: &str| -> Vec<Vec<String>> {
        s.find_entities(name)
            .unwrap()
            .iter()
            .map(|e| {
                let mut texts: Vec<String> = s
                    .facts_of(&e.id, LATER, LATER)
                    .unwrap()
                    .into_iter()
                    .map(|f| f.text)
                    .collect();
                texts.sort();
                texts
            })
            .collect()
    };
    let queued: Vec<String> = s
        .forget_queue()
        .unwrap()
        .into_iter()
        .map(|q| q.r#ref)
        .collect();
    let mut st = s
        .conn()
        .prepare(
            "SELECT p.name, v.verdict, b.name FROM bed_verdict v JOIN entities p ON p.id = v.entity
             LEFT JOIN entities b ON b.id = v.better_than ORDER BY v.seq",
        )
        .unwrap();
    let verdicts: Vec<(String, i64, Option<String>)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    json!({
        "ada example": facts("Ada Example"),
        "ada": facts("Ada"),
        "one ada": ids("Ada Example") == ids("Ada"),
        "bob": facts("Bob"),
        "bobby": facts("Bobby"),
        "queued": queued,
        "verdicts": verdicts,
    })
}

/// [`held`] in a garden fed `support::archive_records` and none of the decisions.
fn undecided() -> Value {
    json!({
        "ada example": [["Ada Example moved to Porto", "Ada Example reads poetry"]],
        "ada": [["Ada plays chess"]],
        "one ada": false,
        "bob": [["Bob sails on weekends"]],
        "bobby": [["Bobby fixed the boat"]],
        "queued": [],
        "verdicts": [],
    })
}

/// [`held`] in a garden fed `support::archive_records` after every decision.
fn decided_all() -> Value {
    let ada = [
        "Ada Example moved to Porto",
        "Ada Example reads poetry",
        "Ada plays chess",
    ];
    json!({
        "ada example": [ada],
        "ada": [ada],
        "one ada": true,
        "bob": [["Bob sails on weekends"]],
        "bobby": [["Bobby fixed the boat"]],
        "queued": ["seed:3", "archive:7"],
        "verdicts": [["Sample Cafe", 1, "Sample Bakery"]],
    })
}

/// The outcome of each entry of `applied`, in the old journal's order.
fn outcomes(applied: &Applied) -> Vec<Outcome> {
    applied.entries.iter().map(|e| e.outcome.clone()).collect()
}

#[test]
fn each_owner_decision_writes_one_entry_of_stable_keys_and_a_night_merge_none() {
    let mut s = Store::open_in_memory().unwrap();
    journal_garden(&mut s);
    assert_eq!(s.decisions().unwrap(), []);
    let merged = decide(&mut s);
    s.unmerge(merged.id, "owner", DECIDED + 5).unwrap();
    s.unforget(&[ForgetRef::Seed(1)], "s1-t4", DECIDED + 6)
        .unwrap();

    let mut want = decided();
    want.push((
        DecisionKind::Unmerge,
        "owner".into(),
        DECIDED + 5,
        ada_merge(),
    ));
    want.push((
        DecisionKind::Forget,
        "s1-t4".into(),
        DECIDED + 6,
        json!({"refs": [seed_one()], "reason": null, "undo": true}),
    ));
    let journal = s.decisions().unwrap();
    let ids: Vec<i64> = journal.iter().map(|d| d.id).collect();
    assert_eq!(ids, [1, 2, 3, 4, 5, 6]);
    assert_eq!(entries(journal), want);
}

#[test]
fn the_export_writes_one_entry_per_decision_once_and_lists_one_without_a_stable_key() {
    let dir = Scratch::new();
    let path = dir.store();
    let mut s = Store::open(&path).unwrap();
    journal_garden(&mut s);
    decide(&mut s);
    let blank = c7::ProposeRequest {
        source_ref: String::new(),
        ..cand("Bob", "Bob plays chess")
    };
    let unsourced = seed_record(&mut s, &blank, DECIDED);
    let live = s.decisions().unwrap();
    drop(s);
    before_the_journal(
        &path,
        &format!(
            "INSERT INTO seed_marks (seed, at, reason, provenance)
             VALUES ({unsourced}, {}, 'a typo', 's1-t9');",
            DECIDED + 5
        ),
    );

    let mut s = Store::open(&path).unwrap();
    assert_eq!(s.decisions().unwrap(), []);
    let counts = BTreeMap::from([
        (DecisionKind::Merge, 1),
        (DecisionKind::PlaceVerdict, 1),
        (DecisionKind::Forget, 2),
    ]);
    let unkeyed = vec![Unkeyed {
        kind: DecisionKind::Forget,
        decision: "seed mark 2".into(),
        why: format!("seed:{unsourced}: a record without a source_ref or text has no stable key"),
    }];
    assert_eq!(
        s.export_decisions().unwrap(),
        Exported {
            written: counts.clone(),
            present: BTreeMap::new(),
            unkeyed: unkeyed.clone(),
        }
    );
    let exported = s.decisions().unwrap();
    assert_eq!(keyed(&exported), keyed(&live));

    assert_eq!(
        s.export_decisions().unwrap(),
        Exported {
            written: BTreeMap::new(),
            present: counts,
            unkeyed,
        }
    );
    assert_eq!(s.decisions().unwrap(), exported);
}

#[test]
fn the_export_command_prints_its_counts_writes_once_and_refuses_a_missing_store() {
    let dir = Scratch::new();
    let path = dir.store();
    let mut s = Store::open(&path).unwrap();
    journal_garden(&mut s);
    decide(&mut s);
    drop(s);
    before_the_journal(&path, "");
    let export = |store: &std::path::Path| {
        Command::new(GARDEN)
            .args(["decisions", "export"])
            .arg(store)
            .output()
            .unwrap()
    };
    let report = |out: &std::process::Output| -> Value {
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let counts = json!({"merge": 1, "place_verdict": 1, "forget": 2});
    assert_eq!(
        report(&export(path.as_path())),
        json!({"written": counts, "present": {}, "unkeyed": {}, "unkeyed_decisions": []})
    );
    assert_eq!(
        report(&export(path.as_path())),
        json!({"written": {}, "present": counts, "unkeyed": {}, "unkeyed_decisions": []})
    );

    let missing = dir.0.join("missing.sqlite3");
    let out = export(missing.as_path());
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let refused: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(refused["error"], "not_found");
    assert!(!missing.exists());
}

#[test]
fn a_garden_rebuilt_from_the_archive_takes_each_decision_of_the_old_journal_once() {
    let mut old = fed(false, &archive_records());
    archive_decisions(&mut old.store_mut());
    let mut new = fed(false, &archive_records());
    assert_eq!(held(new.store()), undecided());

    let first = new
        .store_mut()
        .apply_decisions(&mut old.store_mut(), APPLIED)
        .unwrap();
    assert_eq!(first.lines(), ["applied 6 present 0 pending 0 refused 0"]);
    assert_eq!(held(new.store()), decided_all());
    assert_eq!(
        keyed(&new.store().decisions().unwrap()),
        keyed(&old.store().decisions().unwrap())
    );

    let second = new
        .store_mut()
        .apply_decisions(&mut old.store_mut(), APPLIED + 1)
        .unwrap();
    assert_eq!(second.lines(), ["applied 0 present 6 pending 0 refused 0"]);
    assert_eq!(held(new.store()), decided_all());

    let mut s = new.store_mut();
    for row in s.forget_waiting(0, 10).unwrap() {
        s.clear_forgotten(row.id, APPLIED + 2).unwrap();
    }
    drop(s);
    let after_the_night = held(new.store());
    assert_eq!(
        after_the_night["bob"],
        json!([[]]),
        "the forgotten record's fact"
    );
    assert_eq!(
        after_the_night["ada"],
        json!([["Ada Example moved to Porto", "Ada plays chess"]]),
        "the fact of archive:7"
    );
}

#[test]
fn a_rebuild_with_an_owner_finds_the_owner_merge_present_on_the_owner_entity() {
    let aliases = OWNER_ALIASES.map(String::from);
    let mut old = fed(false, &archive_records());
    archive_decisions(&mut old.store_mut());
    old.store_mut().keep_owner(OWNER_NAME, &aliases).unwrap();
    let mut new = fed(true, &archive_records());

    let applied = new
        .store_mut()
        .apply_decisions(&mut old.store_mut(), APPLIED)
        .unwrap();
    let mut want = vec![Outcome::Applied; 6];
    want[0] = Outcome::Present;
    assert_eq!(outcomes(&applied), want);
    assert_eq!(held(new.store()), decided_all());
    assert_eq!(entity_named(new.store(), "Ada"), entity_id("owner"));
    new.store_mut().keep_owner(OWNER_NAME, &aliases).unwrap();
    let mut journaled = keyed(&old.store().decisions().unwrap());
    journaled.remove(0);
    assert_eq!(keyed(&new.store().decisions().unwrap()), journaled);
}

#[test]
fn an_entry_whose_entity_the_rebuilt_garden_lacks_waits_until_an_import_brings_it() {
    let records = archive_records();
    let mut old = fed(false, &records);
    archive_decisions(&mut old.store_mut());
    let (bobby, others): (Vec<_>, Vec<_>) = records
        .into_iter()
        .partition(|r| r.entity.as_deref() == Some("Bobby"));
    let mut new = fed(false, &others);

    let first = new
        .store_mut()
        .apply_decisions(&mut old.store_mut(), APPLIED)
        .unwrap();
    assert_eq!(
        first.lines(),
        [
            "applied 4 present 0 pending 2 refused 0",
            "5 merge pending: from: no match",
            "6 unmerge pending: merge to undo: no match",
        ]
    );

    bulk_import(&mut new, &bobby, APPLIED + 10);
    let later = new
        .store_mut()
        .apply_decisions(&mut old.store_mut(), APPLIED + 20)
        .unwrap();
    assert_eq!(later.lines(), ["applied 2 present 4 pending 0 refused 0"]);
    assert_eq!(held(new.store()), decided_all());
}

#[test]
fn the_apply_exports_a_store_from_before_the_journal_then_applies_its_owner_merge() {
    let dir = Scratch::new();
    let path = dir.store();
    let mut s = Store::open(&path).unwrap();
    journal_garden(&mut s);
    s.merge_entities(
        &entity_id("p-ada-2"),
        &entity_id("p-ada"),
        &MergeOrigin::new("owner"),
        DECIDED + 1,
    )
    .unwrap();
    drop(s);
    before_the_journal(&path, "");
    let mut old = Store::open(&path).unwrap();
    assert_eq!(old.decisions().unwrap(), []);
    let mut new = Store::open_in_memory().unwrap();
    journal_garden(&mut new);

    let applied = new.apply_decisions(&mut old, APPLIED).unwrap();
    assert_eq!(
        applied.entries,
        [Replayed {
            id: 1,
            kind: DecisionKind::Merge,
            outcome: Outcome::Applied,
        }]
    );
    assert_eq!(
        keyed(&old.decisions().unwrap()),
        [(DecisionKind::Merge, ada_merge())]
    );
    assert_eq!(
        keyed(&new.decisions().unwrap()),
        [(DecisionKind::Merge, ada_merge())]
    );
    assert_eq!(
        new.survivor(&entity_id("p-ada-2")).unwrap().unwrap().id,
        entity_id("p-ada")
    );
}

#[test]
fn an_export_after_live_entries_writes_nothing_for_a_decision_already_journaled() {
    let mut s = Store::open_in_memory().unwrap();
    journal_garden(&mut s);
    s.forget(
        &[ForgetRef::Seed(1), ForgetRef::Journal("archive:7".into())],
        "two at once",
        "s1-t2",
        DECIDED + 1,
    )
    .unwrap();
    let bakery = entity_named(&s, "Sample Bakery");
    let verdict = VerdictWrite {
        verdict: -1,
        note: None,
        said_at: DECIDED,
        source_ref: "chat:msg-2",
        better_than: None,
    };
    Bed::new(&mut s)
        .verdict(&bakery, &verdict, DECIDED + 2)
        .unwrap();
    let osm = Observation {
        key: "osm_id",
        value: "node/9000002",
        checked_at: Some(DECIDED + 3),
        source: "fixture-osm",
        confidence: 1.0,
    };
    Bed::new(&mut s)
        .observe(&bakery, &osm, DECIDED + 3)
        .unwrap();
    let night = MergeOrigin {
        by: "night".into(),
        judge: Some("judge-model merge-v1".into()),
        reason: Some("one man under two names".into()),
    };
    let merged = s
        .merge_entities(
            &entity_id("p-bobby"),
            &entity_id("p-bob"),
            &night,
            DECIDED + 4,
        )
        .unwrap();
    s.unmerge(merged.id, "owner", DECIDED + 5).unwrap();
    s.forget(
        &[ForgetRef::Journal("archive:8".into())],
        "never imported",
        "s1-t3",
        DECIDED + 6,
    )
    .unwrap();
    let live = s.decisions().unwrap();
    assert_eq!(live.len(), 4);

    assert_eq!(
        s.export_decisions().unwrap(),
        Exported {
            written: BTreeMap::new(),
            present: BTreeMap::from([
                (DecisionKind::Unmerge, 1),
                (DecisionKind::PlaceVerdict, 1),
                (DecisionKind::Forget, 2),
            ]),
            unkeyed: Vec::new(),
        }
    );
    assert_eq!(s.decisions().unwrap(), live);
}

#[test]
fn the_apply_command_prints_its_counts_applies_once_and_refuses_a_missing_store_or_bad_arguments() {
    let dir = Scratch::new();
    let (old, new) = (dir.store(), dir.0.join("new.sqlite3"));
    let mut s = Store::open(&old).unwrap();
    journal_garden(&mut s);
    decide(&mut s);
    drop(s);
    journal_garden(&mut Store::open(&new).unwrap());
    let apply = |args: &[&OsStr]| -> Output {
        Command::new(GARDEN)
            .args(["decisions", "apply"])
            .args(args)
            .output()
            .unwrap()
    };
    let from =
        |old: &Path, new: &Path| apply(&[OsStr::new("--from"), old.as_os_str(), new.as_os_str()]);
    let printed = |out: &Output| -> String {
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout.clone()).unwrap()
    };
    assert_eq!(
        printed(&from(&old, &new)),
        "applied 4 present 0 pending 0 refused 0\n"
    );
    assert_eq!(
        printed(&from(&old, &new)),
        "applied 0 present 4 pending 0 refused 0\n"
    );

    let missing = dir.0.join("missing.sqlite3");
    for out in [
        from(&old, &missing),
        from(&missing, &new),
        apply(&[old.as_os_str(), new.as_os_str()]),
        apply(&[OsStr::new("--from"), old.as_os_str()]),
    ] {
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(out.stdout.is_empty(), "{out:?}");
    }
    assert!(!missing.exists());
}

#[test]
fn a_merge_asked_from_the_owner_keeps_the_owner_live_with_both_entities_facts() {
    let aliases = OWNER_ALIASES.map(String::from);
    let mut s = Store::open_in_memory().unwrap();
    s.keep_owner(OWNER_NAME, &aliases).unwrap();
    s.upsert_entity(&entity("p-bob", EntityKind::Person, "Bob", &[]))
        .unwrap();
    let said = DECIDED - 10;
    s.insert_facts(&[
        fact("f-ada", "owner", "Ada Example moved to Porto", said, said),
        fact("f-bob", "p-bob", "Bob sails on weekends", said, said),
    ])
    .unwrap();
    let owner = entity_id("owner");
    s.merge_entities(
        &owner,
        &entity_id("p-bob"),
        &MergeOrigin::new("owner"),
        DECIDED,
    )
    .unwrap();

    assert_eq!(s.survivor(&owner).unwrap().unwrap().id, owner);
    assert_eq!(s.survivor(&entity_id("p-bob")).unwrap().unwrap().id, owner);
    let facts: Vec<String> = s
        .facts_of(&owner, LATER, LATER)
        .unwrap()
        .into_iter()
        .map(|f| f.text)
        .collect();
    assert_eq!(
        facts,
        ["Ada Example moved to Porto", "Bob sails on weekends"]
    );
    s.keep_owner(OWNER_NAME, &aliases).unwrap();
    assert_eq!(
        keyed(&s.decisions().unwrap()),
        [(
            DecisionKind::Merge,
            json!({
                "from": {"kind": "person", "name": "Ada Example", "aliases": ["a. example", "ada"]},
                "into": {"kind": "person", "name": "Bob", "aliases": []},
            })
        )]
    );
}
