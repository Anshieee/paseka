//! The tools of ADR-0126 section 11.2 over the store: catalogue, meals with their checks and
//! revisions, dishes, days and periods against the dated targets, and waiting questions.

use paseka_contracts::generated::c12::{EventOut, RefusalCode};
use rusqlite::Connection;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

pub use crate::catalogue::Product;
use crate::catalogue::{find, lookup_barcode, product_upsert};
use crate::days::days;
use crate::dish::dish;
use crate::meal::{correct, log};
use crate::replay::replay;
use crate::report::{DayArgs, day_view, evening_line, goals_view, notify, period};
use crate::waiting::waiting;
use crate::{time, weight};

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

pub(crate) fn not_found(message: impl Into<String>) -> Fail {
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

/// A call of a host's tool with its arguments, answered by its result or its refusal.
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
    fn only(result: Value) -> Self {
        Self {
            result,
            events: Vec::new(),
        }
    }
}

/// The request's clock, day and settings as a tool sees them.
#[derive(Debug, Clone, PartialEq)]
pub struct Ctx {
    /// The host's time, Unix seconds.
    pub now: i64,
    /// The owner's UTC offset at `now`, seconds.
    pub offset: i64,
    /// The day boundary, seconds after midnight.
    pub day_start: i64,
    /// The logical day of `now`.
    pub day: String,
    /// The owner's current settings, key to text.
    pub settings: Map<String, Value>,
    /// The history of the dated settings as `(key, valid_from, value)`.
    pub dated: Vec<(String, String, String)>,
    /// Whether the owner's language is Russian (else English): the language of the questions
    /// the program opens itself.
    pub ru: bool,
    /// The package's `locale.json`: a text by key, `{en, ru}`; empty when the package has none.
    pub words: Map<String, Value>,
}

impl Ctx {
    /// The text of `key` from the package's `locale.json` in the asked language, else `en`.
    pub fn word<'a>(&'a self, key: &str, en: &'a str) -> &'a str {
        let lang = if self.ru { "ru" } else { "en" };
        self.words
            .get(key)
            .and_then(|t| t.get(lang))
            .and_then(Value::as_str)
            .unwrap_or(en)
    }
}

fn parse<T: DeserializeOwned>(args: &Map<String, Value>) -> Result<T, Fail> {
    serde_json::from_value(Value::Object(args.clone()))
        .map_err(|e| invalid(format!("arguments: {e}")))
}

pub(crate) fn json_text(value: &impl serde::Serialize) -> Result<String, Fail> {
    serde_json::to_string(value).map_err(|e| internal(format!("encode: {e}")))
}

/// Runs `tool` with `args`; `host` calls the host's tools, none in a run that may not call.
///
/// # Errors
/// The tool's refusal: unknown tool, invalid arguments, a failed check, a missing record, a
/// refusal of a host's tool.
pub fn call(
    conn: &mut Connection,
    ctx: &Ctx,
    host: Option<&mut Calls<'_>>,
    tool: &str,
    args: &Map<String, Value>,
) -> Result<Done, Fail> {
    match tool {
        "nutrition_find" => find(conn, &parse(args)?).map(Done::only),
        "nutrition_lookup_barcode" => lookup_barcode(conn, &parse(args)?).map(Done::only),
        "nutrition_product_upsert" => product_upsert(conn, ctx, &parse(args)?).map(Done::only),
        "nutrition_log" => log(conn, ctx, &parse(args)?),
        "nutrition_correct" => correct(conn, ctx, &parse(args)?),
        "nutrition_dish" => dish(conn, ctx, &parse(args)?).map(Done::only),
        "nutrition_day" => {
            let args: DayArgs = parse(args)?;
            let day = args.day.unwrap_or_else(|| ctx.day.clone());
            let Some(days) = time::parse_date(&day) else {
                return Err(invalid("day must be YYYY-MM-DD"));
            };
            let mut view = day_view(conn, ctx, &day)?;
            if let Some(w) = host.map(|h| weight::of_day(h, days)).transpose()?.flatten() {
                view["weight"] = w;
            }
            Ok(Done::only(view))
        }
        "nutrition_goals" => {
            let args: DayArgs = parse(args)?;
            let day = args.day.unwrap_or_else(|| ctx.day.clone());
            if time::parse_date(&day).is_none() {
                return Err(invalid("day must be YYYY-MM-DD"));
            }
            goals_view(conn, ctx, &day).map(Done::only)
        }
        "nutrition_evening" => {
            let args: DayArgs = parse(args)?;
            let day = args.day.unwrap_or_else(|| ctx.day.clone());
            if time::parse_date(&day).is_none() {
                return Err(invalid("day must be YYYY-MM-DD"));
            }
            let view = day_view(conn, ctx, &day)?;
            Ok(Done {
                result: json!({}),
                events: vec![notify(&evening_line(&view, ctx))],
            })
        }
        "nutrition_period" => period(conn, ctx, &parse(args)?).map(Done::only),
        "nutrition_days" => days(conn, ctx, &parse(args)?).map(Done::only),
        "nutrition_waiting" => waiting(conn, ctx, &parse(args)?),
        "nutrition_replay" => replay(conn, &parse(args)?),
        other => Err(Fail {
            code: RefusalCode::UnknownTool,
            message: format!("no tool {other}"),
        }),
    }
}
