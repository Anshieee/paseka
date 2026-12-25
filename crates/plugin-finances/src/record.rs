//! The writes (ADR-0144 sections 4 to 7): a record from the owner's words with its checks, a
//! question instead of a guess, a correction in place with its revision, the open questions,
//! the owner's categories and the rates the agent stores.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use paseka_contracts::generated::c12::RefusalCode;

use crate::money;
use crate::payday;
use crate::report::month_stats;
use crate::russian;
use crate::store::key_of;
use crate::time::{self, When};
use crate::tools::{
    Ctx, Done, Fail, KINDS, Line, ORIGINS, Rates, Txn, internal, invalid, items_of, not_found,
    open_questions, txn_by_id, txn_json,
};

fn expense_kind() -> String {
    "expense".to_owned()
}

fn chat_origin() -> String {
    "chat".to_owned()
}

/// One line of a receipt or an order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemArgs {
    /// What it was.
    pub name: String,
    /// How many, as given.
    #[serde(default)]
    pub quantity: Option<Value>,
    /// What the line costs in the record's currency (its quantity included), decimal text or a
    /// number; a discount line is negative (`"-0.50"`).
    #[serde(default)]
    pub amount: Option<Value>,
}

/// The arguments of `finances_log`; also the draft a question holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogArgs {
    /// The owner's words verbatim.
    pub words: String,
    /// One of the kinds; `expense` by default.
    #[serde(default = "expense_kind")]
    pub kind: String,
    /// The amount, decimal text or a number; none opens a question.
    #[serde(default)]
    pub amount: Option<Value>,
    /// Its ISO 4217 code; none opens a question.
    #[serde(default)]
    pub currency: Option<String>,
    /// The category (name or alias); required for an expense or an income.
    #[serde(default)]
    pub category: Option<String>,
    /// What it was.
    #[serde(default)]
    pub what: Option<String>,
    /// The place or the person; required for a deposit or a debt.
    #[serde(default)]
    pub counterparty: Option<String>,
    /// `borrowed` (default) or `lent`, for a debt only.
    #[serde(default)]
    pub direction: Option<String>,
    /// Local `HH:MM` or `YYYY-MM-DD HH:MM`; now by default.
    #[serde(default)]
    pub at: Option<String>,
    /// Where it came from; `chat` by default.
    #[serde(default = "chat_origin")]
    pub origin: String,
    /// A receipt number or an order id.
    #[serde(default)]
    pub source_ref: Option<String>,
    /// The archive id of a receipt photo.
    #[serde(default)]
    pub photo_ref: Option<String>,
    /// The lines of a receipt or an order.
    #[serde(default)]
    pub items: Vec<ItemArgs>,
    /// Log even when it looks like a record already logged.
    #[serde(default)]
    pub force: bool,
}

/// A category as the store keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Category {
    /// Its id.
    pub id: i64,
    /// Its key, the lower-case name.
    pub key: String,
    /// Its name.
    pub name: String,
    /// `expense` or `income`.
    pub kind: String,
    /// Its aliases, lower case.
    pub aliases: Vec<String>,
    /// Whether the owner archived it.
    pub archived: bool,
}

/// Every category, by kind and the owner's order.
///
/// # Errors
/// A store error.
pub fn categories(conn: &Connection) -> Result<Vec<Category>, Fail> {
    let mut stmt = conn.prepare(
        "SELECT id, key, name, kind, aliases, archived FROM category ORDER BY kind, position, id",
    )?;
    let rows = stmt.query_map([], |r| {
        let aliases: String = r.get(4)?;
        Ok(Category {
            id: r.get(0)?,
            key: r.get(1)?,
            name: r.get(2)?,
            kind: r.get(3)?,
            aliases: serde_json::from_str(&aliases).unwrap_or_default(),
            archived: r.get(5)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn category_json(c: &Category) -> Value {
    json!({"id": c.id, "name": c.name, "kind": c.kind, "aliases": c.aliases, "archived": c.archived})
}

/// The live category of `kind` named or aliased `name`.
fn resolve_category(conn: &Connection, name: &str, kind: &str) -> Result<Category, Fail> {
    let key = key_of(name);
    let all = categories(conn)?;
    let live = || all.iter().filter(|c| c.kind == kind && !c.archived);
    if let Some(c) = live()
        .find(|c| c.key == key)
        .or_else(|| live().find(|c| c.aliases.contains(&key)))
    {
        return Ok(c.clone());
    }
    let names: Vec<&str> = live().map(|c| c.name.as_str()).collect();
    Err(not_found(format!(
        "no {kind} category {name:?}; the owner's are: {}. Pick one of them, or add one with \
         finances_category only when the owner names a new one",
        names.join(", ")
    )))
}

/// A record checked and ready to store.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Ready {
    pub(crate) kind: String,
    pub(crate) direction: Option<String>,
    pub(crate) amount: i64,
    pub(crate) currency: String,
    pub(crate) when: When,
    pub(crate) category: Option<Category>,
    pub(crate) counterparty: Option<String>,
    pub(crate) what: Option<String>,
    pub(crate) words: String,
    pub(crate) origin: String,
    pub(crate) source_ref: Option<String>,
    pub(crate) photo_ref: Option<String>,
    pub(crate) items: Vec<Line>,
}

/// What the checks of a record give: ready, or the amount and currency it still lacks.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Checked {
    Ready(Box<Ready>),
    Missing {
        amount: Option<String>,
        currency: Option<String>,
        when: When,
    },
}

fn text_of(value: Option<&String>, what: &str, max: usize) -> Result<Option<String>, Fail> {
    match value.map(String::as_str).map(str::trim) {
        None | Some("") => Ok(None),
        Some(v) if v.chars().count() > max => {
            Err(invalid(format!("{what} is longer than {max} characters")))
        }
        Some(v) => Ok(Some(v.to_owned())),
    }
}

fn is_balance(kind: &str) -> bool {
    kind.starts_with("deposit") || kind.starts_with("debt")
}

fn check_kind(args: &LogArgs) -> Result<Option<String>, Fail> {
    if !KINDS.contains(&args.kind.as_str()) {
        return Err(invalid(format!(
            "kind {:?} is not one of {}",
            args.kind,
            KINDS.join(", ")
        )));
    }
    if !ORIGINS.contains(&args.origin.as_str()) {
        return Err(invalid(format!(
            "origin {:?} is not one of {}",
            args.origin,
            ORIGINS.join(", ")
        )));
    }
    match (args.kind.starts_with("debt"), args.direction.as_deref()) {
        (true, None) => Ok(Some("borrowed".to_owned())),
        (true, Some(d @ ("borrowed" | "lent"))) => Ok(Some(d.to_owned())),
        (true, Some(d)) => Err(invalid(format!(
            "direction {d:?} is borrowed (the owner owes) or lent (the owner is owed)"
        ))),
        (false, None) => Ok(None),
        (false, Some(_)) => Err(invalid("direction is for a debt only")),
    }
}

fn check_items(args: &LogArgs, exp: u32) -> Result<Vec<Line>, Fail> {
    let mut out = Vec::new();
    for (n, item) in args.items.iter().enumerate() {
        let name = text_of(Some(&item.name), "an item's name", 200)?
            .ok_or_else(|| invalid(format!("item {n} has no name")))?;
        let quantity = match &item.quantity {
            None | Some(Value::Null) => None,
            Some(q) => Some(
                money::amount_text(q)
                    .ok_or_else(|| invalid(format!("item {n}: quantity is a number or a text")))?,
            ),
        };
        let amount = match &item.amount {
            None | Some(Value::Null) => None,
            Some(a) => {
                let text = money::amount_text(a)
                    .ok_or_else(|| invalid(format!("item {n}: amount is decimal text")))?;
                let text = text.trim();
                // A discount line of a receipt is the one negative amount the program takes.
                let (sign, digits) = text.strip_prefix('-').map_or((1, text), |d| (-1, d.trim()));
                Some(
                    sign * money::parse_amount(digits, exp)
                        .map_err(|e| invalid(format!("item {n}: {e}")))?,
                )
            }
        };
        out.push((name, quantity, amount));
    }
    Ok(out)
}

fn has_text(value: Option<&String>) -> bool {
    value.is_some_and(|v| !v.trim().is_empty())
}

/// What a receipt and an order of the assistant carry (ADR-0148 section 2): a receipt its shop,
/// its lines and its number or photo, so that it is found again; an order its service or venue
/// and its order id.
fn check_source(args: &LogArgs, has_counterparty: bool) -> Result<(), Fail> {
    match args.origin.as_str() {
        "receipt" => {
            if !has_counterparty {
                return Err(invalid(
                    "a receipt names its shop as counterparty, as printed on it",
                ));
            }
            if args.items.is_empty() {
                return Err(invalid(
                    "a receipt keeps its lines as items (name, quantity, what the line costs); \
                     read them from the photo",
                ));
            }
            if !has_text(args.source_ref.as_ref()) && !has_text(args.photo_ref.as_ref()) {
                return Err(invalid(
                    "a receipt keeps its number as source_ref or the archive id of its photo as \
                     photo_ref, so that the same receipt is never logged twice",
                ));
            }
            Ok(())
        }
        "order" => {
            if !has_counterparty {
                return Err(invalid(
                    "an order names its service and venue as counterparty (\"Wolt · <venue>\", \
                     \"Bolt\")",
                ));
            }
            if !has_text(args.source_ref.as_ref()) {
                return Err(invalid(
                    "an order keeps the service's order or ride id as source_ref, so that it is \
                     logged once",
                ));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// The checks of a record (ADR-0144 sections 3 and 4), in the order the owner would be asked.
pub(crate) fn check(conn: &Connection, ctx: &Ctx, args: &LogArgs) -> Result<Checked, Fail> {
    let words = text_of(Some(&args.words), "words", 2000)?
        .ok_or_else(|| invalid("words are the owner's words verbatim, never empty"))?;
    let direction = check_kind(args)?;
    let category = match text_of(args.category.as_ref(), "category", 100)? {
        Some(name) => {
            let kind = if args.kind == "income" {
                "income"
            } else {
                "expense"
            };
            Some(resolve_category(conn, &name, kind)?)
        }
        None if matches!(args.kind.as_str(), "expense" | "income") => {
            return Err(invalid(format!(
                "an {} names its category: the owner's word or the closest category \
                 (finances_category lists them)",
                args.kind
            )));
        }
        None => None,
    };
    let counterparty = text_of(args.counterparty.as_ref(), "counterparty", 200)?;
    if is_balance(&args.kind) && counterparty.is_none() {
        return Err(invalid(
            "a deposit or a debt names its counterparty (whom it is owed by or to): ask the owner",
        ));
    }
    check_source(args, counterparty.is_some())?;
    let when =
        time::when(args.at.as_deref(), ctx.now, ctx.offset, ctx.day_start).map_err(invalid)?;
    let currency = match text_of(args.currency.as_ref(), "currency", 10)? {
        Some(c) => Some(money::currency(&c).map_err(invalid)?),
        None => None,
    };
    let amount = match &args.amount {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            money::amount_text(v)
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| invalid("amount is decimal text such as \"12.50\" or a number"))?,
        ),
    };
    let (text, code) = match (amount, currency) {
        (Some(text), Some(code)) => (text, code),
        (amount, currency) => {
            if let Some(text) = &amount {
                money::parse_amount(text, 4).map_err(invalid)?;
            }
            return Ok(Checked::Missing {
                amount,
                currency,
                when,
            });
        }
    };
    let exp = money::exponent(&code).unwrap_or(2);
    let minor = money::parse_amount(&text, exp).map_err(invalid)?;
    Ok(Checked::Ready(Box::new(Ready {
        kind: args.kind.clone(),
        direction,
        amount: minor,
        currency: code,
        items: check_items(args, exp)?,
        when,
        category,
        counterparty,
        what: text_of(args.what.as_ref(), "what", 500)?,
        words,
        origin: args.origin.clone(),
        source_ref: text_of(args.source_ref.as_ref(), "source_ref", 200)?,
        photo_ref: text_of(args.photo_ref.as_ref(), "photo_ref", 200)?,
    })))
}

/// Why a record is taken for one already logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Repeat {
    /// The same kind, amount, currency and category within ten minutes (for a receipt or an
    /// order: of a record that is itself a receipt or an order).
    Near,
    /// The same photo of a receipt.
    Photo,
    /// The same receipt number or order id with the same amount (and the same shop when both
    /// name one).
    Source,
    /// A receipt or an order whose purchase the owner already named in the chat (within ten
    /// minutes with its category, or that day with its amount).
    Named,
}

/// A record already logged that `r` repeats, and why (ADR-0144 section 6, ADR-0148 section 3);
/// `same_only` looks only for the same photo or the same receipt or order (a correction). The
/// same photo or number is looked for first, so that a receipt sent twice is never taken for a
/// purchase to attach it to.
pub(crate) fn duplicate_of(
    conn: &Connection,
    r: &Ready,
    except: Option<i64>,
    same_only: bool,
) -> Result<Option<(i64, Repeat)>, Fail> {
    let except = except.unwrap_or(0);
    if let Some(photo) = &r.photo_ref {
        let same: Option<i64> = conn
            .query_row(
                "SELECT id FROM txn WHERE deleted = 0 AND id != ?2 AND photo_ref = ?1
                 ORDER BY id LIMIT 1",
                params![photo, except],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = same {
            return Ok(Some((id, Repeat::Photo)));
        }
    }
    if let Some(id) = same_source(conn, r, except)? {
        return Ok(Some((id, Repeat::Source)));
    }
    if same_only {
        return Ok(None);
    }
    let source = matches!(r.origin.as_str(), "receipt" | "order");
    let category = r.category.as_ref().map_or(0, |c| c.id);
    let near: Option<(i64, bool)> = conn
        .query_row(
            "SELECT id, origin = 'chat' AND source_ref IS NULL FROM txn
             WHERE deleted = 0 AND id != ?6 AND kind = ?1 AND amount_minor = ?2 AND currency = ?3
               AND IFNULL(category_id, 0) = ?4 AND at BETWEEN ?5 - 600 AND ?5 + 600
             ORDER BY id LIMIT 1",
            params![r.kind, r.amount, r.currency, category, r.when.at, except],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((id, named)) = near {
        // A receipt or an order of a purchase the owner named: attach it; anything else repeats.
        let why = if source && named {
            Repeat::Named
        } else {
            Repeat::Near
        };
        return Ok(Some((id, why)));
    }
    if source {
        let named: Option<i64> = conn
            .query_row(
                "SELECT id FROM txn WHERE deleted = 0 AND id != ?5 AND kind = ?1
                   AND amount_minor = ?2 AND currency = ?3 AND day = ?4 AND origin = 'chat'
                   AND source_ref IS NULL ORDER BY id LIMIT 1",
                params![r.kind, r.amount, r.currency, r.when.day, except],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = named {
            return Ok(Some((id, Repeat::Named)));
        }
    }
    Ok(None)
}

/// A live record with the same receipt number or order id, origin, amount and currency as `r`,
/// unless both name a shop and the shops differ (two shops print the same short number).
fn same_source(conn: &Connection, r: &Ready, except: i64) -> Result<Option<i64>, Fail> {
    let Some(source) = &r.source_ref else {
        return Ok(None);
    };
    let mut stmt = conn.prepare(
        "SELECT id, counterparty FROM txn WHERE deleted = 0 AND id != ?5 AND source_ref = ?1
           AND origin = ?2 AND amount_minor = ?3 AND currency = ?4 ORDER BY id",
    )?;
    let rows = stmt.query_map(
        params![source, r.origin, r.amount, r.currency, except],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)),
    )?;
    let shop = r.counterparty.as_deref().map(key_of);
    for row in rows {
        let (id, other) = row?;
        let other = other.as_deref().map(key_of);
        if shop.is_none() || other.is_none() || shop == other {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// The refusal of a record taken for record `id`, saying what to do instead.
fn repeat_refusal(id: i64, why: Repeat, r: &Ready) -> Fail {
    let attach = format!(
        "to keep this {}'s lines, number and photo, call finances_correct on record {id} with \
         origin, source_ref, photo_ref and items (reason: the receipt or order of that purchase)",
        if r.origin == "order" {
            "order"
        } else {
            "receipt"
        }
    );
    let message = match why {
        Repeat::Near => format!(
            "record {id} has the same amount, kind and category within ten minutes; log it again \
             with force = true only when the owner says it is another one"
        ),
        Repeat::Photo => format!(
            "record {id} was logged from the same photo; nothing stored. Tell the owner it is \
             already in (one line), never log it again"
        ),
        Repeat::Source => format!(
            "record {id} is the same {} with the same total; nothing stored. Tell the owner it \
             is already in (one line); force = true only when the owner says it is another one",
            if r.origin == "order" {
                "order id"
            } else {
                "receipt number"
            }
        ),
        Repeat::Named => format!(
            "record {id} of the same day has the same amount from the owner's words: it is this \
             purchase; {attach}. Log it again with force = true only when the owner says it was \
             another purchase"
        ),
    };
    Fail {
        code: RefusalCode::Duplicate,
        message,
    }
}

/// The balance group of a deposit or a debt: what the owner is owed (`deposit`, `lent`) or owes
/// (`borrowed`).
pub fn group_of(kind: &str, direction: Option<&str>) -> Option<&'static str> {
    if kind.starts_with("deposit") {
        Some("deposit")
    } else if kind.starts_with("debt") {
        Some(if direction == Some("lent") {
            "lent"
        } else {
            "borrowed"
        })
    } else {
        None
    }
}

/// The open amount of a balance group with a counterparty in a currency, minor units.
pub fn open_balance(
    txns: &[Txn],
    group: &str,
    counterparty: &str,
    currency: &str,
    except: Option<i64>,
) -> i64 {
    let key = key_of(counterparty);
    txns.iter()
        .filter(|t| Some(t.id) != except)
        .filter(|t| group_of(&t.kind, t.direction.as_deref()) == Some(group))
        .filter(|t| t.currency == currency)
        .filter(|t| t.counterparty.as_deref().map(key_of).as_deref() == Some(key.as_str()))
        .map(|t| {
            if t.kind.ends_with("_back") {
                -t.amount
            } else {
                t.amount
            }
        })
        .sum()
}

/// A return is refused when it is more than what is open with that counterparty.
pub(crate) fn check_back(
    conn: &Connection,
    ctx: &Ctx,
    r: &Ready,
    except: Option<i64>,
) -> Result<(), Fail> {
    if !r.kind.ends_with("_back") {
        return Ok(());
    }
    let Some(group) = group_of(&r.kind, r.direction.as_deref()) else {
        return Ok(());
    };
    let counterparty = r.counterparty.clone().unwrap_or_default();
    let txns =
        crate::tools::txns_of_kinds(conn, &["deposit", "deposit_back", "debt", "debt_back"])?;
    let open = open_balance(&txns, group, &counterparty, &r.currency, except);
    if r.amount > open {
        return Err(invalid(format!(
            "only {} is open with {counterparty:?} as {}; a return is never more than what is open \
             (finances_balances lists the open ones)",
            money::shown(open.max(0), &r.currency, ctx.ru),
            crate::tools::kind_label(
                r.kind.trim_end_matches("_back"),
                r.direction.as_deref(),
                ctx.ru
            ),
        )));
    }
    Ok(())
}

fn insert_items(conn: &Connection, id: i64, items: &[Line]) -> Result<(), Fail> {
    for (n, (name, quantity, amount)) in items.iter().enumerate() {
        conn.execute(
            "INSERT INTO txn_item (txn_id, position, name, quantity, amount_minor)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, i64::try_from(n).unwrap_or(0), name, quantity, amount],
        )?;
    }
    Ok(())
}

pub(crate) fn insert(conn: &Connection, ctx: &Ctx, r: &Ready) -> Result<i64, Fail> {
    conn.execute(
        "INSERT INTO txn (kind, direction, amount_minor, currency, at, local_at, day, category_id,
                          counterparty, what, words, origin, source_ref, photo_ref, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            r.kind,
            r.direction,
            r.amount,
            r.currency,
            r.when.at,
            r.when.local,
            r.when.day,
            r.category.as_ref().map(|c| c.id),
            r.counterparty,
            r.what,
            r.words,
            r.origin,
            r.source_ref,
            r.photo_ref,
            ctx.now
        ],
    )?;
    let id = conn.last_insert_rowid();
    insert_items(conn, id, &r.items)?;
    Ok(id)
}

/// The currencies to offer for an amount named without one: the main currency, then those of
/// the last 90 days by use, three at most.
fn offered_currencies(conn: &Connection, ctx: &Ctx) -> Result<Vec<String>, Fail> {
    let mut out = vec![ctx.main()];
    let since = time::parse_date(&ctx.day).map_or_else(String::new, |d| time::date(d - 90));
    let mut stmt = conn.prepare(
        "SELECT currency FROM txn WHERE deleted = 0 AND day >= ?1
         GROUP BY currency ORDER BY COUNT(*) DESC, currency",
    )?;
    let used = stmt.query_map(params![since], |r| r.get::<_, String>(0))?;
    for c in used {
        let c = c?;
        if out.len() < 3 && !out.contains(&c) {
            out.push(c);
        }
    }
    if out.len() < 2 {
        out.extend(
            ["EUR", "RSD", "USD"]
                .iter()
                .filter(|c| !out.iter().any(|known| known == *c))
                .take(2)
                .map(|c| (*c).to_owned())
                .collect::<Vec<_>>(),
        );
    }
    Ok(out)
}

/// Opens the question a record without its amount or currency becomes, holding its draft.
fn ask_money(
    conn: &Connection,
    ctx: &Ctx,
    args: &LogArgs,
    amount: Option<&str>,
    currency: Option<&str>,
    when: &When,
) -> Result<Value, Fail> {
    let words = args.words.trim();
    let (question, options) = match (amount, currency) {
        (Some(a), None) => {
            let options: Vec<String> = offered_currencies(conn, ctx)?
                .into_iter()
                .map(|c| format!("{} {c}", a.trim()))
                .collect();
            let q = if ctx.ru {
                russian::fill(
                    russian::text("ask.currency"),
                    &[("amount", a.trim()), ("words", words)],
                )
            } else {
                format!("In which currency is {}: «{words}»?", a.trim())
            };
            (q, options)
        }
        (None, Some(c)) => {
            let q = if ctx.ru {
                russian::fill(
                    russian::text("ask.amount"),
                    &[("currency", c), ("words", words)],
                )
            } else {
                format!("How much {c}: «{words}»?")
            };
            (q, Vec::new())
        }
        _ => {
            let q = if ctx.ru {
                russian::fill(russian::text("ask.both"), &[("words", words)])
            } else {
                format!("How much, and in which currency: «{words}»?")
            };
            (q, Vec::new())
        }
    };
    let mut draft = args.clone();
    draft.at = Some(when.local.clone());
    let draft = serde_json::to_string(&draft).map_err(|e| internal(format!("encode: {e}")))?;
    conn.execute(
        "INSERT INTO waiting (created_at, question, options, draft) VALUES (?1, ?2, ?3, ?4)",
        params![
            ctx.now,
            question,
            serde_json::to_string(&options).map_err(|e| internal(format!("encode: {e}")))?,
            draft
        ],
    )?;
    Ok(json!({
        "id": conn.last_insert_rowid().to_string(),
        "question": question,
        "options": options,
    }))
}

/// Logs `args` in the open transaction `conn`; `answering` is the question whose answer
/// completes it (it may not open another).
fn log_in(
    conn: &Connection,
    ctx: &Ctx,
    args: &LogArgs,
    answering: Option<i64>,
) -> Result<Done, Fail> {
    let r = match check(conn, ctx, args)? {
        Checked::Ready(r) => r,
        Checked::Missing {
            amount,
            currency,
            when,
        } => {
            if answering.is_some() {
                return Err(invalid(
                    "the answer names no amount or no currency; the question stays open",
                ));
            }
            let asked = ask_money(
                conn,
                ctx,
                args,
                amount.as_deref(),
                currency.as_deref(),
                &when,
            )?;
            return Ok(Done::only(json!({
                "logged": null,
                "asked": asked,
                "note": ctx.say(
                    "note.asked",
                    "Nothing stored: the amount or the currency was not named. Ask the owner in one line."
                ),
            })));
        }
    };
    if !args.force
        && let Some((id, why)) = duplicate_of(conn, &r, None, false)?
    {
        return Err(repeat_refusal(id, why, &r));
    }
    check_back(conn, ctx, &r, None)?;
    let id = insert(conn, ctx, &r)?;
    let t = txn_by_id(conn, id)?.ok_or_else(|| internal("the record just stored is gone"))?;
    let mut rates = Rates::new(conn);
    let logged = txn_json(conn, &mut rates, ctx, &t)?;
    let month = month_stats(conn, &mut rates, ctx, &t.day)?;
    let mut result = json!({"logged": logged, "month": month});
    if let Some(check) = lines_check(&r, ctx) {
        result["lines_check"] = check;
    }
    Ok(Done::only(result))
}

/// When every line of a receipt or an order has its amount and they do not add up to the total,
/// the difference for the agent to read the photo again (ADR-0148 section 4); the record is
/// stored with the total as printed.
fn lines_check(r: &Ready, ctx: &Ctx) -> Option<Value> {
    if r.items.is_empty() || r.items.iter().any(|(_, _, a)| a.is_none()) {
        return None;
    }
    let sum: i64 = r.items.iter().filter_map(|(_, _, a)| *a).sum();
    if sum == r.amount {
        return None;
    }
    let exp = money::exponent(&r.currency).unwrap_or(2);
    Some(json!({
        "lines_sum": money::exact(sum, exp),
        "total": money::exact(r.amount, exp),
        "difference": money::exact(r.amount - sum, exp),
        "note": ctx.say(
            "note.lines",
            "The lines do not add up to the total. Read the photo again: a missed line, a discount (a negative line) or a misread digit. Fix the record with finances_correct; if the receipt prints it so, leave it."
        ),
    }))
}

/// `finances_log`: one record from the owner's words, or a question when the amount or the
/// currency is not named.
///
/// # Errors
/// The refusals of the checks, a duplicate, a return over what is open.
pub fn log(conn: &mut Connection, ctx: &Ctx, args: &LogArgs) -> Result<Done, Fail> {
    let tx = conn.transaction()?;
    let done = log_in(&tx, ctx, args, None)?;
    tx.commit()?;
    Ok(done)
}

// ---------------------------------------------------------------------------------------------
// Corrections

/// The arguments of `finances_correct`: the record, why, and each field to change.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrectArgs {
    id: i64,
    reason: String,
    #[serde(default)]
    delete: bool,
    #[serde(default)]
    words: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    amount: Option<Value>,
    #[serde(default)]
    currency: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    what: Option<String>,
    #[serde(default)]
    counterparty: Option<String>,
    #[serde(default)]
    direction: Option<String>,
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    items: Option<Vec<ItemArgs>>,
    /// Where it came from: a chat record becomes the `receipt` or `order` of that purchase.
    #[serde(default)]
    origin: Option<String>,
    #[serde(default)]
    source_ref: Option<String>,
    #[serde(default)]
    photo_ref: Option<String>,
}

fn previous_json(conn: &Connection, t: &Txn) -> Result<String, Fail> {
    let items: Vec<Value> = items_of(conn, t.id)?
        .into_iter()
        .map(|(name, quantity, amount)| json!({"name": name, "quantity": quantity, "amount_minor": amount}))
        .collect();
    Ok(json!({
        "kind": t.kind, "direction": t.direction, "amount_minor": t.amount, "currency": t.currency,
        "at": t.at, "local_at": t.local_at, "day": t.day, "category_id": t.category_id,
        "counterparty": t.counterparty, "what": t.what, "words": t.words, "origin": t.origin,
        "source_ref": t.source_ref, "photo_ref": t.photo_ref, "items": items,
    })
    .to_string())
}

/// The record's `LogArgs` with the corrections of `args` over it.
fn corrected(conn: &Connection, t: &Txn, args: &CorrectArgs) -> Result<LogArgs, Fail> {
    let exp = money::exponent(&t.currency).unwrap_or(2);
    let items = match &args.items {
        Some(items) => items.clone(),
        None => items_of(conn, t.id)?
            .into_iter()
            .map(|(name, quantity, amount)| ItemArgs {
                name,
                quantity: quantity.map(Value::from),
                amount: amount.map(|a| Value::from(money::exact(a, exp))),
            })
            .collect(),
    };
    let kind = args.kind.clone().unwrap_or_else(|| t.kind.clone());
    let direction = if kind.starts_with("debt") {
        args.direction.clone().or_else(|| t.direction.clone())
    } else {
        None
    };
    Ok(LogArgs {
        words: args.words.clone().unwrap_or_else(|| t.words.clone()),
        kind,
        amount: Some(
            args.amount
                .clone()
                .unwrap_or_else(|| Value::from(money::exact(t.amount, exp))),
        ),
        currency: Some(args.currency.clone().unwrap_or_else(|| t.currency.clone())),
        category: args.category.clone().or_else(|| t.category.clone()),
        what: args.what.clone().or_else(|| t.what.clone()),
        counterparty: args.counterparty.clone().or_else(|| t.counterparty.clone()),
        direction,
        at: Some(args.at.clone().unwrap_or_else(|| t.local_at.clone())),
        origin: args.origin.clone().unwrap_or_else(|| t.origin.clone()),
        source_ref: args.source_ref.clone().or_else(|| t.source_ref.clone()),
        photo_ref: args.photo_ref.clone().or_else(|| t.photo_ref.clone()),
        items,
        force: false,
    })
}

/// `finances_correct`: changes a record in place or deletes it, keeping its previous version.
///
/// # Errors
/// No such record, no reason, or the refusals of the checks.
pub fn correct(conn: &mut Connection, ctx: &Ctx, args: &CorrectArgs) -> Result<Done, Fail> {
    if args.reason.trim().is_empty() {
        return Err(invalid("a correction gives its reason"));
    }
    let tx = conn.transaction()?;
    let t = txn_by_id(&tx, args.id)?.ok_or_else(|| not_found(format!("no record {}", args.id)))?;
    let previous = previous_json(&tx, &t)?;
    tx.execute(
        "INSERT INTO txn_revision (txn_id, revision, at, reason, previous) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![t.id, t.revision, ctx.now, args.reason.trim(), previous],
    )?;
    let mut month_day = t.day.clone();
    let mut lines = None;
    if args.delete {
        tx.execute(
            "UPDATE txn SET deleted = 1, revision = revision + 1 WHERE id = ?1",
            params![t.id],
        )?;
    } else {
        let next = corrected(&tx, &t, args)?;
        let Checked::Ready(r) = check(&tx, ctx, &next)? else {
            return Err(invalid("a corrected record keeps an amount and a currency"));
        };
        check_back(&tx, ctx, &r, Some(t.id))?;
        // Attaching a receipt or an order never makes a second record of one already logged.
        if (r.source_ref.is_some() || r.photo_ref.is_some())
            && let Some((id, why)) = duplicate_of(&tx, &r, Some(t.id), true)?
        {
            return Err(repeat_refusal(id, why, &r));
        }
        lines = lines_check(&r, ctx);
        tx.execute(
            "UPDATE txn SET kind = ?2, direction = ?3, amount_minor = ?4, currency = ?5, at = ?6,
                            local_at = ?7, day = ?8, category_id = ?9, counterparty = ?10,
                            what = ?11, words = ?12, origin = ?13, source_ref = ?14,
                            photo_ref = ?15, revision = revision + 1
             WHERE id = ?1",
            params![
                t.id,
                r.kind,
                r.direction,
                r.amount,
                r.currency,
                r.when.at,
                r.when.local,
                r.when.day,
                r.category.as_ref().map(|c| c.id),
                r.counterparty,
                r.what,
                r.words,
                r.origin,
                r.source_ref,
                r.photo_ref
            ],
        )?;
        tx.execute("DELETE FROM txn_item WHERE txn_id = ?1", params![t.id])?;
        insert_items(&tx, t.id, &r.items)?;
        month_day.clone_from(&r.when.day);
    }
    let mut result = Map::new();
    let mut rates = Rates::new(&tx);
    if let Some(now) = txn_by_id(&tx, t.id)? {
        result.insert("record".to_owned(), txn_json(&tx, &mut rates, ctx, &now)?);
    } else {
        result.insert("deleted".to_owned(), json!(t.id));
    }
    if let Some(check) = lines {
        result.insert("lines_check".to_owned(), check);
    }
    result.insert(
        "month".to_owned(),
        month_stats(&tx, &mut rates, ctx, &month_day)?,
    );
    drop(rates);
    tx.commit()?;
    Ok(Done::only(Value::Object(result)))
}

// ---------------------------------------------------------------------------------------------
// Waiting questions

/// A question the agent asks the owner itself.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    question: String,
    #[serde(default)]
    options: Vec<String>,
}

/// An answer: an option, the owner's text, or the amount and currency the agent understood.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    id: Value,
    #[serde(default)]
    option: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    amount: Option<Value>,
    #[serde(default)]
    currency: Option<String>,
    /// The day the money came in (`YYYY-MM-DD` or `DD.MM`), or `YYYY-MM-DD HH:MM`.
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    force: bool,
}

/// The arguments of `finances_waiting`; none lists the open questions.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaitingArgs {
    #[serde(default)]
    ask: Option<Ask>,
    #[serde(default)]
    answer: Option<Answer>,
}

/// The draft of a question completed by an answer: the answer's amount and currency over the
/// draft's. The salary's question (ADR-0150) also takes the day the money came in from `at` or
/// the reply, today when none is named, and keeps the reply as the owner's words; a reply with
/// more than one number besides its date is refused rather than read as an amount.
fn completed(mut draft: LogArgs, ctx: &Ctx, answer: &Answer, reply: &str) -> Result<LogArgs, Fail> {
    let payday = draft.origin == "salary";
    let (said_day, rest) = if payday {
        payday::date_in(reply, &ctx.day)
    } else {
        (None, reply.to_owned())
    };
    if payday && answer.amount.is_none() && payday::numbers_in(&rest) > 1 {
        return Err(invalid(
            "the answer holds more than one number besides its date; give the amount and at \
             as the owner said them, the question stays open",
        ));
    }
    let (amount, code) = money::money_in(&rest);
    if let Some(a) = answer.amount.clone().or_else(|| amount.map(Value::from)) {
        draft.amount = Some(a);
    }
    if let Some(c) = answer.currency.clone().or_else(|| code.map(str::to_owned)) {
        draft.currency = Some(c);
    }
    if payday {
        if draft.words.trim().is_empty() {
            reply.clone_into(&mut draft.words);
        }
        if let Some(day) = answer.at.as_deref().or(said_day.as_deref()) {
            draft.at = payday::at_of(day, &ctx.day)?;
        }
    } else if let Some(at) = &answer.at {
        draft.at = Some(at.clone());
    }
    draft.force = draft.force || answer.force;
    Ok(draft)
}

fn answer_one(conn: &Connection, ctx: &Ctx, answer: &Answer) -> Result<Value, Fail> {
    let id = match &answer.id {
        Value::String(text) => text.parse::<i64>().ok(),
        Value::Number(num) => num.as_i64(),
        _ => None,
    }
    .ok_or_else(|| invalid("answer.id is a question id"))?;
    let row: Option<(String, Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT options, draft, answer FROM waiting WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (options, draft, given) = row.ok_or_else(|| not_found(format!("no question {id}")))?;
    if given.is_some() {
        return Err(Fail {
            code: RefusalCode::Conflict,
            message: format!("question {id} is already answered"),
        });
    }
    let options: Vec<String> = serde_json::from_str(&options).unwrap_or_default();
    let reply = match (&answer.option, &answer.text) {
        (Some(option), _) if options.contains(option) => option.clone(),
        (Some(option), _) => {
            return Err(invalid(format!("{option:?} is not one of the options")));
        }
        (None, Some(said)) if !said.trim().is_empty() => said.trim().to_owned(),
        _ => match (&answer.amount, &answer.currency) {
            (Some(a), Some(c)) => format!("{} {c}", money::amount_text(a).unwrap_or_default()),
            _ => {
                return Err(invalid(
                    "an answer names an option, a text, or amount and currency",
                ));
            }
        },
    };
    let mut answered = json!({"id": id.to_string(), "answer": reply, "applied": false});
    let mut txn: Option<i64> = None;
    if let Some(draft) = draft {
        let draft: LogArgs = serde_json::from_str(&draft)
            .map_err(|e| internal(format!("question {id}: its draft: {e}")))?;
        let done = log_in(conn, ctx, &completed(draft, ctx, answer, &reply)?, Some(id))?;
        txn = done.result.pointer("/logged/id").and_then(Value::as_i64);
        answered["applied"] = json!(txn.is_some());
        answered["logged"] = done.result["logged"].clone();
        answered["month"] = done.result["month"].clone();
    }
    conn.execute(
        "UPDATE waiting SET answer = ?1, answered_at = ?2, txn_id = ?3 WHERE id = ?4",
        params![reply, ctx.now, txn, id],
    )?;
    Ok(answered)
}

/// `finances_waiting`: the open questions; ask one; answer one (the first answer counts, and an
/// answer to a question that holds a record logs it).
///
/// # Errors
/// An empty question, an unknown or answered question, an answer without an amount or currency.
pub fn waiting(conn: &mut Connection, ctx: &Ctx, args: &WaitingArgs) -> Result<Done, Fail> {
    let tx = conn.transaction()?;
    let mut out = Map::new();
    if let Some(ask) = &args.ask {
        if ask.question.trim().is_empty() {
            return Err(invalid("a question is not empty"));
        }
        tx.execute(
            "INSERT INTO waiting (created_at, question, options) VALUES (?1, ?2, ?3)",
            params![
                ctx.now,
                ask.question.trim(),
                serde_json::to_string(&ask.options)
                    .map_err(|e| internal(format!("encode: {e}")))?
            ],
        )?;
        out.insert(
            "asked".to_owned(),
            json!(tx.last_insert_rowid().to_string()),
        );
    }
    if let Some(answer) = &args.answer {
        let answered = answer_one(&tx, ctx, answer)?;
        out.insert("answered".to_owned(), answered);
    }
    out.insert("open".to_owned(), Value::Array(open_questions(&tx, ctx)?));
    tx.commit()?;
    Ok(Done::only(Value::Object(out)))
}

// ---------------------------------------------------------------------------------------------
// Categories

/// A category to add.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddCategory {
    name: String,
    #[serde(default = "expense_kind")]
    kind: String,
    #[serde(default)]
    aliases: Vec<String>,
}

/// A category to rename.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rename {
    name: String,
    to: String,
}

/// The arguments of `finances_category`; none lists the categories.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CategoryArgs {
    #[serde(default)]
    add: Option<AddCategory>,
    #[serde(default)]
    rename: Option<Rename>,
    #[serde(default)]
    archive: Option<String>,
}

fn named(all: &[Category], name: &str) -> Result<Category, Fail> {
    let key = key_of(name);
    all.iter()
        .find(|c| c.key == key)
        .cloned()
        .ok_or_else(|| not_found(format!("no category {name:?}")))
}

fn taken(all: &[Category], name: &str) -> Result<(), Fail> {
    if all.iter().any(|c| c.key == key_of(name)) {
        return Err(Fail {
            code: RefusalCode::Duplicate,
            message: format!("a category {:?} exists", name.trim()),
        });
    }
    Ok(())
}

/// `finances_category`: the owner's categories; add, rename or archive one (records keep it).
///
/// # Errors
/// An empty or taken name, an unknown kind or category.
pub fn category(conn: &mut Connection, ctx: &Ctx, args: &CategoryArgs) -> Result<Value, Fail> {
    let tx = conn.transaction()?;
    let all = categories(&tx)?;
    if let Some(add) = &args.add {
        let name = text_of(Some(&add.name), "name", 100)?
            .ok_or_else(|| invalid("a category has a name"))?;
        if add.kind != "expense" && add.kind != "income" {
            return Err(invalid("a category's kind is expense or income"));
        }
        taken(&all, &name)?;
        let aliases: Vec<String> = add
            .aliases
            .iter()
            .map(|a| key_of(a))
            .filter(|a| !a.is_empty())
            .collect();
        let position: i64 = tx.query_row(
            "SELECT IFNULL(MAX(position), 0) + 1 FROM category",
            [],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO category (key, name, kind, aliases, position, origin, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'owner', ?6)",
            params![
                key_of(&name),
                name,
                add.kind,
                serde_json::to_string(&aliases).map_err(|e| internal(format!("encode: {e}")))?,
                position,
                ctx.now
            ],
        )?;
    }
    if let Some(rename) = &args.rename {
        let c = named(&all, &rename.name)?;
        let to = text_of(Some(&rename.to), "to", 100)?
            .ok_or_else(|| invalid("a new name is not empty"))?;
        if key_of(&to) != c.key {
            taken(&all, &to)?;
        }
        tx.execute(
            "UPDATE category SET key = ?2, name = ?3 WHERE id = ?1",
            params![c.id, key_of(&to), to],
        )?;
    }
    if let Some(name) = &args.archive {
        let c = named(&all, name)?;
        tx.execute(
            "UPDATE category SET archived = 1 WHERE id = ?1",
            params![c.id],
        )?;
    }
    let now: Vec<Value> = categories(&tx)?.iter().map(category_json).collect();
    tx.commit()?;
    Ok(json!({"categories": now}))
}

// ---------------------------------------------------------------------------------------------
// Rates

/// One rate to store: a currency's units per 1 EUR on a day, and its source.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RateIn {
    currency: String,
    day: String,
    per_eur: Value,
    source: String,
}

/// The arguments of `finances_rate`; none lists the latest rates and the ones missing.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RateArgs {
    #[serde(default)]
    set: Vec<RateIn>,
}

/// `finances_rate`: stores reference rates the agent fetched (ADR-0144 section 7).
///
/// # Errors
/// EUR, an unknown currency, a day in the future, a rate that is not a positive decimal, a
/// source not named.
pub fn rate(conn: &mut Connection, ctx: &Ctx, args: &RateArgs) -> Result<Value, Fail> {
    let tx = conn.transaction()?;
    for r in &args.set {
        let currency = money::currency(&r.currency).map_err(invalid)?;
        if currency == "EUR" {
            return Err(invalid("a rate is of another currency per 1 EUR; EUR is 1"));
        }
        if time::parse_date(&r.day).is_none() || r.day > ctx.day {
            return Err(invalid(format!("day {:?} is not a past YYYY-MM-DD", r.day)));
        }
        let text =
            money::amount_text(&r.per_eur).ok_or_else(|| invalid("per_eur is decimal text"))?;
        money::parse_rate(&text).map_err(invalid)?;
        let source = text_of(Some(&r.source), "source", 60)?
            .ok_or_else(|| invalid("a rate names its source (ECB, NBS, owner)"))?;
        tx.execute(
            "INSERT INTO rate (day, currency, per_eur, source, stored_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(day, currency) DO UPDATE SET per_eur = ?3, source = ?4, stored_at = ?5",
            params![r.day, currency, text.trim(), source, ctx.now],
        )?;
    }
    let mut stmt = tx.prepare(
        "SELECT day, currency, per_eur, source FROM rate ORDER BY day DESC, currency LIMIT 30",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(json!({
            "day": r.get::<_, String>(0)?,
            "currency": r.get::<_, String>(1)?,
            "per_eur": r.get::<_, String>(2)?,
            "source": r.get::<_, String>(3)?,
        }))
    })?;
    let rates: Vec<Value> = rows.collect::<Result<_, _>>()?;
    drop(stmt);
    let missing = crate::report::missing_rates(&tx, ctx)?;
    tx.commit()?;
    Ok(json!({"stored": args.set.len(), "rates": rates, "rates_missing": missing}))
}
