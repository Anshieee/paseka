//! Sources (ADR-0160 sections 3 and 4): the `steps_day` and `workout` records of any connector
//! become the owner's entries. The host delivers each `data.<type>` event to `activity_data`,
//! which:
//!
//! - writes each record as an entry with `origin = source:<connector>` and its `source_ref`; a
//!   redelivery or a replay updates that entry in place (a revision only when the amount changed)
//!   and never adds a second one; a record missing from a delivery leaves its entry as it is;
//! - files the day's steps and every run into the built-in kinds "Steps" and "Running" (ADR-0152),
//!   created the first time a connector supplies them, with no question;
//! - asks once per other sport which kind of the owner's it is, or never to record it, whatever
//!   the connector, and keeps the answer in `source_map`: later records of the sport go in by
//!   themselves. The question says how many records of the sport wait and since when. The records
//!   of an unanswered sport, and of a sport never to record, wait in `source_pending`; an answer,
//!   or a change in Settings → Plugins, files them (and moves the sport's entries already filed);
//! - files a record of one connector that is the same workout or day's steps as an entry of
//!   another into that entry (ADR-0160 section 5): the entry keeps every record in `entry_source`
//!   and shows, field by field, the primary source's value where its record has one, else the
//!   others'. The primary is the setting `primary_source`, else the first connector a record was
//!   filed from;
//! - asks once per kind and day when a manual entry and a connector's may describe the same
//!   thing: keep both, keep the device's or keep mine. Until the answer the owner's entry counts
//!   and the device's is held (kept, not counted). «Keep mine» remembers the record's
//!   `source_ref`, so a redelivery does not bring it back.
//!
//! The connector's name is only a label. A workout's title is data: it is stored in `title` and
//! shown, never read as words or as an instruction.

use std::fmt::Write as _;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use paseka_contracts::generated::c12::{Event, StepsDay, StepsDayPayload, Workout, WorkoutPayload};

use crate::tools::{
    Ctx, Done, Fail, Kind, all_kinds, capital, find_kind, internal, invalid, kind_by_id, not_found,
};
use crate::{amount, kind, russian, time};

/// The consumer of `data.steps_day` and `data.workout`.
pub const DATA_TOOL: &str = "activity_data";
/// The type of a day's step count, and the key of the built-in kind "Steps".
pub const STEPS: &str = "steps";
/// The key of the built-in kind "Running".
pub const RUNNING: &str = "running";

/// A built-in kind (ADR-0152): the plugin's own, filled by any source that supplies it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Builtin {
    /// Its key in `kind.builtin`.
    pub key: &'static str,
    /// Its English name, given when it is created.
    en: &'static str,
    /// The key of its Russian name in `locale.ru.txt`.
    ru: &'static str,
    /// The unit it is created with.
    pub unit: &'static str,
    /// The owner's words for it (keys): a kind he names so is this one.
    names: &'static [&'static str],
    /// The types it takes, whatever the connector: `steps` or C12 sports.
    device_types: &'static [&'static str],
    /// Whether the owner may turn it on by hand from Settings (steps); a run comes with its
    /// source or from the owner's words.
    pub manual: bool,
}

/// The built-in kinds: steps and running only; every other kind is the owner's (ADR-0141).
pub const BUILTINS: [Builtin; 2] = [
    Builtin {
        key: STEPS,
        en: "Steps",
        ru: "builtin.steps",
        unit: "steps",
        names: &["шаги", "steps", "шаг", "step"],
        device_types: &[STEPS],
        manual: true,
    },
    Builtin {
        key: RUNNING,
        en: "Running",
        ru: "builtin.running",
        unit: "km",
        names: &["бег", "running", "пробежка", "пробежки", "run", "runs"],
        device_types: &[
            "running",
            "street_running",
            "trail_running",
            "treadmill_running",
            "indoor_running",
            "track_running",
            "virtual_run",
            "ultra_run",
            "obstacle_run",
        ],
        manual: false,
    },
];

impl Builtin {
    /// Its name in the asked language.
    pub fn name(&self, ru: bool) -> &'static str {
        if ru { russian::text(self.ru) } else { self.en }
    }

    /// Whether a kind of `unit` can hold it: steps only in steps (or times), a run in any unit.
    pub fn fits(&self, unit: &str) -> bool {
        self.key != STEPS || unit == "steps" || unit == "count"
    }
}

/// The built-in kind of `key`.
pub fn builtin(key: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|b| b.key == key)
}

/// The built-in kind that takes a source's `device_type`.
pub fn builtin_of_type(device_type: &str) -> Option<&'static Builtin> {
    BUILTINS
        .iter()
        .find(|b| b.device_types.contains(&device_type))
}

/// The built-in kind the owner's word `name` means.
pub fn builtin_of_name(name: &str) -> Option<&'static Builtin> {
    let key = crate::store::key_of(name);
    BUILTINS
        .iter()
        .find(|b| b.names.contains(&key.as_str()) || crate::store::key_of(b.name(true)) == key)
}

/// The kind that is the built-in `key`, if it is on.
///
/// # Errors
/// A store error.
pub fn kind_of_builtin(conn: &Connection, key: &str) -> Result<Option<Kind>, Fail> {
    Ok(all_kinds(conn)?
        .into_iter()
        .find(|k| k.builtin.as_deref() == Some(key)))
}

/// The kind of the built-in `b`: the one on already, else an owner's kind of its name whose unit
/// fits (it becomes the built-in), else a new one in the asked language. None when a kind of its
/// name has a unit that cannot hold it: then the type is asked about as any other.
fn ensure_builtin(conn: &Connection, ctx: &Ctx, b: &Builtin) -> Result<Option<Kind>, Fail> {
    if let Some(k) = kind_of_builtin(conn, b.key)? {
        return Ok(Some(k));
    }
    for name in [b.name(true), b.en].iter().chain(b.names) {
        if let Some(k) = find_kind(conn, name)? {
            if k.builtin.is_some() || !b.fits(&k.unit) {
                return Ok(None);
            }
            conn.execute(
                "UPDATE kind SET builtin = ?2 WHERE id = ?1",
                params![k.id, b.key],
            )?;
            return kind_by_id(conn, k.id);
        }
    }
    let id = kind::create(conn, ctx, b.name(ctx.ru), Some(b.unit), Some("sum"))?;
    conn.execute(
        "UPDATE kind SET builtin = ?2 WHERE id = ?1",
        params![id, b.key],
    )?;
    kind_by_id(conn, id)
}

/// The figures of a run from a source entry's record: distance, duration, pace, average heart
/// rate and elevation gain (those two when the source sent them), whatever the source.
pub fn run_of(data: &str) -> Option<Value> {
    let r: Record = serde_json::from_str(data).ok()?;
    let mut out = Map::new();
    if let Some(m) = r.distance_m.filter(|m| *m > 0) {
        out.insert("distance_km".to_owned(), amount::number(m));
    }
    if let Some(s) = r.duration_s.filter(|s| *s > 0) {
        out.insert(
            "duration_min".to_owned(),
            amount::number((s * 1000 + 30) / 60),
        );
        if let Some(m) = r.distance_m.filter(|m| *m > 0) {
            // Seconds per km, rounded.
            let pace = (s * 1000 + m / 2) / m;
            out.insert(
                "pace_per_km".to_owned(),
                json!(format!("{}:{:02}", pace / 60, pace % 60)),
            );
        }
    }
    if let Some(hr) = r.avg_hr.filter(|hr| *hr > 0) {
        out.insert("avg_hr".to_owned(), json!(hr));
    }
    if let Some(m) = r.elevation_gain_m.filter(|m| *m > 0) {
        out.insert("elevation_gain_m".to_owned(), json!(m));
    }
    if let Some(start) = r.start_local {
        out.insert("start_local".to_owned(), json!(start));
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// A run's duration, pace, heart rate and climb as the ledger shows them:
/// `28 min, 5:23 /km, HR 146, climb 12 m`, in the reader's language; each part only when the run has it.
pub fn run_detail(run: &Value, ru: bool) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(min) = run.get("duration_min").and_then(Value::as_f64) {
        let min = min.round().to_string();
        parts.push(if ru {
            russian::fill(russian::text("run.min"), &[("n", &min)])
        } else {
            format!("{min} min")
        });
    }
    if let Some(pace) = run.get("pace_per_km").and_then(Value::as_str) {
        parts.push(if ru {
            russian::fill(russian::text("run.pace"), &[("pace", pace)])
        } else {
            format!("{pace} /km")
        });
    }
    if let Some(hr) = run.get("avg_hr").and_then(Value::as_i64) {
        parts.push(if ru {
            russian::fill(russian::text("run.hr"), &[("n", &hr.to_string())])
        } else {
            format!("HR {hr}")
        });
    }
    if let Some(m) = run.get("elevation_gain_m").and_then(Value::as_i64) {
        parts.push(if ru {
            russian::fill(russian::text("run.climb"), &[("n", &m.to_string())])
        } else {
            format!("elevation gain {m} m")
        });
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// A connector's name as the owner reads it.
pub fn source_label(source: &str) -> String {
    capital(source)
}

/// One record of a connector as the store keeps it: the day's steps or one workout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The connector that sent it.
    pub source: String,
    /// `steps`, or the workout's C12 sport (`running`).
    pub device_type: String,
    /// The record's C12 `source_ref`, unique within the connector.
    pub source_ref: String,
    /// The record's local calendar day.
    pub day: String,
    /// Local `YYYY-MM-DD HH:MM` of the start; none for the day's steps.
    pub start_local: Option<String>,
    /// Seconds.
    pub duration_s: Option<i64>,
    /// Metres.
    pub distance_m: Option<i64>,
    /// Steps.
    pub steps: Option<i64>,
    /// The device's title: data.
    pub title: Option<String>,
    /// Average heart rate, beats a minute, when the source measured it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_hr: Option<i64>,
    /// Elevation gain, metres, when the source measured it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevation_gain_m: Option<i64>,
}

/// A device type as the owner reads it, and the unit a new kind of it gets.
pub fn type_label(device_type: &str, ru: bool) -> (String, &'static str) {
    let (en, unit) = match device_type {
        STEPS => ("steps", "steps"),
        "running" | "street_running" | "run" => ("running", "km"),
        "trail_running" | "trailrun" => ("trail running", "km"),
        "treadmill_running" | "indoor_running" => ("treadmill running", "km"),
        "walking" | "casual_walking" | "speed_walking" | "walk" => ("walking", "km"),
        "hiking" | "hike" => ("hiking", "km"),
        "cycling" | "road_biking" | "gravel_cycling" => ("cycling", "km"),
        "mountain_biking" => ("mountain biking", "km"),
        "indoor_cycling" => ("indoor cycling", "min"),
        "lap_swimming" | "open_water_swimming" | "swimming" => ("swimming", "m"),
        "strength_training" | "weighttraining" => ("strength training", "min"),
        "yoga" => ("yoga", "min"),
        "pilates" => ("pilates", "min"),
        "cardio" | "indoor_cardio" => ("cardio", "min"),
        "breathwork" => ("breathwork", "min"),
        "bouldering" => ("bouldering", "min"),
        "mountaineering" => ("mountaineering", "min"),
        "rock_climbing" | "rockclimbing" => ("rock climbing", "min"),
        "indoor_climbing" => ("indoor climbing", "min"),
        "meditation" => ("meditation", "min"),
        "stretching" => ("stretching", "min"),
        "floor_climbing" | "stair_climbing" => ("stair climbing", "min"),
        "resort_skiing" | "resort_skiing_snowboarding" | "alpineski" => ("skiing", "min"),
        "cross_country_skiing" | "nordicski" => ("cross-country skiing", "km"),
        "tennis" => ("tennis", "min"),
        "multi_sport" => ("multisport", "min"),
        "hiit" => ("HIIT", "min"),
        "elliptical" => ("elliptical", "min"),
        "indoor_rowing" | "rowing" => ("rowing", "m"),
        other => {
            let words = other.replace('_', " ");
            return (words, "min");
        }
    };
    let key = format!("type.{}", en.to_lowercase().replace([' ', '-'], "_"));
    let label = if ru { russian::text(&key) } else { en };
    (label.to_owned(), unit)
}

/// One line on what each device type is, by the types that share it: the key of its text in the
/// package's `locale.json` (`type_note.<key>`, `{en, ru}`) and the English default.
const TYPE_NOTES: &[(&[&str], &str, &str)] = &[
    (
        &[STEPS],
        "steps",
        "how many steps your watch counted in the day",
    ),
    (
        &["running", "street_running", "run"],
        "running",
        "running outdoors, on streets or in a park",
    ),
    (
        &["trail_running", "trailrun"],
        "trail_running",
        "running on trails, in woods or hills, on rough ground",
    ),
    (
        &["treadmill_running", "indoor_running"],
        "treadmill_running",
        "running indoors, usually on a treadmill",
    ),
    (
        &["walking", "casual_walking", "speed_walking", "walk"],
        "walking",
        "a walk your watch recorded as a workout",
    ),
    (
        &["hiking", "hike"],
        "hiking",
        "a long walk on trails or in the hills, with climbs",
    ),
    (
        &["cycling", "road_biking", "gravel_cycling"],
        "cycling",
        "riding a bike on roads",
    ),
    (
        &["mountain_biking"],
        "mountain_biking",
        "riding a bike on mountain trails and off road",
    ),
    (
        &["indoor_cycling"],
        "indoor_cycling",
        "an exercise bike or a spin class",
    ),
    (
        &["lap_swimming", "open_water_swimming", "swimming"],
        "lap_swimming",
        "swimming in a pool or in open water",
    ),
    (
        &["strength_training", "weighttraining"],
        "strength_training",
        "exercises with weight: barbell, dumbbells, machines or your own body",
    ),
    (
        &["yoga"],
        "yoga",
        "yoga: poses, stretching and calm breathing",
    ),
    (
        &["pilates"],
        "pilates",
        "exercises for the core, posture and flexibility, on a mat or a machine",
    ),
    (
        &["cardio", "indoor_cardio"],
        "cardio",
        "indoor cardio: work for the heart and breath, such as step, jumps or circuits",
    ),
    (
        &["breathwork"],
        "breathwork",
        "exercises in slow, even breathing; the watch follows the breath and the pulse",
    ),
    (
        &["bouldering"],
        "bouldering",
        "climbing low rocks or a wall without a rope, over crash pads",
    ),
    (
        &["mountaineering"],
        "mountaineering",
        "climbing mountains, often with gear: rope, crampons, an ice axe",
    ),
    (
        &["rock_climbing", "rockclimbing"],
        "rock_climbing",
        "climbing rocks with a rope and a belay",
    ),
    (
        &["indoor_climbing"],
        "indoor_climbing",
        "climbing an indoor wall with a rope",
    ),
    (
        &["meditation"],
        "meditation",
        "meditation: calm focus, no exertion",
    ),
    (
        &["stretching"],
        "stretching",
        "stretching the muscles and joints",
    ),
    (
        &["floor_climbing", "stair_climbing"],
        "floor_climbing",
        "walking up stairs, floors climbed",
    ),
    (
        &["resort_skiing", "resort_skiing_snowboarding", "alpineski"],
        "resort_skiing",
        "downhill skiing or snowboarding on a slope",
    ),
    (
        &["cross_country_skiing", "nordicski"],
        "cross_country_skiing",
        "skiing along a cross-country track",
    ),
    (&["tennis"], "tennis", "playing tennis on a court"),
    (
        &["multi_sport"],
        "multi_sport",
        "several sports in a row in one record, such as a triathlon",
    ),
    (
        &["hiit"],
        "hiit",
        "intervals: short all-out bursts with rest between them",
    ),
    (
        &["elliptical"],
        "elliptical",
        "an elliptical trainer: striding with no impact",
    ),
    (
        &["indoor_rowing", "rowing"],
        "indoor_rowing",
        "rowing on a machine or in a boat",
    ),
];

/// One line on what a device type is, for the owner who does not know the word (a type Paseka
/// does not know has none).
pub fn type_note(device_type: &str, ctx: &Ctx) -> Option<String> {
    TYPE_NOTES
        .iter()
        .find(|(types, _, _)| types.contains(&device_type))
        .map(|(_, key, en)| ctx.word(&format!("type_note.{key}"), en).to_owned())
}

/// A C12 count as the store keeps it.
fn int(value: u64, field: &str) -> Result<i64, Fail> {
    i64::try_from(value).map_err(|_| invalid(format!("{field} is out of range")))
}

/// The record of a `steps_day` from `source`; none for a day of 0 steps.
fn steps_record(source: &str, r: StepsDay) -> Result<Option<Record>, Fail> {
    let steps = int(r.steps, "steps")?;
    Ok((steps > 0).then(|| Record {
        source: source.to_owned(),
        device_type: STEPS.to_owned(),
        source_ref: r.source_ref,
        day: r.day,
        start_local: None,
        duration_s: None,
        distance_m: None,
        steps: Some(steps),
        title: None,
        avg_hr: None,
        elevation_gain_m: None,
    }))
}

/// The record of a `workout` from `source`, filed by its sport.
fn workout_record(source: &str, w: Workout) -> Result<Record, Fail> {
    let opt = |value: Option<u64>, field: &str| value.map(|v| int(v, field)).transpose();
    Ok(Record {
        source: source.to_owned(),
        device_type: w.sport,
        source_ref: w.source_ref,
        day: w.day,
        start_local: Some(w.start_local),
        duration_s: Some(int(w.duration_s, "duration_s")?),
        distance_m: opt(w.distance_m, "distance_m")?,
        steps: opt(w.steps, "steps")?,
        title: w.title,
        avg_hr: opt(w.avg_hr, "avg_hr")?,
        elevation_gain_m: opt(w.elevation_gain_m, "elevation_gain_m")?,
    })
}

/// The amount of `r` in thousandths of `k`'s unit (ADR-0147 section 3, exact): steps from the
/// steps; `km` from the metres (a thousandth of a km is a metre); `m` from the metres; `min` from
/// the seconds, rounded; `count` one workout (the steps for the day's steps); a free unit one
/// workout (nothing for the day's steps). None when the record lacks the figure or it is 0.
pub fn amount_for(k: &Kind, r: &Record) -> Option<i64> {
    let day_steps = r.device_type == STEPS;
    let milli = match k.unit.as_str() {
        "steps" => r.steps.and_then(|s| s.checked_mul(1000)),
        "km" => r.distance_m,
        "m" => r.distance_m.and_then(|d| d.checked_mul(1000)),
        "min" => r
            .duration_s
            .and_then(|s| s.checked_mul(1000))
            .map(|ms| (ms + 30) / 60),
        "count" if day_steps => r.steps.and_then(|s| s.checked_mul(1000)),
        _ if day_steps => None,
        _ => Some(1000),
    };
    milli.filter(|m| *m > 0)
}

/// The moment of `r` under the owner's day rule: its start, or the start of its day for the
/// day's steps.
fn when_of(ctx: &Ctx, r: &Record) -> time::When {
    if let Some(start) = &r.start_local
        && let Ok(when) = time::when(Some(start), ctx.now, ctx.offset, ctx.day_start)
    {
        return when;
    }
    let day = time::parse_date(&r.day).unwrap_or_else(|| ctx.today());
    let at = day * 86_400 + ctx.day_start - ctx.offset;
    let at = at.min(ctx.now);
    time::When {
        at,
        local: time::local_at(at, ctx.offset),
        day: r.day.clone(),
    }
}

/// The words of a device entry: neutral, from the type, never the device's title.
fn words_of(r: &Record, ctx: &Ctx) -> String {
    let (label, _) = type_label(&r.device_type, ctx.ru);
    let source = source_label(&r.source);
    if r.device_type == STEPS {
        format!("{source}: {}", ctx.say("steps_of_day", "the day's steps"))
    } else {
        format!("{source}: {label}")
    }
}

/// What the run did.
#[derive(Debug, Clone, Default)]
pub struct Counts {
    imported: i64,
    linked: i64,
    updated: i64,
    held: i64,
    pending: i64,
    asked: Vec<String>,
}

/// What the owner answered about a device type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mapping {
    /// Not answered yet.
    Unanswered,
    /// «Don't record».
    Ignored,
    /// This kind of the owner's.
    Kind(i64),
}

fn mapped(conn: &Connection, device_type: &str) -> Result<Mapping, Fail> {
    let row: Option<(Option<i64>, bool)> = conn
        .query_row(
            "SELECT kind_id, ignored FROM source_map WHERE device_type = ?1",
            params![device_type],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(match row {
        None => Mapping::Unanswered,
        Some((Some(kind), false)) => Mapping::Kind(kind),
        Some(_) => Mapping::Ignored,
    })
}

/// One option of a question about a device type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Choice {
    label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    new_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    new_unit: Option<String>,
    #[serde(default)]
    ignore: bool,
}

/// What a question about a device type holds.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct TypeDraft {
    device_type: String,
    choices: Vec<Choice>,
}

/// What a question about a manual entry and a device's holds.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ConflictDraft {
    kind_id: i64,
    day: String,
}

fn open_about(conn: &Connection, about: &str) -> Result<Option<i64>, Fail> {
    Ok(conn
        .query_row(
            "SELECT id FROM waiting WHERE about_ref = ?1 AND answer IS NULL ORDER BY id LIMIT 1",
            params![about],
            |r| r.get(0),
        )
        .optional()?)
}

fn insert_question(
    conn: &Connection,
    ctx: &Ctx,
    kind_of: &str,
    about: &str,
    question: &str,
    options: &[String],
    draft: &str,
) -> Result<String, Fail> {
    let options = serde_json::to_string(options).map_err(|e| internal(format!("encode: {e}")))?;
    conn.execute(
        "INSERT INTO waiting (created_at, kind_of, question, options, draft, about_ref)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![ctx.now, kind_of, question, options, draft, about],
    )?;
    Ok(conn.last_insert_rowid().to_string())
}

/// The text of a question's option that files the type into `name` for good.
fn always(ctx: &Ctx, name: &str) -> String {
    if ctx.ru {
        russian::fill(russian::text("always"), &[("name", name)])
    } else {
        format!("Record in “{name}” — now and always")
    }
}

/// The option of never recording the type.
fn never(ctx: &Ctx) -> String {
    ctx.say("never", "Never record").to_owned()
}

/// A day `YYYY-MM-DD` as the owner reads it: `12.03.2023` in Russian.
fn day_shown(day: &str, ru: bool) -> String {
    match (ru, day.split('-').collect::<Vec<_>>().as_slice()) {
        (true, [y, m, d]) => format!("{d}.{m}.{y}"),
        _ => day.to_owned(),
    }
}

/// The Russian word for `n` of a thing: `one` (1, 21), `few` (2–4, 22–24) or `many`.
fn plural_ru<'a>(n: i64, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let (tens, units) = (n % 100, n % 10);
    if (11..=14).contains(&tens) {
        many
    } else if units == 1 {
        one
    } else if (2..=4).contains(&units) {
        few
    } else {
        many
    }
}

/// How many records of a type wait, and the day of the first.
fn waiting_of(conn: &Connection, device_type: &str) -> Result<(i64, Option<String>), Fail> {
    Ok(conn.query_row(
        "SELECT COUNT(*), MIN(day) FROM source_pending WHERE device_type = ?1",
        params![device_type],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

/// The connectors that sent records of a type, as the owner reads them: `Garmin, Strava`.
fn senders(conn: &Connection, device_type: &str) -> Result<String, Fail> {
    let mut stmt = conn.prepare(
        "SELECT source FROM source_pending WHERE device_type = ?1
         UNION SELECT substr(origin, 8) FROM entry
           WHERE device_type = ?1 AND origin LIKE 'source:%'
         UNION SELECT s.source FROM entry_source s JOIN entry e ON e.id = s.entry_id
           WHERE e.device_type = ?1
         ORDER BY 1",
    )?;
    let rows = stmt.query_map(params![device_type], |r| r.get::<_, String>(0))?;
    let names = rows
        .map(|name| name.map(|n| source_label(&n)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(names.join(", "))
}

/// What a question about a type is about.
fn type_ref(device_type: &str) -> String {
    format!("type:{device_type}")
}

/// Whether a kind may take records of `device_type`: a built-in kind only its own types; the
/// day's steps only a kind in steps (or times); a workout any kind but one in steps (a kind of the
/// day's steps counts its steps).
fn may_take(k: &Kind, device_type: &str) -> bool {
    if let Some(b) = k.builtin.as_deref().and_then(builtin) {
        b.device_types.contains(&device_type)
    } else if device_type == STEPS {
        k.unit == "steps" || k.unit == "count"
    } else {
        k.unit != "steps"
    }
}

/// The Russian text of [`type_question`]: `n` records of `device_type` from the connectors `name`
/// wait since the day `first`.
fn type_question_ru(ctx: &Ctx, device_type: &str, name: &str, n: i64, first: &str) -> String {
    let (label, _) = type_label(device_type, true);
    let title = capital(&label);
    let count = n.to_string();
    let what = if device_type == STEPS {
        let days = russian::text(plural_ru(n, "days.one", "days.few", "days.many"));
        russian::fill(
            russian::text("ask.type_steps"),
            &[("n", &count), ("days", days)],
        )
    } else {
        let workouts = russian::text(plural_ru(
            n,
            "workouts.one",
            "workouts.few",
            "workouts.many",
        ));
        russian::fill(
            russian::text("ask.type_workouts"),
            &[("label", &label), ("n", &count), ("workouts", workouts)],
        )
    };
    let since = match n {
        0 => String::new(),
        1 => {
            let on = russian::fill(russian::text("ask.type_on"), &[("first", first)]);
            format!(" {on}")
        }
        _ => {
            let from = russian::fill(russian::text("ask.type_first"), &[("first", first)]);
            format!(", {from}")
        }
    };
    let note = type_note(device_type, ctx).map_or_else(String::new, |line| {
        format!(" {}", ctx.word("type_note.line", "{title}: {line}."))
            .replace("{title}", &title)
            .replace("{line}", &line)
    });
    russian::fill(
        russian::text("ask.type"),
        &[
            ("name", name),
            ("what", &what),
            ("since", &since),
            ("note", &note),
        ],
    )
}

/// The question about `device_type` as it reads now: the type in the owner's words, the
/// connectors that sent it, how many of its records wait and since when, and options that say the choice is kept for good
/// ("Record in 'Pilates', now and always", "Never record").
fn type_question(
    conn: &Connection,
    ctx: &Ctx,
    device_type: &str,
) -> Result<(String, Vec<String>, String), Fail> {
    let (label, unit) = type_label(device_type, ctx.ru);
    let title = capital(&label);
    let live: Vec<Kind> = all_kinds(conn)?
        .into_iter()
        .filter(|k| !k.archived && may_take(k, device_type))
        .collect();
    let named = find_kind(conn, &title)?.filter(|k| !k.archived && may_take(k, device_type));
    let mut choices: Vec<Choice> = Vec::new();
    match &named {
        Some(k) => choices.push(Choice {
            label: always(ctx, &k.name),
            kind_id: Some(k.id),
            new_name: None,
            new_unit: None,
            ignore: false,
        }),
        None => choices.push(Choice {
            label: always(ctx, &title),
            kind_id: None,
            new_name: Some(title.clone()),
            new_unit: Some(unit.to_owned()),
            ignore: false,
        }),
    }
    for k in live
        .iter()
        .filter(|k| Some(k.id) != named.as_ref().map(|n| n.id))
    {
        choices.push(Choice {
            label: always(ctx, &k.name),
            kind_id: Some(k.id),
            new_name: None,
            new_unit: None,
            ignore: false,
        });
    }
    choices.push(Choice {
        label: never(ctx),
        kind_id: None,
        new_name: None,
        new_unit: None,
        ignore: true,
    });
    let name = senders(conn, device_type)?;
    let (n, first) = waiting_of(conn, device_type)?;
    let first = first.map_or_else(String::new, |d| day_shown(&d, ctx.ru));
    let question = if ctx.ru {
        type_question_ru(ctx, device_type, &name, n, &first)
    } else {
        let what = if device_type == STEPS {
            format!("the day's steps, {n} day(s)")
        } else {
            format!("«{label}», {n} workout(s)")
        };
        let since = match n {
            0 => String::new(),
            1 => format!(" on {first}"),
            _ => format!(", the first on {first}"),
        };
        let note = type_note(device_type, ctx)
            .map_or_else(String::new, |line| format!(" {title}: {line}."));
        format!(
            "From your {name} watch: {what}{since}.{note} Where should they go? The choice is kept: \
             later ones of this type go there by themselves, with no question. Change it in \
             Settings → Plugins → «Sport and movement»."
        )
    };
    let options: Vec<String> = choices.iter().map(|c| c.label.clone()).collect();
    let draft = serde_json::to_string(&TypeDraft {
        device_type: device_type.to_owned(),
        choices,
    })
    .map_err(|e| internal(format!("encode: {e}")))?;
    Ok((question, options, draft))
}

/// Opens the one question about `device_type` unless it is open already.
fn ask_type(conn: &Connection, ctx: &Ctx, device_type: &str) -> Result<Option<String>, Fail> {
    let about = type_ref(device_type);
    if open_about(conn, &about)?.is_some() {
        return Ok(None);
    }
    let (question, options, draft) = type_question(conn, ctx, device_type)?;
    insert_question(
        conn,
        ctx,
        "source_type",
        &about,
        &question,
        &options,
        &draft,
    )
    .map(Some)
}

/// Closes the open question about `device_type` with `answer` (the type was filed another way:
/// by a built-in kind or in Settings).
fn close_type_question(
    conn: &Connection,
    ctx: &Ctx,
    device_type: &str,
    answer: &str,
) -> Result<(), Fail> {
    conn.execute(
        "UPDATE waiting SET answer = ?2, answered_at = ?3 WHERE about_ref = ?1 AND answer IS NULL",
        params![type_ref(device_type), answer, ctx.now],
    )?;
    Ok(())
}

/// Rewords every open question about a device type as it reads now (its count, its first day,
/// the owner's kinds), and closes one whose type was filed meanwhile.
///
/// # Errors
/// A store error.
pub fn refresh_type_questions(conn: &Connection, ctx: &Ctx) -> Result<(), Fail> {
    let open: Vec<(i64, String)> = {
        let mut stmt = conn.prepare(
            "SELECT id, IFNULL(draft, '{}') FROM waiting WHERE kind_of = 'source_type' AND answer IS NULL",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    for (id, draft) in open {
        let Ok(draft) = serde_json::from_str::<TypeDraft>(&draft) else {
            continue;
        };
        let device_type = draft.device_type.as_str();
        if mapped(conn, device_type)? != Mapping::Unanswered {
            close_type_question(
                conn,
                ctx,
                device_type,
                &filed_words(conn, ctx, device_type)?,
            )?;
            continue;
        }
        let (question, options, draft) = type_question(conn, ctx, device_type)?;
        let options =
            serde_json::to_string(&options).map_err(|e| internal(format!("encode: {e}")))?;
        conn.execute(
            "UPDATE waiting SET question = ?2, options = ?3, draft = ?4 WHERE id = ?1",
            params![id, question, options, draft],
        )?;
    }
    Ok(())
}

/// Where a type is filed, in the owner's words: the answer recorded on its closed question.
fn filed_words(conn: &Connection, ctx: &Ctx, device_type: &str) -> Result<String, Fail> {
    Ok(match mapped(conn, device_type)? {
        Mapping::Kind(id) => match kind_by_id(conn, id)? {
            Some(k) => always(ctx, &k.name),
            None => never(ctx),
        },
        Mapping::Ignored | Mapping::Unanswered => never(ctx),
    })
}

/// The three answers to a manual entry and a device's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    /// Both count.
    Both,
    /// The device's counts; the owner's of that kind and day is deleted.
    Device,
    /// The owner's counts; the device's is deleted and never imported again.
    Mine,
}

fn conflict_options(ctx: &Ctx) -> Vec<String> {
    vec![
        ctx.say("keep.both", "Keep both").to_owned(),
        ctx.say("keep.watch", "Keep the watch's").to_owned(),
        ctx.say("keep.mine", "Keep mine").to_owned(),
    ]
}

fn keep_of(reply: &str, options: &[String]) -> Option<Keep> {
    match options.iter().position(|o| o == reply) {
        Some(0) => return Some(Keep::Both),
        Some(1) => return Some(Keep::Device),
        Some(2) => return Some(Keep::Mine),
        _ => {}
    }
    let text = crate::store::key_of(reply);
    if ["обе", "оба", "both", "все"]
        .iter()
        .any(|w| text.contains(w))
    {
        Some(Keep::Both)
    } else if ["мою", "мои", "моя", "mine", "ручн"]
        .iter()
        .any(|w| text.contains(w))
    {
        Some(Keep::Mine)
    } else if ["час", "watch", "device", "устрой"]
        .iter()
        .any(|w| text.contains(w))
    {
        Some(Keep::Device)
    } else {
        None
    }
}

/// The answer kept for a manual entry and a device's of `about`: open, answered, or never asked.
enum Asked {
    Never,
    Open,
    Answered(Option<Keep>),
}

fn asked_about(conn: &Connection, about: &str) -> Result<Asked, Fail> {
    let row: Option<(Option<String>, String)> = conn
        .query_row(
            "SELECT answer, options FROM waiting WHERE about_ref = ?1 ORDER BY id DESC LIMIT 1",
            params![about],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(match row {
        None => Asked::Never,
        Some((None, _)) => Asked::Open,
        Some((Some(answer), options)) => {
            let options: Vec<String> = serde_json::from_str(&options).unwrap_or_default();
            Asked::Answered(keep_of(&answer, &options))
        }
    })
}

fn conflict_ref(kind: i64, day: &str) -> String {
    format!("conflict:{kind}:{day}")
}

/// Opens the question of a manual entry and a device's of `k` on `day`.
fn ask_conflict(conn: &Connection, ctx: &Ctx, k: &Kind, day: &str) -> Result<String, Fail> {
    let device: i64 = conn.query_row(
        "SELECT IFNULL(SUM(amount_milli), 0) FROM entry WHERE deleted = 0 AND kind_id = ?1
           AND day = ?2 AND origin LIKE 'source:%'",
        params![k.id, day],
        |r| r.get(0),
    )?;
    let mine: i64 = conn.query_row(
        "SELECT IFNULL(SUM(amount_milli), 0) FROM entry WHERE deleted = 0 AND kind_id = ?1
           AND day = ?2 AND origin IN ('chat', 'web')",
        params![k.id, day],
        |r| r.get(0),
    )?;
    let unit = crate::tools::unit_label(&k.unit, ctx.ru);
    let question = if ctx.ru {
        russian::fill(
            russian::text("ask.conflict"),
            &[
                ("day", day),
                ("name", &k.name),
                ("mine", &amount::shown(mine, true)),
                ("watch", &amount::shown(device, true)),
                ("unit", &unit),
            ],
        )
    } else {
        format!(
            "{day}, «{}»: your entry ({} {unit}) and the watch's ({} {unit}) may be the same thing. Which to keep?",
            k.name,
            amount::shown(mine, false),
            amount::shown(device, false),
        )
    };
    let draft = serde_json::to_string(&ConflictDraft {
        kind_id: k.id,
        day: day.to_owned(),
    })
    .map_err(|e| internal(format!("encode: {e}")))?;
    insert_question(
        conn,
        ctx,
        "source_conflict",
        &conflict_ref(k.id, day),
        &question,
        &conflict_options(ctx),
        &draft,
    )
}

fn has_manual(conn: &Connection, kind: i64, day: &str) -> Result<bool, Fail> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM entry WHERE deleted = 0 AND kind_id = ?1 AND day = ?2
           AND origin IN ('chat', 'web')",
        params![kind, day],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

fn skipped(conn: &Connection, source_ref: &str) -> Result<bool, Fail> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM source_skip WHERE source_ref = ?1",
            params![source_ref],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn revise(conn: &Connection, ctx: &Ctx, id: i64, reason: &str) -> Result<(), Fail> {
    let previous: (i64, i64, i64, String, String, i64) = conn.query_row(
        "SELECT kind_id, amount_milli, at, local_at, day, revision FROM entry WHERE id = ?1",
        params![id],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        },
    )?;
    let (kind_id, milli, at, local_at, day, revision) = previous;
    conn.execute(
        "INSERT INTO entry_revision (entry_id, revision, at, reason, previous)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            id,
            revision,
            ctx.now,
            reason,
            json!({"kind_id": kind_id, "amount_milli": milli, "at": at, "local_at": local_at,
                   "day": day})
            .to_string()
        ],
    )?;
    Ok(())
}

/// Keeps `r` in `source_pending`, unfiled.
fn keep_pending(conn: &Connection, ctx: &Ctx, r: &Record) -> Result<(), Fail> {
    let data = serde_json::to_string(r).map_err(|e| internal(format!("encode: {e}")))?;
    conn.execute(
        "INSERT INTO source_pending (source_ref, source, device_type, day, data, seen_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (source_ref) DO UPDATE SET data = ?5, day = ?4, seen_at = ?6",
        params![r.source_ref, r.source, r.device_type, r.day, data, ctx.now],
    )?;
    Ok(())
}

/// Holds `r` in `source_pending` until the owner says which kind its type is, asking once.
fn wait_for_type(
    conn: &Connection,
    ctx: &Ctx,
    r: &Record,
    counts: &mut Counts,
) -> Result<(), Fail> {
    keep_pending(conn, ctx, r)?;
    counts.pending += 1;
    if let Some(id) = ask_type(conn, ctx, &r.device_type)? {
        counts.asked.push(id);
    }
    Ok(())
}

/// The primary source: the setting `primary_source`, else the first connector a record was filed
/// from; none before any.
///
/// # Errors
/// A store error.
pub(crate) fn primary(conn: &Connection, ctx: &Ctx) -> Result<Option<String>, Fail> {
    if let Some(name) = &ctx.primary_source {
        return Ok(Some(name.clone()));
    }
    Ok(conn
        .query_row("SELECT first FROM source_primary", [], |r| r.get(0))
        .optional()?)
}

/// The records filed into entry `id`, in the order they were linked; a record kept without its
/// data is left out.
fn linked(conn: &Connection, id: i64) -> Result<Vec<Record>, Fail> {
    let rows: Vec<(String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT source, data FROM entry_source WHERE entry_id = ?1 AND data IS NOT NULL
             ORDER BY rowid",
        )?;
        let rows = stmt.query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    rows.into_iter()
        .map(|(source, data)| {
            let mut r: Record = serde_json::from_str(&data)
                .map_err(|e| internal(format!("a linked record: {e}")))?;
            r.source = source;
            Ok(r)
        })
        .collect()
}

/// One record of `records`, field by field: the first one's value where it has one, else the
/// next's. The first one gives the connector, the type, the reference and the day.
fn merge(records: Vec<Record>) -> Option<Record> {
    let mut rest = records.into_iter();
    let mut out = rest.next()?;
    for r in rest {
        out.start_local = out.start_local.or(r.start_local);
        out.duration_s = out.duration_s.or(r.duration_s);
        out.distance_m = out.distance_m.or(r.distance_m);
        out.steps = out.steps.or(r.steps);
        out.title = out.title.or(r.title);
        out.avg_hr = out.avg_hr.or(r.avg_hr);
        out.elevation_gain_m = out.elevation_gain_m.or(r.elevation_gain_m);
    }
    Some(out)
}

/// The record entry `id` shows: its records merged, the primary's first.
fn merged(conn: &Connection, ctx: &Ctx, id: i64) -> Result<Option<Record>, Fail> {
    let mut records = linked(conn, id)?;
    if let Some(name) = primary(conn, ctx)?
        && let Some(at) = records.iter().position(|r| r.source == name)
    {
        let first = records.remove(at);
        records.insert(0, first);
    }
    Ok(merge(records))
}

/// Rewrites the source entry `id` in place from its records: a revision only when the amount
/// changed.
fn refile(
    conn: &Connection,
    ctx: &Ctx,
    id: i64,
    reason: &str,
    counts: &mut Counts,
) -> Result<(), Fail> {
    let (kind_id, old): (i64, i64) = conn.query_row(
        "SELECT kind_id, amount_milli FROM entry WHERE id = ?1",
        params![id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let k = kind_by_id(conn, kind_id)?
        .ok_or_else(|| internal(format!("entry {id} has no kind {kind_id}")))?;
    let Some(r) = merged(conn, ctx, id)? else {
        return Ok(());
    };
    let Some(milli) = amount_for(&k, &r) else {
        return Ok(());
    };
    let when = when_of(ctx, &r);
    if old != milli {
        revise(conn, ctx, id, reason)?;
        conn.execute(
            "UPDATE entry SET amount_milli = ?2, revision = revision + 1 WHERE id = ?1",
            params![id, milli],
        )?;
        counts.updated += 1;
    }
    let data = serde_json::to_string(&r).map_err(|e| internal(format!("encode: {e}")))?;
    conn.execute(
        "UPDATE entry SET at = ?2, local_at = ?3, day = ?4, words = ?5, title = ?6,
                          device_type = ?7, source_data = ?8, origin = ?9 WHERE id = ?1",
        params![
            id,
            when.at,
            when.local,
            when.day,
            words_of(&r, ctx),
            r.title,
            r.device_type,
            data,
            format!("source:{}", r.source)
        ],
    )?;
    Ok(())
}

/// How far before a workout's start an entry of another connector may start and still overlap it.
const OVERLAP_WINDOW_S: i64 = 7 * 86_400;

/// The live entry of another connector that `r`, filed into `k`, is the same as (ADR-0160 section
/// 5): an entry of `k` with no record of `r`'s connector; for the day's steps, the steps of that
/// day; for a workout, one whose interval overlaps `r`'s by at least half of the shorter one, the
/// largest overlap first, then the earliest start. The owner's own entries are never matched.
fn same_as(conn: &Connection, ctx: &Ctx, r: &Record, k: &Kind) -> Result<Option<i64>, Fail> {
    const OTHER: &str = "SELECT id, at, source_data FROM entry WHERE deleted = 0
        AND kind_id = ?1 AND origin LIKE 'source:%'
        AND NOT EXISTS (SELECT 1 FROM entry_source s WHERE s.entry_id = entry.id AND s.source = ?2)";
    let when = when_of(ctx, r);
    if r.device_type == STEPS {
        return Ok(conn
            .query_row(
                &format!("{OTHER} AND device_type = ?3 AND day = ?4 ORDER BY at, id LIMIT 1"),
                params![k.id, r.source, STEPS, when.day],
                |row| row.get(0),
            )
            .optional()?);
    }
    let Some(length) = r.duration_s.filter(|s| *s > 0) else {
        return Ok(None);
    };
    let (start, end) = (when.at, when.at + length);
    let candidates: Vec<(i64, i64, Option<String>)> = {
        let mut stmt = conn.prepare(&format!(
            "{OTHER} AND device_type != ?3 AND at < ?4 AND at > ?5 ORDER BY at, id"
        ))?;
        let rows = stmt.query_map(
            params![k.id, r.source, STEPS, end, start - OVERLAP_WINDOW_S],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        rows.collect::<Result<_, _>>()?
    };
    let mut best: Option<(i64, i64)> = None;
    for (id, at, data) in candidates {
        let Some(other) = data
            .as_deref()
            .and_then(|d| serde_json::from_str::<Record>(d).ok())
        else {
            continue;
        };
        let Some(their) = other.duration_s.filter(|s| *s > 0) else {
            continue;
        };
        let overlap = end.min(at + their) - start.max(at);
        if overlap > 0
            && 2 * overlap >= length.min(their)
            && best.is_none_or(|(most, _)| overlap > most)
        {
            best = Some((overlap, id));
        }
    }
    Ok(best.map(|(_, id)| id))
}

/// Files `r` into entry `id` as one more of its records.
fn link(conn: &Connection, r: &Record, id: i64, data: &str) -> Result<(), Fail> {
    conn.execute(
        "INSERT INTO entry_source (source_ref, entry_id, source, data) VALUES (?1, ?2, ?3, ?4)",
        params![r.source_ref, id, r.source, data],
    )?;
    Ok(())
}

/// Re-merges every live entry of more than one record when the primary source is not the one
/// they were merged under.
///
/// # Errors
/// A store error.
pub fn follow_primary(conn: &mut Connection, ctx: &Ctx) -> Result<(), Fail> {
    let row: Option<(String, String)> = conn
        .query_row("SELECT first, applied FROM source_primary", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    let Some((first, applied)) = row else {
        return Ok(());
    };
    let now = ctx.primary_source.clone().unwrap_or(first);
    if now == applied {
        return Ok(());
    }
    let tx = conn.transaction()?;
    let shared: Vec<i64> = {
        let mut stmt = tx.prepare(
            "SELECT s.entry_id FROM entry_source s JOIN entry e ON e.id = s.entry_id
             WHERE e.deleted = 0 GROUP BY s.entry_id HAVING COUNT(*) > 1 ORDER BY s.entry_id",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    let mut counts = Counts::default();
    for id in shared {
        refile(&tx, ctx, id, "the primary source changed", &mut counts)?;
    }
    tx.execute("UPDATE source_primary SET applied = ?1", params![now])?;
    tx.commit()?;
    Ok(())
}

/// Stores `r` as a new device entry of `k`, held when the owner has an entry of that kind and
/// day and has not answered the question yet.
fn insert_new(
    conn: &Connection,
    ctx: &Ctx,
    r: &Record,
    k: &Kind,
    milli: i64,
    when: &time::When,
    counts: &mut Counts,
) -> Result<(), Fail> {
    let about = conflict_ref(k.id, &when.day);
    let held = match asked_about(conn, &about)? {
        Asked::Open => true,
        Asked::Answered(Some(Keep::Mine)) => {
            conn.execute(
                "INSERT OR IGNORE INTO source_skip (source_ref, at) VALUES (?1, ?2)",
                params![r.source_ref, ctx.now],
            )?;
            return Ok(());
        }
        Asked::Answered(_) => false,
        Asked::Never => has_manual(conn, k.id, &when.day)?,
    };
    let data = serde_json::to_string(r).map_err(|e| internal(format!("encode: {e}")))?;
    conn.execute(
        "INSERT INTO source_primary (id, first, applied) VALUES (1, ?1, ?2)
         ON CONFLICT (id) DO NOTHING",
        params![r.source, ctx.primary_source.as_deref().unwrap_or(&r.source)],
    )?;
    conn.execute(
        "INSERT INTO entry (kind_id, amount_milli, at, local_at, day, words, origin, source_ref,
                            created_at, held, title, device_type, source_data)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            k.id,
            milli,
            when.at,
            when.local,
            when.day,
            words_of(r, ctx),
            format!("source:{}", r.source),
            r.source_ref,
            ctx.now,
            held,
            r.title,
            r.device_type,
            data
        ],
    )?;
    link(conn, r, conn.last_insert_rowid(), &data)?;
    if held {
        counts.held += 1;
        if matches!(asked_about(conn, &about)?, Asked::Never) {
            counts.asked.push(ask_conflict(conn, ctx, k, &when.day)?);
        }
    } else {
        counts.imported += 1;
    }
    Ok(())
}

/// Writes `r` (its type confirmed or not) into the open transaction `conn`. The entry is found
/// by the record's `source_ref` in `entry_source` whatever its origin or state, so a record is
/// never stored twice and an entry the owner deleted never comes back; a new record that is
/// another connector's entry ([`same_as`]) is linked to it instead of making one.
fn import(conn: &Connection, ctx: &Ctx, r: &Record, counts: &mut Counts) -> Result<(), Fail> {
    if skipped(conn, &r.source_ref)? {
        return Ok(());
    }
    let existing: Option<(i64, bool)> = conn
        .query_row(
            "SELECT e.id, e.deleted FROM entry_source s JOIN entry e ON e.id = s.entry_id
             WHERE s.source_ref = ?1",
            params![r.source_ref],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if existing.is_some_and(|(_, deleted)| deleted) {
        return Ok(());
    }
    let mut mapping = mapped(conn, &r.device_type)?;
    // Steps and runs go to the built-in kinds, with no question (ADR-0152).
    if mapping == Mapping::Unanswered
        && let Some(b) = builtin_of_type(&r.device_type)
        && let Some(k) = ensure_builtin(conn, ctx, b)?
    {
        map_type(conn, ctx, &r.device_type, Some(k.id))?;
        close_type_question(conn, ctx, &r.device_type, &always(ctx, &k.name))?;
        mapping = Mapping::Kind(k.id);
    }
    let kind_id = match mapping {
        Mapping::Unanswered if existing.is_none() => {
            return wait_for_type(conn, ctx, r, counts);
        }
        // Kept unfiled: the owner may file the type later in Settings.
        Mapping::Ignored if existing.is_none() => return keep_pending(conn, ctx, r),
        Mapping::Unanswered | Mapping::Ignored => return Ok(()),
        Mapping::Kind(kind_id) => kind_id,
    };
    conn.execute(
        "DELETE FROM source_pending WHERE source_ref = ?1",
        params![r.source_ref],
    )?;
    let Some(k) = kind_by_id(conn, kind_id)?.filter(|k| !k.archived) else {
        return Ok(());
    };
    // A kind that takes the day's steps already counts the steps of each activity.
    if r.device_type != STEPS && k.unit == "steps" && mapped(conn, STEPS)? == Mapping::Kind(k.id) {
        return Ok(());
    }
    let data = serde_json::to_string(r).map_err(|e| internal(format!("encode: {e}")))?;
    if let Some((id, _)) = existing {
        conn.execute(
            "UPDATE entry_source SET data = ?2 WHERE source_ref = ?1",
            params![r.source_ref, data],
        )?;
        return refile(conn, ctx, id, "re-synced from the device", counts);
    }
    if let Some(id) = same_as(conn, ctx, r, &k)? {
        link(conn, r, id, &data)?;
        counts.linked += 1;
        return refile(conn, ctx, id, "re-synced from the device", counts);
    }
    let Some(milli) = amount_for(&k, r) else {
        return Ok(());
    };
    insert_new(conn, ctx, r, &k, milli, &when_of(ctx, r), counts)
}

fn counts_json(records: usize, counts: &Counts) -> Value {
    json!({
        "records": records,
        "imported": counts.imported,
        "linked": counts.linked,
        "updated": counts.updated,
        "held": counts.held,
        "pending": counts.pending,
        "asked": counts.asked,
    })
}

/// The records of a `data.steps_day` or `data.workout` event, labelled with its connector.
fn records_of(e: &Event) -> Result<Vec<Record>, Fail> {
    let source = e.emitter.as_str();
    let payload = Value::Object(e.payload.clone());
    let bad = |err: serde_json::Error| invalid(format!("{}: {err}", e.name));
    match e.name.as_str() {
        "data.steps_day" => {
            let p: StepsDayPayload = serde_json::from_value(payload).map_err(bad)?;
            let mut out = Vec::new();
            for r in p.records {
                out.extend(steps_record(source, r)?);
            }
            Ok(out)
        }
        "data.workout" => {
            let p: WorkoutPayload = serde_json::from_value(payload).map_err(bad)?;
            p.records
                .into_iter()
                .map(|w| workout_record(source, w))
                .collect()
        }
        other => Err(invalid(format!("{DATA_TOOL} takes no event {other}"))),
    }
}

/// `activity_data`: files the records of a connector's `data.<type>` event, each by its
/// `source_ref`; idempotent on the event's id and on each record.
///
/// # Errors
/// No event, an event of another type or a payload that is not its C12 type; a store error.
pub fn consume(conn: &mut Connection, ctx: &Ctx, event_in: Option<&Event>) -> Result<Done, Fail> {
    let e = event_in.ok_or_else(|| {
        invalid(format!(
            "{DATA_TOOL} is called by the host with a data event"
        ))
    })?;
    let records = records_of(e)?;
    let seen = conn
        .query_row(
            "SELECT 1 FROM source_event WHERE id = ?1",
            params![e.id],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if seen {
        return Ok(Done::only(
            json!({"records": records.len(), "imported": 0, "repeated": true}),
        ));
    }
    let tx = conn.transaction()?;
    let mut counts = Counts::default();
    adopt(&tx, ctx, &mut counts)?;
    for r in &records {
        import(&tx, ctx, r, &mut counts)?;
    }
    refresh_type_questions(&tx, ctx)?;
    tx.execute(
        "INSERT OR IGNORE INTO source_event (id, at) VALUES (?1, ?2)",
        params![e.id, ctx.now],
    )?;
    tx.commit()?;
    Ok(Done::only(counts_json(records.len(), &counts)))
}

/// After the owner logged an entry of `k` on `day`: when a device entry of that kind and day is
/// counted and nothing was asked about them, holds the device's and opens the question; answers
/// its id.
///
/// # Errors
/// A store error.
pub fn after_manual(
    conn: &Connection,
    ctx: &Ctx,
    k: &Kind,
    day: &str,
) -> Result<Option<String>, Fail> {
    let about = conflict_ref(k.id, day);
    if !matches!(asked_about(conn, &about)?, Asked::Never) {
        return Ok(None);
    }
    let held = conn.execute(
        "UPDATE entry SET held = 1 WHERE deleted = 0 AND held = 0 AND kind_id = ?1 AND day = ?2
           AND origin LIKE 'source:%'",
        params![k.id, day],
    )?;
    if held == 0 {
        return Ok(None);
    }
    ask_conflict(conn, ctx, k, day).map(Some)
}

/// Applies an answer to a question of a source (`source_type` or `source_conflict`) in the open
/// transaction `conn`.
///
/// # Errors
/// `invalid` when the reply fits no option (the question stays open); a store error.
pub fn answer(
    conn: &Connection,
    ctx: &Ctx,
    kind_of: &str,
    draft: &str,
    reply: &str,
    options: &[String],
) -> Result<Done, Fail> {
    match kind_of {
        "source_type" => {
            let draft: TypeDraft =
                serde_json::from_str(draft).map_err(|e| internal(format!("its draft: {e}")))?;
            answer_type(conn, ctx, &draft, reply)
        }
        "source_conflict" => {
            let draft: ConflictDraft =
                serde_json::from_str(draft).map_err(|e| internal(format!("its draft: {e}")))?;
            let keep = keep_of(reply, options).ok_or_else(|| {
                invalid("the answer is keep both, keep the watch's or keep mine; the question stays open")
            })?;
            answer_conflict(conn, ctx, &draft, keep)
        }
        other => Err(internal(format!("no source question {other}"))),
    }
}

fn answer_type(conn: &Connection, ctx: &Ctx, draft: &TypeDraft, reply: &str) -> Result<Done, Fail> {
    let choice = if let Some(c) = draft.choices.iter().find(|c| c.label == reply) {
        c.clone()
    } else {
        let text = crate::store::key_of(reply);
        if let Some(k) = find_kind(conn, reply.trim().trim_matches(['«', '»']))? {
            Choice {
                label: reply.to_owned(),
                kind_id: Some(k.id),
                new_name: None,
                new_unit: None,
                ignore: false,
            }
        } else if [
            "нет",
            "не ",
            "никогда",
            "no",
            "never",
            "ignore",
            "don't",
            "игнор",
        ]
        .iter()
        .any(|w| text.starts_with(w))
        {
            Choice {
                label: reply.to_owned(),
                kind_id: None,
                new_name: None,
                new_unit: None,
                ignore: true,
            }
        } else {
            return Err(invalid(
                "the answer names one of the options or a kind of the owner's; the question stays open",
            ));
        }
    };
    let kind_id = if choice.ignore {
        None
    } else if let Some(id) = choice.kind_id {
        Some(id)
    } else if let Some(name) = &choice.new_name {
        Some(match find_kind(conn, name)? {
            Some(k) => k.id,
            None => kind::create(conn, ctx, name, choice.new_unit.as_deref(), Some("sum"))?,
        })
    } else {
        None
    };
    let mut counts = Counts::default();
    file_type(conn, ctx, &draft.device_type, kind_id, &mut counts)?;
    let kind_name = match kind_id {
        Some(id) => kind_by_id(conn, id)?.map(|k| k.name),
        None => None,
    };
    Ok(Done::only(json!({
        "source_map": {
            "device_type": draft.device_type,
            "kind": kind_name,
            "ignored": kind_id.is_none(),
        },
        "imported": counts.imported,
        "held": counts.held,
        "asked": counts.asked,
    })))
}

/// Keeps the owner's choice for `device_type`, whatever the connector: `kind_id`, or none for
/// never.
fn map_type(
    conn: &Connection,
    ctx: &Ctx,
    device_type: &str,
    kind_id: Option<i64>,
) -> Result<(), Fail> {
    conn.execute(
        "INSERT INTO source_map (device_type, kind_id, ignored, confirmed_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (device_type) DO UPDATE SET kind_id = ?2, ignored = ?3, confirmed_at = ?4",
        params![device_type, kind_id, kind_id.is_none(), ctx.now],
    )?;
    Ok(())
}

/// Files `device_type` into `kind_id` (none: never), now and for good, whatever the connector: keeps the
/// choice, moves the type's entries already filed elsewhere (each retired with a revision and its
/// record filed again; one the owner deleted stays deleted), files the records that wait, and
/// closes the type's question.
fn file_type(
    conn: &Connection,
    ctx: &Ctx,
    device_type: &str,
    kind_id: Option<i64>,
    counts: &mut Counts,
) -> Result<(), Fail> {
    let before = mapped(conn, device_type)?;
    let after = kind_id.map_or(Mapping::Ignored, Mapping::Kind);
    map_type(conn, ctx, device_type, kind_id)?;
    // The records of another type that shared a moved entry are filed again by their own type.
    let mut others = Vec::new();
    if before != after && before != Mapping::Unanswered {
        let filed: Vec<i64> = {
            let mut stmt = conn.prepare(
                "SELECT id FROM entry WHERE deleted = 0
                   AND origin LIKE 'source:%' AND device_type = ?1 AND source_data IS NOT NULL",
            )?;
            let rows = stmt.query_map(params![device_type], |r| r.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        for id in filed {
            let records = linked(conn, id)?;
            revise(conn, ctx, id, "the owner filed the device type elsewhere")?;
            conn.execute(
                "UPDATE entry SET deleted = 1, held = 0, source_ref = NULL, revision = revision + 1
                 WHERE id = ?1",
                params![id],
            )?;
            conn.execute("DELETE FROM entry_source WHERE entry_id = ?1", params![id])?;
            for r in records {
                if r.device_type == device_type {
                    keep_pending(conn, ctx, &r)?;
                } else {
                    others.push(r);
                }
            }
        }
    }
    let pending: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT data FROM source_pending WHERE device_type = ?1 ORDER BY day, source_ref",
        )?;
        let rows = stmt.query_map(params![device_type], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    if kind_id.is_some() {
        for data in pending {
            let r: Record = serde_json::from_str(&data)
                .map_err(|e| internal(format!("a pending record: {e}")))?;
            import(conn, ctx, &r, counts)?;
            conn.execute(
                "DELETE FROM source_pending WHERE source_ref = ?1",
                params![r.source_ref],
            )?;
        }
    }
    for r in &others {
        import(conn, ctx, r, counts)?;
    }
    close_type_question(
        conn,
        ctx,
        device_type,
        &filed_words(conn, ctx, device_type)?,
    )
}

/// Files the waiting records of every type a built-in kind takes (ADR-0152): the steps and runs
/// a connector sent before the kinds were built in, and their questions closed.
///
/// # Errors
/// A store error.
pub fn adopt(conn: &Connection, ctx: &Ctx, counts: &mut Counts) -> Result<(), Fail> {
    let types: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT p.device_type FROM source_pending p
               LEFT JOIN source_map m ON m.device_type = p.device_type
             WHERE m.device_type IS NULL ORDER BY p.device_type",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    for device_type in types {
        if let Some(b) = builtin_of_type(&device_type)
            && let Some(k) = ensure_builtin(conn, ctx, b)?
        {
            file_type(conn, ctx, &device_type, Some(k.id), counts)?;
        }
    }
    Ok(())
}

/// [`adopt`] and [`refresh_type_questions`] before "Waiting for you" is read.
///
/// # Errors
/// A store error.
pub fn before_waiting(conn: &Connection, ctx: &Ctx) -> Result<(), Fail> {
    adopt(conn, ctx, &mut Counts::default())?;
    refresh_type_questions(conn, ctx)
}

// ---------------------------------------------------------------------------------------------
// Settings → Plugins: where each device type goes (the owner may change his answer)

/// The arguments of `activity_source_types`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypesArgs {
    #[serde(default)]
    query: Option<String>,
}

/// The arguments of `activity_source_type_set`: the type and where it goes (`kind:<id>`, `new`, `ignore`); the form sends back its title, which is not stored.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeSetArgs {
    id: String,
    kind: String,
    #[serde(default, rename = "title")]
    _title: Option<String>,
}

/// Every type a connector has sent.
fn known_types(conn: &Connection) -> Result<Vec<String>, Fail> {
    let mut stmt = conn.prepare(
        "SELECT device_type FROM source_map UNION SELECT device_type FROM source_pending
         ORDER BY 1",
    )?;
    let rows = stmt.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// A type as the Settings list shows it: its title, where it goes, and the choices.
fn type_item(conn: &Connection, ctx: &Ctx, device_type: &str) -> Result<Value, Fail> {
    let (label, _) = type_label(device_type, ctx.ru);
    let title = capital(&label);
    let mapping = mapped(conn, device_type)?;
    let (n, _) = waiting_of(conn, device_type)?;
    // The type in the owner's words with one line on what it is, then its connectors.
    let mut shown = type_note(device_type, ctx)
        .map_or_else(|| title.clone(), |line| format!("{title} — {line}"));
    let from = senders(conn, device_type)?;
    if !from.is_empty() {
        let _ = write!(shown, " · {from}");
    }
    if n > 0 {
        let what = match mapping {
            Mapping::Unanswered => ctx.say("sources.unanswered", "waiting for your answer"),
            _ => ctx.say("sources.ignored", "not recorded"),
        };
        let _ = write!(shown, " · {what}: {n}");
    }
    let to = |name: &str| {
        if ctx.ru {
            russian::fill(russian::text("sources.to"), &[("name", name)])
        } else {
            format!("in “{name}”")
        }
    };
    let mut choices: Vec<Value> = Vec::new();
    let mut named = false;
    for k in all_kinds(conn)?
        .into_iter()
        .filter(|k| (!k.archived && may_take(k, device_type)) || mapping == Mapping::Kind(k.id))
    {
        named |= crate::store::key_of(&k.name) == crate::store::key_of(&title);
        choices.push(json!({"value": format!("kind:{}", k.id), "label": to(&k.name)}));
    }
    if !named {
        let label = if ctx.ru {
            russian::fill(russian::text("sources.new"), &[("name", &title)])
        } else {
            format!("in a new kind “{title}”")
        };
        choices.push(json!({"value": "new", "label": label}));
    }
    choices.push(json!({"value": "ignore", "label": ctx.say("sources.ignore", "don't record")}));
    let value = match mapping {
        Mapping::Kind(id) => format!("kind:{id}"),
        Mapping::Ignored => "ignore".to_owned(),
        Mapping::Unanswered => {
            choices
                .push(json!({"value": "ask", "label": ctx.say("sources.ask", "not decided yet")}));
            "ask".to_owned()
        }
    };
    Ok(json!({
        "id": device_type,
        "title": shown,
        "kind": value,
        "labels": {"kind": ctx.say("sources.kind", "Record in")},
        "choices": {"kind": choices},
        "order": ["kind"],
    }))
}

/// `activity_source_types`: every type a connector has sent and where it goes, for Settings
/// → Plugins; with `query`, those whose name holds it.
///
/// # Errors
/// A store error.
pub fn types(conn: &Connection, ctx: &Ctx, args: &TypesArgs) -> Result<Value, Fail> {
    let query = args
        .query
        .as_deref()
        .map_or_else(String::new, crate::store::key_of);
    let mut items = Vec::new();
    for device_type in known_types(conn)? {
        let (label, _) = type_label(&device_type, ctx.ru);
        if query.is_empty() || label.contains(&query) || device_type.contains(&query) {
            items.push(type_item(conn, ctx, &device_type)?);
        }
    }
    let hint = if items.is_empty() {
        ctx.say("sources.none", "No watch has sent a workout yet.")
    } else {
        ctx.say(
            "sources.hint",
            "Where the workouts of each type from your watch go. A change holds for all later ones and moves those already recorded.",
        )
    };
    Ok(json!({"items": items, "hint": hint}))
}

/// `activity_source_type_set`: the owner files a device type elsewhere from Settings: into one of
/// his kinds, a new kind of the type's name, or never; the type's entries move with it.
///
/// # Errors
/// An unknown type or choice, an archived kind, a store error.
pub fn type_set(conn: &mut Connection, ctx: &Ctx, args: &TypeSetArgs) -> Result<Done, Fail> {
    let device_type = args.id.as_str();
    let tx = conn.transaction()?;
    if !known_types(&tx)?.iter().any(|t| t == device_type) {
        return Err(not_found(format!("no device type {device_type}")));
    }
    let kind_id = match args.kind.as_str() {
        "ignore" => None,
        "ask" => {
            if mapped(&tx, device_type)? != Mapping::Unanswered {
                return Err(invalid("the type is filed already: choose a kind or never"));
            }
            let saved = type_item(&tx, ctx, device_type)?;
            tx.commit()?;
            return Ok(Done::only(json!({"saved": saved})));
        }
        "new" => {
            let (label, unit) = type_label(device_type, ctx.ru);
            let title = capital(&label);
            Some(match find_kind(&tx, &title)? {
                Some(k) => k.id,
                None => kind::create(&tx, ctx, &title, Some(unit), Some("sum"))?,
            })
        }
        other => {
            let id = other
                .strip_prefix("kind:")
                .and_then(|n| n.parse::<i64>().ok())
                .ok_or_else(|| invalid(format!("kind {other:?} is kind:<id>, new or ignore")))?;
            let k = kind_by_id(&tx, id)?.ok_or_else(|| not_found(format!("no kind {id}")))?;
            if k.archived {
                return Err(invalid(format!("the kind {:?} is archived", k.name)));
            }
            Some(k.id)
        }
    };
    let mut counts = Counts::default();
    file_type(&tx, ctx, device_type, kind_id, &mut counts)?;
    let saved = type_item(&tx, ctx, device_type)?;
    tx.commit()?;
    Ok(Done::only(
        json!({"saved": saved, "imported": counts.imported, "held": counts.held}),
    ))
}

fn answer_conflict(
    conn: &Connection,
    ctx: &Ctx,
    draft: &ConflictDraft,
    keep: Keep,
) -> Result<Done, Fail> {
    let (kind, day) = (draft.kind_id, draft.day.as_str());
    let device: Vec<(i64, String)> = {
        let mut stmt = conn.prepare(
            "SELECT id, IFNULL(source_ref, '') FROM entry WHERE deleted = 0 AND kind_id = ?1
               AND day = ?2 AND origin LIKE 'source:%'",
        )?;
        let rows = stmt.query_map(params![kind, day], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    let mine: Vec<i64> = {
        let mut stmt = conn.prepare(
            "SELECT id FROM entry WHERE deleted = 0 AND kind_id = ?1 AND day = ?2
               AND origin IN ('chat', 'web')",
        )?;
        let rows = stmt.query_map(params![kind, day], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    let mut deleted = Vec::new();
    match keep {
        Keep::Both | Keep::Device => {
            for (id, _) in &device {
                conn.execute("UPDATE entry SET held = 0 WHERE id = ?1", params![id])?;
            }
            if keep == Keep::Device {
                for id in &mine {
                    revise(conn, ctx, *id, "the owner kept the watch's entry")?;
                    conn.execute(
                        "UPDATE entry SET deleted = 1, revision = revision + 1 WHERE id = ?1",
                        params![id],
                    )?;
                    deleted.push(*id);
                }
            }
        }
        Keep::Mine => {
            for (id, source_ref) in &device {
                revise(conn, ctx, *id, "the owner kept their own entry")?;
                conn.execute(
                    "UPDATE entry SET deleted = 1, held = 0, revision = revision + 1 WHERE id = ?1",
                    params![id],
                )?;
                if !source_ref.is_empty() {
                    conn.execute(
                        "INSERT OR IGNORE INTO source_skip (source_ref, at) VALUES (?1, ?2)",
                        params![source_ref, ctx.now],
                    )?;
                }
                deleted.push(*id);
            }
        }
    }
    let kept = match keep {
        Keep::Both => "both",
        Keep::Device => "device",
        Keep::Mine => "mine",
    };
    Ok(Done::only(
        json!({"kept": kept, "day": day, "deleted": deleted}),
    ))
}
