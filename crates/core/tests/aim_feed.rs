//! The dashboard's feed of the core's goals (ADR-0189 section 12): the core's `goals` entry of
//! the days, a layer of the goals and the user's steps due each day within C12's bounds, and
//! `aims_today`, the goals Today lists, read from goals created through the store with a fixed
//! clock. Synthetic data only.

#![allow(missing_docs, clippy::unwrap_used)]

mod common;

use common::{AIM_AT, DAY, Scratch, aim_host, entry, goal, mail};
use paseka_contracts::generated::c12::{DayState, Days, RefusalCode};
use paseka_contracts::plugin_client::AimStepOwner;
use paseka_core::plugins::Host;
use paseka_core::plugins::aims::{State, Who};
use paseka_core::plugins::host::aim_feed::{AimToday, MAX_TODAY, MAX_TODAY_BYTES};
use paseka_core::plugins::host::days::check_days;

/// The cells of the one layer `goals` of `days` with lines: each day, state and lines.
fn marked(days: &Days) -> Vec<(String, DayState, Vec<String>)> {
    assert_eq!(days.layers.len(), 1);
    assert_eq!(days.layers[0].id, "goals");
    days.layers[0]
        .days
        .iter()
        .filter_map(|c| Some((c.day.clone(), c.state, c.lines.clone()?)))
        .collect()
}

/// The `goals` entry of `host` from `from` to `to` at `now`, which must answer and keep C12.
fn layer(host: &Host, from: &str, to: &str, now: i64) -> Days {
    let entry = host.aim_days(from, to, "en", now);
    assert_eq!((entry.plugin.as_str(), entry.core), ("goals", true));
    assert_eq!(entry.title, "Goals / deadlines");
    let days = entry.days.unwrap_or_else(|| panic!("{:?}", entry.refusal));
    check_days(&days, from, to).unwrap();
    assert_eq!(days.layers[0].days.len(), 6, "one cell a day");
    days
}

#[test]
fn each_goal_is_a_line_of_its_due_day_met_when_done_and_missed_once_past() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let day = |k: i64| host.day_of(t + k * DAY);
    let long = "a synthetic report is filed ".repeat(20);
    let step = Some(("call the synthetic agent", Who::Owner));
    let goals = [
        ("a synthetic permit is issued", State::Done, -2, None),
        ("a synthetic form is filed", State::Open, -1, None),
        (long.as_str(), State::LooksDone, -1, None),
        ("a synthetic flat is let", State::Open, 0, step),
        ("a synthetic car is sold", State::Draft, 1, None),
        ("a synthetic parcel 1 is collected", State::Open, 2, None),
        ("a synthetic parcel 2 is collected", State::Open, 2, None),
        ("a synthetic parcel 3 is collected", State::Open, 2, None),
        ("a synthetic parcel 4 is collected", State::Open, 2, None),
        ("a synthetic boat is sold", State::Rejected, 3, None),
    ];
    for (gist, state, due, step) in goals {
        goal(&mut store, gist, state, Some(&day(due)), step, 0);
    }

    let days = layer(&host, &day(-2), &day(3), t);
    let clipped: String = long.chars().take(119).collect::<String>() + "…";
    let lines = |texts: &[&str]| texts.iter().map(|t| (*t).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        marked(&days),
        [
            (
                day(-2),
                DayState::Met,
                lines(&["a synthetic permit is issued"])
            ),
            (
                day(-1),
                DayState::Missed,
                lines(&["a synthetic form is filed", clipped.as_str()])
            ),
            (day(0), DayState::Open, lines(&["a synthetic flat is let"])),
            (
                day(1),
                DayState::Open,
                lines(&["a synthetic car is sold", "call the synthetic agent"])
            ),
            (
                day(2),
                DayState::Open,
                lines(&[
                    "a synthetic parcel 1 is collected",
                    "a synthetic parcel 2 is collected",
                    "+2 more"
                ])
            ),
        ]
    );
    let crowded = &days.layers[0].days[4];
    assert_eq!(crowded.value, Some(4.0));
    assert!(crowded.text.as_deref().unwrap().ends_with(" +3"));
    let rejected = &days.layers[0].days[5];
    assert_eq!((rejected.state, rejected.value), (DayState::NoData, None));
}

#[test]
fn only_a_live_goals_step_the_user_owns_is_a_line_and_one_past_its_reminder_is_todays() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let day = |k: i64| host.day_of(t + k * DAY);
    let three_days_ago = -3 * 24 * 60;
    let steps = [
        (
            "call the synthetic bank",
            Who::Owner,
            State::Open,
            three_days_ago,
        ),
        ("the synthetic agent drafts it", Who::Agent, State::Open, 0),
        (
            "the synthetic office replies",
            Who::ThirdParty,
            State::Draft,
            0,
        ),
        ("sign the synthetic lease", Who::Owner, State::Done, 0),
        ("post the synthetic form", Who::Owner, State::Rejected, 0),
    ];
    for (n, (text, who, state, minute)) in steps.into_iter().enumerate() {
        let gist = format!("a synthetic goal {n} is reached");
        goal(&mut store, &gist, state, None, Some((text, who)), minute);
    }
    let days = layer(&host, &day(-3), &day(2), t);
    assert_eq!(
        marked(&days),
        [(
            day(0),
            DayState::Open,
            vec!["call the synthetic bank".to_owned()]
        )]
    );
}

#[test]
fn today_lists_the_live_goals_due_soon_or_waiting_on_the_user_due_first_then_the_oldest_step() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let day = |k: i64| host.day_of(t + k * DAY);
    let (user, agent, other) = (Who::Owner, Who::Agent, Who::ThirdParty);
    let (open, done, rejected) = (State::Open, State::Done, State::Rejected);
    let goals = [
        (
            "visa is issued",
            open,
            None,
            ("book it", user),
            -2 * 24 * 60,
        ),
        ("flat is let", open, None, ("call the agent", user), 0),
        ("car is sold", open, None, ("list it", agent), 0),
        ("permit is issued", open, Some(1), ("stamp it", other), 0),
        (
            "form is filed",
            State::Draft,
            Some(0),
            ("sign the form", user),
            0,
        ),
        ("bike is sold", open, Some(2), ("list it", agent), 0),
        ("lease is signed", done, Some(0), ("sign it", user), 0),
        ("boat is sold", rejected, Some(0), ("sell it", user), 0),
    ];
    let ids: Vec<i64> = goals
        .into_iter()
        .map(|(gist, state, due, step, minute)| {
            let due = due.map(day);
            goal(&mut store, gist, state, due.as_deref(), Some(step), minute)
        })
        .collect();
    let (draft, tomorrow) = (ids[4], ids[3]);
    let site = "site:page:https://example.test/case/5";
    let opened = entry("the synthetic office opened a case", Some(site), 1);
    store.append(draft, &opened).unwrap();
    let letter = mail(7);
    let wrote = entry("the synthetic office wrote", Some(&letter), 1);
    store.append(tomorrow, &wrote).unwrap();

    let today: Vec<AimToday> = host.aims_today(t).unwrap();
    let shown: Vec<i64> = today.iter().map(|a| a.id).collect();
    assert_eq!(shown, [draft, tomorrow, ids[0], ids[1]]);
    let first = &today[0];
    assert!(first.draft);
    assert_eq!(first.due.as_deref(), Some(day(0).as_str()));
    let step = first.next_step.as_ref().unwrap();
    assert_eq!(
        (step.text.as_str(), step.owner),
        ("sign the form", AimStepOwner::Owner)
    );
    let fact = first.last.as_ref().unwrap();
    assert_eq!(
        (fact.text.as_str(), fact.source.as_str()),
        ("the synthetic office opened a case", site)
    );
    assert_eq!(first.link.as_deref(), Some("https://example.test/case/5"));
    let second = &today[1];
    assert!(!second.draft);
    let owner = second.next_step.as_ref().map(|s| s.owner);
    assert_eq!(owner, Some(AimStepOwner::ThirdParty));
    let fact = second.last.as_ref().unwrap();
    assert_eq!(
        (fact.source.as_str(), second.link.as_deref()),
        (letter.as_str(), None)
    );
    assert_eq!((&today[2].last, &today[2].link), (&None, &None));
    // The dashboard reads these keys as JSON; a goal without a fact or a link has them null.
    let wire = serde_json::to_value(&today[2]).unwrap();
    let mut keys: Vec<&str> = wire
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    let read = ["draft", "due", "gist", "id", "last", "link", "next_step"];
    assert_eq!(keys, read);
    assert!(wire["last"].is_null() && wire["link"].is_null());
}

#[test]
fn today_answers_at_most_twenty_goals_and_whole_goals_within_its_byte_bound() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let mut created = Vec::new();
    for n in 0..MAX_TODAY + 2 {
        let gist = format!("a synthetic parcel {n} is collected");
        let minute = i64::try_from(n).unwrap();
        let step = Some(("collect it", Who::Owner));
        created.push(goal(&mut store, &gist, State::Open, None, step, minute));
    }
    let today = host.aims_today(t).unwrap();
    let ids: Vec<i64> = today.iter().map(|a| a.id).collect();
    assert_eq!(ids, created[..MAX_TODAY]);

    let scratch = Scratch::new();
    let (host, mut store) = aim_host(&scratch, t);
    // A control character is six bytes of JSON: each goal is over 12 KiB.
    let wide = "\u{1}".repeat(1000);
    for _ in 0..MAX_TODAY {
        let step = Some((wide.as_str(), Who::Owner));
        let id = goal(&mut store, &wide, State::Open, None, step, 0);
        store.append(id, &entry(&wide, Some(&mail(1)), 1)).unwrap();
    }
    let today = host.aims_today(t).unwrap();
    assert!(!today.is_empty() && today.len() < MAX_TODAY);
    assert!(serde_json::to_vec(&today).unwrap().len() <= MAX_TODAY_BYTES);
}

#[test]
fn a_closed_goal_the_feed_does_not_show_is_not_read() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let day = |k: i64| host.day_of(t + k * DAY);
    for (gist, state, due) in [
        ("a synthetic boat is sold", State::Done, Some(-4)),
        ("a synthetic bike is sold", State::Done, Some(3)),
        ("a synthetic visa is issued", State::Done, None),
        ("a synthetic crate is shipped", State::Rejected, Some(0)),
    ] {
        goal(&mut store, gist, state, due.map(day).as_deref(), None, 0);
    }
    // Each of the 400 goals refuses a read: its links are not JSON.
    let db = rusqlite::Connection::open(host.settings().state.join("aims.sqlite")).unwrap();
    db.execute_batch(
        "UPDATE aim SET links = 'unreadable';
         WITH RECURSIVE copy(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM copy WHERE n < 99)
         INSERT INTO aim (gist, done_when, due, links, state, revision, created_at)
         SELECT gist, done_when, due, links, state, revision, created_at FROM aim, copy;",
    )
    .unwrap();
    assert!(store.list(None).is_err());
    let step = Some(("sign the synthetic lease", Who::Owner));
    for (gist, state, due, step) in [
        ("a synthetic permit is issued", State::Done, -3, step),
        ("a synthetic form is filed", State::Done, 2, None),
        ("a synthetic flat is let", State::Open, 0, None),
    ] {
        goal(&mut store, gist, state, Some(&day(due)), step, 0);
    }
    // Nor does a done goal that is shown need its history.
    db.execute_batch(
        "UPDATE revision SET change = 'unreadable'
         WHERE aim_id IN (SELECT id FROM aim WHERE state = 'done');",
    )
    .unwrap();

    let days = layer(&host, &day(-3), &day(2), t);
    let line = |k: i64, state: DayState, gist: &str| (day(k), state, vec![gist.to_owned()]);
    assert_eq!(
        marked(&days),
        [
            line(-3, DayState::Met, "a synthetic permit is issued"),
            line(0, DayState::Open, "a synthetic flat is let"),
            line(2, DayState::Met, "a synthetic form is filed"),
        ]
    );
    let today = host.aims_today(t).unwrap();
    let gists: Vec<&str> = today.iter().map(|a| a.gist.as_str()).collect();
    assert_eq!(gists, ["a synthetic flat is let"]);
}

#[test]
fn a_goals_store_that_cannot_be_read_is_refused_never_an_empty_list() {
    let scratch = Scratch::new();
    let t = AIM_AT;
    let (host, mut store) = aim_host(&scratch, t);
    let step = Some(("sign it", Who::Owner));
    goal(
        &mut store,
        "a synthetic form is filed",
        State::Open,
        None,
        step,
        0,
    );
    drop(store);
    rusqlite::Connection::open(host.settings().state.join("aims.sqlite"))
        .unwrap()
        .execute_batch("ALTER TABLE aim RENAME TO kept")
        .unwrap();
    let refused = host.aims_today(t).unwrap_err();
    assert_eq!(refused.code, RefusalCode::Internal);
    assert!(
        refused.message.contains("no such table"),
        "{}",
        refused.message
    );
    let today = host.day_of(t);
    let answer = host.aim_days(&today, &today, "en", t);
    assert_eq!(answer.days, None);
    let refused = answer.refusal.unwrap();
    assert_eq!(refused.code, RefusalCode::Internal);
    assert!(
        refused.message.contains("no such table"),
        "{}",
        refused.message
    );
}
