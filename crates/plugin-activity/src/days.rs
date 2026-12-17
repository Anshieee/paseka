//! The plugin's days of C12 1.2.0 (ADR-0187): the layers `steps`, `sleep` and `weight` of the
//! dashboard's calendar, one cell per day.
//!
//! - `steps`: the built-in "Steps" kind judged against its day goal exactly as `activity_period`
//!   marks its days ([`state_of`] of the day's value), with the day's other kinds as its lines;
//! - `sleep`: the day's night as `activity_sleep` picks last night, judged against the optional
//!   setting `sleep_goal_hours` (a minimum);
//! - `weight`: the day's last weigh-in as `activity_weight`'s day series picks it, judged against
//!   the optional setting `weight_goal_kg` (a ceiling).
//!
//! A layer without its goal set is `open` on a day with data, never judged by a default the
//! owner did not choose. Every number is an integer of the layer's own unit (whole steps,
//! minutes, tenths of a kilogram), so a cell's number, its text and its state agree.

use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::source::STEPS;
use crate::tools::{
    Calls, Ctx, Entry, Fail, Kind, all_kinds, entries_between, goal_on, invalid, state_of,
    unit_label, value_of,
};
use crate::{amount, sleep, time, weight};

/// The most days one call covers: a month grid of six weeks.
pub const MOST_DAYS: i64 = 42;
/// The most characters of a cell's line (C12 `DayCell.lines`).
const LINE_MAX: usize = 120;
/// The most lines of a cell.
const LINES_MAX: usize = 3;
/// The setting of the sleep goal, hours a night at least; empty is no goal.
pub const SLEEP_GOAL: &str = "sleep_goal_hours";
/// The setting of the weight goal, kg at most; empty is no goal.
pub const WEIGHT_GOAL: &str = "weight_goal_kg";

/// The arguments of `activity_days`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DaysArgs {
    from: String,
    to: String,
    today: String,
}

/// The day counts of a call: `from`, `to` and the host's logical `today`.
#[derive(Debug, Clone, Copy)]
struct Range {
    from: i64,
    to: i64,
    today: i64,
}

impl Range {
    /// The range of `args`, at most [`MOST_DAYS`] days, `to` not before `from`.
    fn of(args: &DaysArgs) -> Result<Self, Fail> {
        let day = |text: &str, what: &str| {
            time::parse_date(text).ok_or_else(|| invalid(format!("{what} must be YYYY-MM-DD")))
        };
        let range = Self {
            from: day(&args.from, "from")?,
            to: day(&args.to, "to")?,
            today: day(&args.today, "today")?,
        };
        if range.to < range.from {
            return Err(invalid("to must not be before from"));
        }
        if range.to - range.from + 1 > MOST_DAYS {
            return Err(invalid(format!("at most {MOST_DAYS} days")));
        }
        Ok(range)
    }
}

/// A layer's totals over its finished days, in the layer's integer unit: the summed values, how
/// many days had one, and the days met and judged.
#[derive(Debug, Default)]
struct Tally {
    sum: i64,
    valued: i64,
    met: u32,
    judged: u32,
}

impl Tally {
    fn add(&mut self, value: Option<i64>, state: &str) {
        if let Some(v) = value {
            self.sum += v;
            self.valued += 1;
        }
        if state == "met" {
            self.met += 1;
        }
        if matches!(state, "met" | "missed") {
            self.judged += 1;
        }
    }

    /// C12 `DayTotal`: the sum (only `with_sum`) and the mean rounded to the nearest unit, each
    /// with its text by `shown`, when a finished day has a value; the days met and judged.
    fn json(&self, with_sum: bool, shown: &dyn Fn(i64) -> (Value, String)) -> Value {
        let mut out = Map::new();
        if self.valued > 0 {
            if with_sum {
                let (value, text) = shown(self.sum);
                out.insert("sum".to_owned(), value);
                out.insert("sum_text".to_owned(), json!(text));
            }
            let mean = (self.sum + self.valued / 2).div_euclid(self.valued);
            let (value, text) = shown(mean);
            out.insert("average".to_owned(), value);
            out.insert("average_text".to_owned(), json!(text));
        }
        out.insert("met".to_owned(), json!(self.met));
        out.insert("judged".to_owned(), json!(self.judged));
        Value::Object(out)
    }
}

/// C12 `DayCell`: the day, its state, its value with its text, and its lines.
fn cell(day: &str, state: &str, shown: Option<(Value, String)>, lines: Vec<String>) -> Value {
    let mut out = Map::new();
    out.insert("day".to_owned(), json!(day));
    out.insert("state".to_owned(), json!(state));
    if let Some((value, text)) = shown {
        out.insert("value".to_owned(), value);
        out.insert("text".to_owned(), Value::String(text));
    }
    let lines: Vec<Value> = lines
        .into_iter()
        .filter(|l| !l.trim().is_empty())
        .take(LINES_MAX)
        .map(|l| Value::String(l.chars().take(LINE_MAX).collect()))
        .collect();
    if !lines.is_empty() {
        out.insert("lines".to_owned(), Value::Array(lines));
    }
    Value::Object(out)
}

/// A day with nothing recorded.
fn empty(day: &str) -> Value {
    cell(day, "no_data", None, Vec::new())
}

/// C12 `DayLayer` of `id` with its label and unit from `locale.json`.
fn layer(
    ctx: &Ctx,
    id: &str,
    label_en: &str,
    unit_en: &str,
    cells: Vec<Value>,
    total: Value,
) -> Value {
    let mut out = Map::new();
    out.insert("id".to_owned(), json!(id));
    let label = ctx.word(&format!("days.{id}.label"), label_en);
    out.insert("label".to_owned(), json!(label));
    let unit = ctx.word(&format!("days.{id}.unit"), unit_en);
    out.insert("unit".to_owned(), json!(unit));
    out.insert("days".to_owned(), Value::Array(cells));
    out.insert("total".to_owned(), total);
    Value::Object(out)
}

/// The state of a day with a value: a finished day `met` or `missed` against its goal, `open`
/// without one; today `met` only when `irreversible` says nothing left of it can undo the goal,
/// else `open`.
fn judged(n: i64, today: i64, met: Option<bool>, irreversible: bool) -> &'static str {
    match met {
        Some(true) if n < today || irreversible => "met",
        Some(false) if n < today => "missed",
        _ => "open",
    }
}

/// The thousandths of a goal setting in force on `day`: decimal text above 0; none when empty
/// or not a number.
fn goal_setting(ctx: &Ctx, key: &str, day: &str) -> Option<i64> {
    ctx.setting_on(key, day)
        .and_then(|text| amount::parse(&text).ok())
}

/// Whole steps as a value and its text: `10 000`.
fn steps_shown(steps: i64, ctx: &Ctx) -> (Value, String) {
    (json!(steps), amount::shown(steps * amount::SCALE, ctx.ru))
}

/// Minutes of sleep as hours to two decimals and `h:mm`: `7.08`, `7:05`.
fn hours_shown(minutes: i64) -> (Value, String) {
    let hundredths = (minutes * 100 + 30).div_euclid(60);
    (
        amount::number(hundredths * 10),
        format!("{}:{:02}", minutes.div_euclid(60), minutes.rem_euclid(60)),
    )
}

/// Tenths of a kilogram as kg and its text with one decimal: `81,6` in Russian, `81.6` in
/// English.
fn kg_shown(tenths: i64, ctx: &Ctx) -> (Value, String) {
    let mark = if ctx.ru { ',' } else { '.' };
    (
        amount::number(tenths * 100),
        format!("{}{mark}{}", tenths.div_euclid(10), tenths.rem_euclid(10)),
    )
}

/// The lines of a day of steps: each other kind of the day with its value, `running 5.2 km`, in
/// the owner's order.
fn workout_lines(kinds: &[Kind], steps: Option<&Kind>, of_day: &[Entry], ctx: &Ctx) -> Vec<String> {
    kinds
        .iter()
        .filter(|k| steps.is_none_or(|s| s.id != k.id))
        .filter(|k| of_day.iter().any(|e| e.kind_id == k.id))
        .take(LINES_MAX)
        .map(|k| {
            format!(
                "{} {} {}",
                k.name,
                amount::shown(value_of(k, of_day), ctx.ru),
                unit_label(&k.unit, ctx.ru)
            )
        })
        .collect()
}

/// The layer `steps`: a day with an entry of any kind has data; its value is the built-in
/// "Steps" kind's (0 without a Steps entry while a day goal is in force), judged against its day
/// goal as `activity_period` judges it; the other kinds are its lines. Today is `met` once a goal
/// without a maximum is reached.
fn steps_layer(conn: &Connection, ctx: &Ctx, r: Range) -> Result<Value, Fail> {
    let kinds = all_kinds(conn)?;
    let steps = kinds
        .iter()
        .find(|k| !k.archived && k.builtin.as_deref() == Some(STEPS));
    let entries = entries_between(conn, &time::date(r.from), &time::date(r.to))?;
    let mut cells = Vec::new();
    let mut tally = Tally::default();
    for n in r.from..=r.to {
        let day = time::date(n);
        let of_day: Vec<Entry> = entries.iter().filter(|e| e.day == day).cloned().collect();
        if n > r.today || of_day.is_empty() {
            cells.push(empty(&day));
            continue;
        }
        // As `activity_period` judges a day: with a day goal of Steps in force, a day of other
        // kinds only counts its steps as 0; without a goal and without steps it is not judged.
        let mut value = None;
        let mut state = "open";
        if let Some(k) = steps {
            let goal = goal_on(conn, k.id, "day", &day)?;
            if goal.is_some() || of_day.iter().any(|e| e.kind_id == k.id) {
                let milli = value_of(k, &of_day);
                let met = goal.map(|g| state_of(milli, g) == "met");
                let irreversible = goal.is_some_and(|g| g.max.is_none());
                value = Some((milli + amount::SCALE / 2).div_euclid(amount::SCALE));
                state = judged(n, r.today, met, irreversible);
            }
        }
        if n < r.today {
            tally.add(value, state);
        }
        let lines = workout_lines(&kinds, steps, &of_day, ctx);
        cells.push(cell(&day, state, value.map(|v| steps_shown(v, ctx)), lines));
    }
    let total = tally.json(true, &|v| steps_shown(v, ctx));
    Ok(layer(ctx, "steps", "Sport / steps", "steps", cells, total))
}

/// The layer `sleep`: the day's night in hours, met when it is at least the goal of
/// `sleep_goal_hours` in force that day; last night is over, so today's is judged too. Its line
/// is bed and waking: `23:50 – 06:55`.
fn sleep_layer(ctx: &Ctx, host: &mut Calls<'_>, r: Range) -> Result<Value, Fail> {
    let nights = sleep::nights(host, &time::date(r.from), &time::date(r.to))?;
    let mut cells = Vec::new();
    let mut tally = Tally::default();
    for n in r.from..=r.to {
        let day = time::date(n);
        let night = nights.iter().find(|s| s.day == day);
        let Some(night) = night.filter(|_| n <= r.today) else {
            cells.push(empty(&day));
            continue;
        };
        let minutes = (night.seconds + 30).div_euclid(60);
        // The goal in thousandths of an hour, as minutes: 7.5 h is 450 min.
        let goal = goal_setting(ctx, SLEEP_GOAL, &day).map(|milli| (milli * 60 + 500) / 1000);
        let state = judged(n, r.today, goal.map(|g| minutes >= g), true);
        if n < r.today {
            tally.add(Some(minutes), state);
        }
        let line = format!(
            "{} – {}",
            night.start_local.get(11..16).unwrap_or_default(),
            night.end_local.get(11..16).unwrap_or_default()
        );
        cells.push(cell(&day, state, Some(hours_shown(minutes)), vec![line]));
    }
    let total = tally.json(false, &hours_shown);
    Ok(layer(ctx, "sleep", "Sleep", "h", cells, total))
}

/// The layer `weight`: the day's last weigh-in in kg, met when it is at most the ceiling of
/// `weight_goal_kg` in force that day; today, while it runs, is `open`.
fn weight_layer(ctx: &Ctx, host: &mut Calls<'_>, r: Range) -> Result<Value, Fail> {
    let weights = weight::by_day(host, &time::date(r.from), &time::date(r.to))?;
    let mut cells = Vec::new();
    let mut tally = Tally::default();
    for n in r.from..=r.to {
        let day = time::date(n);
        let grams = weights.iter().find(|(d, _)| *d == day).map(|(_, g)| *g);
        let Some(grams) = grams.filter(|_| n <= r.today) else {
            cells.push(empty(&day));
            continue;
        };
        let tenths = (grams + 50).div_euclid(100);
        // The ceiling in thousandths of a kg, grams; judged on the weight as shown.
        let goal = goal_setting(ctx, WEIGHT_GOAL, &day);
        let state = judged(n, r.today, goal.map(|g| tenths * 100 <= g), false);
        if n < r.today {
            tally.add(Some(tenths), state);
        }
        cells.push(cell(&day, state, Some(kg_shown(tenths, ctx)), Vec::new()));
    }
    let total = tally.json(false, &|v| kg_shown(v, ctx));
    Ok(layer(ctx, "weight", "Weight", "kg", cells, total))
}

/// `activity_days`: C12 `Days` of `from` to `to` (at most 42 days) with the layers `steps`,
/// `sleep` and `weight`; the totals count the finished days only, those before `today`. Sleep
/// and weight are read from the core's data layer with `data_query`.
///
/// # Errors
/// A malformed day, a reversed range or one over 42 days; a store error; the refusal of
/// `data_query`.
pub fn days(
    conn: &Connection,
    ctx: &Ctx,
    host: &mut Calls<'_>,
    args: &DaysArgs,
) -> Result<Value, Fail> {
    let r = Range::of(args)?;
    let layers = vec![
        steps_layer(conn, ctx, r)?,
        sleep_layer(ctx, host, r)?,
        weight_layer(ctx, host, r)?,
    ];
    Ok(json!({"from": args.from, "to": args.to, "layers": layers}))
}
