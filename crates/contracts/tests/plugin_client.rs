//! The goal offers' items of `paseka_contracts::plugin_client` on the wire, named by their `kind`,
//! and the requests and answers of the core goals' ops. Synthetic data only.

#![allow(missing_docs, clippy::unwrap_used)]

use paseka_contracts::plugin_client::{
    AimAppended, AimChange, AimEdit, AimEntry, AimRevision, AimState, AimStepOwner, AimToday,
    AimWhy, AimsList, ClientRequest, GoalNudgedAim, GoalNudgedItem, GoalOffer, GoalOfferEntry,
    GoalsNudged, GoalsNudgedOutcome,
};
use serde_json::{Value, json};

#[test]
fn offer_items_read_by_their_kind_and_written_back_the_same() {
    let gap = json!({"kind": "plugin", "plugin": "fake", "label": "steps", "value": 0.0,
                     "min": 10.0, "remaining": 10.0, "unit": "", "period": "day"});
    let goal = json!({"kind": "aim", "id": 7, "gist": "a synthetic form is filed",
                      "due": "2030-03-18", "why": "due"});
    let offer = json!({"id": "g-1", "lang": "en", "items": [goal, gap]});
    let read: GoalOffer = serde_json::from_value(offer.clone()).unwrap();
    assert_eq!(
        read.items[0].aim().map(|g| (g.id, g.why)),
        Some((7, AimWhy::Due))
    );
    assert_eq!(read.items[1].gap().map(|g| g.label.as_str()), Some("steps"));
    assert_eq!(serde_json::to_value(&read).unwrap(), offer);
    let text = serde_json::to_string(&read.items).unwrap();
    let again: Vec<GoalOfferEntry> = serde_json::from_str(&text).unwrap();
    assert_eq!(again, read.items);
}

#[test]
fn nudged_items_read_by_their_kind_and_written_back_the_same() {
    let answer = json!({"offer_id": "g-1", "outcome": "used", "items": [
        {"kind": "aim", "id": 7, "why": "step", "outcome": "used"},
        {"kind": "plugin", "plugin": "fake", "label": "steps", "outcome": "used"},
    ]});
    let read: GoalsNudged = serde_json::from_value(answer.clone()).unwrap();
    assert_eq!(
        read.items[0],
        GoalNudgedItem::Aim(GoalNudgedAim {
            id: 7,
            why: AimWhy::Step,
            outcome: GoalsNudgedOutcome::Used,
        })
    );
    assert!(matches!(&read.items[1], GoalNudgedItem::Plugin(g) if g.label == "steps"));
    assert_eq!(serde_json::to_value(&read).unwrap(), answer);
}

#[test]
fn an_item_without_a_known_kind_or_with_a_stray_key_is_refused() {
    let entry = |item: Value| serde_json::from_value::<GoalOfferEntry>(item).unwrap_err();
    let goal = json!({"id": 7, "gist": "a synthetic form is filed", "why": "step"});
    assert!(entry(goal.clone()).to_string().contains("kind"));
    let mut other = goal.clone();
    other["kind"] = json!("note");
    assert!(entry(other).to_string().contains("note"));
    let mut stray = goal;
    stray["kind"] = json!("aim");
    stray["tone"] = json!("sharp");
    assert!(entry(stray).to_string().contains("tone"));
    let nudged = json!({"kind": "aim", "id": 7, "why": "step"});
    assert!(serde_json::from_value::<GoalNudgedItem>(nudged).is_err());
}

#[test]
fn goal_op_requests_read_and_written_back_the_same() {
    let by_source = json!({"source": "mail:message:<1@example.test>", "reason": "a letter"});
    let by_owner = json!({"actor": "owner", "reason": "the user said so"});
    let goal = json!({"gist": "a synthetic permit is issued",
                      "done_when": "a synthetic permit arrives",
                      "next_step": {"text": "the synthetic office replies", "owner": "third_party"},
                      "due": "2030-03-18", "links": ["mail:message:<1@example.test>"]});
    let edits = [
        json!({"gist": "a synthetic permit is in hand"}),
        json!({"done_when": "a synthetic stamp is seen"}),
        json!({"next_step": {"text": "call the synthetic office", "owner": "owner"}}),
        json!({"next_step": null}),
        json!({"due": "2030-03-19"}),
        json!({"due": null}),
        json!({"links": ["calendar:event:synthetic-1"]}),
    ];
    let mut requests = vec![
        json!({"op": "aims_list"}),
        json!({"op": "aims_list", "state": "draft"}),
        json!({"op": "aim_history", "aim": 3}),
        json!({"op": "aim_create", "state": "draft", "goal": goal, "cause": by_source}),
        json!({"op": "aim_state", "aim": 3, "state": "looks_done", "cause": by_owner}),
        json!({"op": "aim_append", "aim": 3,
               "entry": {"text": "the synthetic office wrote", "source": "mail:message:<2@x>"}}),
        json!({"op": "aim_append", "aim": 3, "entry": {"text": "no source"}}),
        json!({"op": "aims_cleanup"}),
        json!({"op": "aims_today"}),
    ];
    for edit in &edits {
        requests.push(json!({"op": "aim_edit", "aim": 3, "edit": edit, "cause": by_owner}));
    }
    for request in requests {
        let read: ClientRequest = serde_json::from_value(request.clone()).unwrap();
        assert_eq!(serde_json::to_value(&read).unwrap(), request);
    }
    let cleared: AimEdit = serde_json::from_value(json!({"next_step": null})).unwrap();
    assert_eq!(cleared, AimEdit::NextStep(None));
}

#[test]
fn goal_op_answers_read_and_written_back_the_same() {
    let entry = |id: i64| {
        json!({"id": id, "aim": 3, "at": 1_900_000_060, "text": "the synthetic office wrote",
               "source": format!("mail:message:<{id}@example.test>")})
    };
    let goal = json!({"id": 3, "gist": "a synthetic permit is issued",
                      "done_when": "a synthetic permit arrives",
                      "next_step": {"text": "the synthetic office replies", "owner": "third_party"},
                      "due": "2030-03-18", "links": ["mail:message:<1@example.test>"],
                      "state": "draft", "revision": 2, "created_at": 1_900_000_000,
                      "journal": [entry(4)]});
    let bare = json!({"id": 5, "gist": "a synthetic flat is let", "done_when": "a lease is signed",
                      "links": [], "state": "looks_done", "revision": 1,
                      "created_at": 1_900_000_000, "journal": []});
    let list = json!({"aims": [goal, bare], "cut": true});
    let read: AimsList = serde_json::from_value(list.clone()).unwrap();
    assert_eq!(
        read.aims[0].next_step.as_ref().map(|s| s.owner),
        Some(AimStepOwner::ThirdParty)
    );
    assert_eq!(read.aims[1].state, AimState::LooksDone);
    assert_eq!(serde_json::to_value(&read).unwrap(), list);
    let appended = json!({"entry": entry(6), "removed": [entry(4)]});
    let read: AimAppended = serde_json::from_value(appended.clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), appended);
    let removed = json!([entry(4), entry(5)]);
    let read: Vec<AimEntry> = serde_json::from_value(removed.clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), removed);
    let history = json!([
        {"revision": 1, "at": 1_900_000_000, "change": "created", "previous": null,
         "reason": "a letter", "source": "mail:message:<1@example.test>"},
        {"revision": 2, "at": 1_900_000_060, "change": "next_step",
         "previous": {"text": "send the synthetic form", "who": "owner"},
         "reason": "the user said so", "actor": "owner"},
    ]);
    let read: Vec<AimRevision> = serde_json::from_value(history.clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), history);
    for state in ["open", "draft", "looks_done", "done", "rejected"] {
        let read: AimState = serde_json::from_value(json!(state)).unwrap();
        assert_eq!(serde_json::to_value(read).unwrap(), json!(state));
    }
    for change in [
        "created",
        "gist",
        "done_when",
        "next_step",
        "due",
        "links",
        "state",
    ] {
        let read: AimChange = serde_json::from_value(json!(change)).unwrap();
        assert_eq!(serde_json::to_value(read).unwrap(), json!(change));
    }
}

#[test]
fn todays_goals_read_and_written_back_the_same() {
    let last = json!({"id": 4, "aim": 3, "at": 1_900_000_060,
                      "text": "the synthetic office opened a case",
                      "source": "site:page:https://example.test/case/3"});
    let linked = json!({"id": 3, "gist": "a synthetic permit is issued", "draft": true,
                        "next_step": {"text": "call the synthetic office", "owner": "owner"},
                        "due": "2030-03-18", "last": last,
                        "link": "https://example.test/case/3"});
    let bare = json!({"id": 5, "gist": "a synthetic flat is let", "draft": false,
                      "next_step": null, "due": null, "last": null, "link": null});
    let today = json!([linked, bare]);
    let read: Vec<AimToday> = serde_json::from_value(today.clone()).unwrap();
    assert!(read[0].draft);
    assert_eq!(read[0].last.as_ref().map(|e| e.aim), Some(3));
    assert_eq!(read[1].next_step, None);
    assert_eq!(serde_json::to_value(&read).unwrap(), today);
    let missing = json!({"id": 5, "gist": "a synthetic flat is let", "draft": false});
    let read: AimToday = serde_json::from_value(missing).unwrap();
    assert_eq!((read.last, read.link), (None, None));
}
