//! C7 `dated` (ADR-0190): the facts that fall on the days of a range, the owner's important days.
//! An event counts on the day its source gave ahead of it (`valid_from` at 00:00 UTC, after the
//! source was observed), once per entity and day; a birthday given as a date on each anniversary;
//! nothing superseded, expired, told on its own day or without a given date. All people and
//! events are fictional.

#![allow(missing_docs, clippy::unwrap_used)]

mod support;

use paseka_garden::api::{ApiError, Garden};
use paseka_garden::dated::parse_day;
use paseka_garden::model::{EntityKind, FactId};
use paseka_garden::wire::c7;
use support::{attributed, entity, fact, lexical_garden};

const DAY: i64 = 86_400;

/// 00:00 UTC of `YYYY-MM-DD`.
fn midnight(day: &str) -> i64 {
    parse_day(day).unwrap() * DAY
}

/// When the facts were written: 2026-12-01, before every day the tests ask for.
fn recorded() -> i64 {
    midnight("2026-12-01") + 3_600
}

/// When the tests ask: 2026-12-20.
fn now() -> i64 {
    midnight("2026-12-20")
}

/// Adds the event entity `id` named `name` and answers its id.
fn event(g: &mut Garden, id: &str, name: &str) -> String {
    g.store_mut()
        .upsert_entity(&entity(id, EntityKind::Event, name, &[]))
        .unwrap()
        .0
}

/// The synthetic garden: Ada Example born 14 December 1990, Bob Sample whose birthday has no
/// given date, Cleo Sample born 29 February 2000; the example app's launch on 16 December with
/// two facts, a team dinner that day, a meeting written at the moment it was heard of (no given
/// date), a fair superseded, a sale expired, a report dated the day it was told of and a trip in
/// January, all but the report told of on 1 December.
fn garden() -> (Garden, Vec<String>) {
    let r = recorded();
    let mut g = lexical_garden(
        &[
            ("p-ada", "Ada Example"),
            ("p-bob", "Bob Sample"),
            ("p-cleo", "Cleo Sample"),
            ("p-dana", "Dana Sample"),
        ],
        &[
            attributed(
                "birthday",
                fact(
                    "f-ada-born",
                    "p-ada",
                    "Ada Example was born on 14 December 1990.",
                    midnight("1990-12-14"),
                    r,
                ),
            ),
            attributed(
                "birthday",
                fact(
                    "f-bob-born",
                    "p-bob",
                    "Bob Sample has his birthday in mid-December.",
                    midnight("2026-12-14") + 7_200,
                    r,
                ),
            ),
            attributed(
                "birthday",
                fact(
                    "f-cleo-born",
                    "p-cleo",
                    "Cleo Sample was born on 29 February 2000.",
                    midnight("2000-02-29"),
                    r,
                ),
            ),
            // Imported from a journal section of 22 November: no date of its own, so it starts
            // when it was observed, 00:00 UTC of the section's day.
            attributed(
                "birthday",
                fact(
                    "f-dana-born",
                    "p-dana",
                    "Dana Sample has a birthday soon.",
                    midnight("2026-11-22"),
                    midnight("2026-11-22"),
                ),
            ),
        ],
    );
    let launch = event(&mut g, "e-launch", "Launch of the example app");
    let dinner = event(&mut g, "e-dinner", "Team dinner");
    let meeting = event(&mut g, "e-meeting", "Meeting with the printer");
    let fair = event(&mut g, "e-fair", "Winter fair");
    let sale = event(&mut g, "e-sale", "Bakery sale");
    let trip = event(&mut g, "e-trip", "Trip to the coast");
    let report = event(&mut g, "e-report", "Quarterly report written");
    let day = midnight("2026-12-16");
    let mut expiring = fact(
        "f-sale",
        &sale,
        "The bakery sale is on 13 December.",
        midnight("2026-12-13"),
        r,
    );
    expiring.expires_at = Some(r + 60);
    let facts = [
        fact(
            "f-launch",
            &launch,
            "The example app launches on 16 December.",
            day,
            r,
        ),
        fact(
            "f-launch-2",
            &launch,
            "The launch of the example app is on 16 December.",
            day,
            r + 10,
        ),
        fact(
            "f-dinner",
            &dinner,
            "The team dinner is on 16 December.",
            day,
            r,
        ),
        fact(
            "f-meeting",
            &meeting,
            "A meeting with the printer was mentioned.",
            midnight("2026-12-15") + 3_600,
            r,
        ),
        fact(
            "f-fair",
            &fair,
            "The winter fair is on 12 December.",
            midnight("2026-12-12"),
            r,
        ),
        expiring,
        // Told on its own day: the day's log, not an important day.
        fact(
            "f-report",
            &report,
            "The quarterly report was written on 15 December.",
            midnight("2026-12-15"),
            midnight("2026-12-15") + 36_000,
        ),
        fact(
            "f-trip",
            &trip,
            "The trip to the coast starts on 5 January.",
            midnight("2027-01-05"),
            r,
        ),
    ];
    let ids = [launch, dinner, meeting, fair, sale, trip, report].to_vec();
    {
        let mut store = g.store_mut();
        store.insert_facts(&facts).unwrap();
        store.supersede(&FactId("f-fair".into()), r + 100).unwrap();
    }
    (g, ids)
}

fn dated(g: &Garden, from: &str, to: &str) -> Result<c7::DatedResponse, ApiError> {
    g.garden_dated(
        &c7::DatedRequest {
            from: from.into(),
            to: to.into(),
        },
        now(),
    )
}

/// An item as `(day, kind, entity name, fact id, year)`.
type Listed = (String, c7::DatedKind, String, String, Option<i64>);

/// Each item as [`Listed`].
fn listed(answer: &c7::DatedResponse) -> Vec<Listed> {
    answer
        .items
        .iter()
        .map(|i| {
            (
                i.day.clone(),
                i.kind,
                i.name.clone(),
                i.fact.clone(),
                i.year,
            )
        })
        .collect()
}

#[test]
fn a_week_lists_the_birthday_and_the_dated_events_once_each() {
    let (g, ids) = garden();
    let answer = dated(&g, "2026-12-11", "2026-12-17").unwrap();
    assert_eq!(
        listed(&answer),
        vec![
            (
                "2026-12-14".into(),
                c7::DatedKind::Birthday,
                "Ada Example".into(),
                "f-ada-born".into(),
                Some(1990)
            ),
            (
                "2026-12-16".into(),
                c7::DatedKind::Event,
                "Launch of the example app".into(),
                "f-launch".into(),
                None
            ),
            (
                "2026-12-16".into(),
                c7::DatedKind::Event,
                "Team dinner".into(),
                "f-dinner".into(),
                None
            ),
        ],
        "no undated birthday or meeting, no superseded fair, no expired sale, no report told on its day"
    );
    assert_eq!(answer.items[1].entity, ids[0]);
    assert_eq!(
        answer.items[1].text,
        "The example app launches on 16 December."
    );
    assert_eq!(answer.truncated, None);
}

#[test]
fn a_range_across_the_new_year_holds_the_january_event_and_no_other_day() {
    let (g, _) = garden();
    let answer = dated(&g, "2026-12-30", "2027-01-30").unwrap();
    assert_eq!(
        listed(&answer),
        vec![(
            "2027-01-05".into(),
            c7::DatedKind::Event,
            "Trip to the coast".into(),
            "f-trip".into(),
            None
        )]
    );
}

#[test]
fn a_leap_day_birthday_falls_on_the_28th_of_a_common_year_and_never_before_birth() {
    let (g, _) = garden();
    let common = dated(&g, "2027-02-20", "2027-03-05").unwrap();
    assert_eq!(
        listed(&common),
        vec![(
            "2027-02-28".into(),
            c7::DatedKind::Birthday,
            "Cleo Sample".into(),
            "f-cleo-born".into(),
            Some(2000)
        )]
    );
    let leap = dated(&g, "2028-02-20", "2028-03-05").unwrap();
    assert_eq!(leap.items.len(), 1);
    assert_eq!(leap.items[0].day, "2028-02-29");
    let before_birth = dated(&g, "1989-12-01", "1989-12-31").unwrap();
    assert!(before_birth.items.is_empty(), "{before_birth:?}");
}

#[test]
fn a_bad_day_a_reversed_range_and_more_than_62_days_are_invalid() {
    let (g, _) = garden();
    for (from, to) in [
        ("16.12.2026", "2026-12-17"),
        ("2026-12-11", "2026-02-30"),
        ("2026-12-17", "2026-12-11"),
        ("2026-12-01", "2027-02-01"),
    ] {
        let refused = dated(&g, from, to).unwrap_err();
        assert!(
            matches!(refused, ApiError::Invalid(_)),
            "{from} {to}: {refused}"
        );
    }
    assert!(dated(&g, "2026-12-01", "2027-01-31").is_ok(), "62 days");
}

#[test]
fn a_birthday_that_starts_when_it_was_told_is_no_date() {
    let (g, _) = garden();
    let answer = dated(&g, "2026-11-15", "2026-11-30").unwrap();
    assert!(answer.items.is_empty(), "{answer:?}");
}

#[test]
fn a_long_text_is_cut_to_240_characters() {
    let (mut g, _) = garden();
    let party = event(&mut g, "e-party", "Long party");
    let text = "word ".repeat(100);
    g.store_mut()
        .insert_fact(&fact(
            "f-party",
            &party,
            &text,
            midnight("2026-12-12"),
            recorded(),
        ))
        .unwrap();
    let answer = dated(&g, "2026-12-12", "2026-12-12").unwrap();
    assert_eq!(answer.items.len(), 1);
    let cut = &answer.items[0].text;
    assert_eq!(cut.chars().count(), 240);
    assert!(cut.ends_with('…'), "{cut}");
}
