//! Weigh-ins (ADR-0165, ADR-0167 section 10): the owner's body weight, kept by the core's data
//! layer, which joins a weigh-in's paths (a scale's record, the owner's entry by hand), chooses
//! what it shows and keeps its revisions. This program reaches the layer only through the host:
//!
//! - `activity_weight_log` sends the owner's entry as one `data.weight` record
//!   `activity:hand:<id>` with the owner's words, after asking `data_query` for the same weight by
//!   hand within the hour; whether it joins a scale's weigh-in is the layer's rule, not this one's;
//! - `activity_weight_correct` calls `data_correct`;
//! - `activity_weight` reads with `data_query`: the day's weight is the day's last record by time.
//!
//! A weigh-in is not a kind: it has no day's sum and no place in the week's matrix; its only goal
//! is the calendar's optional ceiling `weight_goal_kg` (`crate::days`, ADR-0187).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use paseka_contracts::generated::c12::{DataRecord, EventOut, RefusalCode};

use crate::layer::{CORRECT, HAND, QUERY, given, source_label};
use crate::tools::{Calls, Ctx, Done, Fail, internal, invalid, not_found};
use crate::{amount, layer, time};

/// How near in time the same weight by hand is a duplicate.
pub const DUPLICATE_SECONDS: i64 = 3_600;
/// The days `activity_weight` shows by default.
pub const DEFAULT_DAYS: i64 = 90;
/// The most days `activity_weight` shows.
pub const MAX_DAYS: i64 = 366;
/// The lightest and heaviest weight taken, grams.
const MIN_GRAMS: i64 = 1_000;
const MAX_GRAMS: i64 = 500_000;
/// The most weigh-ins `activity_weight` lists.
const MAX_LISTED: usize = 60;
/// The days the change in `last` looks back.
const CHANGE_DAYS: i64 = 30;
/// The first day a read of the whole history starts from.
const EPOCH: &str = "1970-01-01";

/// One live path of a weigh-in as the layer delivered it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Path {
    source: String,
    grams: i64,
    at: i64,
    local_at: String,
    source_type: Option<String>,
    words: Option<String>,
}

/// A live weigh-in as the layer shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Weigh {
    id: u64,
    revision: u64,
    grams: i64,
    at: i64,
    local_at: String,
    day: String,
    fixed: bool,
    paths: Vec<Path>,
}

/// The weigh-in of the layer's record `r`.
fn weigh_of(r: &DataRecord) -> Result<Weigh, Fail> {
    let bad = |what: &str| internal(format!("{QUERY}: weight record {}: {what}", r.id));
    let grams = |value: &Map<String, Value>| {
        value
            .get("weight_g")
            .and_then(Value::as_i64)
            .ok_or_else(|| bad("weight_g is not whole grams"))
    };
    let text = |value: &Map<String, Value>, key: &str| {
        value.get(key).and_then(Value::as_str).map(str::to_owned)
    };
    let mut paths = Vec::new();
    for s in r.sources.iter().filter(|s| !s.removed) {
        let d = &s.delivered;
        paths.push(Path {
            source: s.source.clone(),
            grams: grams(d)?,
            at: text(d, "at")
                .as_deref()
                .and_then(time::instant)
                .ok_or_else(|| bad("a path's at is not RFC 3339"))?,
            local_at: text(d, "at_local").ok_or_else(|| bad("a path has no at_local"))?,
            source_type: text(d, "source_type"),
            words: text(d, "words"),
        });
    }
    Ok(Weigh {
        id: r.id,
        revision: r.revision,
        grams: grams(&r.value)?,
        at: r
            .at
            .as_deref()
            .and_then(time::instant)
            .ok_or_else(|| bad("at is not RFC 3339"))?,
        local_at: r
            .at_local
            .clone()
            .ok_or_else(|| bad("it has no at_local"))?,
        day: r.day.clone(),
        fixed: r.corrected,
        paths,
    })
}

/// The live weigh-ins of the days `from..=to` from the layer, paged with `next`, by time.
fn between(host: &mut Calls<'_>, from: &str, to: &str) -> Result<Vec<Weigh>, Fail> {
    let mut out = layer::between(host, "weight", from, to)?
        .iter()
        .map(weigh_of)
        .collect::<Result<Vec<_>, _>>()?;
    out.sort_by_key(|w| (w.at, w.id));
    Ok(out)
}

/// The weight of each day of `from..=to` that has a weigh-in, by day, as `(day, grams)`: the
/// day's last live weigh-in by time, as `activity_weight`'s day series picks it.
///
/// # Errors
/// The refusal of `data_query`, a record that is not a weigh-in.
pub fn by_day(host: &mut Calls<'_>, from: &str, to: &str) -> Result<Vec<(String, i64)>, Fail> {
    let mut last: BTreeMap<String, i64> = BTreeMap::new();
    for w in between(host, from, to)? {
        last.insert(w.day, w.grams);
    }
    Ok(last.into_iter().collect())
}

/// The live weigh-in `id` from the layer.
fn by_id(host: &mut Calls<'_>, id: u64) -> Result<Weigh, Fail> {
    layer::by_id(host, "weight", id)?
        .map(|r| weigh_of(&r))
        .transpose()?
        .ok_or_else(|| not_found(format!("no weigh-in {id}")))
}

// ---------------------------------------------------------------------------------------------
// By hand

fn chat_origin() -> String {
    "chat".to_owned()
}

/// The arguments of `activity_weight_log`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogArgs {
    /// The weight in kg as the owner said it: decimal text or a number.
    weight_kg: Value,
    /// Local `HH:MM` or `YYYY-MM-DD HH:MM`; now by default.
    #[serde(default)]
    at: Option<String>,
    /// The web form's logical day `YYYY-MM-DD` (with `time`), instead of `at`.
    #[serde(default)]
    day: Option<String>,
    /// The web form's local `HH:MM` (with `day`), instead of `at`.
    #[serde(default)]
    time: Option<String>,
    /// The owner's words verbatim, when said.
    #[serde(default)]
    words: Option<String>,
    /// `chat` (default) or `web`.
    #[serde(default = "chat_origin")]
    origin: String,
    /// Log even when the same weight was logged by hand within the hour.
    #[serde(default)]
    force: bool,
}

/// The arguments of `activity_weight_correct`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrectArgs {
    /// The weigh-in: the layer's record id.
    id: Value,
    /// Why.
    reason: String,
    /// Delete it.
    #[serde(default)]
    delete: bool,
    /// The right weight in kg.
    #[serde(default)]
    weight_kg: Option<Value>,
    /// The right local time `HH:MM` or `YYYY-MM-DD HH:MM`.
    #[serde(default)]
    at: Option<String>,
}

/// The arguments of `activity_weight`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportArgs {
    /// The last day shown, today by default.
    #[serde(default)]
    to: Option<String>,
    /// How many days up to `to`: 7 to 366, 90 by default.
    #[serde(default)]
    days: Option<i64>,
}

/// Grams of the owner's kg.
fn grams_of(value: &Value) -> Result<i64, Fail> {
    let grams = amount::parse_value(value).map_err(|e| invalid(format!("weight_kg: {e}")))?;
    if !(MIN_GRAMS..=MAX_GRAMS).contains(&grams) {
        return Err(invalid(format!(
            "weight_kg {} is not a body weight in kg (1 to 500)",
            amount::exact(grams)
        )));
    }
    Ok(grams)
}

/// When a hand entry was: `at`, else the form's `day` and `time` (a time before `day_start`
/// belongs to the next calendar date of that logical day; a past day without a time is its noon),
/// else now.
fn when_of(ctx: &Ctx, args: &LogArgs) -> Result<time::When, Fail> {
    let at = match (
        given(args.at.as_ref()),
        given(args.day.as_ref()),
        given(args.time.as_ref()),
    ) {
        (Some(at), _, _) => Some(at.to_owned()),
        (None, None, None) => None,
        (None, day, clock) => {
            let day = ctx.day_or_today(day)?;
            match clock {
                Some(t) => {
                    let secs = time::parse_hhmm(t)
                        .ok_or_else(|| invalid(format!("time {t:?} is not HH:MM")))?;
                    let date = if secs < ctx.day_start { day + 1 } else { day };
                    Some(format!("{} {t}", time::date(date)))
                }
                None if day == ctx.today() => None,
                None => Some(format!("{} 12:00", time::date(day))),
            }
        }
    };
    time::when(at.as_deref(), ctx.now, ctx.offset, ctx.day_start).map_err(invalid)
}

/// `activity_weight_log`: one weigh-in by hand, sent to the layer as a `data.weight` record; the
/// layer files it after this run, so the answer is the entry sent, without a record id.
///
/// # Errors
/// A weight that is not a body weight in kg, a time in the future, a duplicate within the hour,
/// the refusal of `data_query`.
pub fn log(
    conn: &mut Connection,
    ctx: &Ctx,
    host: &mut Calls<'_>,
    args: &LogArgs,
) -> Result<Done, Fail> {
    if !crate::entry::ORIGINS.contains(&args.origin.as_str()) {
        return Err(invalid(format!("origin {:?} is chat or web", args.origin)));
    }
    let grams = grams_of(&args.weight_kg)?;
    let when = when_of(ctx, args)?;
    let words = layer::words_of(args.words.as_ref());
    if !args.force {
        let day = time::parse_date(&when.day).ok_or_else(|| internal("a logical day"))?;
        let near = between(host, &time::date(day - 1), &time::date(day + 1))?;
        let twin = near.iter().find(|w| {
            w.paths.iter().any(|p| {
                p.source == HAND && p.grams == grams && (p.at - when.at).abs() <= DUPLICATE_SECONDS
            })
        });
        if let Some(w) = twin {
            return Err(Fail {
                code: RefusalCode::Duplicate,
                message: format!(
                    "the same weight was logged by hand within the hour (weigh-in {}); \
                     set force only when the owner says it is another weigh-in",
                    w.id
                ),
            });
        }
    }
    let id = layer::next_hand(conn)?;
    let mut record = json!({
        "source_ref": format!("activity:{HAND}:{id}"),
        "at": time::rfc3339(when.at, ctx.offset),
        "at_local": when.local,
        "day": when.local.get(..10).unwrap_or_default(),
        "weight_g": grams,
        "source_type": args.origin,
    });
    if let Some(words) = &words {
        record["words"] = json!(words);
    }
    let path = Path {
        source: HAND.to_owned(),
        grams,
        at: when.at,
        local_at: when.local.clone(),
        source_type: Some(args.origin.clone()),
        words,
    };
    let source = path_json(&path, ctx);
    let label = path_label(&path, ctx);
    let logged = json!({
        "id": null,
        "day": when.day,
        "local_at": when.local,
        "weight_kg": amount::number(grams),
        "text": kg_text(grams, ctx),
        "detail": label,
        "sources": [source],
        "fixed": false,
        "revision": null,
    });
    let mut payload = Map::new();
    payload.insert("records".to_owned(), json!([record]));
    Ok(Done {
        result: json!({
            "logged": logged,
            "note": ctx.word("weight.logged", "The weight is logged."),
        }),
        events: vec![EventOut {
            name: "data.weight".to_owned(),
            day: None,
            payload,
        }],
    })
}

/// `activity_weight_correct`: the right weight or time of a weigh-in, or its deletion, with the
/// reason, by the host's `data_correct`; the layer keeps the previous version and no later
/// record overrides the owner's value.
///
/// # Errors
/// No reason, no id, nothing to change, the refusals of the checks and of `data_correct`.
pub fn correct(ctx: &Ctx, host: &mut Calls<'_>, args: &CorrectArgs) -> Result<Done, Fail> {
    let reason = args.reason.trim();
    if reason.is_empty() {
        return Err(invalid("a correction gives its reason"));
    }
    let id = layer::record_id(&args.id, "a weigh-in")?;
    if args.delete {
        host(
            CORRECT,
            json!({"type": "weight", "id": id, "delete": true, "reason": reason}),
        )?;
        return Ok(Done::only(json!({"deleted": id})));
    }
    let grams = args.weight_kg.as_ref().map(grams_of).transpose()?;
    let mut change = json!({"type": "weight", "id": id, "reason": reason});
    if let Some(at) = given(args.at.as_ref()) {
        // A bare `HH:MM` is a time of the weigh-in's own date, not of today.
        let full = if at.contains([' ', 'T']) {
            at.to_owned()
        } else {
            let w = by_id(host, id)?;
            format!("{} {at}", w.local_at.get(..10).unwrap_or_default())
        };
        let t = time::when(Some(&full), ctx.now, ctx.offset, ctx.day_start).map_err(invalid)?;
        change["at"] = json!(time::rfc3339(t.at, ctx.offset));
        change["at_local"] = json!(t.local);
    } else if grams.is_none() {
        return Err(invalid("a correction names weight_kg, at or delete"));
    }
    if let Some(grams) = grams {
        change["weight_g"] = json!(grams);
    }
    let record: DataRecord = serde_json::from_value(host(CORRECT, change)?)
        .map_err(|e| internal(format!("{CORRECT}: {e}")))?;
    let w = weigh_of(&record)?;
    Ok(Done::only(json!({"weigh_in": weigh_json(&w, ctx)})))
}

// ---------------------------------------------------------------------------------------------
// The view

/// A weight as the owner reads it: `78,45` and the unit in the asked language.
fn kg_text(grams: i64, ctx: &Ctx) -> String {
    format!(
        "{} {}",
        amount::shown(grams, ctx.ru),
        ctx.word("weight.kg", "kg")
    )
}

/// A path as the owner reads it: `Garmin, scale`, `by hand`.
fn path_label(p: &Path, ctx: &Ctx) -> String {
    source_label(&p.source, p.source_type.as_deref(), ctx)
}

/// A path as the tools answer it: an entry by hand names where it was typed (`chat` or `web`),
/// a connector's record `source:<name>`.
fn path_json(p: &Path, ctx: &Ctx) -> Value {
    let origin = if p.source == HAND {
        json!(p.source_type)
    } else {
        json!(format!("source:{}", p.source))
    };
    let mut s = json!({
        "source": p.source,
        "label": path_label(p, ctx),
        "origin": origin,
        "weight_kg": amount::number(p.grams),
        "local_at": p.local_at,
    });
    if let Some(words) = &p.words {
        s["words"] = json!(words);
    }
    s
}

/// A weigh-in as the tools answer it, with every live path it came by.
fn weigh_json(w: &Weigh, ctx: &Ctx) -> Value {
    let detail = w
        .paths
        .iter()
        .map(|p| path_label(p, ctx))
        .collect::<Vec<_>>()
        .join(" + ");
    let detail = if w.fixed {
        format!("{detail} · {}", ctx.word("corrected", "corrected"))
    } else {
        detail
    };
    json!({
        "id": w.id,
        "day": w.day,
        "local_at": w.local_at,
        "weight_kg": amount::number(w.grams),
        "text": kg_text(w.grams, ctx),
        "detail": detail,
        "sources": w.paths.iter().map(|p| path_json(p, ctx)).collect::<Vec<_>>(),
        "fixed": w.fixed,
        "revision": w.revision,
    })
}

/// The weigh-ins `activity_weight` reads: those of its period, and the history before it once
/// a look back needs it.
struct History {
    from: i64,
    period: Vec<Weigh>,
    earlier: Option<Vec<Weigh>>,
}

impl History {
    /// The last weigh-in on or before `day`.
    fn last_by(&mut self, host: &mut Calls<'_>, day: i64) -> Result<Option<Weigh>, Fail> {
        let text = time::date(day);
        if let Some(w) = self.period.iter().rev().find(|w| w.day <= text) {
            return Ok(Some(w.clone()));
        }
        let earlier = match &self.earlier {
            Some(earlier) => earlier,
            None => self
                .earlier
                .insert(between(host, EPOCH, &time::date(self.from - 1))?),
        };
        Ok(earlier.iter().rev().find(|w| w.day <= text).cloned())
    }
}

/// `activity_weight`: the last weigh-in as a C12 `Stat` (`last`) and as a weigh-in with its change
/// over 30 days (`last_weigh_in`), the day series (a day's weight is its last record by time), the
/// period's weigh-ins with their paths, and the floor the chart starts from.
///
/// # Errors
/// A malformed day or number of days; the refusal of `data_query`.
pub fn report(ctx: &Ctx, host: &mut Calls<'_>, args: &ReportArgs) -> Result<Value, Fail> {
    let to = ctx.day_or_today(args.to.as_deref())?;
    let days = args.days.unwrap_or(DEFAULT_DAYS);
    if !(7..=MAX_DAYS).contains(&days) {
        return Err(invalid(format!("days is 7 to {MAX_DAYS}")));
    }
    let from = to - days + 1;
    let (from_text, to_text) = (time::date(from), time::date(to));
    let mut history = History {
        from,
        period: between(host, &from_text, &to_text)?,
        earlier: None,
    };
    let in_period = &history.period;
    let series: Vec<Value> = time::days_between(from, to)
        .into_iter()
        .map(|day| {
            let day_last = in_period.iter().rev().find(|w| w.day == day);
            json!({"day": day, "weight_kg": day_last.map(|w| amount::number(w.grams))})
        })
        .collect();
    let floor = in_period
        .iter()
        .map(|w| w.grams)
        .min()
        .map(|g| json!((g / 1_000 - 1).max(0)));
    let skip = in_period.len().saturating_sub(MAX_LISTED);
    let records: Vec<Value> = in_period[skip..]
        .iter()
        .map(|w| weigh_json(w, ctx))
        .collect();
    let count = in_period.len();
    let (last, last_weigh_in) = match history.last_by(host, to)? {
        Some(w) => {
            let shown = weigh_json(&w, ctx);
            let day = time::parse_date(&w.day).unwrap_or(to);
            let mut note = format!(
                "{} {} · {}",
                ctx.day_month(day),
                w.local_at.get(11..16).unwrap_or_default(),
                shown["detail"].as_str().unwrap_or_default()
            );
            let change = history
                .last_by(host, day - CHANGE_DAYS)?
                .map(|old| w.grams - old.grams);
            if let Some(delta) = change {
                let sign = match delta.cmp(&0) {
                    std::cmp::Ordering::Greater => "+",
                    std::cmp::Ordering::Less => "−",
                    std::cmp::Ordering::Equal => "±",
                };
                let _ = write!(
                    note,
                    " · {sign}{} {}",
                    kg_text(delta.abs(), ctx),
                    ctx.word("weight.in_30_days", "in 30 days")
                );
            }
            let mut weigh_in = shown;
            weigh_in["change_30d_kg"] = change.map_or(Value::Null, amount::number);
            (
                json!({
                    "value": amount::number(w.grams),
                    "target": null,
                    "state": "unknown",
                    "unit": "kg",
                    "note": note,
                }),
                weigh_in,
            )
        }
        None => (
            json!({"value": null, "target": null, "state": "unknown", "unit": "kg",
                   "note": ctx.word("weight.none", "no weigh-in yet")}),
            Value::Null,
        ),
    };
    Ok(json!({
        "unit": "kg",
        "from": from_text,
        "to": to_text,
        "last": last,
        "last_weigh_in": last_weigh_in,
        "metrics": ["weight_kg"],
        "days": series,
        "floor": floor,
        "records": records,
        "count": count,
    }))
}
