//! The tools of ADR-0142 phase 1 over the store (ADR-0144): the request's context, refusals,
//! the dispatch, the records as the store keeps them, the rates and the sums every view is built
//! from. The records' writes are in [`crate::record`], the views in [`crate::report`].

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

use paseka_contracts::generated::c12::{EventOut, RefusalCode};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::money::{self, Rate};
use crate::{import, payday, record, report, russian, time};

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

/// The request's clock, day, settings and language as a tool sees them.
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
    /// Whether the asked language is Russian (else English).
    pub ru: bool,
    /// The package's `locale.json`: a text by key, `{en, ru}`; empty when the package has none.
    pub words: Map<String, Value>,
}

/// The default of the setting `main_currency` (the owner, 2026-12-01: "euro by default").
pub const DEFAULT_MAIN: &str = "EUR";

impl Ctx {
    /// The main currency: the setting `main_currency` when it is an ISO 4217 code, else EUR.
    pub fn main(&self) -> String {
        self.settings
            .get("main_currency")
            .and_then(Value::as_str)
            .and_then(|c| money::currency(c).ok())
            .unwrap_or_else(|| DEFAULT_MAIN.to_owned())
    }

    /// The text of `key` from `locale.ru.txt` when Russian is asked, else `en`.
    pub fn say<'a>(&self, key: &'a str, en: &'a str) -> &'a str {
        if self.ru { russian::text(key) } else { en }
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
    tool: &str,
    args: &Map<String, Value>,
) -> Result<Done, Fail> {
    match tool {
        "finances_log" => record::log(conn, ctx, &parse(args)?),
        "finances_correct" => record::correct(conn, ctx, &parse(args)?),
        "finances_waiting" => record::waiting(conn, ctx, &parse(args)?),
        "finances_salary" => payday::due(conn, ctx, &parse(args)?),
        "finances_category" => record::category(conn, ctx, &parse(args)?).map(Done::only),
        "finances_import" => import::import(conn, ctx, &parse(args)?),
        "finances_rate" => record::rate(conn, ctx, &parse(args)?).map(Done::only),
        "finances_month" => report::month(conn, ctx, &parse(args)?).map(Done::only),
        "finances_by_category" => report::by_category(conn, ctx, &parse(args)?).map(Done::only),
        "finances_balances" => report::balances(conn, ctx, &parse(args)?).map(Done::only),
        "finances_period" => report::period(conn, ctx, &parse(args)?).map(Done::only),
        "finances_months" => report::months(conn, ctx, &parse(args)?).map(Done::only),
        "finances_day" => report::day(conn, ctx, &parse(args)?).map(Done::only),
        "finances_days" => crate::days::days(conn, ctx, &parse(args)?).map(Done::only),
        "finances_evening" => report::evening(conn, ctx, &parse(args)?),
        other => Err(Fail {
            code: RefusalCode::UnknownTool,
            message: format!("no tool {other}"),
        }),
    }
}

// ---------------------------------------------------------------------------------------------
// Kinds

/// The kinds of a record (ADR-0144 section 4).
pub const KINDS: [&str; 7] = [
    "expense",
    "income",
    "deposit",
    "deposit_back",
    "debt",
    "debt_back",
    "transfer",
];

/// Where a record came from (ADR-0142 section 2).
pub const ORIGINS: [&str; 6] = ["chat", "receipt", "order", "salary", "import", "web"];

/// A kind as the owner reads it.
pub fn kind_label(kind: &str, direction: Option<&str>, ru: bool) -> &'static str {
    match (kind, direction, ru) {
        ("expense", _, true) => russian::text("kind.expense"),
        ("expense", _, false) => "expense",
        ("income", _, true) => russian::text("kind.income"),
        ("income", _, false) => "income",
        ("deposit", _, true) => russian::text("kind.deposit"),
        ("deposit", _, false) => "deposit",
        ("deposit_back", _, true) => russian::text("kind.deposit_back"),
        ("deposit_back", _, false) => "deposit returned",
        ("debt", Some("lent"), true) => russian::text("kind.lent"),
        ("debt", Some("lent"), false) => "lent",
        ("debt", _, true) => russian::text("kind.debt"),
        ("debt", _, false) => "borrowed",
        ("debt_back", Some("lent"), true) => russian::text("kind.lent_back"),
        ("debt_back", Some("lent"), false) => "loan repaid to me",
        ("debt_back", _, true) => russian::text("kind.debt_back"),
        ("debt_back", _, false) => "debt repaid",
        (_, _, true) => russian::text("kind.transfer"),
        (_, _, false) => "transfer",
    }
}

// ---------------------------------------------------------------------------------------------
// Records

/// One record as the store keeps it, with its category's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Txn {
    /// Its id.
    pub id: i64,
    /// One of [`KINDS`].
    pub kind: String,
    /// `borrowed` or `lent` for a debt.
    pub direction: Option<String>,
    /// The amount in minor units.
    pub amount: i64,
    /// Its ISO 4217 code.
    pub currency: String,
    /// When, Unix seconds.
    pub at: i64,
    /// When, local `YYYY-MM-DD HH:MM`.
    pub local_at: String,
    /// Its logical day.
    pub day: String,
    /// Its category's id.
    pub category_id: Option<i64>,
    /// Its category's name.
    pub category: Option<String>,
    /// The place or the person.
    pub counterparty: Option<String>,
    /// What it was.
    pub what: Option<String>,
    /// The owner's words verbatim.
    pub words: String,
    /// One of [`ORIGINS`].
    pub origin: String,
    /// A receipt number or an order id.
    pub source_ref: Option<String>,
    /// The archive id of a receipt photo.
    pub photo_ref: Option<String>,
    /// Its revision, 1 when never corrected.
    pub revision: i64,
}

const TXN_SELECT: &str = "SELECT t.id, t.kind, t.direction, t.amount_minor, t.currency, t.at,
       t.local_at, t.day, t.category_id, c.name, t.counterparty, t.what, t.words, t.origin,
       t.source_ref, t.photo_ref, t.revision
  FROM txn t LEFT JOIN category c ON c.id = t.category_id";

fn txn_row(r: &Row<'_>) -> rusqlite::Result<Txn> {
    Ok(Txn {
        id: r.get(0)?,
        kind: r.get(1)?,
        direction: r.get(2)?,
        amount: r.get(3)?,
        currency: r.get(4)?,
        at: r.get(5)?,
        local_at: r.get(6)?,
        day: r.get(7)?,
        category_id: r.get(8)?,
        category: r.get(9)?,
        counterparty: r.get(10)?,
        what: r.get(11)?,
        words: r.get(12)?,
        origin: r.get(13)?,
        source_ref: r.get(14)?,
        photo_ref: r.get(15)?,
        revision: r.get(16)?,
    })
}

/// The live records of the days `from..=to`, oldest first.
///
/// # Errors
/// A store error.
pub fn txns_between(conn: &Connection, from: &str, to: &str) -> Result<Vec<Txn>, Fail> {
    let mut stmt = conn.prepare(&format!(
        "{TXN_SELECT} WHERE t.deleted = 0 AND t.day >= ?1 AND t.day <= ?2 ORDER BY t.at, t.id"
    ))?;
    let rows = stmt.query_map(params![from, to], txn_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Every live record of a kind of `kinds`, oldest first.
///
/// # Errors
/// A store error.
pub fn txns_of_kinds(conn: &Connection, kinds: &[&str]) -> Result<Vec<Txn>, Fail> {
    let mut stmt = conn.prepare(&format!(
        "{TXN_SELECT} WHERE t.deleted = 0 ORDER BY t.at, t.id"
    ))?;
    let rows = stmt.query_map([], txn_row)?;
    let all: Vec<Txn> = rows.collect::<Result<_, _>>()?;
    Ok(all
        .into_iter()
        .filter(|t| kinds.contains(&t.kind.as_str()))
        .collect())
}

/// The live record `id`, if any.
///
/// # Errors
/// A store error.
pub fn txn_by_id(conn: &Connection, id: i64) -> Result<Option<Txn>, Fail> {
    Ok(conn
        .query_row(
            &format!("{TXN_SELECT} WHERE t.deleted = 0 AND t.id = ?1"),
            params![id],
            txn_row,
        )
        .optional()?)
}

/// One line of a record: its name, its quantity as given, its amount in minor units.
pub type Line = (String, Option<String>, Option<i64>);

/// The lines of record `id`.
///
/// # Errors
/// A store error.
pub fn items_of(conn: &Connection, id: i64) -> Result<Vec<Line>, Fail> {
    let mut stmt = conn.prepare(
        "SELECT name, quantity, amount_minor FROM txn_item WHERE txn_id = ?1 ORDER BY position, id",
    )?;
    let rows = stmt.query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

// ---------------------------------------------------------------------------------------------
// Rates and sums

/// What a conversion lacks: the currencies without a rate for the day.
pub type Missing = Vec<String>;

/// The stored rates, read once per currency and day in a run.
pub struct Rates<'c> {
    conn: &'c Connection,
    cache: HashMap<(String, String), Option<Rate>>,
}

/// How many days before a record's day a stored rate still counts (the ECB publishes on working
/// days only; Easter and Christmas leave up to four days without a rate).
pub const RATE_DAYS: i64 = 7;

impl<'c> Rates<'c> {
    /// The rates of `conn`.
    pub fn new(conn: &'c Connection) -> Self {
        Self {
            conn,
            cache: HashMap::new(),
        }
    }

    /// The units of `currency` per 1 EUR for `day`: the rate stored for the day or the latest
    /// within [`RATE_DAYS`] before it; EUR is 1.
    ///
    /// # Errors
    /// A store error.
    pub fn per_eur(&mut self, currency: &str, day: &str) -> Result<Option<Rate>, Fail> {
        if currency == "EUR" {
            return Ok(Some(money::EUR_RATE));
        }
        let key = (currency.to_owned(), day.to_owned());
        if let Some(found) = self.cache.get(&key) {
            return Ok(*found);
        }
        let earliest =
            time::parse_date(day).map_or_else(String::new, |d| time::date(d - RATE_DAYS));
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT per_eur FROM rate WHERE currency = ?1 AND day <= ?2 AND day >= ?3
                 ORDER BY day DESC LIMIT 1",
                params![currency, day, earliest],
                |r| r.get(0),
            )
            .optional()?;
        let rate = text.and_then(|t| money::parse_rate(&t).ok());
        self.cache.insert(key, rate);
        Ok(rate)
    }

    /// `amount` of `currency` on `day` in `main`, or the currencies whose rate is missing.
    ///
    /// # Errors
    /// A store error, or an amount too large to convert.
    pub fn convert(
        &mut self,
        amount: i64,
        currency: &str,
        day: &str,
        main: &str,
    ) -> Result<Result<i64, Missing>, Fail> {
        if currency == main {
            return Ok(Ok(amount));
        }
        let from = self.per_eur(currency, day)?;
        let to = self.per_eur(main, day)?;
        let (Some(from), Some(to)) = (from, to) else {
            let mut missing = Vec::new();
            if from.is_none() {
                missing.push(currency.to_owned());
            }
            if to.is_none() {
                missing.push(main.to_owned());
            }
            return Ok(Err(missing));
        };
        let from_exp = money::exponent(currency).unwrap_or(2);
        let to_exp = money::exponent(main).unwrap_or(2);
        money::convert(amount, from_exp, from, to_exp, to)
            .map(Ok)
            .ok_or_else(|| internal(format!("{amount} {currency} is too large to convert")))
    }
}

/// A sum in the main currency: the converted part, the amounts left out by currency, and the
/// `(currency, day)` rates that would have converted them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sum {
    /// The converted part, minor units of the main currency.
    pub converted: i64,
    /// The part without a rate, minor units by currency.
    pub left: BTreeMap<String, i64>,
    /// The rates missing, as `(currency, day)`.
    pub missing: BTreeSet<(String, String)>,
    /// The exact amounts by their own currency.
    pub exact: BTreeMap<String, i64>,
}

impl Sum {
    /// Adds `amount` of `currency` on `day` (negative to take it off).
    ///
    /// # Errors
    /// A store error.
    pub fn add(
        &mut self,
        rates: &mut Rates<'_>,
        amount: i64,
        currency: &str,
        day: &str,
        main: &str,
    ) -> Result<(), Fail> {
        *self.exact.entry(currency.to_owned()).or_insert(0) += amount;
        match rates.convert(amount, currency, day, main)? {
            Ok(v) => self.converted += v,
            Err(missing) => {
                *self.left.entry(currency.to_owned()).or_insert(0) += amount;
                for c in missing {
                    self.missing.insert((c, day.to_owned()));
                }
            }
        }
        Ok(())
    }

    /// Whether nothing was added.
    pub fn is_empty(&self) -> bool {
        self.exact.is_empty()
    }

    /// The converted part in whole units of `main`; `None` when only amounts without a rate
    /// were added (unknown, never 0).
    pub fn whole(&self, main: &str) -> Option<i64> {
        if self.converted == 0 && !self.left.is_empty() {
            None
        } else {
            Some(money::whole(
                self.converted,
                money::exponent(main).unwrap_or(2),
            ))
        }
    }

    /// The amounts left out, as the tab shows them: `35 000 RSD, 20 USD`.
    pub fn left_text(&self, ru: bool) -> String {
        self.left
            .iter()
            .map(|(c, m)| money::shown(*m, c, ru))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// The C12 `Stat` of a sum: whole units of `main` with its code, and `note` (the period) with
/// what was left out for want of a rate.
pub fn stat(sum: &Sum, main: &str, ctx: &Ctx, note: &str) -> Value {
    let mut line = note.to_owned();
    if !sum.left.is_empty() {
        if !line.is_empty() {
            line.push_str(" · ");
        }
        line.push_str(ctx.say("no_rate", "no rate:"));
        line.push(' ');
        line.push_str(&sum.left_text(ctx.ru));
    }
    let mut out = json!({
        "value": sum.whole(main),
        "target": null,
        "state": "unknown",
        "unit": main,
    });
    if !line.is_empty() {
        out["note"] = json!(line);
    }
    out
}

/// The exact amounts of a sum by currency as decimal text.
pub fn exact_json(sum: &Sum) -> Value {
    let map: Map<String, Value> = sum
        .exact
        .iter()
        .map(|(c, m)| {
            (
                c.clone(),
                json!(money::exact(*m, money::exponent(c).unwrap_or(2))),
            )
        })
        .collect();
    Value::Object(map)
}

/// The rates a set of sums lacks, as `[{currency, day}]`.
pub fn missing_json<'a>(sums: impl IntoIterator<Item = &'a Sum>) -> Value {
    let mut all = BTreeSet::new();
    for s in sums {
        all.extend(s.missing.iter().cloned());
    }
    Value::Array(
        all.into_iter()
            .map(|(currency, day)| json!({"currency": currency, "day": day}))
            .collect(),
    )
}

/// A record as the tools answer it: the exact amount for the agent, a `detail` line in whole
/// units for the tab (with its value in the main currency when another), its lines.
///
/// # Errors
/// A store error.
pub fn txn_json(
    conn: &Connection,
    rates: &mut Rates<'_>,
    ctx: &Ctx,
    t: &Txn,
) -> Result<Value, Fail> {
    let main = ctx.main();
    let exp = money::exponent(&t.currency).unwrap_or(2);
    let mut detail = money::shown(t.amount, &t.currency, ctx.ru);
    let mut in_main = Value::Null;
    if t.currency != main {
        match rates.convert(t.amount, &t.currency, &t.day, &main)? {
            Ok(converted) => {
                let _ = write!(detail, " ≈ {}", money::shown(converted, &main, ctx.ru));
                in_main = json!(money::exact(converted, money::exponent(&main).unwrap_or(2)));
            }
            Err(_) => {
                let _ = write!(
                    detail,
                    " ({})",
                    ctx.say("no_rate", "no rate:").trim_end_matches(':')
                );
            }
        }
    }
    let label = t
        .category
        .clone()
        .unwrap_or_else(|| kind_label(&t.kind, t.direction.as_deref(), ctx.ru).to_owned());
    detail.push_str(" · ");
    detail.push_str(&label);
    if t.category.is_some() && !matches!(t.kind.as_str(), "expense" | "income") {
        let _ = write!(
            detail,
            " ({})",
            kind_label(&t.kind, t.direction.as_deref(), ctx.ru)
        );
    }
    if let Some(who) = &t.counterparty {
        detail.push_str(" · ");
        detail.push_str(who);
    }
    // Where a record came from, when not the owner's words (ADR-0148 section 5).
    match (t.origin.as_str(), &t.source_ref) {
        ("receipt", Some(number)) => {
            let _ = write!(detail, " · {} №{number}", ctx.say("receipt", "receipt"));
        }
        ("receipt", None) => {
            let _ = write!(detail, " · {}", ctx.say("receipt", "receipt"));
        }
        ("order", _) => {
            let _ = write!(detail, " · {}", ctx.say("order", "assistant's order"));
        }
        _ => {}
    }
    let items: Vec<Value> = items_of(conn, t.id)?
        .into_iter()
        .map(|(name, quantity, amount)| {
            let price = amount.map(|a| money::exact(a, exp));
            let mut text = name.clone();
            if let Some(qty) = &quantity {
                let _ = write!(text, " ×{qty}");
            }
            if let Some(each) = &price {
                let _ = write!(text, " · {each} {}", t.currency);
            }
            json!({"name": name, "quantity": quantity, "price": price, "text": text})
        })
        .collect();
    Ok(json!({
        "id": t.id,
        "kind": t.kind,
        "direction": t.direction,
        "amount": money::exact(t.amount, exp),
        "amount_minor": t.amount,
        "currency": t.currency,
        "in_main": in_main,
        "category": t.category,
        "counterparty": t.counterparty,
        "what": t.what,
        "words": t.words,
        "day": t.day,
        "local_at": t.local_at,
        "origin": t.origin,
        "source_ref": t.source_ref,
        "photo_ref": t.photo_ref,
        "revision": t.revision,
        "detail": detail,
        "items": items,
    }))
}

/// The open questions, oldest first, as the host's `waiting` reads them.
///
/// # Errors
/// A store error.
pub fn open_questions(conn: &Connection, ctx: &Ctx) -> Result<Vec<Value>, Fail> {
    let mut stmt = conn.prepare(
        "SELECT id, created_at, question, options, draft IS NOT NULL FROM waiting
         WHERE answer IS NULL ORDER BY id",
    )?;
    let rows = stmt.query_map([], |r| {
        let created: i64 = r.get(1)?;
        let options: String = r.get(3)?;
        Ok(json!({
            "id": r.get::<_, i64>(0)?.to_string(),
            "created_at": created,
            "created_local": time::local_at(created, ctx.offset),
            "question": r.get::<_, String>(2)?,
            "options": serde_json::from_str::<Value>(&options).unwrap_or_else(|_| json!([])),
            "holds_record": r.get::<_, bool>(4)?,
        }))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}
