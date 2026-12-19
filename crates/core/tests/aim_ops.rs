//! The client socket's ops of the core's goals (ADR-0189 section 3): each op's round trip
//! through the real socket of a host, the refusals that write nothing, `aims_cleanup` after a
//! lowered journal limit and the count and byte bounds of `aims_list`. Synthetic data only.

#![allow(missing_docs, clippy::unwrap_used)]

mod common;

use common::{
    Scratch, agent_cause, aim, aim_ok, aim_refused, aim_socket, cause, create_request, entry, mail,
};
use paseka_contracts::generated::c12::RefusalCode;
use paseka_contracts::plugin_client::{
    AimActor, AimAppended, AimChange, AimEntry, AimGoal, AimNextStep, AimRevision, AimState,
    AimStepOwner, AimsList,
};
use paseka_core::plugins::aims::{Actor, By, JOURNAL_LIMIT};
use paseka_core::plugins::host::now;
use serde_json::json;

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
