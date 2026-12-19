//! Sleep in the activity program (ADR-0167 sections 4.2 and 10), through its tool seam: the
//! program binary reads the request and the host's scripted `CallResult` lines on stdin and writes
//! its `Call` lines and its response on stdout. A night or nap by hand resolves its interval from
//! the owner's times, asks `data_query` for an overlapping hand entry and goes out as one
//! `data.sleep` record; a correction or a deletion is a `data_correct`; the view reads the layer
//! page by page and picks last night by time. Fictional data.

#![allow(missing_docs, clippy::unwrap_used, clippy::too_many_lines)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use paseka_contracts::generated::c12::{
    Context, ContextLang, Op, RefusalCode, Request, RequestFace, RequestType, Response,
};
use paseka_plugin_activity::time;
use serde_json::{Map, Value, json};

/// The owner's UTC offset: +02:00.
const OFFSET: i64 = 7_200;

struct Store {
    dir: PathBuf,
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn package() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/activity")
}

/// 2026-01-15 10:00 local (08:00 UTC).
fn now() -> i64 {
    time::days_from_civil(2026, 1, 15) * 86_400 + 8 * 3600
}

/// What one run of the program wrote: its `Call` lines and its response.
struct Run {
    calls: Vec<Value>,
    response: Response,
}

impl Run {
    fn ok(&self) -> &Value {
        assert!(self.response.ok, "{:?}", self.response.refusal);
        self.response.result.as_ref().unwrap()
    }

    fn refused(&self) -> (RefusalCode, &str) {
        assert!(!self.response.ok, "{:?}", self.response.result);
        let r = self.response.refusal.as_ref().unwrap();
        (r.code, r.message.as_str())
    }

    fn records_sent(&self) -> Vec<Value> {
        self.response
            .events
            .iter()
            .flatten()
            .filter(|e| e.name == "data.sleep")
            .flat_map(|e| e.payload["records"].as_array().unwrap().clone())
            .collect()
    }
}

/// The host's answer to a call of `tool`: its result.
fn answer(tool: &str, result: &Value) -> Value {
    json!({"type": "result", "tool": tool, "ok": true, "result": result})
}

/// A `data_query` page of `records`, with `next` when given.
fn page(records: &[Value], next: Option<u64>) -> Value {
    let mut p = json!({"records": records});
    if let Some(n) = next {
        p["next"] = json!(n);
    }
    answer("data_query", &p)
}

/// A local `YYYY-MM-DD HH:MM` at +02:00 in RFC 3339.
fn at(local: &str) -> String {
    format!("{}:00+02:00", local.replace(' ', "T"))
}

/// A path of a sleep record: `source` (a connector or `hand`) from `start` to `end`, local.
fn path(source: &str, n: u32, kind: &str, start: &str, end: &str) -> Value {
    let (writer, what) = if source == "hand" {
        ("activity", "hand")
    } else {
        (source, "sleep")
    };
    let delivered = json!({
        "source_ref": format!("{writer}:{what}:{n}"), "kind": kind,
        "start": at(start), "start_local": start, "end": at(end), "end_local": end,
        "day": &end[..10],
    });
    json!({"source": source, "writer": writer, "source_ref": delivered["source_ref"],
           "delivered": delivered, "last_seen": now(), "removed": false})
}

/// A live sleep record `id` of `kind` shown from `start` to `end`, local, with `paths`.
fn record(id: u64, kind: &str, start: &str, end: &str, paths: &[Value]) -> Value {
    json!({
        "id": id, "type": "sleep", "revision": 1, "start": at(start), "start_local": start,
        "end": at(end), "end_local": end, "day": &end[..10], "value": {"kind": kind},
        "corrected": false, "deleted": false, "sources": paths,
    })
}

impl Store {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "paseka-activity-sleep-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Self { dir };
        let run = run(&store.request(Op::Migrate, None, json!({})), &[]);
        assert!(run.response.ok, "migrate: {:?}", run.response.refusal);
        store
    }

    fn request(&self, op: Op, tool: Option<&str>, args: Value) -> Request {
        Request {
            r#type: RequestType::Request,
            id: "test".to_owned(),
            op,
            tool: tool.map(str::to_owned),
            args: match args {
                Value::Object(map) => Some(map),
                _ => None,
            },
            context: Context {
                day: "2026-01-15".to_owned(),
                now: u64::try_from(now()).unwrap(),
                tz: "Etc/GMT-2".to_owned(),
                utc_offset: OFFSET,
                day_start: "00:00".to_owned(),
                lang: ContextLang::En,
            },
            package: package().display().to_string(),
            store: self.dir.display().to_string(),
            settings: Map::new(),
            dated: None,
            face: RequestFace::Agent,
            event: None,
            on_behalf_of: None,
            may_call: true,
            broker: None,
            secrets: None,
            subscribed: None,
        }
    }

    fn call(&self, tool: &str, args: Value, answers: &[Value]) -> Run {
        run(&self.request(Op::Call, Some(tool), args), answers)
    }
}

/// Runs the program on `request` with the host's `answers`, one line each, after it.
fn run(request: &Request, answers: &[Value]) -> Run {
    let mut child = Command::new(env!("CARGO_BIN_EXE_paseka-plugin-activity"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{}", serde_json::to_string(request).unwrap()).unwrap();
        for a in answers {
            writeln!(stdin, "{a}").unwrap();
        }
    }
    let mut calls = Vec::new();
    let mut response = None;
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line: Value = serde_json::from_str(&line.unwrap()).unwrap();
        match line["type"].as_str() {
            Some("call") => calls.push(line),
            Some("response") => response = Some(serde_json::from_value(line).unwrap()),
            other => panic!("an unexpected line of type {other:?}"),
        }
    }
    assert!(child.wait().unwrap().success());
    Run {
        calls,
        response: response.unwrap(),
    }
}

/// The `args` of each `Call` of `tool` among `calls`.
fn args_of(calls: &[Value], tool: &str) -> Vec<Value> {
    calls
        .iter()
        .filter(|c| c["tool"] == json!(tool))
        .map(|c| c["args"].clone())
        .collect()
}

#[test]
fn a_night_across_midnight_is_sent_as_one_record_with_its_offsets_and_day() {
    let s = Store::new("midnight");
    let run = s.call(
        "activity_sleep_log",
        json!({"kind": "night", "start": "23:40", "end": "07:10",
               "words": "bed 23:40, up 7:10"}),
        &[page(&[], None)],
    );
    assert_eq!(
        args_of(&run.calls, "data_query"),
        [json!({"type": "sleep", "from": "2026-01-14", "to": "2026-01-16", "limit": 500})]
    );
    assert_eq!(
        run.records_sent(),
        [json!({
            "source_ref": "activity:hand:1", "kind": "night",
            "start": "2026-01-14T23:40:00+02:00", "start_local": "2026-01-14 23:40",
            "end": "2026-01-15T07:10:00+02:00", "end_local": "2026-01-15 07:10",
            "day": "2026-01-15", "words": "bed 23:40, up 7:10",
        })]
    );
    assert_eq!(
        run.ok()["logged"],
        json!({
            "id": null, "revision": null, "kind": "night", "day": "2026-01-15",
            "start_local": "2026-01-14 23:40", "end_local": "2026-01-15 07:10",
            "duration_s": 27_000, "text": "Night 23:40–07:10, 7 h 30 min", "detail": "by hand",
            "corrected": false,
            "sources": [{"source": "hand", "label": "by hand", "start_local": "2026-01-14 23:40",
                         "end_local": "2026-01-15 07:10", "words": "bed 23:40, up 7:10"}],
        })
    );
    assert_eq!(run.ok()["note"], json!("The sleep is logged."));
}

#[test]
fn bed_and_waking_said_in_the_morning_are_this_morning_and_a_nap_is_its_own_kind() {
    let s = Store::new("morning");
    let sent = |args: Value| {
        let run = s.call("activity_sleep_log", args, &[page(&[], None)]);
        let r = run.records_sent()[0].clone();
        (
            r["kind"].clone(),
            r["start_local"].clone(),
            r["end_local"].clone(),
            r["day"].clone(),
        )
    };
    // Said at 10:00: bed at 1:30 and up at 9 are this morning.
    assert_eq!(
        sent(json!({"kind": "night", "start": "01:30", "end": "09:00"})),
        (
            json!("night"),
            json!("2026-01-15 01:30"),
            json!("2026-01-15 09:00"),
            json!("2026-01-15")
        )
    );
    // A nap with its date, and the same through the web form's day and box.
    let nap = (
        json!("nap"),
        json!("2026-01-14 14:00"),
        json!("2026-01-14 14:40"),
        json!("2026-01-14"),
    );
    assert_eq!(
        sent(json!({"kind": "nap", "start": "14:00", "end": "2026-01-14 14:40"})),
        nap
    );
    assert_eq!(
        sent(json!({"nap": true, "start": "14:00", "end": "14:40", "day": "2026-01-14"})),
        nap
    );
    // A bare end later than now is yesterday's, as a weigh-in's time.
    assert_eq!(
        sent(json!({"kind": "nap", "start": "14:00", "end": "14:40"})),
        nap
    );
    // Every hand entry has its own id.
    let run = s.call(
        "activity_sleep_log",
        json!({"nap": false, "start": "22:00", "end": "06:00", "day": "2026-01-13"}),
        &[page(&[], None)],
    );
    assert_eq!(
        (
            &run.records_sent()[0]["source_ref"],
            &run.records_sent()[0]["kind"]
        ),
        (&json!("activity:hand:5"), &json!("night"))
    );
}

#[test]
fn a_wrong_interval_kind_or_an_overlapping_hand_entry_is_refused_and_nothing_is_sent() {
    let s = Store::new("refused");
    for (args, says) in [
        (
            json!({"kind": "night", "start": "09:00", "end": "09:00"}),
            "is not after start",
        ),
        (
            json!({"kind": "night", "start": "2026-01-15 09:00", "end": "2026-01-15 08:00"}),
            "is not after start",
        ),
        (
            json!({"kind": "night", "start": "2026-01-13 20:00", "end": "2026-01-15 07:00"}),
            "over 24 hours",
        ),
        (
            json!({"kind": "nap", "start": "2026-01-15 11:00", "end": "2026-01-15 12:00"}),
            "in the future",
        ),
        (
            json!({"kind": "siesta", "start": "14:00", "end": "14:40"}),
            "night or nap",
        ),
        (
            json!({"kind": "nap", "nap": true, "start": "14:00", "end": "14:40"}),
            "not both",
        ),
    ] {
        let run = s.call("activity_sleep_log", args.clone(), &[]);
        let (code, message) = run.refused();
        assert_eq!(code, RefusalCode::Invalid, "{args}");
        assert!(message.contains(says), "{args}: {message}");
        assert_eq!(run.calls, Vec::<Value>::new());
        assert_eq!(run.records_sent(), Vec::<Value>::new());
    }
    // A hand night that overlaps the entry, joined to a watch's, is a duplicate named by its id.
    let filed = record(
        7,
        "night",
        "2026-01-15 01:30",
        "2026-01-15 09:00",
        &[
            path("garmin", 3, "night", "2026-01-15 01:47", "2026-01-15 08:52"),
            path("hand", 2, "night", "2026-01-15 01:30", "2026-01-15 09:00"),
        ],
    );
    let twin = s.call(
        "activity_sleep_log",
        json!({"kind": "night", "start": "02:00", "end": "08:30"}),
        &[page(&[filed], None)],
    );
    let (code, message) = twin.refused();
    assert_eq!(code, RefusalCode::Duplicate);
    assert!(
        message.contains("sleep 7") && message.contains("activity_sleep_correct"),
        "{message}"
    );
    assert_eq!(twin.records_sent(), Vec::<Value>::new());
    // A watch's night alone, a hand nap over the night, or a hand night that ended before the
    // entry began are no duplicate.
    let watch = record(
        8,
        "night",
        "2026-01-15 01:47",
        "2026-01-15 08:52",
        &[path(
            "garmin",
            4,
            "night",
            "2026-01-15 01:47",
            "2026-01-15 08:52",
        )],
    );
    let nap = record(
        9,
        "nap",
        "2026-01-15 03:00",
        "2026-01-15 03:30",
        &[path(
            "hand",
            5,
            "nap",
            "2026-01-15 03:00",
            "2026-01-15 03:30",
        )],
    );
    let before = record(
        10,
        "night",
        "2026-01-14 01:00",
        "2026-01-14 08:00",
        &[path(
            "hand",
            6,
            "night",
            "2026-01-14 01:00",
            "2026-01-14 08:00",
        )],
    );
    let logged = s.call(
        "activity_sleep_log",
        json!({"kind": "night", "start": "01:30", "end": "09:00"}),
        &[page(&[watch, nap, before], None)],
    );
    assert_eq!(logged.records_sent().len(), 1);
}

#[test]
fn the_view_pages_the_layer_and_picks_last_night_by_time_not_by_id() {
    let s = Store::new("view");
    let mut garmin = path("garmin", 1, "night", "2026-01-15 01:47", "2026-01-15 08:52");
    garmin["delivered"]["score"] = json!(82);
    let mut hand = path("hand", 3, "night", "2026-01-15 01:30", "2026-01-15 09:00");
    hand["delivered"]["words"] = json!("went to bed at 1:30, got up at 9");
    let mut joined = record(
        3,
        "night",
        "2026-01-15 01:30",
        "2026-01-15 09:00",
        &[garmin, hand],
    );
    joined["value"] = json!({"kind": "night", "asleep_s": 24_000, "deep_s": 5_400,
                             "light_s": 12_600, "rem_s": 6_000, "awake_s": 1_200, "score": 82});
    joined["revision"] = json!(2);
    let nap = record(
        4,
        "nap",
        "2026-01-15 14:00",
        "2026-01-15 14:40",
        &[path(
            "hand",
            4,
            "nap",
            "2026-01-15 14:00",
            "2026-01-15 14:40",
        )],
    );
    let mut older = record(
        9,
        "night",
        "2026-01-13 23:00",
        "2026-01-14 07:00",
        &[path(
            "hand",
            9,
            "night",
            "2026-01-13 23:00",
            "2026-01-14 07:00",
        )],
    );
    older["corrected"] = json!(true);
    let yesterday_nap = record(
        11,
        "nap",
        "2026-01-14 13:00",
        "2026-01-14 13:20",
        &[path(
            "hand",
            11,
            "nap",
            "2026-01-14 13:00",
            "2026-01-14 13:20",
        )],
    );
    let run = s.call(
        "activity_sleep",
        json!({}),
        &[
            page(&[joined, nap], Some(4)),
            page(&[older, yesterday_nap], None),
        ],
    );
    assert_eq!(
        args_of(&run.calls, "data_query"),
        [
            json!({"type": "sleep", "from": "2026-01-02", "to": "2026-01-15", "limit": 500}),
            json!({"type": "sleep", "from": "2026-01-02", "to": "2026-01-15", "limit": 500,
                   "after": 4}),
        ]
    );
    let view = run.ok();
    let night = json!({
        "id": 3, "revision": 2, "kind": "night", "day": "2026-01-15",
        "start_local": "2026-01-15 01:30", "end_local": "2026-01-15 09:00", "duration_s": 27_000,
        "asleep_s": 24_000, "deep_s": 5_400, "light_s": 12_600, "rem_s": 6_000, "awake_s": 1_200,
        "score": 82, "text": "Night 01:30–09:00, 7 h 30 min",
        "detail": "Garmin + by hand · score 82", "corrected": false,
        "sources": [
            {"source": "garmin", "label": "Garmin", "start_local": "2026-01-15 01:47",
             "end_local": "2026-01-15 08:52"},
            {"source": "hand", "label": "by hand", "start_local": "2026-01-15 01:30",
             "end_local": "2026-01-15 09:00", "words": "went to bed at 1:30, got up at 9"},
        ],
    });
    assert_eq!(view["last_night"], night);
    assert_eq!(
        view["last"],
        json!({"value": 7.5, "target": null, "state": "unknown", "unit": "h",
               "note": "Jan 15 01:30–09:00 · Garmin + by hand · score 82"})
    );
    let ids = |key: &str| -> Vec<Value> {
        view[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].clone())
            .collect()
    };
    assert_eq!(ids("naps"), [json!(4)]);
    assert_eq!(ids("records"), [json!(9), json!(11), json!(3), json!(4)]);
    assert_eq!(view["count"], json!(4));
    assert_eq!(view["records"][0]["detail"], json!("by hand · corrected"));
    assert_eq!(view["records"][3]["text"], json!("Nap 14:00–14:40, 40 min"));
    assert_eq!(view["records"][0].get("score"), None);
    // No sleep: no value, no last night, nothing listed.
    let empty = s.call("activity_sleep", json!({"days": 7}), &[page(&[], None)]);
    assert_eq!(
        empty.ok()["last"],
        json!({"value": null, "target": null, "state": "unknown", "unit": "h",
               "note": "no night yet"})
    );
    assert_eq!(empty.ok()["last_night"], Value::Null);
    assert_eq!(empty.ok()["records"], json!([]));
    let wide = s.call("activity_sleep", json!({"days": 61}), &[]);
    assert_eq!(wide.refused().0, RefusalCode::Invalid);
}

/// A watch that did not sync for days: the latest night ended five days before `to`, so there
/// is no last night, and the note names the day of the last known one.
#[test]
fn a_night_of_an_earlier_day_is_not_last_night_and_the_note_names_its_day() {
    let s = Store::new("gap");
    let old = record(
        5,
        "night",
        "2026-01-09 23:52",
        "2026-01-10 08:20",
        &[path(
            "garmin",
            5,
            "night",
            "2026-01-09 23:52",
            "2026-01-10 08:20",
        )],
    );
    let run = s.call("activity_sleep", json!({}), &[page(&[old], None)]);
    let view = run.ok();

    assert_eq!(
        view["last"],
        json!({"value": null, "target": null, "state": "unknown", "unit": "h",
               "note": "no night for Jan 15 · last known Jan 10"})
    );
    assert_eq!(view["last_night"], Value::Null);
    assert_eq!(view["records"][0]["id"], json!(5));
    assert_eq!(view["count"], json!(1));
    // The same night is last night on the day it ended.
    let old = record(
        5,
        "night",
        "2026-01-09 23:52",
        "2026-01-10 08:20",
        &[path(
            "garmin",
            5,
            "night",
            "2026-01-09 23:52",
            "2026-01-10 08:20",
        )],
    );
    let then = s.call(
        "activity_sleep",
        json!({"to": "2026-01-10"}),
        &[page(&[old], None)],
    );
    assert_eq!(then.ok()["last"]["value"], json!(8.5));
    assert_eq!(then.ok()["last_night"]["id"], json!(5));
}

#[test]
fn a_correction_calls_data_correct_with_the_interval_kind_or_delete_and_the_reason() {
    let s = Store::new("correct");
    let night = record(
        3,
        "night",
        "2026-01-15 01:30",
        "2026-01-15 09:00",
        &[path(
            "hand",
            3,
            "night",
            "2026-01-15 01:30",
            "2026-01-15 09:00",
        )],
    );
    let mut after = record(
        3,
        "night",
        "2026-01-14 23:50",
        "2026-01-15 09:30",
        &[path(
            "hand",
            3,
            "night",
            "2026-01-15 01:30",
            "2026-01-15 09:00",
        )],
    );
    after["revision"] = json!(3);
    after["corrected"] = json!(true);
    let corrected = answer("data_correct", &after);
    // Bare times are read against the record's own dates: the end on its end date, the start
    // the evening before when later than the end.
    let run = s.call(
        "activity_sleep_correct",
        json!({"id": 3, "revision": 2, "start": "23:50", "end": "09:30",
               "reason": "went to bed earlier"}),
        &[page(std::slice::from_ref(&night), None), corrected.clone()],
    );
    assert_eq!(
        args_of(&run.calls, "data_query"),
        [json!({"type": "sleep", "ids": [3], "limit": 1})]
    );
    assert_eq!(
        args_of(&run.calls, "data_correct"),
        [
            json!({"type": "sleep", "id": 3, "revision": 2, "reason": "went to bed earlier",
                "start": "2026-01-14T23:50:00+02:00", "start_local": "2026-01-14 23:50",
                "end": "2026-01-15T09:30:00+02:00", "end_local": "2026-01-15 09:30"})
        ]
    );
    let sleep = &run.ok()["sleep"];
    assert_eq!(
        (
            &sleep["id"],
            &sleep["revision"],
            &sleep["corrected"],
            &sleep["deleted"]
        ),
        (&json!(3), &json!(3), &json!(true), &json!(false))
    );
    assert_eq!(sleep["detail"], json!("by hand · corrected"));
    // A dated time or the kind alone asks nothing first.
    let run = s.call(
        "activity_sleep_correct",
        json!({"id": "3", "kind": "nap", "end": "2026-01-15 09:10", "reason": "a nap"}),
        std::slice::from_ref(&corrected),
    );
    assert_eq!(
        args_of(&run.calls, "data_correct"),
        [
            json!({"type": "sleep", "id": 3, "reason": "a nap", "kind": "nap",
                "end": "2026-01-15T09:10:00+02:00", "end_local": "2026-01-15 09:10"})
        ]
    );
    assert_eq!(args_of(&run.calls, "data_query"), Vec::<Value>::new());
    let mut gone = night.clone();
    gone["deleted"] = json!(true);
    let run = s.call(
        "activity_sleep_correct",
        json!({"id": 3, "delete": true, "reason": "logged twice"}),
        &[answer("data_correct", &gone)],
    );
    assert_eq!(
        args_of(&run.calls, "data_correct"),
        [json!({"type": "sleep", "id": 3, "delete": true, "reason": "logged twice"})]
    );
    assert_eq!(run.ok()["sleep"]["deleted"], json!(true));
    // The refusal of data_correct is the tool's, in one line.
    let stale = s.call(
        "activity_sleep_correct",
        json!({"id": 3, "revision": 1, "kind": "nap", "reason": "a nap"}),
        &[
            json!({"type": "result", "tool": "data_correct", "ok": false,
                 "refusal": {"code": "invalid", "message": "data_correct: revision 1 is stale"}}),
        ],
    );
    assert_eq!(
        stale.refused(),
        (RefusalCode::Invalid, "data_correct: revision 1 is stale")
    );
    // No reason, nothing to change, delete with a change, a wrong kind: refused, nothing called.
    for args in [
        json!({"id": 3, "kind": "nap", "reason": " "}),
        json!({"id": 3, "reason": "why"}),
        json!({"id": 3, "delete": true, "kind": "nap", "reason": "why"}),
        json!({"id": 3, "kind": "siesta", "reason": "why"}),
        json!({"id": 0, "kind": "nap", "reason": "why"}),
    ] {
        let run = s.call("activity_sleep_correct", args.clone(), &[]);
        assert_eq!(run.refused().0, RefusalCode::Invalid, "{args}");
        assert_eq!(run.calls, Vec::<Value>::new());
    }
}
