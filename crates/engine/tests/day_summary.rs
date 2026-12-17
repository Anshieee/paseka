//! The day summary of `paseka-engine serve` (ADR-0188) on the layer its callers read: C6
//! `day_summary` of the built binary with the fake gateway as the model and as the archive, the
//! file it stores, and the night's stage f, which asks `serve` for the previous day. Synthetic
//! records only.

#![allow(missing_docs, clippy::unwrap_used)]

mod c6_wire;
mod fake_gateway;

use std::fmt::Write as _;
use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use c6_wire::{Engine, command, ok, post, start};
use fake_gateway::{Answer, FakeGateway, LIVENESS, Scratch, json_bytes, request, text_step, turns};
use paseka_civil::Zone;
use paseka_engine::day_summary;
use paseka_engine::wire::c6::{DaySourceKind, DaySummary, DaySummaryAnswer, DaySummaryState};
use serde_json::{Value, json};

/// A past day the tests summarize.
const DAY: &str = "2026-01-10";
/// Noon UTC of [`DAY`].
const NOON: i64 = 1_768_046_400;
/// The model's summary of [`DAY`].
const SUMMARY: &str = r#"Here it is: {"text": "Alex moved the review to Thursday, and the owner planned to call Alex back.", "events": [{"time": "12:00", "text": "Alex moved the review to Thursday.", "source": {"kind": "mail", "label": "mail"}}], "people": [{"name": "Alex", "note": "the review"}]}"#;

/// One entry of the fake archive.
struct Entry {
    source: &'static str,
    seq: u64,
    id: &'static str,
    who: &'static str,
    at: i64,
    text: &'static str,
}

/// A mail, the owner's message and the assistant's reply in the dialogue at noon of the day of
/// `noon`, and a mail three days later.
fn entries(noon: i64) -> Vec<Entry> {
    vec![
        Entry {
            source: "mail",
            seq: 1,
            id: "inbox/1",
            who: "Alex <alex@example.invalid>",
            at: noon,
            text: "The review moves to Thursday.",
        },
        Entry {
            source: "mail",
            seq: 2,
            id: "inbox/2",
            who: "Alex <alex@example.invalid>",
            at: noon + 3 * 86_400,
            text: "A mail of another day.",
        },
        Entry {
            source: "dialogue",
            seq: 1,
            id: "owner/1/1",
            who: "user",
            at: noon + 60,
            text: "Remind me to call Alex back.",
        },
        Entry {
            source: "dialogue",
            seq: 2,
            id: "owner/1/2",
            who: "assistant",
            at: noon + 61,
            text: "The agents ran a backup task.",
        },
    ]
}

/// The fake archive of `entries`, answering C10 `sources` and `list`.
fn archive(entries: Vec<Entry>) -> FakeGateway {
    let fake = FakeGateway::start(vec![]);
    let entries = Arc::new(entries);
    let all = Arc::clone(&entries);
    fake.respond(
        "POST /v1/sources",
        Box::new(move |_| {
            let mut names: Vec<&str> = Vec::new();
            for entry in all.iter() {
                if !names.contains(&entry.source) {
                    names.push(entry.source);
                }
            }
            let sources: Vec<Value> = names
                .iter()
                .map(|name| {
                    let seqs: Vec<u64> = all
                        .iter()
                        .filter(|e| e.source == *name)
                        .map(|e| e.seq)
                        .collect();
                    json!({"source": name, "entries": seqs.len(),
                        "last_seq": seqs.iter().max().unwrap()})
                })
                .collect();
            json_bytes(
                200,
                &serde_json::to_vec(&json!({"sources": sources})).unwrap(),
            )
        }),
    );
    fake.respond(
        "POST /v1/list",
        Box::new(move |asked| {
            let asked: Value = serde_json::from_slice(&asked.body).unwrap();
            let after = asked["after"].as_u64().unwrap_or(0);
            let limit = usize::try_from(asked["limit"].as_u64().unwrap_or(100)).unwrap();
            let chars = usize::try_from(asked["text_chars"].as_u64().unwrap_or(4_000)).unwrap();
            let mine: Vec<&Entry> = entries
                .iter()
                .filter(|e| asked["source"] == e.source && e.seq > after)
                .collect();
            let page: Vec<Value> = mine
                .iter()
                .take(limit)
                .map(|e| {
                    let mut listed = json!({"seq": e.seq, "id": format!("{:064x}", e.seq),
                        "external_id": e.id, "who": e.who, "at": e.at, "kind": "text/plain",
                        "put_at": e.at, "text": e.text.chars().take(chars).collect::<String>()});
                    if asked["lengths"] == true {
                        listed["text_len"] = json!(e.text.chars().count());
                    }
                    listed
                })
                .collect();
            let more = mine.len() > limit;
            json_bytes(
                200,
                &serde_json::to_vec(&json!({"entries": page, "more": more})).unwrap(),
            )
        }),
    );
    fake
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
    let records = archive(entries(NOON));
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
fn a_malformed_answer_twice_fails_the_day_without_a_file_and_is_not_asked_again_at_once() {
    let model = FakeGateway::start(vec![
        text_step("I cannot summarize this day."),
        text_step("{\"events\": []}"),
    ]);
    let records = archive(entries(NOON));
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
    let records = archive(entries(NOON));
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
    let records = archive(entries(start_of_day + 43_200));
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
