//! `paseka-garden owner namesakes` on a synthetic store that keeps the owner: the dry run lists
//! the people, events and preferences named like the owner and changes nothing; `--apply` merges
//! those within the bound of current facts into `owner` across kinds, one merge journal row each
//! that `merge_undo` reverses and `decisions apply` replays, leaves a larger namesake and a place,
//! reports a merge the store refuses and every clash of a namesake left, and merges nothing while
//! `owner` is no person. Every name is invented.

#![allow(missing_docs, clippy::unwrap_used)]

mod support;

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use paseka_garden::merge;
use paseka_garden::model::{EntityId, EntityKind, Fact};
use paseka_garden::store::{MergeOrigin, MergeRecord, OWNER, Store, StoreError};
use support::{OWNER_ALIASES, OWNER_NAME, Scratch, attributed, entity, fact};

const GARDEN: &str = env!("CARGO_BIN_EXE_paseka-garden");

/// When the synthetic facts were recorded, before any run of the command.
const RECORDED: i64 = 1_700_000_000;

/// The store at `path`: the owner with a home city, the people `ada-example-2`, `ada-example-3`
/// and `ada-x` (an alias in another spelling) with one fact each, `ada-example-4` with three,
/// `ada-example-5` with one that sets the owner's home city again, and two that are no
/// namesakes: the item `ada-example-6` and the person `ada-quill`.
fn namesake_store(path: &Path) {
    let mut s = Store::open(path).unwrap();
    s.keep_owner(OWNER_NAME, &OWNER_ALIASES.map(String::from))
        .unwrap();
    let people: [(&str, EntityKind, &str, &[&str]); 7] = [
        ("ada-example-2", EntityKind::Person, "Ada Example", &[]),
        ("ada-example-3", EntityKind::Person, "ADA EXAMPLE", &[]),
        ("ada-x", EntityKind::Person, "Lin", &["\u{c0}da Example"]),
        ("ada-example-4", EntityKind::Person, "Ada Example", &[]),
        ("ada-example-5", EntityKind::Person, "Ada Exampl", &[]),
        ("ada-example-6", EntityKind::Item, "Ada Example", &[]),
        ("ada-quill", EntityKind::Person, "Ada Quill", &[]),
    ];
    for (id, kind, name, aliases) in people {
        s.upsert_entity_unresolved(&entity(id, kind, name, aliases))
            .unwrap();
    }
    let city =
        |id: &str, e: &str, text: &str| attributed("home_city", fact(id, e, text, 0, RECORDED));
    s.insert_fact(&city("f-owner", OWNER, "The owner lives in Sample Town."))
        .unwrap();
    s.insert_fact(&city(
        "f-5",
        "ada-example-5",
        "The owner lives in Linden Town.",
    ))
    .unwrap();
    let one = [
        ("f-2", "ada-example-2"),
        ("f-3", "ada-example-3"),
        ("f-x", "ada-x"),
        ("f-4a", "ada-example-4"),
        ("f-4b", "ada-example-4"),
        ("f-4c", "ada-example-4"),
        ("f-6", "ada-example-6"),
        ("f-l", "ada-quill"),
    ];
    for (id, e) in one {
        s.insert_fact(&fact(id, e, &format!("Detail {id}."), 0, RECORDED))
            .unwrap();
    }
}

/// The store at `path`: the owner with one fact, the preference `pref-ada` named like the owner
/// and the event `event-ada` named like an alias of it with one fact each, the person
/// `ada-exampl` one edit apart with three, and the place `place-ada` named like the owner with
/// one.
fn kinds_store(path: &Path) {
    let mut s = Store::open(path).unwrap();
    s.keep_owner(OWNER_NAME, &OWNER_ALIASES.map(String::from))
        .unwrap();
    let named: [(&str, EntityKind, &str); 4] = [
        ("pref-ada", EntityKind::Preference, "Ada Example"),
        ("event-ada", EntityKind::Event, "A. Example"),
        ("ada-exampl", EntityKind::Person, "Ada Exampl"),
        ("place-ada", EntityKind::Place, "Ada Example"),
    ];
    for (id, kind, name) in named {
        s.upsert_entity_unresolved(&entity(id, kind, name, &[]))
            .unwrap();
    }
    let facts = [
        ("f-owner", OWNER),
        ("f-pref", "pref-ada"),
        ("f-event", "event-ada"),
        ("f-p1", "ada-exampl"),
        ("f-p2", "ada-exampl"),
        ("f-p3", "ada-exampl"),
        ("f-place", "place-ada"),
    ];
    for (id, e) in facts {
        s.insert_fact(&fact(id, e, &format!("Detail {id}."), 0, RECORDED))
            .unwrap();
    }
}

/// The stdout lines of the binary run with `args`; it must exit 0.
fn garden(args: &[&OsStr]) -> Vec<String> {
    let out = Command::new(GARDEN).args(args).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The command's stdout lines for `args` after `owner namesakes STORE`; it must exit 0.
fn namesakes(store: &Path, args: &[&str]) -> Vec<String> {
    let mut all = vec![
        OsStr::new("owner"),
        OsStr::new("namesakes"),
        store.as_os_str(),
    ];
    all.extend(args.iter().map(OsStr::new));
    garden(&all)
}

/// A transaction time after every run of the command so far.
fn after_the_runs() -> i64 {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    i64::try_from(since_epoch).unwrap() + 1
}

/// Each live entity with its current facts, by id.
fn census(s: &Store) -> Vec<(EntityId, usize)> {
    let mut ids: Vec<EntityId> = s.entity_names().unwrap().into_iter().map(|e| e.0).collect();
    ids.dedup();
    ids.into_iter()
        .map(|id| {
            let n = s.current_count(&id).unwrap();
            (id, n)
        })
        .collect()
}

#[test]
fn a_dry_run_lists_the_namesakes_with_their_facts_and_changes_nothing() {
    let dir = Scratch::new();
    let path = dir.store();
    namesake_store(&path);
    let before = census(&Store::open(&path).unwrap());
    assert_eq!(
        namesakes(&path, &[]),
        [
            "namesakes 5 mergeable 4 merged 0 refused 0 over_bound 1",
            "ada-example-2 facts 1 clashes 0 mergeable",
            "ada-example-3 facts 1 clashes 0 mergeable",
            "ada-example-4 facts 3 clashes 0 over_bound",
            "ada-example-5 facts 1 clashes 1 mergeable",
            "ada-example-5 clash f-5 f-owner home_city",
            "ada-x facts 1 clashes 0 mergeable",
        ]
    );
    assert_eq!(
        namesakes(&path, &["--max-facts", "3"])[0],
        "namesakes 5 mergeable 5 merged 0 refused 0 over_bound 0"
    );
    let s = Store::open(&path).unwrap();
    assert_eq!(census(&s), before);
    assert_eq!(s.merges(None, 10).unwrap(), Vec::<MergeRecord>::new());
}

#[test]
fn apply_merges_the_one_fact_namesakes_into_the_owner_and_one_merge_undoes() {
    let dir = Scratch::new();
    let path = dir.store();
    namesake_store(&path);
    let lines = namesakes(&path, &["--apply"]);
    assert_eq!(
        lines[..4],
        [
            "namesakes 5 mergeable 0 merged 3 refused 1 over_bound 1",
            "ada-example-2 facts 1 clashes 0 merged 1",
            "ada-example-3 facts 1 clashes 0 merged 2",
            "ada-example-4 facts 3 clashes 0 over_bound",
        ]
    );
    assert!(
        lines[4].starts_with("ada-example-5 facts 1 clashes 1 refused ")
            && lines[4].contains("home_city"),
        "{lines:?}"
    );
    assert_eq!(
        lines[5..],
        [
            "ada-example-5 clash f-5 f-owner home_city",
            "ada-x facts 1 clashes 0 merged 3",
        ]
    );

    let mut s = Store::open(&path).unwrap();
    let owner = EntityId(OWNER.into());
    let origin = MergeOrigin {
        by: "owner".into(),
        judge: None,
        reason: Some("owner namesake".into()),
    };
    let journal: Vec<(i64, EntityId, EntityId, MergeOrigin)> = s
        .merges(None, 10)
        .unwrap()
        .into_iter()
        .map(|r: MergeRecord| (r.id, r.from, r.into, r.origin))
        .collect();
    let merged = |id: i64, from: &str| (id, EntityId(from.into()), owner.clone(), origin.clone());
    assert_eq!(
        journal,
        [
            merged(3, "ada-x"),
            merged(2, "ada-example-3"),
            merged(1, "ada-example-2")
        ]
    );
    assert_eq!(s.current_count(&owner).unwrap(), 4);
    let live: Vec<EntityId> = census(&s).into_iter().map(|(id, _)| id).collect();
    for kept in [
        "ada-example-4",
        "ada-example-5",
        "ada-example-6",
        "ada-quill",
    ] {
        assert!(live.contains(&EntityId(kept.into())), "{kept}");
    }

    merge::undo(&mut s, 1, after_the_runs()).unwrap();
    let back = EntityId("ada-example-2".into());
    assert_eq!(s.survivor(&back).unwrap().unwrap().id, back);
    assert_eq!(s.current_count(&back).unwrap(), 1);
    assert_eq!(s.current_count(&owner).unwrap(), 3);
}

#[test]
fn apply_merges_one_fact_namesakes_of_other_kinds_and_an_undo_restores_the_kind() {
    let dir = Scratch::new();
    let path = dir.store();
    kinds_store(&path);
    assert_eq!(
        namesakes(&path, &[]),
        [
            "namesakes 3 mergeable 2 merged 0 refused 0 over_bound 1",
            "ada-exampl facts 3 clashes 0 over_bound",
            "event-ada facts 1 clashes 0 mergeable",
            "pref-ada facts 1 clashes 0 mergeable",
        ]
    );
    assert_eq!(
        namesakes(&path, &["--apply"]),
        [
            "namesakes 3 mergeable 0 merged 2 refused 0 over_bound 1",
            "ada-exampl facts 3 clashes 0 over_bound",
            "event-ada facts 1 clashes 0 merged 1",
            "pref-ada facts 1 clashes 0 merged 2",
        ]
    );

    let mut s = Store::open(&path).unwrap();
    let owner = EntityId(OWNER.into());
    let (pref, event, place) = (
        EntityId("pref-ada".into()),
        EntityId("event-ada".into()),
        EntityId("place-ada".into()),
    );
    let journal: Vec<(i64, EntityId, EntityId, EntityKind)> = s
        .merges(None, 10)
        .unwrap()
        .into_iter()
        .map(|r: MergeRecord| (r.id, r.from, r.into, r.kind))
        .collect();
    assert_eq!(
        journal,
        [
            (2, pref.clone(), owner.clone(), EntityKind::Preference),
            (1, event, owner.clone(), EntityKind::Event),
        ]
    );
    assert_eq!(s.current_count(&owner).unwrap(), 3);
    assert_eq!(s.survivor(&place).unwrap().unwrap().id, place);
    assert_eq!(s.current_count(&place).unwrap(), 1);

    merge::undo(&mut s, 2, after_the_runs()).unwrap();
    let restored = s.survivor(&pref).unwrap().unwrap();
    assert_eq!(
        (restored.id, restored.kind),
        (pref.clone(), EntityKind::Preference)
    );
    assert_eq!(s.current_count(&pref).unwrap(), 1);
    assert_eq!(s.current_count(&owner).unwrap(), 2);
}

#[test]
fn a_rebuilt_garden_replays_the_cross_kind_namesake_merges_once() {
    let dir = Scratch::new();
    let (old, new) = (dir.store(), dir.0.join("new.sqlite3"));
    kinds_store(&old);
    kinds_store(&new);
    assert_eq!(
        namesakes(&old, &["--apply"])[0],
        "namesakes 3 mergeable 0 merged 2 refused 0 over_bound 1"
    );
    let apply = || {
        garden(&[
            OsStr::new("decisions"),
            OsStr::new("apply"),
            OsStr::new("--from"),
            old.as_os_str(),
            new.as_os_str(),
        ])
    };
    assert_eq!(apply(), ["applied 2 present 0 pending 0 refused 0"]);
    assert_eq!(apply(), ["applied 0 present 2 pending 0 refused 0"]);

    let s = Store::open(&new).unwrap();
    let owner = EntityId(OWNER.into());
    let journal: Vec<(EntityId, EntityId, EntityKind)> = s
        .merges(None, 10)
        .unwrap()
        .into_iter()
        .map(|r: MergeRecord| (r.from, r.into, r.kind))
        .collect();
    assert_eq!(
        journal,
        [
            (
                EntityId("pref-ada".into()),
                owner.clone(),
                EntityKind::Preference
            ),
            (
                EntityId("event-ada".into()),
                owner.clone(),
                EntityKind::Event
            ),
        ]
    );
    assert_eq!(s.current_count(&owner).unwrap(), 3);
}

#[test]
fn a_merge_of_two_kinds_needs_its_own_call_and_never_ends_the_owner() {
    let dir = Scratch::new();
    let path = dir.store();
    kinds_store(&path);
    let mut s = Store::open(&path).unwrap();
    let (owner, origin) = (EntityId(OWNER.into()), MergeOrigin::new("owner"));
    let event = EntityId("event-ada".into());
    let at = RECORDED + 1;
    let refusals = [
        (
            s.merge_entities(&EntityId("pref-ada".into()), &owner, &origin, at),
            "only one kind merges",
        ),
        (
            s.merge_entities(&owner, &event, &origin, at),
            "only one kind merges",
        ),
        (
            s.merge_across_kinds(&owner, &event, &origin, at),
            "never merged away",
        ),
    ];
    for (refused, reason) in refusals {
        let err = refused.unwrap_err();
        assert!(
            matches!(&err, StoreError::Invalid(why) if why.contains(reason)),
            "{err:?}"
        );
    }
    assert_eq!(s.merges(None, 10).unwrap(), Vec::<MergeRecord>::new());
}

/// The owner with a home city until 100 and another from 100 on and a job, and `ada-example-2`
/// with an open-ended home city and a job of its own.
fn clashing_store(path: &Path) {
    let mut s = Store::open(path).unwrap();
    s.keep_owner(OWNER_NAME, &OWNER_ALIASES.map(String::from))
        .unwrap();
    s.upsert_entity_unresolved(&entity(
        "ada-example-2",
        EntityKind::Person,
        "Ada Example",
        &[],
    ))
    .unwrap();
    let set = |attribute: &str, id: &str, e: &str, from: i64| {
        attributed(
            attribute,
            fact(id, e, &format!("Detail {id}."), from, RECORDED),
        )
    };
    s.insert_facts(&[
        Fact {
            valid_to: Some(100),
            ..set("home_city", "f-first", OWNER, 0)
        },
        set("home_city", "f-second", OWNER, 100),
        set("job", "f-mill", OWNER, 0),
        set("home_city", "f-city", "ada-example-2", 0),
        set("job", "f-job", "ada-example-2", 0),
    ])
    .unwrap();
}

#[test]
fn every_clash_of_a_namesake_is_listed_over_the_bound_within_it_and_refused() {
    let dir = Scratch::new();
    let path = dir.store();
    clashing_store(&path);
    let clashes = [
        "ada-example-2 clash f-city f-first home_city",
        "ada-example-2 clash f-city f-second home_city",
        "ada-example-2 clash f-job f-mill job",
    ];
    let runs: [(&[&str], &str); 4] = [
        (&[], "over_bound"),
        (&["--apply"], "over_bound"),
        (&["--max-facts", "2"], "mergeable"),
        (&["--max-facts", "2", "--apply"], "refused "),
    ];
    for (args, fate) in runs {
        let lines = namesakes(&path, args);
        let line = format!("ada-example-2 facts 2 clashes 3 {fate}");
        assert!(lines[1].starts_with(&line), "{args:?}: {lines:?}");
        assert_eq!(lines[2..], clashes, "{args:?}");
        assert!(!lines.concat().contains("Detail"), "{args:?}: {lines:?}");
    }
}

#[test]
fn a_namesake_left_is_listed_with_its_clash_with_a_fact_a_later_merge_of_the_run_moved() {
    let dir = Scratch::new();
    let path = dir.store();
    clashing_store(&path);
    let mut s = Store::open(&path).unwrap();
    s.upsert_entity_unresolved(&entity(
        "ada-example-3",
        EntityKind::Person,
        "Ada Example",
        &[],
    ))
    .unwrap();
    for (id, e) in [("f-dog", "ada-example-2"), ("f-late", "ada-example-3")] {
        s.insert_fact(&attributed(
            "pet",
            fact(id, e, &format!("Detail {id}."), 0, RECORDED),
        ))
        .unwrap();
    }
    drop(s);
    let lines = namesakes(&path, &["--apply"]);
    assert_eq!(lines[1], "ada-example-2 facts 3 clashes 4 over_bound");
    assert!(
        lines[5].starts_with("ada-example-2 clash f-dog f-late~") && lines[5].ends_with(" pet"),
        "{lines:?}"
    );
    assert_eq!(lines[6..], ["ada-example-3 facts 1 clashes 0 merged 1"]);
}

#[test]
fn an_owner_entity_of_another_kind_stops_apply_before_any_merge() {
    let dir = Scratch::new();
    let path = dir.store();
    let mut s = Store::open(&path).unwrap();
    for (id, name) in [(OWNER, OWNER_NAME), ("pref-ada", "Ada Exampl")] {
        s.upsert_entity_unresolved(&entity(id, EntityKind::Preference, name, &[]))
            .unwrap();
    }
    s.insert_fact(&fact("f-pref", "pref-ada", "Detail f-pref.", 0, RECORDED))
        .unwrap();
    drop(s);

    let out = Command::new(GARDEN)
        .args(["owner", "namesakes"])
        .arg(&path)
        .arg("--apply")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(out.stdout, Vec::<u8>::new());
    let stderr = String::from_utf8(out.stderr).unwrap();
    let first = stderr.lines().next().unwrap_or_default();
    assert!(
        first.contains("entity owner is a preference, not a person")
            && first.contains("[garden.owner]"),
        "{stderr}"
    );
    let s = Store::open(&path).unwrap();
    assert_eq!(s.merges(None, 10).unwrap(), Vec::<MergeRecord>::new());
    assert_eq!(s.current_count(&EntityId("pref-ada".into())).unwrap(), 1);
}
