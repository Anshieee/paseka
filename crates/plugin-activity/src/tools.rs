//! The tools of ADR-0141 phase 1 over the store (ADR-0147): the request's context, refusals, the
//! dispatch, the kinds, entries and goals as the store keeps them, and the values of a day and a
//! week every view is built from. The writes are in [`crate::entry`] and [`crate::kind`], the
//! views in [`crate::report`].

use paseka_contracts::generated::c12::{EventOut, RefusalCode};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::{amount, entry, kind, report, russian, time};

/// A refusal: its C12 code and one line for the reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail {
    /// The code.
    pub code: RefusalCode,
    /// The reason.
    pub message: String,
}

/// An `invalid` refusal.
pub fn invalid(message: impl Into<String>) -> Fail {
    Fail {
        code: RefusalCode::Invalid,
        message: message.into(),
    }
}

/// An `internal` refusal.
pub fn internal(message: impl Into<String>) -> Fail {
    Fail {
        code: RefusalCode::Internal,
        message: message.into(),
    }
}

/// A `not_found` refusal.
pub fn not_found(message: impl Into<String>) -> Fail {
    Fail {
        code: RefusalCode::NotFound,
        message: message.into(),
    }
}

impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Self {
        internal(format!("store: {e}"))
    }
}

/// The host's tools a run may call (C12 `Call`, ADR-0129 section 7): a tool's name and arguments
/// in, its result or its refusal out.
pub type Calls<'a> = dyn FnMut(&str, Value) -> Result<Value, Fail> + 'a;

/// What a tool answers: its result and the events of its change.
#[derive(Debug, Clone, PartialEq)]
pub struct Done {
    /// The result.
    pub result: Value,
    /// The events to emit.
    pub events: Vec<EventOut>,
}

impl Done {
    /// A result without events.
    pub fn only(result: Value) -> Self {
        Self {
            result,
            events: Vec::new(),
        }
    }
}

/// The request's clock, day and language as a tool sees them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ctx {
    /// The host's time, Unix seconds.
    pub now: i64,
    /// The owner's UTC offset at `now`, seconds.
    pub offset: i64,
    /// The day boundary, seconds after midnight.
    pub day_start: i64,
    /// The logical day of `now`.
    pub day: String,
    /// Whether the asked language is Russian (else English).
    pub ru: bool,
    /// The package's `locale.json`: a text by key, `{en, ru}`; empty when the package has none.
    pub words: Map<String, Value>,
    /// The setting `primary_source`, a connector's name; none when unset.
    pub primary_source: Option<String>,
    /// The owner's current settings, key to text.
    pub settings: Map<String, Value>,
    /// The history of the dated settings as `(key, valid_from, value)`.
    pub dated: Vec<(String, String, String)>,
}

impl Ctx {
    /// The text of `key` from `locale.ru.txt` when Russian is asked, else `en`.
    pub fn say<'a>(&self, key: &'a str, en: &'a str) -> &'a str {
        if self.ru { russian::text(key) } else { en }
    }

    /// The text of `key` from the package's `locale.json` in the asked language, else `en`.
    pub fn word<'a>(&'a self, key: &str, en: &'a str) -> &'a str {
        let lang = if self.ru { "ru" } else { "en" };
        self.words
            .get(key)
            .and_then(|t| t.get(lang))
            .and_then(Value::as_str)
            .unwrap_or(en)
    }

    /// A day with its month as the dashboard writes it (`Jan 15`, in Russian the day first): the month's short
    /// name from `locale.json` (`month.1` to `month.12`).
    pub fn day_month(&self, days: i64) -> String {
        let text = time::date(days);
        let (m, d) = (&text[5..7], text[8..10].trim_start_matches('0'));
        let en = match m {
            "01" => "Jan",
            "02" => "Feb",
            "03" => "Mar",
            "04" => "Apr",
            "05" => "May",
            "06" => "Jun",
            "07" => "Jul",
            "08" => "Aug",
            "09" => "Sep",
            "10" => "Oct",
            "11" => "Nov",
            _ => "Dec",
        };
        let key = format!("month.{}", m.trim_start_matches('0'));
        let month = self.word(&key, en);
        if self.ru {
            format!("{d} {month}")
        } else {
            format!("{month} {d}")
        }
    }

    /// The day count of `day` when given, else of today.
    ///
    /// # Errors
    /// `day` is not `YYYY-MM-DD`.
    pub fn day_or_today(&self, day: Option<&str>) -> Result<i64, Fail> {
        let text = day.unwrap_or(&self.day);
        time::parse_date(text).ok_or_else(|| invalid(format!("day {text:?} is not YYYY-MM-DD")))
    }

    /// The day count of today.
    pub fn today(&self) -> i64 {
        time::parse_date(&self.day).unwrap_or(0)
    }

    /// The text of setting `key` in force on `day`: the dated history when it has one, else the
    /// current value; none when it is empty.
    pub fn setting_on(&self, key: &str, day: &str) -> Option<String> {
        let history: Vec<&(String, String, String)> =
            self.dated.iter().filter(|(k, _, _)| k == key).collect();
        let value = if history.is_empty() {
            self.settings
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_owned)
        } else {
            history
                .iter()
                .filter(|(_, from, _)| from.as_str() <= day)
                .max_by(|a, b| a.1.cmp(&b.1))
                .map(|(_, _, v)| v.clone())
        };
        value.filter(|v| !v.trim().is_empty())
    }
}

/// The arguments of a tool as `T`.
///
/// # Errors
/// `invalid` naming the field.
pub fn parse<T: DeserializeOwned>(args: &Map<String, Value>) -> Result<T, Fail> {
    serde_json::from_value(Value::Object(args.clone()))
        .map_err(|e| invalid(format!("arguments: {e}")))
}

/// The most characters of a `notify` text.
pub const NOTIFY_MAX: usize = 280;

/// A `notify` event of `text`, cut at a word to [`NOTIFY_MAX`] characters ending in "…".
pub fn notify(text: &str) -> EventOut {
    let mut payload = Map::new();
    payload.insert("text".to_owned(), json!(cut(text, NOTIFY_MAX)));
    EventOut {
        name: "notify".to_owned(),
        day: None,
        payload,
    }
}

/// `text` whole when it has at most `max` characters, else its words that fit before "…".
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max.saturating_sub(1)).collect();
    let kept = if chars.next().is_some_and(char::is_whitespace) {
        head.trim_end()
    } else {
        head.rfind(char::is_whitespace)
            .map_or(head.as_str(), |i| head[..i].trim_end())
    };
    format!("{kept}…")
}

/// Runs `tool` with `args`.
///
/// # Errors
/// The tool's refusal: unknown tool, invalid arguments, a failed check, a missing record.
pub fn call(
    conn: &mut Connection,
    ctx: &Ctx,
    host: &mut Calls<'_>,
    tool: &str,
    args: &Map<String, Value>,
) -> Result<Done, Fail> {
    match tool {
        "activity_log" => entry::log(conn, ctx, &parse(args)?),
        "activity_correct" => entry::correct(conn, ctx, &parse(args)?),
        "activity_waiting" => entry::waiting(conn, ctx, &parse(args)?),
        "activity_kinds" => kind::kinds(conn, ctx, &parse(args)?).map(Done::only),
        "activity_kind_upsert" => kind::upsert(conn, ctx, &parse(args)?).map(Done::only),
        "activity_goal_set" => kind::goal_set(conn, ctx, &parse(args)?).map(Done::only),
        "activity_day" => report::day(conn, ctx, &parse(args)?).map(Done::only),
        "activity_period" => report::period(conn, ctx, &parse(args)?).map(Done::only),
        "activity_goals" => report::goals(conn, ctx, &parse(args)?).map(Done::only),
        "activity_evening" => report::evening(conn, ctx, &parse(args)?),
        "activity_source_types" => crate::source::types(conn, ctx, &parse(args)?).map(Done::only),
        "activity_source_type_set" => crate::source::type_set(conn, ctx, &parse(args)?),
        "activity_weight_log" => crate::weight::log(conn, ctx, host, &parse(args)?),
        "activity_weight_correct" => crate::weight::correct(ctx, host, &parse(args)?),
        "activity_weight" => crate::weight::report(ctx, host, &parse(args)?).map(Done::only),
        "activity_sleep_log" => crate::sleep::log(conn, ctx, host, &parse(args)?),
        "activity_sleep_correct" => crate::sleep::correct(ctx, host, &parse(args)?),
        "activity_sleep" => crate::sleep::report(ctx, host, &parse(args)?).map(Done::only),
        "activity_days" => crate::days::days(conn, ctx, host, &parse(args)?).map(Done::only),
        crate::source::DATA_TOOL => Err(invalid(format!(
            "{} is called by the host with a data event",
            crate::source::DATA_TOOL
        ))),
        other => Err(Fail {
            code: RefusalCode::UnknownTool,
            message: format!("no tool {other}"),
        }),
    }
}

// ---------------------------------------------------------------------------------------------
// Units

/// The units a kind may have besides a free one the owner names (ADR-0141 section 2).
pub const UNITS: [&str; 5] = ["count", "steps", "min", "km", "m"];

/// The unit of the owner's word: one of [`UNITS`] for a known word, else the word itself.
pub fn unit_of(word: &str) -> String {
    let key = crate::store::key_of(word);
    let known = match key.trim_end_matches('.') {
        "" | "count" | "times" | "reps" | "раз" | "раза" | "повторений" | "повторения" | "шт" => {
            "count"
        }
        "steps" | "step" | "шаги" | "шагов" | "шаг" | "шага" => "steps",
        "min" | "mins" | "minutes" | "minute" | "мин" | "минут" | "минуты" | "минута" => {
            "min"
        }
        "km" | "км" | "километров" | "километра" | "километры" => {
            "km"
        }
        "m" | "м" | "метров" | "метра" | "метры" => "m",
        _ => return word.trim().to_owned(),
    };
    known.to_owned()
}

/// A unit as the owner reads it.
pub fn unit_label(unit: &str, ru: bool) -> String {
    let label = match (unit, ru) {
        ("count", true) => russian::text("unit.count"),
        ("count", false) => "times",
        ("steps", true) => russian::text("unit.steps"),
        ("min", true) => russian::text("unit.min"),
        ("km", true) => russian::text("unit.km"),
        ("m", true) => russian::text("unit.m"),
        _ => unit,
    };
    label.to_owned()
}

/// The first letter of `text` in upper case.
pub fn capital(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

// ---------------------------------------------------------------------------------------------
// Kinds

/// A kind of activity as the store keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kind {
    /// Its id.
    pub id: i64,
    /// Its key, the lower-case name.
    pub key: String,
    /// Its name in the owner's words.
    pub name: String,
    /// Its aliases, lower case.
    pub aliases: Vec<String>,
    /// One of [`UNITS`] or a free unit.
    pub unit: String,
    /// `sum` or `max`: how a day adds up.
    pub aggregate: String,
    /// Whether a goal of it is done in one go (no pace through the day, ADR-0143).
    pub one_go: bool,
    /// Whether the owner archived it.
    pub archived: bool,
    /// The built-in kind it is (`steps`, `running`, ADR-0152), none for the owner's own.
    pub builtin: Option<String>,
    /// Whether the tables show it: one of [`SHOWN`], `auto` by default.
    pub shown: String,
    /// When it was created, Unix seconds.
    pub created_at: i64,
}

impl Kind {
    /// The kind as the views name its column: `Push-ups, times`.
    pub fn label(&self, ru: bool) -> String {
        format!("{}, {}", capital(&self.name), unit_label(&self.unit, ru))
    }

    /// Whether a day of it is its best entry rather than the sum.
    pub fn is_max(&self) -> bool {
        self.aggregate == "max"
    }
}

const KIND_SELECT: &str =
    "SELECT id, key, name, aliases, unit, aggregate, one_go, archived, builtin, shown, created_at
     FROM kind";

fn kind_row(r: &Row<'_>) -> rusqlite::Result<Kind> {
    let aliases: String = r.get(3)?;
    Ok(Kind {
        id: r.get(0)?,
        key: r.get(1)?,
        name: r.get(2)?,
        aliases: serde_json::from_str(&aliases).unwrap_or_default(),
        unit: r.get(4)?,
        aggregate: r.get(5)?,
        one_go: r.get(6)?,
        archived: r.get(7)?,
        builtin: r.get(8)?,
        shown: r.get(9)?,
        created_at: r.get(10)?,
    })
}

/// Every kind, archived ones included, in the owner's order.
///
/// # Errors
/// A store error.
pub fn all_kinds(conn: &Connection) -> Result<Vec<Kind>, Fail> {
    let mut stmt = conn.prepare(&format!("{KIND_SELECT} ORDER BY position, id"))?;
    let rows = stmt.query_map([], kind_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The kind `id`, if any.
///
/// # Errors
/// A store error.
pub fn kind_by_id(conn: &Connection, id: i64) -> Result<Option<Kind>, Fail> {
    Ok(conn
        .query_row(
            &format!("{KIND_SELECT} WHERE id = ?1"),
            params![id],
            kind_row,
        )
        .optional()?)
}

/// The kind named or aliased `name`, archived ones included.
///
/// # Errors
/// A store error.
pub fn find_kind(conn: &Connection, name: &str) -> Result<Option<Kind>, Fail> {
    let key = crate::store::key_of(name);
    if key.is_empty() {
        return Ok(None);
    }
    let all = all_kinds(conn)?;
    Ok(all
        .iter()
        .find(|k| k.key == key)
        .or_else(|| all.iter().find(|k| k.aliases.contains(&key)))
        .cloned())
}

/// The names of the live kinds, for a refusal or a question.
///
/// # Errors
/// A store error.
pub fn kind_names(conn: &Connection) -> Result<String, Fail> {
    let names: Vec<String> = all_kinds(conn)?
        .into_iter()
        .filter(|k| !k.archived)
        .map(|k| k.name)
        .collect();
    Ok(if names.is_empty() {
        "none yet".to_owned()
    } else {
        names.join(", ")
    })
}

// ---------------------------------------------------------------------------------------------
// Entries

/// One entry as the store keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its id.
    pub id: i64,
    /// Its kind's id.
    pub kind_id: i64,
    /// The amount in thousandths of the kind's unit.
    pub milli: i64,
    /// When, Unix seconds.
    pub at: i64,
    /// When, local `YYYY-MM-DD HH:MM`.
    pub local_at: String,
    /// Its logical day.
    pub day: String,
    /// The owner's words verbatim.
    pub words: String,
    /// `chat`, `web`, or a source's `source:<name>` (phase 2).
    pub origin: String,
    /// Its revision, 1 when never corrected.
    pub revision: i64,
    /// A device's title of the activity: data, never the owner's words.
    pub title: Option<String>,
    /// A source entry's record (JSON, data): the figures of a run (ADR-0152).
    pub source_data: Option<String>,
}

impl Entry {
    /// The connector of a source entry, none for the owner's own.
    pub fn source(&self) -> Option<&str> {
        self.origin.strip_prefix("source:")
    }
}

const ENTRY_SELECT: &str = "SELECT id, kind_id, amount_milli, at, local_at, day, words, origin, revision, title, source_data FROM entry";

fn entry_row(r: &Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: r.get(0)?,
        kind_id: r.get(1)?,
        milli: r.get(2)?,
        at: r.get(3)?,
        local_at: r.get(4)?,
        day: r.get(5)?,
        words: r.get(6)?,
        origin: r.get(7)?,
        revision: r.get(8)?,
        title: r.get(9)?,
        source_data: r.get(10)?,
    })
}

/// The live entries of the days `from..=to`, oldest first; a device entry held for the owner's
/// answer (ADR-0147 phase 2) is not one of them.
///
/// # Errors
/// A store error.
pub fn entries_between(conn: &Connection, from: &str, to: &str) -> Result<Vec<Entry>, Fail> {
    let mut stmt = conn.prepare(&format!(
        "{ENTRY_SELECT} WHERE deleted = 0 AND held = 0 AND day >= ?1 AND day <= ?2 ORDER BY at, id"
    ))?;
    let rows = stmt.query_map(params![from, to], entry_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The live entry `id`, if any (a held one is not live until the owner answers).
///
/// # Errors
/// A store error.
pub fn entry_by_id(conn: &Connection, id: i64) -> Result<Option<Entry>, Fail> {
    Ok(conn
        .query_row(
            &format!("{ENTRY_SELECT} WHERE deleted = 0 AND held = 0 AND id = ?1"),
            params![id],
            entry_row,
        )
        .optional()?)
}

/// An entry as the tools answer it: its amount for the agent, and a `detail` line for the tab.
pub fn entry_json(e: &Entry, k: Option<&Kind>, ctx: &Ctx) -> Value {
    let (name, unit) = k.map_or_else(
        || ("?".to_owned(), String::new()),
        |k| (k.name.clone(), unit_label(&k.unit, ctx.ru)),
    );
    let mut detail = format!("{} {unit} · {name}", amount::shown(e.milli, ctx.ru));
    let mut out = json!({
        "id": e.id,
        "kind": name,
        "kind_id": e.kind_id,
        "amount": amount::number(e.milli),
        "unit": unit,
        "words": e.words,
        "day": e.day,
        "local_at": e.local_at,
        "origin": e.origin,
        "revision": e.revision,
    });
    if let Some(source) = e.source() {
        detail.push_str(" · ");
        detail.push_str(&crate::source::source_label(source));
        out["source"] = json!(source);
        if let Some(title) = &e.title {
            out["title"] = json!(title);
        }
        if k.is_some_and(|k| k.builtin.as_deref() == Some(crate::source::RUNNING))
            && let Some(run) = e.source_data.as_deref().and_then(crate::source::run_of)
        {
            if let Some(more) = crate::source::run_detail(&run, ctx.ru) {
                detail.push_str(" · ");
                detail.push_str(&more);
            }
            out["run"] = run;
        }
    }
    out["detail"] = json!(detail);
    out
}

// ---------------------------------------------------------------------------------------------
// Goals and values

/// The periods of a goal (the owner's answer 2: day and week only).
pub const PERIODS: [&str; 2] = ["day", "week"];

/// Whether the tables show a kind: `auto` when it is active, `always`, or `never`; a kind with an
/// entry in the shown period is shown whatever this says.
pub const SHOWN: [&str; 3] = ["auto", "always", "never"];

/// A goal in force: its bounds in thousandths and the day it holds from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Goal {
    /// The minimum, if any.
    pub min: Option<i64>,
    /// The maximum, if any.
    pub max: Option<i64>,
}

/// The goal of `kind` for `period` in force on `day`; none when none was set or it was cleared.
///
/// # Errors
/// A store error.
pub fn goal_on(
    conn: &Connection,
    kind: i64,
    period: &str,
    day: &str,
) -> Result<Option<Goal>, Fail> {
    let row: Option<(Option<i64>, Option<i64>)> = conn
        .query_row(
            "SELECT min_milli, max_milli FROM goal WHERE kind_id = ?1 AND period = ?2
               AND valid_from <= ?3 ORDER BY valid_from DESC, id DESC LIMIT 1",
            params![kind, period, day],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(row.and_then(|(min, max)| (min.is_some() || max.is_some()).then_some(Goal { min, max })))
}

/// The value of `kind` over `entries` (each of its own day): the sum, or the best entry of a
/// `max` kind; 0 when there is none.
pub fn value_of(k: &Kind, entries: &[Entry]) -> i64 {
    let of_kind = entries
        .iter()
        .filter(|e| e.kind_id == k.id)
        .map(|e| e.milli);
    if k.is_max() {
        of_kind.max().unwrap_or(0)
    } else {
        of_kind.sum()
    }
}

/// The state of `value` against `goal` (ADR-0147 section 6): `over` above the maximum, `under`
/// below the minimum, else `met`.
pub fn state_of(value: i64, goal: Goal) -> &'static str {
    if goal.max.is_some_and(|max| value > max) {
        "over"
    } else if goal.min.is_some_and(|min| value < min) {
        "under"
    } else {
        "met"
    }
}

/// The days a goal of `period` judges on day `day`: the day itself, or its ISO week from Monday
/// to the day.
pub fn span(period: &str, day: i64) -> (i64, i64) {
    if period == "week" {
        (time::monday_of(day), day)
    } else {
        (day, day)
    }
}

/// One goal judged on a day: its kind, period, value, bounds and state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    /// The kind.
    pub kind: Kind,
    /// `day` or `week`.
    pub period: &'static str,
    /// The value of the period up to the day, thousandths.
    pub value: i64,
    /// The goal in force.
    pub goal: Goal,
    /// `met`, `under` or `over`.
    pub state: &'static str,
}

impl Judged {
    /// What is left to the minimum, thousandths; none without a minimum.
    pub fn remaining(&self) -> Option<i64> {
        self.goal.min.map(|min| (min - self.value).max(0))
    }

    /// Its id, stable within the plugin: `kind:<id>:<period>`.
    pub fn id(&self) -> String {
        format!("kind:{}:{}", self.kind.id, self.period)
    }

    /// The bounds as the C12 `Stat.target`.
    pub fn target(&self) -> Value {
        let mut out = Map::new();
        if let Some(min) = self.goal.min {
            out.insert("min".to_owned(), amount::number(min));
        }
        if let Some(max) = self.goal.max {
            out.insert("max".to_owned(), amount::number(max));
        }
        Value::Object(out)
    }
}

/// Every goal in force on day `day` of the live kinds, each judged against the entries of its
/// period, by kind in the owner's order, the day's before the week's.
///
/// # Errors
/// A store error.
pub fn judged_on(conn: &Connection, day: i64) -> Result<Vec<Judged>, Fail> {
    let day_text = time::date(day);
    let week = entries_between(conn, &time::date(time::monday_of(day)), &day_text)?;
    let mut out = Vec::new();
    for k in all_kinds(conn)?.into_iter().filter(|k| !k.archived) {
        for period in PERIODS {
            let Some(goal) = goal_on(conn, k.id, period, &day_text)? else {
                continue;
            };
            let (from, _) = span(period, day);
            let from = time::date(from);
            let of_period: Vec<Entry> = week
                .iter()
                .filter(|e| e.day >= from && e.day <= day_text)
                .cloned()
                .collect();
            // A `max` kind's week is its best day, which is its best entry of the week.
            let value = value_of(&k, &of_period);
            out.push(Judged {
                kind: k.clone(),
                period,
                value,
                state: state_of(value, goal),
                goal,
            });
        }
    }
    Ok(out)
}
