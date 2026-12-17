//! The goal offers' items of `paseka_contracts::plugin_client` on the wire, named by their `kind`.
//! Synthetic data only.

#![allow(missing_docs, clippy::unwrap_used)]

use paseka_contracts::plugin_client::{
    AimWhy, GoalNudgedAim, GoalNudgedItem, GoalOffer, GoalOfferEntry, GoalsNudged,
    GoalsNudgedOutcome,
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
