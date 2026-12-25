//! The client socket's ops of the core's goals (ADR-0189 section 3): each op's round trip
//! through the real socket of a host, the refusals that write nothing, `aims_cleanup` after a
//! lowered journal limit, one goal whole with the addresses of its sources, the count and byte
//! bounds of `aims_list` and `aims_heads`, and a goal's people: set, asked for and never looked
//! for. Synthetic data only.

#![allow(missing_docs, clippy::unwrap_used)]

mod common;

use common::{
    AIM_AT, Scratch, agent_cause, aim, aim_ok, aim_refused, aim_socket, cause, create_request,
    entry, goal, mail, packages,
};
use paseka_contracts::generated::c12::RefusalCode;
use paseka_contracts::plugin_client::{
    AimActor, AimAppended, AimChange, AimEntry, AimGoal, AimNextStep, AimRevision, AimState,
    AimStepOwner, AimsList,
};
use paseka_core::plugins::aims::{
    Actor, By, JOURNAL_LIMIT, MAX_ENTITY, MAX_LINKS, MAX_PEOPLE, MAX_SOURCE, MAX_TEXT, NewAim,
    State, Step, Who,
};
use paseka_core::plugins::host::aim_ops::{MAX_HEADS_BYTES, MAX_LISTED, MAX_PEOPLE_ASKED};
use paseka_core::plugins::host::now;
use serde_json::{Value, json};

/// The ids of the goals of the `aims_heads` answer `heads`, in its order.
fn head_ids(heads: &Value) -> Vec<i64> {
    let aims = heads["aims"].as_array().unwrap();
    aims.iter().map(|a| a["id"].as_i64().unwrap()).collect()
}

/// `count` distinct synthetic entity ids.
fn entities(count: usize) -> Vec<String> {
    (0..count).map(|n| format!("synthetic-{n}")).collect()
}

/// The bytes of the goals' store of the host over `scratch`.
fn store_bytes(scratch: &Scratch) -> Vec<u8> {
    std::fs::read(packages::settings(scratch).state.join("aims.sqlite")).unwrap()
}

#[test]
fn each_goal_op_round_trips_over_the_client_socket() {
    let scratch = Scratch::new();
    let (socket, _) = aim_socket(&scratch, JOURNAL_LIMIT);
    let before = now();
    let extra = json!({
        "next_step": {"text": "the synthetic office replies", "owner": "third_party"},
        "due": "2030-03-18",
        "links": [mail(1)],
    });
    let created: AimGoal = aim_ok(
        &socket,
        &create_request("a synthetic permit is issued", "draft", &extra),
    );
    assert_eq!(
        (created.state, created.revision, created.journal.len()),
        (AimState::Draft, 1, 0)
    );
    assert_eq!(
        created.next_step,
        Some(AimNextStep {
            text: "the synthetic office replies".to_owned(),
            owner: AimStepOwner::ThirdParty,
        })
    );
    assert_eq!(created.links, [mail(1)]);
    assert!((before..=now()).contains(&created.created_at));
    let id = created.id;
    let edited: AimGoal = aim_ok(
        &socket,
        &json!({"op": "aim_edit", "aim": id, "edit": {"gist": "a synthetic permit is in hand"},
                "cause": agent_cause("the office used other words")}),
    );
    assert_eq!(
        (edited.gist.as_str(), edited.revision),
        ("a synthetic permit is in hand", 2)
    );
    let cleared: AimGoal = aim_ok(
        &socket,
        &json!({"op": "aim_edit", "aim": id, "edit": {"next_step": null},
                "cause": agent_cause("the office replied")}),
    );
    assert_eq!((cleared.next_step, cleared.revision), (None, 3));
    let opened: AimGoal = aim_ok(
        &socket,
        &json!({"op": "aim_state", "aim": id, "state": "open",
                "cause": {"source": mail(2), "reason": "the user confirmed it"}}),
    );
    assert_eq!((opened.state, opened.revision), (AimState::Open, 4));
    let appended: AimAppended = aim_ok(
        &socket,
        &json!({"op": "aim_append", "aim": id,
                "entry": {"text": "the synthetic office opened a case", "source": mail(3)}}),
    );
    assert_eq!(
        (appended.entry.aim, appended.entry.source.as_str()),
        (id, mail(3).as_str())
    );
    assert!((before..=now()).contains(&appended.entry.at));
    assert_eq!(appended.removed, []);
    let listed: AimsList = aim_ok(&socket, &json!({"op": "aims_list"}));
    assert!(!listed.cut);
    assert_eq!(listed.aims.len(), 1);
    assert_eq!(listed.aims[0].journal, [appended.entry]);
    assert_eq!(listed.aims[0].revision, 4);
    let drafts: AimsList = aim_ok(&socket, &json!({"op": "aims_list", "state": "draft"}));
    assert_eq!(drafts.aims, []);
    let history: Vec<AimRevision> = aim_ok(&socket, &json!({"op": "aim_history", "aim": id}));
    let changes: Vec<AimChange> = history.iter().map(|r| r.change).collect();
    assert_eq!(
        changes,
        [
            AimChange::Created,
            AimChange::Gist,
            AimChange::NextStep,
            AimChange::State
        ]
    );
    assert_eq!(history[1].previous, json!("a synthetic permit is issued"));
    assert_eq!(
        (history[1].actor, history[3].source.as_deref()),
        (Some(AimActor::Agent), Some(mail(2).as_str()))
    );
    let removed: Vec<AimEntry> = aim_ok(&socket, &json!({"op": "aims_cleanup"}));
    assert_eq!(removed, []);
}

#[test]
fn an_append_without_a_source_or_with_one_of_another_form_is_refused_and_writes_nothing() {
    let scratch = Scratch::new();
    let (socket, _) = aim_socket(&scratch, JOURNAL_LIMIT);
    let id = aim_ok::<AimGoal>(
        &socket,
        &create_request("a synthetic form is filed", "open", &json!({})),
    )
    .id;
    let text = "the synthetic office wrote back";
    let missing = aim_refused(
        &socket,
        &json!({"op": "aim_append", "aim": id, "entry": {"text": text}}),
    );
    assert_eq!(missing.code, RefusalCode::Invalid);
    assert!(
        missing.message.contains("entry.source"),
        "{}",
        missing.message
    );
    let odd = "a letter from the office";
    let other = aim_refused(
        &socket,
        &json!({"op": "aim_append", "aim": id, "entry": {"text": text, "source": odd}}),
    );
    assert_eq!(other.code, RefusalCode::Invalid);
    assert!(other.message.contains("entry.source"), "{}", other.message);
    assert!(!other.message.contains(odd), "{}", other.message);
    let listed: AimsList = aim_ok(&socket, &json!({"op": "aims_list"}));
    assert_eq!(listed.aims[0].journal, []);
}

#[test]
fn a_goal_created_with_its_first_entry_has_it_and_a_bad_entry_writes_no_goal() {
    let scratch = Scratch::new();
    let (socket, _) = aim_socket(&scratch, JOURNAL_LIMIT);
    let text = "the synthetic letter asks for a permit";
    let mut request = create_request("a synthetic permit is issued", "draft", &json!({}));
    request["entry"] = json!({"text": text, "source": mail(1)});
    let created: AimGoal = aim_ok(&socket, &request);
    let journal: Vec<(i64, &str, &str)> = created
        .journal
        .iter()
        .map(|e| (e.aim, e.text.as_str(), e.source.as_str()))
        .collect();
    assert_eq!(journal, [(created.id, text, mail(1).as_str())]);
    for bad in [
        json!({"text": text}),
        json!({"text": " ", "source": mail(2)}),
    ] {
        let mut request = create_request("a synthetic visa is issued", "draft", &json!({}));
        request["entry"] = bad;
        let refused = aim_refused(&socket, &request);
        assert_eq!(refused.code, RefusalCode::Invalid, "{}", refused.message);
    }
    let listed: AimsList = aim_ok(&socket, &json!({"op": "aims_list"}));
    let ids: Vec<i64> = listed.aims.iter().map(|a| a.id).collect();
    assert_eq!(ids, [created.id]);
    assert_eq!(listed.aims[0].journal, created.journal);
}

#[test]
fn an_edit_of_a_missing_goal_is_refused_as_not_found() {
    let scratch = Scratch::new();
    let (socket, _) = aim_socket(&scratch, JOURNAL_LIMIT);
    let edit = json!({"op": "aim_edit", "aim": 99, "edit": {"gist": "a synthetic gist"},
                      "cause": agent_cause("the agent read a letter")});
    let refused = aim_refused(&socket, &edit);
    assert_eq!(
        (refused.code, refused.message.as_str()),
        (RefusalCode::NotFound, "no goal 99")
    );
    let mut without_id = edit;
    without_id.as_object_mut().unwrap().remove("aim");
    let refused = aim_refused(&socket, &without_id);
    assert_eq!(
        (refused.code, refused.message.as_str()),
        (RefusalCode::Invalid, "this op needs `aim`")
    );
}

#[test]
fn a_bad_state_value_or_cause_is_refused_and_writes_nothing() {
    let scratch = Scratch::new();
    let (socket, _) = aim_socket(&scratch, JOURNAL_LIMIT);
    let id = aim_ok::<AimGoal>(
        &socket,
        &create_request("a synthetic car is sold", "open", &json!({})),
    )
    .id;
    let bad = "finished";
    for request in [
        json!({"op": "aim_state", "aim": id, "state": bad, "cause": agent_cause("it is sold")}),
        json!({"op": "aims_list", "state": bad}),
        create_request("a synthetic boat is sold", bad, &json!({})),
    ] {
        let refused = aim_refused(&socket, &request);
        assert_eq!(refused.code, RefusalCode::Invalid, "{request}");
        assert!(refused.message.contains("`state`"), "{}", refused.message);
        assert!(!refused.message.contains(bad), "{}", refused.message);
    }
    let done = aim_refused(
        &socket,
        &create_request("a synthetic bike is sold", "done", &json!({})),
    );
    assert_eq!(done.code, RefusalCode::Invalid);
    let both = json!({"actor": "agent", "source": mail(1), "reason": "it is sold"});
    for wrong in [both, json!({"reason": "it is sold"})] {
        let refused = aim_refused(
            &socket,
            &json!({"op": "aim_state", "aim": id, "state": "done", "cause": wrong}),
        );
        assert_eq!(refused.code, RefusalCode::Invalid);
        assert!(refused.message.contains("`cause`"), "{}", refused.message);
    }
    let history: Vec<AimRevision> = aim_ok(&socket, &json!({"op": "aim_history", "aim": id}));
    assert_eq!(history.len(), 1);
    let listed: AimsList = aim_ok(&socket, &json!({"op": "aims_list"}));
    let states: Vec<(i64, AimState)> = listed.aims.iter().map(|a| (a.id, a.state)).collect();
    assert_eq!(states, [(id, AimState::Open)]);
}

#[test]
fn cleanup_trims_each_journal_written_under_a_higher_limit_to_the_hosts() {
    let scratch = Scratch::new();
    let (socket, mut store) = aim_socket(&scratch, JOURNAL_LIMIT + 3);
    let by = By::Actor(Actor::Agent);
    let long = store
        .create(
            &aim("a synthetic visa is issued"),
            &cause(by, "found", 0),
            None,
        )
        .unwrap()
        .id;
    let short = store
        .create(
            &aim("a synthetic flat is let"),
            &cause(by, "found", 0),
            None,
        )
        .unwrap()
        .id;
    let mut written = Vec::new();
    for n in 0..JOURNAL_LIMIT + 3 {
        let source = mail(u32::try_from(n).unwrap());
        let minute = i64::try_from(n).unwrap();
        let appended = store
            .append(
                long,
                &entry("the synthetic consulate wrote", Some(&source), minute),
            )
            .unwrap();
        written.push(appended.entry.id);
    }
    store
        .append(
            short,
            &entry("the synthetic tenant wrote", Some(&mail(900)), 0),
        )
        .unwrap();
    let removed: Vec<AimEntry> = aim_ok(&socket, &json!({"op": "aims_cleanup"}));
    let trimmed: Vec<(i64, i64)> = removed.iter().map(|e| (e.aim, e.id)).collect();
    let oldest: Vec<(i64, i64)> = written[..3].iter().map(|n| (long, *n)).collect();
    assert_eq!(trimmed, oldest);
    let listed: AimsList = aim_ok(&socket, &json!({"op": "aims_list"}));
    let kept: Vec<usize> = listed.aims.iter().map(|a| a.journal.len()).collect();
    assert_eq!(kept, [JOURNAL_LIMIT, 1]);
    assert_eq!(listed.aims[0].journal[0].id, written[3]);
    let again: Vec<AimEntry> = aim_ok(&socket, &json!({"op": "aims_cleanup"}));
    assert_eq!(again, []);
}

#[test]
fn aims_list_answers_the_newest_200_goals_and_says_it_is_cut() {
    let scratch = Scratch::new();
    let (socket, mut store) = aim_socket(&scratch, JOURNAL_LIMIT);
    let by = By::Actor(Actor::Owner);
    let mut created = Vec::new();
    for n in 0..202 {
        let gist = format!("a synthetic parcel {n} is collected");
        let goal = store.create(&aim(&gist), &cause(by, "the user set it", 0), None);
        created.push(goal.unwrap().id);
    }
    let listed: AimsList = aim_ok(&socket, &json!({"op": "aims_list"}));
    assert!(listed.cut);
    let answered: Vec<i64> = listed.aims.iter().map(|a| a.id).collect();
    assert_eq!(answered, created[2..]);
    let open: AimsList = aim_ok(&socket, &json!({"op": "aims_list", "state": "open"}));
    assert_eq!((open.cut, open.aims.len()), (true, 200));
}

#[test]
fn aims_list_cuts_whole_goals_to_keep_its_answer_within_1_mib_and_says_it_is_cut() {
    let scratch = Scratch::new();
    let (socket, mut store) = aim_socket(&scratch, JOURNAL_LIMIT);
    let by = By::Actor(Actor::Owner);
    // A control character is six bytes of JSON: 36 entries are over 216 KiB, five goals over 1 MiB.
    let wide = "\u{1}".repeat(1000);
    let mut created = Vec::new();
    for n in 0..5 {
        let gist = format!("a synthetic crate {n} is shipped");
        let id = store
            .create(&aim(&gist), &cause(by, "the user set it", 0), None)
            .unwrap()
            .id;
        for minute in 0..36 {
            let source = mail(u32::try_from(minute).unwrap());
            store
                .append(id, &entry(&wide, Some(&source), minute))
                .unwrap();
        }
        created.push(id);
    }
    let listed: AimsList = aim_ok(&socket, &json!({"op": "aims_list"}));
    assert!(listed.cut);
    let answered: Vec<i64> = listed.aims.iter().map(|a| a.id).collect();
    assert_eq!(answered, created[1..]);
    assert!(listed.aims.iter().all(|a| a.journal.len() == 36));
}

#[test]
fn aim_get_answers_one_goal_whole_with_the_address_of_each_source_that_has_one() {
    let scratch = Scratch::new();
    let (socket, mut store) = aim_socket(&scratch, JOURNAL_LIMIT);
    let page = "https://example.test/case/5";
    let site = format!("site:page:{page}");
    let links = [mail(1), site.clone()];
    let step = Step {
        text: "the synthetic office replies".to_owned(),
        who: Who::ThirdParty,
    };
    let new = NewAim {
        next_step: Some(&step),
        due: Some("2030-03-18"),
        links: &links,
        state: State::Draft,
        ..aim("a synthetic permit is issued")
    };
    let found = cause(By::Actor(Actor::Agent), "the agent found it", 0);
    let id = store.create(&new, &found, None).unwrap().id;
    let wrote = entry("the synthetic office wrote", Some(&links[0]), 1);
    let older = store.append(id, &wrote).unwrap().entry.id;
    let opened = entry("the synthetic office opened a case", Some(&site), 2);
    let newer = store.append(id, &opened).unwrap().entry.id;

    let whole: Value = aim_ok(&socket, &json!({"op": "aim_get", "aim": id}));
    assert_eq!(
        whole,
        json!({
            "id": id, "gist": "a synthetic permit is issued",
            "done_when": "a synthetic confirmation arrives",
            "next_step": {"text": "the synthetic office replies", "owner": "third_party"},
            "due": "2030-03-18", "state": "draft", "revision": 1, "created_at": AIM_AT,
            "links": [{"source": mail(1)}, {"source": site, "link": page}],
            "journal": [
                {"id": older, "aim": id, "at": AIM_AT + 60, "text": "the synthetic office wrote",
                 "source": mail(1)},
                {"id": newer, "aim": id, "at": AIM_AT + 120, "source": site, "link": page,
                 "text": "the synthetic office opened a case"},
            ],
        })
    );
    let refused = aim_refused(&socket, &json!({"op": "aim_get", "aim": 99}));
    assert_eq!(
        (refused.code, refused.message.as_str()),
        (RefusalCode::NotFound, "no goal 99")
    );
}

#[test]
fn aim_get_answers_the_largest_goal_the_store_keeps_uncut() {
    let scratch = Scratch::new();
    let (socket, mut store) = aim_socket(&scratch, JOURNAL_LIMIT);
    // A control character is six bytes of JSON and a quote, the widest a source holds, two.
    let wide = "\u{1}".repeat(MAX_TEXT);
    let source = |n: usize| {
        let start = format!("site:page:https://{n:02}");
        let rest = "\"".repeat(MAX_SOURCE - start.len());
        start + &rest
    };
    let links: Vec<String> = (0..MAX_LINKS).map(source).collect();
    let step = Step {
        text: wide.clone(),
        who: Who::ThirdParty,
    };
    let new = NewAim {
        done_when: &wide,
        next_step: Some(&step),
        due: Some("2030-03-18"),
        links: &links,
        ..aim(&wide)
    };
    let set = cause(By::Actor(Actor::Owner), "the user set it", 0);
    let id = store.create(&new, &set, None).unwrap().id;
    for _ in 0..JOURNAL_LIMIT {
        store.append(id, &entry(&wide, Some(&links[0]), 1)).unwrap();
    }
    let whole: Value = aim_ok(&socket, &json!({"op": "aim_get", "aim": id}));
    let count = |field: &str| whole[field].as_array().map(Vec::len);
    assert_eq!(
        (count("journal"), count("links")),
        (Some(JOURNAL_LIMIT), Some(MAX_LINKS))
    );
}

#[test]
fn aims_heads_answers_the_goals_of_a_state_newest_first_each_with_its_newest_entry_only() {
    let scratch = Scratch::new();
    let (socket, mut store) = aim_socket(&scratch, JOURNAL_LIMIT);
    let step = Some(("sign the synthetic form", Who::Owner));
    let due = Some("2030-03-18");
    let gist = "a synthetic form is filed";
    let open = goal(&mut store, gist, State::Open, due, step, 3);
    let site = "site:page:https://example.test/case/5";
    for (text, source, minute) in [
        ("the synthetic office wrote", mail(1), 4),
        ("the synthetic office opened a case", site.to_owned(), 5),
    ] {
        let new = entry(text, Some(&source), minute);
        store.append(open, &new).unwrap();
    }
    let last = store.get(open).unwrap().journal[1].id;
    let mut newest = vec![open];
    for state in [State::Draft, State::LooksDone, State::Done, State::Rejected] {
        let id = goal(&mut store, "a synthetic car is sold", state, None, None, 0);
        newest.insert(0, id);
        let request = json!({"op": "aims_heads", "state": state.as_str()});
        let heads: Value = aim_ok(&socket, &request);
        let bare = json!({"id": id, "state": state.as_str(), "gist": "a synthetic car is sold",
                          "done_when": "a synthetic confirmation arrives", "created_at": AIM_AT});
        assert_eq!(heads, json!({"aims": [bare], "cut": false}));
    }
    let heads: Value = aim_ok(&socket, &json!({"op": "aims_heads", "state": "open"}));
    let filed = json!({
        "id": open, "state": "open", "gist": gist,
        "done_when": "a synthetic confirmation arrives",
        "next_step": {"text": "sign the synthetic form", "owner": "owner"},
        "due": "2030-03-18", "created_at": AIM_AT + 180,
        "last": {"id": last, "aim": open, "at": AIM_AT + 300, "source": site,
                 "text": "the synthetic office opened a case",
                 "link": "https://example.test/case/5"},
    });
    assert_eq!(heads, json!({"aims": [filed], "cut": false}));
    let all: Value = aim_ok(&socket, &json!({"op": "aims_heads"}));
    assert_eq!(head_ids(&all), newest);
    let refused = aim_refused(&socket, &json!({"op": "aims_heads", "state": "finished"}));
    assert_eq!(refused.code, RefusalCode::Invalid);
    assert!(refused.message.contains("`state`"), "{}", refused.message);
}

#[test]
fn a_closed_goal_older_than_the_newest_200_is_cut_from_the_heads_and_answered_by_its_id() {
    let scratch = Scratch::new();
    let (socket, mut store) = aim_socket(&scratch, JOURNAL_LIMIT);
    let gist = "a synthetic visa is issued";
    let closed = goal(&mut store, gist, State::Done, None, None, 0);
    let mut newest = Vec::new();
    for n in 0..MAX_LISTED {
        let gist = format!("a synthetic parcel {n} is collected");
        let id = goal(&mut store, &gist, State::Open, None, None, 0);
        newest.insert(0, id);
    }
    let all: Value = aim_ok(&socket, &json!({"op": "aims_heads"}));
    assert_eq!(
        (head_ids(&all), &all["cut"]),
        (newest.clone(), &json!(true))
    );
    let open: Value = aim_ok(&socket, &json!({"op": "aims_heads", "state": "open"}));
    assert_eq!((head_ids(&open), &open["cut"]), (newest, &json!(false)));
    let whole: Value = aim_ok(&socket, &json!({"op": "aim_get", "aim": closed}));
    assert_eq!(
        (&whole["gist"], &whole["state"]),
        (&json!(gist), &json!("done"))
    );
}

#[test]
fn aims_heads_cuts_whole_goals_to_keep_its_byte_bound_and_says_it_is_cut() {
    let scratch = Scratch::new();
    let (socket, mut store) = aim_socket(&scratch, JOURNAL_LIMIT);
    // A control character is six bytes of JSON: 24 goals of a gist and an entry are over 280 KiB.
    let wide = "\u{1}".repeat(MAX_TEXT);
    let mut newest = Vec::new();
    for _ in 0..24 {
        let id = goal(&mut store, &wide, State::Open, None, None, 0);
        store.append(id, &entry(&wide, Some(&mail(1)), 1)).unwrap();
        newest.insert(0, id);
    }
    let heads: Value = aim_ok(&socket, &json!({"op": "aims_heads"}));
    assert_eq!(heads["cut"], json!(true));
    let ids = head_ids(&heads);
    assert!(!ids.is_empty() && ids.len() < newest.len());
    assert_eq!(ids, newest[..ids.len()]);
    let bytes = serde_json::to_vec(&heads["aims"]).unwrap().len();
    let one = bytes / ids.len();
    assert!((MAX_HEADS_BYTES - one..=MAX_HEADS_BYTES).contains(&bytes));
}

#[test]
fn a_goals_store_that_cannot_be_read_is_an_internal_refusal_of_each_read() {
    let scratch = Scratch::new();
    let (socket, mut store) = aim_socket(&scratch, JOURNAL_LIMIT);
    let gist = "a synthetic form is filed";
    let id = goal(&mut store, gist, State::Open, None, None, 0);
    drop(store);
    rusqlite::Connection::open(packages::settings(&scratch).state.join("aims.sqlite"))
        .unwrap()
        .execute_batch("ALTER TABLE aim RENAME TO kept")
        .unwrap();
    for request in [
        json!({"op": "aim_get", "aim": id}),
        json!({"op": "aims_heads"}),
        json!({"op": "aims_heads", "state": "open"}),
    ] {
        let refused = aim_refused(&socket, &request);
        assert_eq!(refused.code, RefusalCode::Internal, "{request}");
        assert!(refused.message.contains("no such table"), "{request}");
    }
}

#[test]
fn a_goals_people_are_set_replaced_and_emptied_in_any_state_and_nothing_else_changes() {
    let scratch = Scratch::new();
    let (socket, mut store) = aim_socket(&scratch, JOURNAL_LIMIT);
    for state in [
        State::Open,
        State::Draft,
        State::LooksDone,
        State::Done,
        State::Rejected,
    ] {
        let gist = "a synthetic flat is let";
        let id = goal(&mut store, gist, state, Some("2030-03-18"), None, 0);
        store
            .append(id, &entry("a tenant wrote", Some(&mail(1)), 1))
            .unwrap();
        let one = json!({"op": "aim_get", "aim": id});
        let heads = json!({"op": "aims_heads", "state": state.as_str()});
        let history = json!({"op": "aim_history", "aim": id});
        let bare: Value = aim_ok(&socket, &one);
        let bare_heads: Value = aim_ok(&socket, &heads);
        let revisions: Value = aim_ok(&socket, &history);
        assert_eq!(bare.get("people"), None, "never looked for");
        assert_eq!(bare_heads["aims"][0].get("people"), None);

        for (given, kept) in [
            (
                json!(["person-b", "person-a"]),
                json!(["person-a", "person-b"]),
            ),
            (json!(["person-c"]), json!(["person-c"])),
            (json!([]), json!([])),
        ] {
            let set = json!({"op": "aim_people", "aim": id, "people": given});
            let mut whole = bare.clone();
            whole["people"] = kept.clone();
            assert_eq!(aim_ok::<Value>(&socket, &set), whole);
            assert_eq!(aim_ok::<Value>(&socket, &one), whole);
            let mut linked = bare_heads.clone();
            linked["aims"][0]["people"] = kept;
            assert_eq!(aim_ok::<Value>(&socket, &heads), linked);

            let written = store_bytes(&scratch);
            assert_eq!(aim_ok::<Value>(&socket, &set), whole);
            assert_eq!(store_bytes(&scratch), written, "the same set again");
        }
        assert_eq!(aim_ok::<Value>(&socket, &history), revisions);
    }
    let listed: AimsList = aim_ok(&socket, &json!({"op": "aims_list"}));
    assert_eq!(listed.aims.len(), 5);
}

#[test]
fn a_refused_set_of_people_writes_nothing() {
    let scratch = Scratch::new();
    let (socket, mut store) = aim_socket(&scratch, JOURNAL_LIMIT);
    let gist = "a synthetic car is sold";
    let id = goal(&mut store, gist, State::Open, None, None, 0);
    let widest: Vec<String> = (0..MAX_PEOPLE)
        .map(|n| format!("{n:0>MAX_ENTITY$}"))
        .collect();
    let set = json!({"op": "aim_people", "aim": id, "people": widest});
    let whole: Value = aim_ok(&socket, &set);
    assert_eq!(whole["people"], json!(widest));
    let before = store_bytes(&scratch);
    for people in [
        json!([""]),
        json!([" "]),
        json!(["person\na"]),
        json!(["x".repeat(MAX_ENTITY + 1)]),
        json!(["person-a", "person-b", "person-a"]),
        json!(entities(MAX_PEOPLE + 1)),
    ] {
        let request = json!({"op": "aim_people", "aim": id, "people": people});
        let refused = aim_refused(&socket, &request);
        assert_eq!(refused.code, RefusalCode::Invalid, "{request}");
    }
    let refused = aim_refused(&socket, &json!({"op": "aim_people", "aim": id}));
    assert_eq!(
        (refused.code, refused.message.as_str()),
        (RefusalCode::Invalid, "this op needs `people`")
    );
    let unknown = json!({"op": "aim_people", "aim": 99, "people": ["person-a"]});
    let refused = aim_refused(&socket, &unknown);
    assert_eq!(
        (refused.code, refused.message.as_str()),
        (RefusalCode::NotFound, "no goal 99")
    );
    assert_eq!(store_bytes(&scratch), before);
}

#[test]
fn aims_heads_answers_the_goals_linked_to_any_of_the_given_people() {
    let scratch = Scratch::new();
    let (socket, mut store) = aim_socket(&scratch, JOURNAL_LIMIT);
    let mut linked = |state: State, people: Option<&[&str]>| {
        let id = goal(
            &mut store,
            "a synthetic visa is issued",
            state,
            None,
            None,
            0,
        );
        if let Some(people) = people {
            let ids: Vec<String> = people.iter().map(|p| (*p).to_owned()).collect();
            store.set_people(id, &ids).unwrap();
        }
        id
    };
    let first = linked(State::Open, Some(&["person-a"]));
    let closed = linked(State::Done, Some(&["person-b"]));
    let both = linked(State::Open, Some(&["person-b", "person-c"]));
    linked(State::Open, Some(&[]));
    linked(State::Open, None);
    let found = |people: Value, state: Option<&str>| {
        let mut request = json!({"op": "aims_heads", "people": people});
        if let Some(state) = state {
            request["state"] = json!(state);
        }
        let heads: Value = aim_ok(&socket, &request);
        assert_eq!(heads["cut"], json!(false), "{request}");
        head_ids(&heads)
    };
    assert_eq!(found(json!(["person-a"]), None), [first]);
    assert_eq!(found(json!(["person-c", "person-b"]), None), [both, closed]);
    let everyone = json!(["person-a", "person-b", "person-x"]);
    assert_eq!(found(everyone.clone(), None), [both, closed, first]);
    assert_eq!(found(everyone.clone(), Some("open")), [both, first]);
    assert_eq!(found(everyone, Some("draft")), [] as [i64; 0]);
    assert_eq!(found(json!([]), None), [] as [i64; 0]);
    let mut merged = entities(MAX_PEOPLE_ASKED);
    "person-a".clone_into(&mut merged[MAX_PEOPLE_ASKED - 1]);
    assert_eq!(found(json!(merged), None), [first]);

    for people in [
        json!(["person-a", ""]),
        json!(["x".repeat(MAX_ENTITY + 1)]),
        json!(entities(MAX_PEOPLE_ASKED + 1)),
    ] {
        let request = json!({"op": "aims_heads", "people": people});
        let refused = aim_refused(&socket, &request);
        assert_eq!(refused.code, RefusalCode::Invalid, "{request}");
    }
}

#[test]
fn the_goals_of_a_person_past_the_newest_200_are_cut_and_goals_of_others_do_not_count() {
    let scratch = Scratch::new();
    let (socket, mut store) = aim_socket(&scratch, JOURNAL_LIMIT);
    let people = ["person-a".to_owned()];
    let gist = "a synthetic parcel is collected";
    let mut newest = Vec::new();
    for n in 0..=MAX_LISTED {
        let state = if n == 0 { State::Done } else { State::Open };
        let id = goal(&mut store, gist, state, None, None, 0);
        store.set_people(id, &people).unwrap();
        newest.insert(0, id);
    }
    goal(&mut store, gist, State::Open, None, None, 0);
    let heads: Value = aim_ok(&socket, &json!({"op": "aims_heads", "people": people}));
    assert_eq!(
        (head_ids(&heads), &heads["cut"]),
        (newest[..MAX_LISTED].to_vec(), &json!(true))
    );
    let open = json!({"op": "aims_heads", "people": people, "state": "open"});
    let heads: Value = aim_ok(&socket, &open);
    assert_eq!(
        (head_ids(&heads), &heads["cut"]),
        (newest[..MAX_LISTED].to_vec(), &json!(false))
    );
}

#[test]
fn the_goals_whose_people_were_never_looked_for_are_read_page_by_page() {
    let scratch = Scratch::new();
    let (socket, mut store) = aim_socket(&scratch, JOURNAL_LIMIT);
    let mut newest = Vec::new();
    for n in 0..MAX_LISTED + 4 {
        let state = if n % 2 == 0 { State::Open } else { State::Done };
        let gist = format!("a synthetic crate {n} is shipped");
        newest.insert(0, goal(&mut store, &gist, state, None, None, 0));
    }
    store.set_people(newest.remove(1), &[]).unwrap();
    let found = ["person-a".to_owned()];
    let last = newest.len() - 1;
    store.set_people(newest.remove(last), &found).unwrap();

    let page: Value = aim_ok(&socket, &json!({"op": "aims_people_pending"}));
    let ids = head_ids(&page);
    assert_eq!(
        (ids.as_slice(), &page["cut"]),
        (&newest[..MAX_LISTED], &json!(true))
    );
    assert_eq!(page["aims"][0].get("people"), None);
    let next = json!({"op": "aims_people_pending", "aim": ids[MAX_LISTED - 1]});
    let page: Value = aim_ok(&socket, &next);
    assert_eq!(
        (head_ids(&page).as_slice(), &page["cut"]),
        (&newest[MAX_LISTED..], &json!(false))
    );
}
