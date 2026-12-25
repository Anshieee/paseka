//! `paseka-connector-calendar` over its C11 stdio seam against a fake Calendar behind a fake
//! broker: a first full listing over pages, the item of an event, a rerun with nothing new, the
//! bound of `limit` and a resumed run, an expired sync token, cancelled events with and without the
//! answer of their lookup, an event over the line cap, and the `error` line of each failure.

mod common;

use std::time::{SystemTime, UNIX_EPOCH};

use common::{
    Calendar, EVENT_LIST, Event, base64, big_event, cancelled, cancelled_occurrence, deleted,
    event, events, request, rfc3339, run, run_with,
};
use paseka_contracts::generated::c11::{BrokerCallError, ErrorCode};
use serde_json::{Value, json};

/// The seconds since 1970.
fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock");
    i64::try_from(now.as_secs()).expect("seconds")
}

/// The `timeMin` of the full listing `cursor` walks, after checking that it is 30 days before a
/// time between `before` and now.
fn window(cursor: &str, before: i64) -> String {
    let highest = rfc3339(now() - 30 * 86_400);
    let lowest = rfc3339(before - 30 * 86_400);
    let ["full", from, _, _] = cursor.split(' ').collect::<Vec<_>>()[..] else {
        panic!("not a full listing's cursor: {cursor}");
    };
    assert!(
        lowest.as_str() <= from && from <= highest.as_str(),
        "{from} is not within {lowest} and {highest}"
    );
    from.to_owned()
}

/// The first call of the full listing from `from`.
fn full(from: &str) -> String {
    format!("{EVENT_LIST}&timeMin={}", from.replace(':', "%3A"))
}

/// The external ids of `events`.
fn ids(events: &[Event]) -> Vec<String> {
    events.iter().map(|e| e.id.clone()).collect()
}

/// The external ids of a run's `put` lines.
fn put_ids(put: &[(String, String)]) -> Vec<String> {
    put.iter().map(|(id, _)| id.clone()).collect()
}

/// The titles of `events`, which no line but an item may hold.
fn titles(events: &[Event]) -> impl Iterator<Item = &str> {
    events.iter().map(|e| e.title.as_str())
}

#[test]
fn a_first_run_lists_every_page_of_the_last_30_days_and_ends_at_the_sync_token() {
    let events = events(5);
    let before = now();
    let run = run(&Calendar::new(events.clone()), &request(None, 100));
    let put = run.put();
    let from = window(&put[0].1, before);
    let at = |page: &str, done: u32| format!("full {from} {page} {done}");
    let checkpoints: Vec<String> = put.iter().map(|(_, cursor)| cursor.clone()).collect();
    assert_eq!(put_ids(&put), ids(&events));
    assert_eq!(
        checkpoints,
        [
            at("-", 1),
            at("-", 2),
            at("page-2", 1),
            at("page-2", 2),
            at("page-4", 1)
        ]
    );
    assert_eq!(run.done(), Some("sync sync-5 - 0"));
    let list = full(&from);
    assert_eq!(
        run.calls,
        [
            list.clone(),
            format!("{list}&pageToken=page-2"),
            format!("{list}&pageToken=page-4"),
        ]
    );
    run.assert_holds_none_of(titles(&events));
}

#[test]
fn an_item_carries_the_event_id_update_time_organizer_text_and_json() {
    let one = event(1);
    let run = run(&Calendar::new(vec![one.clone()]), &request(None, 100));
    assert_eq!(
        run.items(),
        [json!({
            "type": "item",
            "external_id": "evt0001",
            "who": "Organizer 1 <organizer-1@example.test>",
            "at": one.at,
            "kind": "application/json",
            "text": "Meeting 1\n2026-12-01T09:00:00Z to 2026-12-01T10:00:00Z\nRoom 1\n\n\
                     Agenda of meeting 1",
            "bytes_b64": base64(one.json.to_string().as_bytes(), false),
        })]
    );
}

#[test]
fn a_rerun_with_nothing_new_puts_nothing_and_keeps_its_cursor() {
    let run = run(
        &Calendar::new(events(3)),
        &request(Some("sync sync-3 - 0"), 100),
    );
    assert!(run.put().is_empty(), "{:?}", run.lines);
    assert_eq!(run.done(), None);
    assert_eq!(run.calls, [format!("{EVENT_LIST}&syncToken=sync-3")]);
}

#[test]
fn a_run_puts_at_most_limit_events_and_the_next_resumes_from_its_checkpoint() {
    let events = events(5);
    let calendar = Calendar::new(events.clone());
    let before = now();
    let first = run(&calendar, &request(None, 3));
    let put = first.put();
    let from = window(&put[0].1, before);
    assert_eq!(put_ids(&put), ids(&events[..3]));
    let stored = format!("full {from} page-2 1");
    assert_eq!(put[2].1, stored);
    assert_eq!(first.done(), Some(stored.as_str()));
    assert_eq!(first.calls.len(), 2);

    let resumed = run(&calendar, &request(Some(&stored), 100));
    assert_eq!(put_ids(&resumed.put()), ids(&events[3..]));
    let list = full(&from);
    assert_eq!(
        resumed.calls,
        [
            format!("{list}&pageToken=page-2"),
            format!("{list}&pageToken=page-4")
        ]
    );
    assert_eq!(resumed.done(), Some("sync sync-5 - 0"));

    let changed = run(
        &calendar.change(event(6)),
        &request(Some("sync sync-5 - 0"), 100),
    );
    assert_eq!(
        changed.put(),
        [("evt0006".to_owned(), "sync sync-5 - 1".to_owned())]
    );
    assert_eq!(changed.done(), Some("sync sync-6 - 0"));
    assert_eq!(changed.calls, [format!("{EVENT_LIST}&syncToken=sync-5")]);
}

#[test]
fn an_expired_sync_token_starts_one_full_listing_and_a_second_410_ends_in_an_error() {
    let events = events(3);
    let before = now();
    let expired = Calendar::new(events.clone()).expire("sync-1");
    let relisted = run(&expired, &request(Some("sync sync-1 - 0"), 100));
    let put = relisted.put();
    let from = window(&put[0].1, before);
    assert_eq!(put_ids(&put), ids(&events));
    let list = full(&from);
    assert_eq!(
        relisted.calls,
        [
            format!("{EVENT_LIST}&syncToken=sync-1"),
            list.clone(),
            format!("{list}&pageToken=page-2"),
        ]
    );
    assert_eq!(relisted.done(), Some("sync sync-3 - 0"));

    let gone = run(
        &Calendar::new(events.clone()).gone(),
        &request(Some("sync sync-1 - 0"), 100),
    );
    assert_eq!(
        gone.only_error(),
        (
            ErrorCode::SourceUnavailable,
            "the event list answered HTTP 410 to a full listing".to_owned()
        )
    );
    assert_eq!(gone.calls.len(), 2);
    assert!(gone.calls[1].starts_with(&format!("{EVENT_LIST}&timeMin=")));
    gone.assert_holds_none_of(titles(&events));
}

#[test]
fn a_cancelled_or_deleted_event_is_put_as_cancelled() {
    let (off, gone) = (cancelled(1), deleted(2));
    let calendar = Calendar::new(events(2))
        .change(off.clone())
        .change(gone.clone());
    let before = now();
    let run = run(&calendar, &request(Some("sync sync-2 - 0"), 100));
    assert_eq!(put_ids(&run.put()), ["evt0001", "evt0002"]);
    let seen = run.items()[1]["at"].clone();
    assert_given_since(before, &seen);
    assert_eq!(
        run.items(),
        [
            json!({
                "type": "item",
                "external_id": "evt0001",
                "who": "Organizer 1 <organizer-1@example.test>",
                "at": off.at,
                "kind": "application/json",
                "text": "Cancelled: Meeting 1\n2026-12-01T09:00:00Z to 2026-12-01T10:00:00Z\n\
                         Room 1\n\nAgenda of meeting 1",
                "bytes_b64": base64(off.json.to_string().as_bytes(), false),
            }),
            json!({
                "type": "item",
                "external_id": "evt0002",
                "at": seen,
                "kind": "application/json",
                "text": "Cancelled",
                "bytes_b64": base64(gone.json.to_string().as_bytes(), false),
            }),
        ]
    );
    assert_eq!(run.done(), Some("sync sync-4 - 0"));
}

/// Asserts that `at` is a time the run gave between `before` and now.
fn assert_given_since(before: i64, at: &Value) {
    let given: i64 = at.to_string().trim_end_matches(".0").parse().expect("at");
    assert!(before <= given && given <= now(), "{given}");
}

#[test]
fn a_bare_cancellation_takes_its_title_and_times_from_the_lookup_and_keeps_its_bytes() {
    let (listed, found) = (deleted(1), cancelled(1));
    let calendar = Calendar::new(events(1))
        .change(listed.clone())
        .lookup_answer(200, &found.json);
    let run = run(&calendar, &request(Some("sync sync-1 - 0"), 100));
    assert_eq!(
        run.items(),
        [json!({
            "type": "item",
            "external_id": "evt0001",
            "who": "Organizer 1 <organizer-1@example.test>",
            "at": found.at,
            "kind": "application/json",
            "text": "Cancelled: Meeting 1\n2026-12-01T09:00:00Z to 2026-12-01T10:00:00Z\n\
                     Room 1\n\nAgenda of meeting 1",
            "bytes_b64": base64(listed.json.to_string().as_bytes(), false),
        })]
    );
    assert_eq!(
        run.calls,
        [
            format!("{EVENT_LIST}&syncToken=sync-1"),
            "GET /calendar/v3/calendars/primary/events/evt0001".to_owned(),
        ]
    );
    run.assert_holds_none_of(["Meeting 1"]);
}

#[test]
fn a_cancelled_occurrence_whose_lookup_fails_is_put_with_its_original_start() {
    let gone = cancelled_occurrence(1);
    let listed = Calendar::new(vec![gone.clone(), event(2)]);
    let mut untimed = cancelled(1).json;
    untimed["updated"] = json!("yesterday");
    let cases = [
        listed.clone(),
        listed.clone().lookup_answer(403, &json!({})),
        listed.clone().lookup_answer(503, &json!({})),
        listed.clone().lookup_answer(200, &json!([])),
        listed.clone().lookup_answer(200, &untimed),
        // Restored since the listing: its title and time belong to a later version.
        listed.clone().lookup_answer(200, &event(1).json),
        listed.refuse_lookup(BrokerCallError::Refused, "the caller may not"),
    ];
    for calendar in cases {
        let before = now();
        let run = run(&calendar, &request(None, 100));
        assert_eq!(put_ids(&run.put()), [gone.id.as_str(), "evt0002"]);
        let item = &run.items()[0];
        assert_eq!(item["text"], "Cancelled\n2026-12-15T09:00:00Z");
        assert_given_since(before, &item["at"]);
        assert_eq!(run.done(), Some("sync sync-2 - 0"));
        run.assert_holds_none_of(["Meeting 1"]);
    }
}

#[test]
fn a_cancellation_listed_again_keeps_the_time_it_got_first() {
    let found = cancelled(1);
    let missing = Calendar::new(vec![deleted(1)]);
    let answered = missing.clone().lookup_answer(200, &found.json);
    let at = |calendar: &Calendar, request: &Value| run(calendar, request).items()[0]["at"].clone();

    let known = request(None, 100);
    assert_eq!(at(&answered, &known), json!(found.at));
    assert_eq!(at(&missing, &known), json!(found.at));

    let before = now();
    let unknown = request(None, 100);
    let given = at(&missing, &unknown);
    assert_given_since(before, &given);
    assert_eq!(at(&answered, &unknown), given);
}

#[test]
fn an_event_over_the_line_cap_is_too_large_the_next_is_put_and_a_rerun_skips_both() {
    let calendar = Calendar::new(vec![big_event(1), event(2)]);
    let first = run(&calendar, &request(None, 100));
    assert_eq!(put_ids(&first.put()), ["too_large evt0001", "evt0002"]);
    assert_eq!(first.done(), Some("sync sync-2 - 0"));
    first.assert_holds_none_of(["Meeting 1", "Meeting 2"]);

    let rerun = run(&calendar, &request(Some("sync sync-2 - 0"), 100));
    assert!(rerun.put().is_empty(), "{:?}", rerun.lines);
    assert_eq!(rerun.calls, [format!("{EVENT_LIST}&syncToken=sync-2")]);
}

#[test]
fn a_refusal_of_the_broker_ends_the_run_in_its_error_code() {
    let ungranted = "the Google grant holds no calendar scope: the owner ticks Calendar for \
                     Google on Settings -> Connectors and allows it on Google's screen";
    let refresh = "the token refresh at oauth2.googleapis.com answered HTTP 400 invalid_grant";
    let cases = [
        (
            BrokerCallError::AuthFailed,
            ungranted,
            ErrorCode::AuthFailed,
        ),
        (BrokerCallError::AuthFailed, refresh, ErrorCode::AuthFailed),
        (
            BrokerCallError::KeyUnreadable,
            "the grant has no secret GOOGLE_OAUTH_TOKEN",
            ErrorCode::KeyUnreadable,
        ),
        (
            BrokerCallError::SourceUnavailable,
            "the token refresh at oauth2.googleapis.com answered HTTP 503",
            ErrorCode::SourceUnavailable,
        ),
        (
            BrokerCallError::NotDeclared,
            "the run has no grant",
            ErrorCode::Internal,
        ),
    ];
    for (refused, message, code) in cases {
        let calendar = Calendar::new(events(1)).refuse(refused, message);
        let run = run(&calendar, &request(Some("sync sync-1 - 0"), 100));
        assert_eq!(
            run.only_error(),
            (code, format!("the event list: {message}"))
        );
        assert_eq!(run.calls, [format!("{EVENT_LIST}&syncToken=sync-1")]);
    }
}

#[test]
fn a_calendar_error_status_ends_in_its_error_without_the_answers_message() {
    let answer = |code: u16, status: &str| json!({"error": {"code": code, "message": "Meeting 1 is private", "status": status}});
    let cases = [
        (401, answer(401, "UNAUTHENTICATED"), ErrorCode::AuthFailed),
        (403, answer(403, "PERMISSION_DENIED"), ErrorCode::AuthFailed),
        (
            429,
            answer(429, "RESOURCE_EXHAUSTED"),
            ErrorCode::RateLimited,
        ),
        (500, json!({}), ErrorCode::SourceUnavailable),
        (
            503,
            answer(503, "UNAVAILABLE"),
            ErrorCode::SourceUnavailable,
        ),
    ];
    for (status, body, code) in cases {
        let calendar = Calendar::new(events(1)).list_answer(status, &body);
        let run = run(&calendar, &request(Some("sync sync-1 - 0"), 100));
        let word = body["error"]["status"]
            .as_str()
            .map_or_else(String::new, |w| format!(" {w}"));
        let message = format!("the event list answered HTTP {status}{word}");
        assert_eq!(run.only_error(), (code, message));
        assert_eq!(run.calls, [format!("{EVENT_LIST}&syncToken=sync-1")]);
        run.assert_holds_none_of(["Meeting 1"]);
    }
}

#[test]
fn an_argument_or_a_bad_cursor_ends_the_run_before_any_call() {
    let calendar = Calendar::new(events(1));
    let argued = run_with(&calendar, &request(None, 100), &["--all"]);
    assert_eq!(
        argued.only_error(),
        (
            ErrorCode::BadRequest,
            r#"unknown arguments ["--all"]"#.to_owned()
        )
    );
    let bad = "the cursor is not <full|sync> <time|sync token> <page token|-> <count>";
    for cursor in [
        "sync",
        "full yesterday - 0",
        "sync sync-1 - many",
        "next sync-1 - 0",
    ] {
        let run = run(&calendar, &request(Some(cursor), 100));
        assert_eq!(run.only_error(), (ErrorCode::BadCursor, bad.to_owned()));
        assert!(run.calls.is_empty(), "{:?}", run.calls);
    }
    assert!(argued.calls.is_empty(), "{:?}", argued.calls);
}
