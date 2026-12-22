//! The day summary of `paseka-engine serve` (ADR-0188) on the layer its callers read: C6
//! `day_summary` of the built binary with the fake gateway as the model and as the archive, the
//! file it stores, and the night's stage f, which asks `serve` for the previous day. Synthetic
//! records only.

#![allow(missing_docs, clippy::unwrap_used)]

mod c6_wire;
mod fake_archive;
mod fake_gateway;

use std::fmt::Write as _;
use std::fs;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use c6_wire::{Engine, command, ok, post, start};
use fake_archive::{Entries, entry};
use fake_gateway::{Answer, FakeGateway, LIVENESS, Scratch, request, text_step, turns};
use paseka_civil::Zone;
use paseka_engine::day_summary;
use paseka_engine::wire::c6::{DaySourceKind, DaySummary, DaySummaryAnswer, DaySummaryState};
use paseka_engine::wire::c10;
use serde_json::json;

/// A past day the tests summarize.
const DAY: &str = "2026-01-10";
/// Noon UTC of [`DAY`].
const NOON: i64 = 1_768_046_400;
/// The model's summary of [`DAY`].
const SUMMARY: &str = r#"Here it is: {"text": "Alex moved the review to Thursday, and the owner planned to call Alex back.", "events": [{"time": "12:00", "text": "Alex moved the review to Thursday.", "source": {"kind": "mail", "label": "mail"}}], "people": [{"name": "Alex", "note": "the review"}]}"#;

/// A mail, the owner's message and the assistant's reply in the dialogue at noon of the day of
/// `noon`, and a mail three days later.
fn entries(noon: i64) -> Entries {
    #[allow(
        clippy::cast_precision_loss,
        reason = "a Unix time of a synthetic record, far inside f64"
    )]
    let record = |seq, id, who, at: i64, text| c10::Listed {
        kind: "text/plain".to_owned(),
        put_at: at as f64,
        ..entry(seq, id, who, at as f64, text)
    };
    let alex = "Alex <alex@example.invalid>";
    fake_archive::of_sources(vec![
        (
            "mail",
            record(1, "inbox/1", alex, noon, "The review moves to Thursday."),
        ),
        (
            "mail",
            record(
                2,
                "inbox/2",
                alex,
                noon + 3 * 86_400,
                "A mail of another day.",
            ),
        ),
        (
            "dialogue",
            record(
                1,
                "owner/1/1",
                "user",
                noon + 60,
                "Remind me to call Alex back.",
            ),
        ),
        (
            "dialogue",
            record(
                2,
                "owner/1/2",
                "assistant",
                noon + 61,
                "The agents ran a backup task.",
            ),
        ),
    ])
}

/// `serve` in `dir` on the model `model` and the archive `archive`, in UTC.
fn serve(dir: &Scratch, model: &FakeGateway, archive: &FakeGateway) -> Engine {
    let config = c6_wire::config(&dir.0, model.socket(), &dir.path("c6.sock"));
    let mut text = fs::read_to_string(&config).unwrap();
    writeln!(
        text,
        "timezone = \"UTC\"\n\n[memory]\nsocket = \"{}\"",
        archive.socket().display()
    )
    .unwrap();
    fs::write(&config, text).unwrap();
    start(&dir.0, &config)
}

/// C6 `day_summary` of `day`.
fn ask(engine: &Engine, day: &str, generate: bool) -> DaySummaryAnswer {
    let body = json!({"day": day, "generate": generate});
    serde_json::from_slice(ok(&post(&engine.socket, "day_summary", &body))).unwrap()
}

/// The answer for `day` once it is no longer `pending`, within [`LIVENESS`].
fn settled(engine: &Engine, day: &str) -> DaySummaryAnswer {
    let deadline = Instant::now() + LIVENESS;
    loop {
        let answer = ask(engine, day, false);
        if answer.state != DaySummaryState::Pending {
            return answer;
        }
        assert!(Instant::now() < deadline, "{day} stayed pending");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn now() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap()
}

#[test]
fn a_missing_day_is_written_once_from_the_owners_records_and_then_read_from_its_file() {
    let model = FakeGateway::start(vec![text_step(SUMMARY)]);
    let records = fake_archive::start(&entries(NOON));
    let dir = Scratch::new();
    let engine = serve(&dir, &model, &records);

    let missing = ask(&engine, DAY, false);
    assert_eq!(missing.state, DaySummaryState::Missing);
    assert_eq!(missing.summary, None);
    assert_eq!(turns(&model).len(), 0, "no model turn");

    assert_eq!(ask(&engine, DAY, true).state, DaySummaryState::Pending);
    let ready = settled(&engine, DAY);
    assert_eq!(ready.state, DaySummaryState::Ready, "{:?}", ready.reason);
    let summary = ready.summary.unwrap();
    assert!(summary.text.starts_with("Alex moved the review"));
    assert_eq!(summary.events.len(), 1);
    assert_eq!(summary.events[0].time.as_deref(), Some("12:00"));
    assert_eq!(summary.events[0].source.kind, DaySourceKind::Mail);
    assert_eq!(summary.people[0].name, "Alex");
    assert_eq!(
        summary.sources,
        vec![DaySourceKind::Mail, DaySourceKind::Chat]
    );
    assert_eq!(summary.model.as_deref(), Some("qb/small"));

    let stored: DaySummary = serde_json::from_slice(
        &fs::read(dir.0.join("day-summaries").join(format!("{DAY}.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(stored, summary);

    // One request without tools on the night's route, holding the day's mail and the owner's
    // own message, never the assistant's reply nor a record of another day.
    let sent = turns(&model);
    assert_eq!(sent.len(), 1);
    let turn = request(&sent[0]);
    assert_eq!(turn.route, "small");
    assert!(turn.tools.is_none());
    let input = String::from_utf8_lossy(&sent[0]).into_owned();
    assert!(input.contains("The review moves to Thursday."));
    assert!(input.contains("Remind me to call Alex back."));
    assert!(!input.contains("backup task"));
    assert!(!input.contains("another day"));

    // A second opening reads the file and asks the model nothing.
    let again = ask(&engine, DAY, true);
    assert_eq!(again.state, DaySummaryState::Ready);
    assert_eq!(again.summary, Some(summary));
    assert_eq!(turns(&model).len(), 1);
}

#[test]
fn a_record_of_a_source_with_gaps_is_read_once() {
    let model = FakeGateway::start(vec![text_step(SUMMARY)]);
    #[allow(
        clippy::cast_precision_loss,
        reason = "a Unix time of a synthetic record, far inside f64"
    )]
    let noon = NOON as f64;
    let mail = |seq: u64, text| {
        let id = format!("inbox/{seq}");
        entry(seq, &id, "Alex <alex@example.invalid>", noon, text)
    };
    let records = fake_archive::start(&fake_archive::entries(
        "mail",
        vec![
            mail(1, "The review moves to Thursday."),
            mail(30, "The keys are in the red box."),
            mail(100, "The boat is moored in Town 2."),
        ],
    ));
    let dir = Scratch::new();
    let engine = serve(&dir, &model, &records);

    ask(&engine, DAY, true);
    let ready = settled(&engine, DAY);
    assert_eq!(ready.state, DaySummaryState::Ready, "{:?}", ready.reason);
    let sent = turns(&model);
    assert_eq!(sent.len(), 1);
    let input = String::from_utf8_lossy(&sent[0]);
    for text in ["to Thursday.", "in the red box.", "in Town 2."] {
        assert_eq!(input.matches(text).count(), 1, "{text}: {input}");
    }
}

#[test]
fn a_malformed_answer_twice_fails_the_day_without_a_file_and_is_not_asked_again_at_once() {
    let model = FakeGateway::start(vec![
        text_step("I cannot summarize this day."),
        text_step("{\"events\": []}"),
    ]);
    let records = fake_archive::start(&entries(NOON));
    let dir = Scratch::new();
    let engine = serve(&dir, &model, &records);

    assert_eq!(ask(&engine, DAY, true).state, DaySummaryState::Pending);
    let failed = settled(&engine, DAY);
    assert_eq!(failed.state, DaySummaryState::Failed);
    assert_eq!(
        failed.reason.as_deref(),
        Some("the answer was not a day summary")
    );
    assert_eq!(failed.summary, None);
    assert!(
        !dir.0
            .join("day-summaries")
            .join(format!("{DAY}.json"))
            .exists()
    );
    assert_eq!(turns(&model).len(), 2);

    assert_eq!(ask(&engine, DAY, true).state, DaySummaryState::Failed);
    assert_eq!(turns(&model).len(), 2);
}

#[test]
fn a_day_without_records_is_stored_empty_without_the_model_and_today_is_refused() {
    let model = FakeGateway::start(Vec::<Answer>::new());
    let records = fake_archive::start(&entries(NOON));
    let dir = Scratch::new();
    let engine = serve(&dir, &model, &records);

    assert_eq!(
        ask(&engine, "2026-01-05", true).state,
        DaySummaryState::Pending
    );
    let empty = settled(&engine, "2026-01-05");
    assert_eq!(empty.state, DaySummaryState::Ready, "{:?}", empty.reason);
    let summary = empty.summary.unwrap();
    assert_eq!(summary.text, "");
    assert!(summary.events.is_empty() && summary.sources.is_empty());
    assert_eq!(summary.model, None);
    assert_eq!(turns(&model).len(), 0, "no model turn");

    let today = day_summary::logical_day(&Zone::utc(), 0, now() + 120);
    let refused = post(
        &engine.socket,
        "day_summary",
        &json!({"day": today, "generate": true}),
    );
    assert_eq!(refused.status, 400);
    let refused = post(
        &engine.socket,
        "day_summary",
        &json!({"day": "10.01.2026", "generate": true}),
    );
    assert_eq!(refused.status, 400);
}

#[test]
fn the_night_asks_serve_for_yesterday_once() {
    let yesterday = day_summary::previous_day(&Zone::utc(), 0, now());
    let (start_of_day, _) = day_summary::window(&Zone::utc(), 0, &yesterday).unwrap();
    let model = FakeGateway::start(vec![text_step(SUMMARY)]);
    let records = fake_archive::start(&entries(start_of_day + 43_200));
    let dir = Scratch::new();
    let engine = serve(&dir, &model, &records);
    let config = dir.path("paseka.toml");
    let night = || {
        let out = command(
            &dir.0,
            &[
                "night",
                "--stage",
                "f",
                "--config",
                config.to_str().unwrap(),
            ],
        )
        .output()
        .unwrap();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        String::from_utf8(out.stderr).unwrap()
    };

    let first = night();
    assert!(
        first.contains(&format!("day summary {yesterday}: pending")),
        "{first}"
    );
    let ready = settled(&engine, &yesterday);
    assert_eq!(ready.state, DaySummaryState::Ready, "{:?}", ready.reason);
    assert!(
        dir.0
            .join("day-summaries")
            .join(format!("{yesterday}.json"))
            .exists()
    );

    let second = night();
    assert!(
        second.contains(&format!("day summary {yesterday}: ready")),
        "{second}"
    );
    assert_eq!(turns(&model).len(), 1);
}
