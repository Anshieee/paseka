//! Reminders of the core's goals in the goal nudges' channel (ADR-0143, "Core goals in the
//! channel"): the host's `goals_context` and `goals_nudged` over goals created through the store,
//! with a fake clock. Synthetic data only.

#![allow(missing_docs, clippy::unwrap_used)]

mod common;

use std::path::PathBuf;

use common::inbox::{inbox_event, serve_inbox};
use common::{
    AIM_AT, DAY, Scratch, aim, aim_host, cause, entry, mail, offered_aim, stage_goal_gap,
    turned_on_before_today,
};
use paseka_contracts::generated::c12::RefusalCode;
use paseka_contracts::plugin_client::{
    AimWhy, GoalNudgedAim, GoalNudgedItem, GoalsNone, GoalsNudgedOutcome,
};
use paseka_core::plugins::aims::{Actor, Aims, By, NewAim, State, Step, Who};
use paseka_core::plugins::host::now;
use paseka_core::plugins::{Host, Settings};
use serde_json::{Value, json};

const HOUR: i64 = 3_600;

#[test]
fn a_step_the_owner_owns_reminds_one_two_and_four_days_after_it_was_set_then_weekly() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let step = Step {
        text: "call the synthetic bank".to_owned(),
        who: Who::Owner,
    };
    let new = NewAim {
        next_step: Some(&step),
        ..aim("a synthetic account is open")
    };
    let by = By::Actor(Actor::Owner);
    let id = store
        .create(&new, &cause(by, "the user set it", 0), None)
        .unwrap()
        .id;
    for days in [1, 2, 4, 11, 18] {
        let at = t + days * DAY;
        assert_eq!(
            host.goals_context(at - HOUR / 2, "en").none,
            Some(GoalsNone::NoGaps),
            "before day {days}"
        );
        let (offer, goal) = offered_aim(&host, at);
        assert_eq!((goal.id, goal.why), (id, AimWhy::Step), "day {days}");
        assert_eq!(
            goal.next_step.map(|s| s.text).as_deref(),
            Some("call the synthetic bank")
        );
        let used = host.goals_nudged(&offer, true, at + 60).unwrap();
        assert_eq!(
            used.items,
            [GoalNudgedItem::Aim(GoalNudgedAim {
                id,
                why: AimWhy::Step,
                outcome: GoalsNudgedOutcome::Used
            })]
        );
    }
}

#[test]
fn a_due_day_reminds_the_day_before_and_on_the_day() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let due = host.day_of(t + 2 * DAY);
    let new = NewAim {
        due: Some(&due),
        ..aim("a synthetic form is filed")
    };
    let letter = mail(1);
    let id = store
        .create(
            &new,
            &cause(By::Source(&letter), "the letter names a day", 0),
            None,
        )
        .unwrap()
        .id;
    assert_eq!(
        host.goals_context(t, "en").none,
        Some(GoalsNone::NoGaps),
        "two days before"
    );
    for days in [1, 2] {
        let at = t + days * DAY;
        let (offer, goal) = offered_aim(&host, at);
        assert_eq!(
            (goal.id, goal.why, goal.due.as_deref()),
            (id, AimWhy::Due, Some(due.as_str())),
            "day {days}"
        );
        host.goals_nudged(&offer, true, at + 60).unwrap();
        assert_eq!(
            host.goals_context(at + 5 * HOUR, "en").none,
            Some(GoalsNone::NoGaps),
            "once on day {days}"
        );
    }
    assert_eq!(
        host.goals_context(t + 3 * DAY, "en").none,
        Some(GoalsNone::NoGaps),
        "the day after"
    );
}

#[test]
fn a_step_of_someone_else_reminds_only_when_its_goal_moved_or_was_silent_for_long() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let step = Step {
        text: "the synthetic bank answers".to_owned(),
        who: Who::ThirdParty,
    };
    let new = NewAim {
        next_step: Some(&step),
        ..aim("a synthetic account is open")
    };
    let by = By::Actor(Actor::Agent);
    let id = store
        .create(&new, &cause(by, "the agent found it", 0), None)
        .unwrap()
        .id;
    assert_eq!(
        host.goals_context(t + DAY, "en").none,
        Some(GoalsNone::NoGaps),
        "no cadence"
    );
    let letter = mail(2);
    let news = "the synthetic bank asked for a form";
    store
        .append(id, &entry(news, Some(&letter), 24 * 60 + 60))
        .unwrap();
    let (offer, goal) = offered_aim(&host, t + DAY + 2 * HOUR);
    assert_eq!((goal.id, goal.why), (id, AimWhy::Movement));
    assert_eq!(goal.news.as_deref(), Some(news));
    let used_at = t + DAY + 2 * HOUR + 60;
    host.goals_nudged(&offer, true, used_at).unwrap();
    assert_eq!(
        host.goals_context(t + DAY + 7 * HOUR, "en").none,
        Some(GoalsNone::NoGaps),
        "the news was told"
    );
    assert_eq!(
        host.goals_context(used_at + 14 * DAY - HOUR, "en").none,
        Some(GoalsNone::NoGaps),
        "not silent for 14 days yet"
    );
    let (_, goal) = offered_aim(&host, used_at + 14 * DAY);
    assert_eq!((goal.id, goal.why), (id, AimWhy::Silence));
}

#[test]
fn a_goal_of_someone_else_created_with_an_entry_reminds_only_after_a_new_one() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let step = Step {
        text: "the synthetic office replies".to_owned(),
        who: Who::ThirdParty,
    };
    let new = NewAim {
        next_step: Some(&step),
        ..aim("a synthetic permit is issued")
    };
    let letter = mail(4);
    let id = store
        .create(
            &new,
            &cause(By::Source(&letter), "the letter asks for it", 0),
            None,
        )
        .unwrap()
        .id;
    store
        .append(
            id,
            &entry("the synthetic office opened a case", Some(&letter), 0),
        )
        .unwrap();
    assert_eq!(
        host.goals_context(t + HOUR, "en").none,
        Some(GoalsNone::NoGaps),
        "the initial entry is seen"
    );
    let reply = mail(5);
    let news = "the synthetic office asked for a photo";
    store.append(id, &entry(news, Some(&reply), 120)).unwrap();
    let (_, goal) = offered_aim(&host, t + 3 * HOUR);
    assert_eq!(
        (goal.id, goal.why, goal.news.as_deref()),
        (id, AimWhy::Movement, Some(news))
    );
}

#[test]
fn a_skipped_reminder_stays_due_and_only_a_used_one_moves_the_goal_on() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let step = Step {
        text: "sign the synthetic form".to_owned(),
        who: Who::Owner,
    };
    let new = NewAim {
        next_step: Some(&step),
        ..aim("a synthetic form is filed")
    };
    let by = By::Actor(Actor::Owner);
    let id = store
        .create(&new, &cause(by, "the user set it", 0), None)
        .unwrap()
        .id;
    let at = t + DAY;
    let (offer, _) = offered_aim(&host, at);
    let skipped = host.goals_nudged(&offer, false, at + 60).unwrap();
    assert_eq!(
        skipped.items,
        [GoalNudgedItem::Aim(GoalNudgedAim {
            id,
            why: AimWhy::Step,
            outcome: GoalsNudgedOutcome::Skipped
        })]
    );
    assert_eq!(
        host.goals_context(at + 20 * 60, "en").none,
        Some(GoalsNone::SkipPause)
    );
    // After the pause the goal is offered again; left unreported, the offer counts as skipped.
    let (_, goal) = offered_aim(&host, at + 31 * 60);
    assert_eq!((goal.id, goal.why), (id, AimWhy::Step));
    let again = at + 31 * 60 + 10 * 60 + 30 * 60;
    let (offer, goal) = offered_aim(&host, again);
    assert_eq!((goal.id, goal.why), (id, AimWhy::Step));
    host.goals_nudged(&offer, true, again + 60).unwrap();
    assert_eq!(
        host.goals_context(at + 6 * HOUR, "en").none,
        Some(GoalsNone::NoGaps),
        "used: the next reminder is the second day's"
    );
    let (_, goal) = offered_aim(&host, t + 2 * DAY);
    assert_eq!(goal.id, id);
}

#[test]
fn goal_reminders_and_plugin_gaps_share_one_daily_budget() {
    let scratch = Scratch::new();
    let t = now();
    let (host, mut store) = aim_host(&scratch, t);
    host.set_core_setting("goal_nudges_min_gap_hours", "1", "en")
        .unwrap();
    assert_eq!(host.nudging().max_per_day, 2);
    host.enable("fake", "en").unwrap();
    turned_on_before_today(&host, "fake");
    let today = host.day_of(t);
    let new = NewAim {
        due: Some(&today),
        ..aim("a synthetic parcel is collected")
    };
    let by = By::Actor(Actor::Owner);
    let first = store
        .create(&new, &cause(by, "the user set it", 0), None)
        .unwrap()
        .id;
    // The goal alone: the plugin has no gap yet.
    let (offer, goal) = offered_aim(&host, t);
    assert_eq!((goal.id, goal.why), (first, AimWhy::Due));
    host.goals_nudged(&offer, true, t + 60).unwrap();
    // Then the plugin's gap alone: the goal was reminded of today.
    stage_goal_gap(&scratch);
    host.refresh_all_goals();
    let offer = host
        .goals_context(t + HOUR + 120, "en")
        .offer
        .expect("the plugin's gap");
    let gaps: Vec<&str> = offer
        .items
        .iter()
        .map(|i| i.gap().map_or("a goal", |g| g.label.as_str()))
        .collect();
    assert_eq!(gaps, ["steps"]);
    host.goals_nudged(&offer.id, true, t + HOUR + 180).unwrap();
    // A goal of someone else moved, but one used reminder and one used gap are the day's N = 2.
    let step = Step {
        text: "the synthetic office replies".to_owned(),
        who: Who::ThirdParty,
    };
    let moved = NewAim {
        next_step: Some(&step),
        ..aim("a synthetic permit is issued")
    };
    let second = store
        .create(&moved, &cause(by, "the user set it", 0), None)
        .unwrap()
        .id;
    assert_eq!(
        host.goals_context(t + 2 * HOUR + 200, "en").none,
        Some(GoalsNone::MaxPerDay)
    );
    let letter = mail(3);
    store
        .append(
            second,
            &entry("the synthetic office wrote back", Some(&letter), 1),
        )
        .unwrap();
    assert_eq!(
        host.goals_context(t + 2 * HOUR + 240, "en").none,
        Some(GoalsNone::MaxPerDay)
    );
    // One more a day: the goal comes first, the gap after it.
    host.set_core_setting("goal_nudges_max_per_day", "3", "en")
        .unwrap();
    let offer = host
        .goals_context(t + 2 * HOUR + 300, "en")
        .offer
        .expect("the third of the day");
    assert_eq!(
        offer.items[0].aim().map(|g| (g.id, g.why)),
        Some((second, AimWhy::Movement))
    );
    assert_eq!(
        offer.items[1].gap().map(|g| g.label.as_str()),
        Some("steps")
    );
}

#[test]
fn goal_reminders_keep_the_quiet_window_and_the_last_call() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let today = host.day_of(t);
    let new = NewAim {
        due: Some(&today),
        ..aim("a synthetic parcel is collected")
    };
    let by = By::Actor(Actor::Owner);
    let id = store
        .create(&new, &cause(by, "the user set it", 0), None)
        .unwrap()
        .id;
    // `t` is an hour into a waking window of 15 hours: the quiet window ended an hour before it,
    // and the last call is two hours before the next one starts.
    assert_eq!(
        host.goals_context(t - HOUR - 60, "en").none,
        Some(GoalsNone::Quiet)
    );
    assert_eq!(
        host.goals_context(t + 12 * HOUR, "en").none,
        Some(GoalsNone::LastCall)
    );
    let (_, goal) = offered_aim(&host, t);
    assert_eq!((goal.id, goal.why), (id, AimWhy::Due));
}

#[test]
fn only_open_draft_and_looks_done_goals_remind() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    host.set_core_setting("goal_nudges_max_per_day", "6", "en")
        .unwrap();
    host.set_core_setting("goal_nudges_min_gap_hours", "1", "en")
        .unwrap();
    let today = host.day_of(t);
    let by = By::Actor(Actor::Owner);
    let mut live = Vec::new();
    for (gist, created, then) in [
        ("a synthetic trip is booked", State::Open, Some(State::Done)),
        (
            "a synthetic gym is joined",
            State::Draft,
            Some(State::Rejected),
        ),
        ("a synthetic visa is issued", State::Draft, None),
        (
            "a synthetic car is sold",
            State::Open,
            Some(State::LooksDone),
        ),
        ("a synthetic flat is let", State::Open, None),
    ] {
        let new = NewAim {
            due: Some(&today),
            state: created,
            ..aim(gist)
        };
        let id = store
            .create(&new, &cause(by, "the user set it", 0), None)
            .unwrap()
            .id;
        if let Some(state) = then {
            store
                .set_state(id, state, &cause(by, "the user said so", 1))
                .unwrap();
        }
        if !matches!(then, Some(State::Done | State::Rejected)) {
            live.push(id);
        }
    }
    let mut reminded = Vec::new();
    let mut at = t;
    for _ in 0..live.len() {
        let (offer, goal) = offered_aim(&host, at);
        reminded.push(goal.id);
        host.goals_nudged(&offer, true, at + 1).unwrap();
        at += HOUR + 60;
    }
    assert_eq!(reminded, live);
    assert_eq!(
        host.goals_context(at, "en").none,
        Some(GoalsNone::NoGaps),
        "done and rejected never remind"
    );
}

#[test]
fn the_switch_turns_goal_reminders_off_and_leaves_plugin_gaps_on() {
    let scratch = Scratch::new();
    let t = now();
    let (host, mut store) = aim_host(&scratch, t);
    host.enable("fake", "en").unwrap();
    turned_on_before_today(&host, "fake");
    stage_goal_gap(&scratch);
    host.refresh_all_goals();
    let today = host.day_of(t);
    let new = NewAim {
        due: Some(&today),
        ..aim("a synthetic parcel is collected")
    };
    let by = By::Actor(Actor::Owner);
    let id = store
        .create(&new, &cause(by, "the user set it", 0), None)
        .unwrap()
        .id;
    host.set_core_setting("aim_reminders", "false", "en")
        .unwrap();
    let offer = host.goals_context(t, "en").offer.expect("the plugin's gap");
    let kinds: Vec<Option<&str>> = offer
        .items
        .iter()
        .map(|i| i.gap().map(|g| g.label.as_str()))
        .collect();
    assert_eq!(kinds, [Some("steps")]);
    host.goals_nudged(&offer.id, false, t + 1).unwrap();
    host.set_core_setting("aim_reminders", "true", "en")
        .unwrap();
    let offer = host
        .goals_context(t + 31 * 60, "en")
        .offer
        .expect("the goal and the gap");
    assert_eq!(offer.items[0].aim().map(|g| g.id), Some(id));
    assert_eq!(
        offer.items[1].gap().map(|g| g.label.as_str()),
        Some("steps")
    );
    assert_eq!(offer.items.len(), 2);
}

#[test]
fn the_cadence_is_core_settings_with_defaults_checked_and_in_force() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let settings = host.core_settings("en");
    let shown = |key: &str| {
        settings
            .iter()
            .find(|s| s.key == key)
            .map(|s| (s.default.as_str(), s.value.as_str()))
    };
    for (key, default) in [
        ("aim_reminders", "true"),
        ("aim_reminders_step_days", "1,2,4"),
        ("aim_reminders_step_every_days", "7"),
        ("aim_reminders_due_days", "0,1"),
        ("aim_reminders_silence_days", "14"),
        ("aim_reminders_still_needed_days", "3,7,14,30"),
    ] {
        assert_eq!(shown(key), Some((default, default)), "{key}");
    }
    for (key, value) in [
        ("aim_reminders", "maybe"),
        ("aim_reminders_step_days", "0"),
        ("aim_reminders_step_days", "1,x"),
        ("aim_reminders_step_every_days", "0"),
        ("aim_reminders_due_days", "31"),
        ("aim_reminders_silence_days", "366"),
        ("aim_reminders_still_needed_days", "0,3"),
    ] {
        assert_eq!(
            host.set_core_setting(key, value, "en").unwrap_err().code,
            RefusalCode::Invalid,
            "{key} = {value}"
        );
    }
    let days = host
        .set_core_setting("aim_reminders_step_days", "5, 3,3", "en")
        .unwrap();
    assert_eq!(days.value, "3,5");
    host.set_core_setting("aim_reminders_step_every_days", "2", "en")
        .unwrap();
    let step = Step {
        text: "send the synthetic form".to_owned(),
        who: Who::Owner,
    };
    let new = NewAim {
        next_step: Some(&step),
        ..aim("a synthetic form is filed")
    };
    let by = By::Actor(Actor::Owner);
    let id = store
        .create(&new, &cause(by, "the user set it", 0), None)
        .unwrap()
        .id;
    for days in [3, 5, 7] {
        assert_eq!(
            host.goals_context(t + (days - 1) * DAY, "en").none,
            Some(GoalsNone::NoGaps),
            "day {}",
            days - 1
        );
        let (offer, goal) = offered_aim(&host, t + days * DAY + HOUR);
        assert_eq!((goal.id, goal.why), (id, AimWhy::Step), "day {days}");
        host.goals_nudged(&offer, true, t + days * DAY + HOUR + 60)
            .unwrap();
    }
    // The agent's tool sets them as it sets the goal nudges'.
    let off = host
        .agent_goal_nudges(
            json!({"set": {"aim_reminders": false}})
                .as_object()
                .unwrap(),
            "en",
        )
        .unwrap();
    assert_eq!(off["changed"], json!(["aim_reminders"]));
    assert_eq!(
        host.goals_context(t + 9 * DAY + HOUR, "en").none,
        Some(GoalsNone::NoGaps)
    );
}

/// [`aim_host`] with an owner inbox served in `scratch`, and the inbox's root.
fn aim_host_with_inbox(scratch: &Scratch, t: i64) -> (Host, Aims, PathBuf) {
    let (host, store) = aim_host(scratch, t);
    let (root, socket) = serve_inbox(&scratch.0);
    let settings = Settings {
        inbox: Some((root.clone(), socket)),
        ..host.settings().clone()
    };
    drop(host);
    (Host::open(settings).expect("the host"), store, root)
}

/// The id of the due-day message of the logical day of `at`.
fn due_event(host: &Host, at: i64) -> String {
    format!("core:goals:{}:due", host.day_of(at))
}

#[test]
fn a_draft_asks_whether_it_is_still_needed_less_often_each_time() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let new = NewAim {
        state: State::Draft,
        ..aim("a synthetic gym is joined")
    };
    let by = By::Actor(Actor::Agent);
    let id = store
        .create(&new, &cause(by, "the agent found it", 0), None)
        .unwrap()
        .id;
    // Days from the creation, then from each used ask: 3, 7, 14, then every 30.
    let mut since = t;
    for days in [3, 7, 14, 30, 30] {
        let at = since + days * DAY;
        assert_eq!(
            host.goals_context(at - HOUR / 2, "en").none,
            Some(GoalsNone::NoGaps),
            "before the ask after {days} days"
        );
        let (offer, goal) = offered_aim(&host, at);
        assert_eq!((goal.id, goal.why), (id, AimWhy::StillNeeded), "{days}");
        host.goals_nudged(&offer, true, at + 60).unwrap();
        since = at + 60;
    }
    assert_eq!(store.get(id).unwrap().state, State::Draft);
}

#[test]
fn a_skipped_still_needed_ask_stays_due_and_silence_never_closes_the_draft() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let new = NewAim {
        state: State::Draft,
        ..aim("a synthetic visa is issued")
    };
    let letter = mail(6);
    let id = store
        .create(
            &new,
            &cause(By::Source(&letter), "the letter asks", 0),
            None,
        )
        .unwrap()
        .id;
    let at = t + 3 * DAY;
    let (offer, _) = offered_aim(&host, at);
    let skipped = host.goals_nudged(&offer, false, at + 60).unwrap();
    assert_eq!(
        skipped.items,
        [GoalNudgedItem::Aim(GoalNudgedAim {
            id,
            why: AimWhy::StillNeeded,
            outcome: GoalsNudgedOutcome::Skipped
        })]
    );
    let (_, goal) = offered_aim(&host, at + 31 * 60);
    assert_eq!((goal.id, goal.why), (id, AimWhy::StillNeeded));
    // A year of silence: never answered, the ask stays due and the draft stays a draft.
    let (_, goal) = offered_aim(&host, t + 365 * DAY);
    assert_eq!((goal.id, goal.why), (id, AimWhy::StillNeeded));
    assert_eq!(store.get(id).unwrap().state, State::Draft);
}

#[test]
fn a_goal_the_run_closed_is_reported_once_and_a_reopened_or_user_closed_one_never() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let owner = By::Actor(Actor::Owner);
    let mut ids = Vec::new();
    for (n, gist) in [
        (7, "a synthetic account is open"),
        (8, "a synthetic card is issued"),
        (9, "a synthetic loan is repaid"),
    ] {
        let id = store
            .create(&aim(gist), &cause(owner, "the user set it", 0), None)
            .unwrap()
            .id;
        let letter = mail(n);
        let line = format!("the synthetic bank confirmed: {gist}");
        let closed = cause(By::Source(&letter), "the goals' run, direct fact", 1);
        store.set_state(id, State::Done, &closed).unwrap();
        store.append(id, &entry(&line, Some(&letter), 1)).unwrap();
        ids.push(id);
    }
    let [run, reopened, by_user] = ids[..] else {
        panic!("{ids:?}")
    };
    store
        .set_state(reopened, State::Open, &cause(owner, "not done", 2))
        .unwrap();
    store
        .set_state(by_user, State::Open, &cause(owner, "not done", 2))
        .unwrap();
    store
        .set_state(by_user, State::Done, &cause(owner, "the user closed it", 3))
        .unwrap();
    let at = t + HOUR;
    let (offer, goal) = offered_aim(&host, at);
    assert_eq!((goal.id, goal.why), (run, AimWhy::Closed));
    assert_eq!(
        (goal.news.as_deref(), goal.link.as_deref()),
        (
            Some("the synthetic bank confirmed: a synthetic account is open"),
            Some(mail(7).as_str())
        )
    );
    assert_eq!((goal.next_step, goal.due), (None, None));
    host.goals_nudged(&offer, false, at + 60).unwrap();
    let (offer, goal) = offered_aim(&host, at + 31 * 60);
    assert_eq!(
        (goal.id, goal.why),
        (run, AimWhy::Closed),
        "a skip keeps it due"
    );
    host.goals_nudged(&offer, true, at + 32 * 60).unwrap();
    assert_eq!(
        host.goals_context(at + 5 * HOUR, "en").none,
        Some(GoalsNone::NoGaps),
        "reported once; a reopened goal and the user's closure are not"
    );
}

#[test]
fn the_due_day_message_goes_once_on_the_due_day_only() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store, root) = aim_host_with_inbox(&scratch, t);
    let owner = By::Actor(Actor::Owner);
    let mut due_on = |days: i64, gist: &str| {
        let due = host.day_of(t + days * DAY);
        let new = NewAim {
            due: Some(&due),
            ..aim(gist)
        };
        store
            .create(&new, &cause(owner, "the user set it", 0), None)
            .unwrap()
            .id
    };
    let parcel = due_on(1, "a synthetic parcel is collected");
    due_on(2, "a synthetic form is filed");
    let replied = due_on(4, "a synthetic permit is renewed");
    // The day before: no message, only the reply line.
    let check = host.lone_at(t);
    assert_eq!(host.due_message(check - 60), Some(check));
    host.due_message(check);
    assert_eq!(inbox_event(&root, &due_event(&host, t)).0, None);
    // On the due day at the check: one message, then none again that day.
    let check = host.lone_at(t + DAY);
    let next = host.due_message(check).unwrap();
    assert_eq!(next, host.lone_at(t + 2 * DAY));
    let (packet, n) = inbox_event(&root, &due_event(&host, check));
    assert_eq!(n, 1);
    let packet = packet.unwrap();
    assert_eq!(packet["kind"], json!("goal_nudge"));
    let payload: Value = serde_json::from_str(packet["payload"].as_str().unwrap()).unwrap();
    let items = payload["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{payload}");
    assert_eq!(
        (&items[0]["kind"], &items[0]["id"], &items[0]["why"]),
        (&json!("aim"), &json!(parcel), &json!("due"))
    );
    assert_eq!(host.due_message(check + 60), Some(next));
    assert_eq!(
        host.goals_context(check + 30 * 60, "en").none,
        Some(GoalsNone::MinGap),
        "it counts as the day's used nudge"
    );
    // A check the host first makes in the quiet window is missed, and the day after has none.
    host.due_message(t + 2 * DAY + 15 * HOUR);
    assert_eq!(inbox_event(&root, &due_event(&host, t + 2 * DAY)).0, None);
    host.due_message(host.lone_at(t + 3 * DAY));
    assert_eq!(inbox_event(&root, &due_event(&host, t + 3 * DAY)).0, None);
    // A due-day reminder used in a reply leaves no message.
    let (offer, goal) = offered_aim(&host, t + 4 * DAY);
    assert_eq!((goal.id, goal.why), (replied, AimWhy::Due));
    host.goals_nudged(&offer, true, t + 4 * DAY + 60).unwrap();
    host.due_message(host.lone_at(t + 4 * DAY));
    assert_eq!(inbox_event(&root, &due_event(&host, t + 4 * DAY)).0, None);
    assert_eq!(
        inbox_event(&root, &due_event(&host, t + DAY)).1,
        1,
        "one in all"
    );
}

#[test]
fn a_closing_report_and_the_due_day_message_share_n_with_plugin_gaps() {
    let scratch = Scratch::new();
    let t = now();
    let (host, mut store, root) = aim_host_with_inbox(&scratch, t);
    host.set_core_setting("goal_nudges_min_gap_hours", "1", "en")
        .unwrap();
    host.enable("fake", "en").unwrap();
    turned_on_before_today(&host, "fake");
    stage_goal_gap(&scratch);
    host.refresh_all_goals();
    let owner = By::Actor(Actor::Owner);
    let closed = store
        .create(
            &aim("a synthetic account is open"),
            &cause(owner, "the user set it", 0),
            None,
        )
        .unwrap()
        .id;
    let letter = mail(10);
    let run = cause(By::Source(&letter), "the goals' run, direct fact", 1);
    store.set_state(closed, State::Done, &run).unwrap();
    store
        .append(
            closed,
            &entry("the synthetic bank opened it", Some(&letter), 1),
        )
        .unwrap();
    // The closure and the gap in one offer, then the gap alone: N = 2 used.
    let offer = host.goals_context(t, "en").offer.expect("the closure");
    assert_eq!(
        offer.items[0].aim().map(|g| (g.id, g.why)),
        Some((closed, AimWhy::Closed))
    );
    assert_eq!(
        offer.items[1].gap().map(|g| g.label.as_str()),
        Some("steps")
    );
    host.goals_nudged(&offer.id, true, t + 60).unwrap();
    let offer = host
        .goals_context(t + HOUR + 120, "en")
        .offer
        .expect("the gap");
    assert_eq!(offer.items.len(), 1);
    host.goals_nudged(&offer.id, true, t + HOUR + 180).unwrap();
    // A goal due today then waits: no reply line and no message over N.
    let today = host.day_of(t);
    let new = NewAim {
        due: Some(&today),
        ..aim("a synthetic parcel is collected")
    };
    store
        .create(&new, &cause(owner, "the user set it", 0), None)
        .unwrap();
    assert_eq!(
        host.goals_context(t + 2 * HOUR + 240, "en").none,
        Some(GoalsNone::MaxPerDay)
    );
    let check = host.lone_at(t);
    host.due_message(check);
    assert_eq!(inbox_event(&root, &due_event(&host, check)).0, None);
    let audit: Vec<String> = host
        .audit_lines("core")
        .into_iter()
        .map(|(_, line)| line)
        .collect();
    assert!(
        audit.contains(&format!("due-day message of {today}: none (max_per_day)")),
        "{audit:?}"
    );
}
