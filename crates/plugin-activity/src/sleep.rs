//! Sleep (ADR-0167 sections 2, 4.2 and 10): the owner's nights and naps, kept by the core's data
//! layer, which joins a night's paths (a watch's record, the owner's entry by hand) and shows the
//! owner's interval with the watch's measures. This program reaches the layer only through the
//! host:
//!
//! - `activity_sleep_log` sends the owner's entry as one `data.sleep` record `activity:hand:<id>`
//!   with the owner's words, after asking `data_query` for a hand entry of the same kind that
//!   overlaps it; whether it joins a watch's night is the layer's rule, not this one's;
//! - `activity_sleep_correct` calls `data_correct`;
//! - `activity_sleep` reads with `data_query`: last night is the latest night by its end.
//!
//! Sleep is not a kind: it has no day's sum and no place in the week's matrix; its only goal is
//! the calendar's optional minimum `sleep_goal_hours` (`crate::days`, ADR-0187).

use std::collections::BTreeMap;

use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use paseka_contracts::generated::c12::{DataRecord, EventOut, RefusalCode};

use crate::layer::{CORRECT, HAND, QUERY, given, source_label};
use crate::tools::{Calls, Ctx, Done, Fail, internal, invalid, not_found};
use crate::{amount, layer, time};

/// The kinds of sleep: a night and a nap are never one record.
pub const KINDS: [&str; 2] = ["night", "nap"];
/// The days `activity_sleep` shows by default.
pub const DEFAULT_DAYS: i64 = 14;
/// The most days `activity_sleep` shows.
pub const MAX_DAYS: i64 = 60;
/// The longest sleep, seconds.
const MAX_SECONDS: i64 = 86_400;
/// The measures a record shows when a watch gave them.
const MEASURES: [&str; 6] = ["asleep_s", "deep_s", "light_s", "rem_s", "awake_s", "score"];
/// The `source_ref` prefix of this program's entries by hand.
const HAND_REF: &str = "activity:hand:";

/// The arguments of `activity_sleep_log`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogArgs {
    /// `night` or `nap`.
    #[serde(default)]
    kind: Option<String>,
    /// The web form's box: a nap when set, else a night; instead of `kind`.
    #[serde(default)]
    nap: Option<bool>,
    /// Bed, or the nap's start: local `HH:MM` or `YYYY-MM-DD HH:MM`.
    start: String,
    /// Waking: local `HH:MM` or `YYYY-MM-DD HH:MM`, never in the future.
    end: String,
    /// The web form's date `YYYY-MM-DD` of a bare `end`.
    #[serde(default)]
    day: Option<String>,
    /// The owner's words verbatim, when said.
    #[serde(default)]
    words: Option<String>,
}

/// The arguments of `activity_sleep_correct`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrectArgs {
    /// The sleep: the layer's record id.
    id: Value,
    /// Why.
    reason: String,
    /// The revision the owner saw.
    #[serde(default)]
    revision: Option<u64>,
    /// The right start, local `HH:MM` or `YYYY-MM-DD HH:MM`.
    #[serde(default)]
    start: Option<String>,
    /// The right end, local `HH:MM` of the record's end date or `YYYY-MM-DD HH:MM`.
    #[serde(default)]
    end: Option<String>,
    /// The right kind.
    #[serde(default)]
    kind: Option<String>,
    /// Delete it.
    #[serde(default)]
    delete: bool,
}

/// The arguments of `activity_sleep`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportArgs {
    /// The last day shown, today by default.
    #[serde(default)]
    to: Option<String>,
    /// How many days up to `to`: 1 to 60, 14 by default.
    #[serde(default)]
    days: Option<i64>,
}

/// One live path of a sleep as the layer delivered it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Path {
    source: String,
    source_ref: String,
    source_type: Option<String>,
    start_local: String,
    end_local: String,
    words: Option<String>,
}

/// A live sleep as the layer shows it.
#[derive(Debug, Clone, PartialEq)]
struct Slept {
    id: u64,
    revision: u64,
    kind: String,
    start: i64,
    end: i64,
    start_local: String,
    end_local: String,
    day: String,
    measures: Map<String, Value>,
    corrected: bool,
    paths: Vec<Path>,
}

/// The sleep of the layer's record `r`.
fn slept_of(r: &DataRecord) -> Result<Slept, Fail> {
    let bad = |what: &str| internal(format!("{QUERY}: sleep record {}: {what}", r.id));
    let text = |value: &Map<String, Value>, key: &str| {
        value.get(key).and_then(Value::as_str).map(str::to_owned)
    };
    let mut paths = Vec::new();
    for s in r.sources.iter().filter(|s| !s.removed) {
        let d = &s.delivered;
        paths.push(Path {
            source: s.source.clone(),
            source_ref: s.source_ref.clone(),
            source_type: text(d, "source_type"),
            start_local: text(d, "start_local").ok_or_else(|| bad("a path has no start_local"))?,
            end_local: text(d, "end_local").ok_or_else(|| bad("a path has no end_local"))?,
            words: text(d, "words"),
        });
    }
    let instant = |at: Option<&str>, key: &str| {
        at.and_then(time::instant)
            .ok_or_else(|| bad(&format!("{key} is not RFC 3339")))
    };
    let local = |at: Option<&String>, key: &str| {
        at.cloned().ok_or_else(|| bad(&format!("it has no {key}")))
    };
    Ok(Slept {
        id: r.id,
        revision: r.revision,
        kind: r
            .value
            .get("kind")
            .and_then(Value::as_str)
            .filter(|k| KINDS.contains(k))
            .ok_or_else(|| bad("kind is not night or nap"))?
            .to_owned(),
        start: instant(r.start.as_deref(), "start")?,
        end: instant(r.end.as_deref(), "end")?,
        start_local: local(r.start_local.as_ref(), "start_local")?,
        end_local: local(r.end_local.as_ref(), "end_local")?,
        day: r.day.clone(),
        measures: MEASURES
            .iter()
            .filter_map(|k| r.value.get(*k).map(|v| ((*k).to_owned(), v.clone())))
            .collect(),
        corrected: r.corrected,
        paths,
    })
}

/// The live sleeps of the days `from..=to` from the layer, by start.
fn between(host: &mut Calls<'_>, from: &str, to: &str) -> Result<Vec<Slept>, Fail> {
    let mut out = layer::between(host, "sleep", from, to)?
        .iter()
        .map(slept_of)
        .collect::<Result<Vec<_>, _>>()?;
    out.sort_by_key(|s| (s.start, s.id));
    Ok(out)
}

/// A night as the calendar's days read it (ADR-0187).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Night {
    /// Its logical day, the day it ended.
    pub day: String,
    /// From bed to waking, seconds.
    pub seconds: i64,
    /// Bed, local `YYYY-MM-DD HH:MM`.
    pub start_local: String,
    /// Waking, local `YYYY-MM-DD HH:MM`.
    pub end_local: String,
}

/// The night of each day of `from..=to` that has one, by day: the latest live night by its end
/// whose day it is, as `activity_sleep` picks last night; naps are not nights.
///
/// # Errors
/// The refusal of `data_query`, a record that is not a sleep.
pub fn nights(host: &mut Calls<'_>, from: &str, to: &str) -> Result<Vec<Night>, Fail> {
    let all = between(host, from, to)?;
    let mut last: BTreeMap<&str, &Slept> = BTreeMap::new();
    for s in all.iter().filter(|s| s.kind == "night") {
        let slot = last.entry(s.day.as_str()).or_insert(s);
        if (s.end, s.id) > (slot.end, slot.id) {
            *slot = s;
        }
    }
    Ok(last
        .into_values()
        .map(|s| Night {
            day: s.day.clone(),
            seconds: s.end - s.start,
            start_local: s.start_local.clone(),
            end_local: s.end_local.clone(),
        })
        .collect())
}

// ---------------------------------------------------------------------------------------------
// By hand

/// One of [`KINDS`].
fn checked_kind(kind: &str) -> Result<&'static str, Fail> {
    KINDS
        .iter()
        .find(|k| **k == kind)
        .copied()
        .ok_or_else(|| invalid(format!("kind {kind:?} is night or nap")))
}

/// The kind of an entry: `kind`, else the form's `nap` box.
fn kind_of(kind: Option<&String>, nap: Option<bool>) -> Result<&'static str, Fail> {
    match (given(kind), nap) {
        (Some(_), Some(_)) => Err(invalid("kind or nap, not both")),
        (Some(kind), None) => checked_kind(kind),
        (None, Some(true)) => Ok("nap"),
        (None, Some(false)) => Ok("night"),
        (None, None) => Err(invalid("kind is night or nap")),
    }
}

/// Whether a local time names its date.
fn dated(text: &str) -> bool {
    text.contains([' ', 'T'])
}

/// When a sleep ended: `end`, on `date` when it is a bare `HH:MM`; never in the future.
fn end_of(ctx: &Ctx, end: &str, date: Option<&str>) -> Result<time::When, Fail> {
    let full = match date {
        Some(date) if !dated(end) => format!("{date} {end}"),
        _ => end.to_owned(),
    };
    time::when(Some(&full), ctx.now, ctx.offset, ctx.day_start)
        .map_err(|e| invalid(format!("end: {e}")))
}

/// Local seconds of `start`: a `YYYY-MM-DD HH:MM` as is; a bare `HH:MM` on the date of the local
/// end `end_local`, or on the day before when it is later than the end's time.
fn start_of(start: &str, end_local: Option<i64>) -> Result<i64, Fail> {
    let malformed = || invalid(format!("start {start:?} is not HH:MM or YYYY-MM-DD HH:MM"));
    if dated(start) {
        return time::parse_local(&start.replacen('T', " ", 1)).ok_or_else(malformed);
    }
    let secs = time::parse_hhmm(start).ok_or_else(malformed)?;
    let end_local = end_local.ok_or_else(|| internal("a bare start is read against its end"))?;
    let on = end_local.div_euclid(MAX_SECONDS) * MAX_SECONDS + secs;
    Ok(if on > end_local { on - MAX_SECONDS } else { on })
}

/// The interval of an entry by hand, Unix seconds and local text.
struct Span {
    start: i64,
    end: i64,
    start_local: String,
    end_local: String,
}

/// The interval of `start` and `end` (on the form's `date`), with end after start within 24
/// hours and never in the future.
fn span_of(ctx: &Ctx, start: &str, end: &str, date: Option<&str>) -> Result<Span, Fail> {
    let end = end_of(ctx, end.trim(), date)?;
    let end_local = time::parse_local(&end.local).ok_or_else(|| internal("a local end"))?;
    let start = start_of(start.trim(), Some(end_local))? - ctx.offset;
    let start_local = time::local_at(start, ctx.offset);
    if end.at <= start {
        return Err(invalid(format!(
            "end {} is not after start {start_local}",
            end.local
        )));
    }
    if end.at - start > MAX_SECONDS {
        return Err(invalid(format!(
            "from {start_local} to {} is over 24 hours",
            end.local
        )));
    }
    Ok(Span {
        start,
        end: end.at,
        start_local,
        end_local: end.local,
    })
}

/// `activity_sleep_log`: one night or nap by hand, sent to the layer as a `data.sleep` record;
/// the layer files it after this run, so the answer is the entry sent, without a record id.
///
/// # Errors
/// An unknown kind, a malformed time, an end in the future, not after the start or over 24 hours
/// after it, a hand entry of the kind that overlaps it, the refusal of `data_query`.
pub fn log(
    conn: &mut Connection,
    ctx: &Ctx,
    host: &mut Calls<'_>,
    args: &LogArgs,
) -> Result<Done, Fail> {
    let kind = kind_of(args.kind.as_ref(), args.nap)?;
    let span = span_of(ctx, &args.start, &args.end, given(args.day.as_ref()))?;
    let day = span.end_local.get(..10).unwrap_or_default().to_owned();
    let words = layer::words_of(args.words.as_ref());
    let date = time::parse_date(&day).ok_or_else(|| internal("a local date"))?;
    let near = between(host, &time::date(date - 1), &time::date(date + 1))?;
    let twin = near.iter().find(|s| {
        s.kind == kind
            && s.start < span.end
            && span.start < s.end
            && s.paths.iter().any(|p| p.source_ref.starts_with(HAND_REF))
    });
    if let Some(s) = twin {
        return Err(Fail {
            code: RefusalCode::Duplicate,
            message: format!(
                "a {kind} by hand overlapping it is logged already (sleep {}); \
                 correct that one with activity_sleep_correct",
                s.id
            ),
        });
    }
    let id = layer::next_hand(conn)?;
    let source_ref = format!("{HAND_REF}{id}");
    let mut record = json!({
        "source_ref": source_ref,
        "kind": kind,
        "start": time::rfc3339(span.start, ctx.offset),
        "start_local": span.start_local,
        "end": time::rfc3339(span.end, ctx.offset),
        "end_local": span.end_local,
        "day": day,
    });
    if let Some(words) = &words {
        record["words"] = json!(words);
    }
    let sent = Slept {
        id: 0,
        revision: 0,
        kind: kind.to_owned(),
        start: span.start,
        end: span.end,
        start_local: span.start_local.clone(),
        end_local: span.end_local.clone(),
        day,
        measures: Map::new(),
        corrected: false,
        paths: vec![Path {
            source: HAND.to_owned(),
            source_ref,
            source_type: None,
            start_local: span.start_local,
            end_local: span.end_local,
            words,
        }],
    };
    let mut logged = sleep_json(&sent, ctx);
    logged["id"] = Value::Null;
    logged["revision"] = Value::Null;
    let mut payload = Map::new();
    payload.insert("records".to_owned(), json!([record]));
    Ok(Done {
        result: json!({
            "logged": logged,
            "note": ctx.word("sleep.logged", "The sleep is logged."),
        }),
        events: vec![EventOut {
            name: "data.sleep".to_owned(),
            day: None,
            payload,
        }],
    })
}

/// `activity_sleep_correct`: the right start, end or kind of a sleep, or its deletion, with the
/// reason, by the host's `data_correct`; a bare time is read against the record's own dates. The
/// layer keeps the previous version and no later record overrides the owner's interval.
///
/// # Errors
/// No reason, no id, nothing to change, a malformed time or kind, an end in the future, the
/// refusals of `data_query` and `data_correct`.
pub fn correct(ctx: &Ctx, host: &mut Calls<'_>, args: &CorrectArgs) -> Result<Done, Fail> {
    let reason = args.reason.trim();
    if reason.is_empty() {
        return Err(invalid("a correction gives its reason"));
    }
    let id = layer::record_id(&args.id, "a sleep")?;
    let (start, end, kind) = (
        given(args.start.as_ref()),
        given(args.end.as_ref()),
        given(args.kind.as_ref()),
    );
    let mut change = json!({"type": "sleep", "id": id, "reason": reason});
    if let Some(revision) = args.revision {
        change["revision"] = json!(revision);
    }
    if args.delete {
        if start.or(end).or(kind).is_some() {
            return Err(invalid("delete goes alone, with its reason"));
        }
        change["delete"] = json!(true);
    } else if start.or(end).or(kind).is_none() {
        return Err(invalid("a correction names start, end, kind or delete"));
    }
    if let Some(kind) = kind {
        change["kind"] = json!(checked_kind(kind)?);
    }
    let bare = |t: Option<&str>| t.is_some_and(|t| !dated(t));
    let current = if bare(start) || bare(end) {
        let r =
            layer::by_id(host, "sleep", id)?.ok_or_else(|| not_found(format!("no sleep {id}")))?;
        Some(slept_of(&r)?)
    } else {
        None
    };
    let mut end_local = current
        .as_ref()
        .and_then(|c| time::parse_local(&c.end_local));
    if let Some(end) = end {
        let date = current.as_ref().and_then(|c| c.end_local.get(..10));
        let w = end_of(ctx, end, date)?;
        change["end"] = json!(time::rfc3339(w.at, ctx.offset));
        end_local = time::parse_local(&w.local);
        change["end_local"] = json!(w.local);
    }
    if let Some(start) = start {
        let at = start_of(start, end_local)? - ctx.offset;
        change["start"] = json!(time::rfc3339(at, ctx.offset));
        change["start_local"] = json!(time::local_at(at, ctx.offset));
    }
    let record: DataRecord = serde_json::from_value(host(CORRECT, change)?)
        .map_err(|e| internal(format!("{CORRECT}: {e}")))?;
    let mut sleep = sleep_json(&slept_of(&record)?, ctx);
    sleep["deleted"] = json!(record.deleted);
    Ok(Done::only(json!({"sleep": sleep})))
}

// ---------------------------------------------------------------------------------------------
// The view

/// `01:30–09:00` of a local interval.
fn interval_text(start_local: &str, end_local: &str) -> String {
    format!(
        "{}–{}",
        start_local.get(11..16).unwrap_or_default(),
        end_local.get(11..16).unwrap_or_default()
    )
}

/// A duration as the owner reads it: `7 h 30 min`, `40 min`.
fn duration_text(seconds: i64, ctx: &Ctx) -> String {
    let minutes = seconds / 60;
    let (h, m) = (minutes / 60, minutes % 60);
    let (hw, mw) = (ctx.word("sleep.h", "h"), ctx.word("sleep.min", "min"));
    match (h, m) {
        (0, m) => format!("{m} {mw}"),
        (h, 0) => format!("{h} {hw}"),
        (h, m) => format!("{h} {hw} {m} {mw}"),
    }
}

/// A path as the tools answer it: its label, its own interval and the owner's words.
fn path_json(p: &Path, ctx: &Ctx) -> Value {
    let mut out = json!({
        "source": p.source,
        "label": source_label(&p.source, p.source_type.as_deref(), ctx),
        "start_local": p.start_local,
        "end_local": p.end_local,
    });
    if let Some(words) = &p.words {
        out["words"] = json!(words);
    }
    out
}

/// The sources, the score and the correction of a sleep in one line: `by hand + Garmin · score 82`.
fn detail_of(s: &Slept, ctx: &Ctx) -> String {
    let mut parts = vec![
        s.paths
            .iter()
            .map(|p| source_label(&p.source, p.source_type.as_deref(), ctx))
            .collect::<Vec<_>>()
            .join(" + "),
    ];
    if let Some(score) = s.measures.get("score") {
        parts.push(format!("{} {score}", ctx.word("sleep.score", "score")));
    }
    if s.corrected {
        parts.push(ctx.word("corrected", "corrected").to_owned());
    }
    parts.join(" · ")
}

/// A sleep as the tools answer it, with its measures when a watch gave them and every live path.
fn sleep_json(s: &Slept, ctx: &Ctx) -> Value {
    let duration = s.end - s.start;
    let kind = if s.kind == "nap" {
        ctx.word("sleep.nap", "Nap")
    } else {
        ctx.word("sleep.night", "Night")
    };
    let mut out = json!({
        "id": s.id,
        "revision": s.revision,
        "kind": s.kind,
        "day": s.day,
        "start_local": s.start_local,
        "end_local": s.end_local,
        "duration_s": duration,
        "text": format!(
            "{kind} {}, {}",
            interval_text(&s.start_local, &s.end_local),
            duration_text(duration, ctx)
        ),
        "detail": detail_of(s, ctx),
        "corrected": s.corrected,
        "sources": s.paths.iter().map(|p| path_json(p, ctx)).collect::<Vec<_>>(),
    });
    for (key, value) in &s.measures {
        out[key] = value.clone();
    }
    out
}

/// Last night as a C12 `Stat`: its hours to a tenth, with its date, interval and sources. With
/// no night that ended on `to`, no value, and the note names the day of `known`, the latest
/// night before it.
fn last_stat(night: Option<&Slept>, known: Option<&Slept>, to: i64, ctx: &Ctx) -> Value {
    let unit = ctx.word("sleep.h", "h");
    let Some(n) = night else {
        let note = match known.and_then(|k| time::parse_date(&k.day)) {
            Some(day) => format!(
                "{} {} · {} {}",
                ctx.word("sleep.none_for", "no night for"),
                ctx.day_month(to),
                ctx.word("sleep.last_known", "last known"),
                ctx.day_month(day)
            ),
            None => ctx.word("sleep.none", "no night yet").to_owned(),
        };
        return json!({"value": null, "target": null, "state": "unknown", "unit": unit,
                      "note": note});
    };
    let tenths = (n.end - n.start + 180) / 360;
    let day = time::parse_date(&n.day).map_or_else(String::new, |d| ctx.day_month(d));
    json!({
        "value": amount::number(tenths * 100),
        "target": null,
        "state": "unknown",
        "unit": unit,
        "note": format!(
            "{day} {} · {}",
            interval_text(&n.start_local, &n.end_local),
            detail_of(n, ctx)
        ),
    })
}

/// `activity_sleep`: last night (the latest live night by its end whose day is `to`; none when
/// the period's latest night ended earlier, whose day `last`'s note then names) as a C12 `Stat`
/// (`last`) and as a record (`last_night`), the naps of `to`, and the period's nights and naps
/// oldest first.
///
/// # Errors
/// A malformed day or number of days; the refusal of `data_query`.
pub fn report(ctx: &Ctx, host: &mut Calls<'_>, args: &ReportArgs) -> Result<Value, Fail> {
    let to = ctx.day_or_today(args.to.as_deref())?;
    let days = args.days.unwrap_or(DEFAULT_DAYS);
    if !(1..=MAX_DAYS).contains(&days) {
        return Err(invalid(format!("days is 1 to {MAX_DAYS}")));
    }
    let (from_text, to_text) = (time::date(to - days + 1), time::date(to));
    let all = between(host, &from_text, &to_text)?;
    let known = all
        .iter()
        .filter(|s| s.kind == "night")
        .max_by_key(|s| (s.end, s.id));
    // A night that ended on an earlier day is not last night: a watch that did not sync for
    // days must not show an old night as the last one.
    let last = all
        .iter()
        .filter(|s| s.kind == "night" && s.day == to_text)
        .max_by_key(|s| (s.end, s.id));
    let naps: Vec<Value> = all
        .iter()
        .filter(|s| s.kind == "nap" && s.day == to_text)
        .map(|s| sleep_json(s, ctx))
        .collect();
    let records: Vec<Value> = all.iter().map(|s| sleep_json(s, ctx)).collect();
    Ok(json!({
        "from": from_text,
        "to": to_text,
        "last": last_stat(last, known, to, ctx),
        "last_night": last.map_or(Value::Null, |s| sleep_json(s, ctx)),
        "naps": naps,
        "records": records,
        "count": all.len(),
    }))
}
