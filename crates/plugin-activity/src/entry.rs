//! The entries (ADR-0147 sections 5 to 7): one from the owner's words with its checks, a question
//! instead of a guess (a kind the owner has not got, an amount not named), a duplicate within five
//! minutes refused, a correction in place with its revision, and the open questions.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use paseka_contracts::generated::c12::RefusalCode;

use crate::tools::{
    Ctx, Done, Entry, Fail, Kind, entries_between, entry_by_id, entry_json, find_kind, internal,
    invalid, judged_on, kind_by_id, kind_names, not_found, unit_label, value_of,
};
use crate::{amount, kind, report, time};

fn chat_origin() -> String {
    "chat".to_owned()
}

/// Where an entry may come from in phase 1 (a source's `source:<name>` comes with phase 2).
pub const ORIGINS: [&str; 2] = ["chat", "web"];

/// How near in time two entries of one kind and amount are a duplicate (ADR-0147 section 7): a
/// repeated delivery of the same message lands within seconds; a second set comes minutes later.
pub const DUPLICATE_SECONDS: i64 = 300;

/// The arguments of `activity_log`; also the draft a question holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogArgs {
    /// The owner's words verbatim.
    pub words: String,
    /// The kind in the owner's words (its name or an alias).
    pub kind: String,
    /// The amount in the kind's unit, decimal text or a number; none opens a question.
    #[serde(default)]
    pub amount: Option<Value>,
    /// The unit a new kind would have (`count`, `steps`, `min`, `km`, `m` or the owner's word).
    #[serde(default)]
    pub unit: Option<String>,
    /// How a new kind's day adds up: `sum` or `max`.
    #[serde(default)]
    pub aggregate: Option<String>,
    /// Local `HH:MM` or `YYYY-MM-DD HH:MM`; now by default.
    #[serde(default)]
    pub at: Option<String>,
    /// `chat` (default) or `web`.
    #[serde(default = "chat_origin")]
    pub origin: String,
    /// Log even when it looks like an entry already logged within the hour.
    #[serde(default)]
    pub force: bool,
}

fn words_of(words: &str) -> Result<String, Fail> {
    let words = words.trim();
    if words.is_empty() {
        return Err(invalid("words are the owner's words verbatim, never empty"));
    }
    if words.chars().count() > 2000 {
        return Err(invalid("words are longer than 2000 characters"));
    }
    Ok(words.to_owned())
}

/// An entry of the owner's own of the same kind and amount within five minutes of `at`, other than
/// `except`; a device's entry is never a duplicate, it is a question (ADR-0141 section 4).
fn duplicate_of(
    conn: &Connection,
    kind: i64,
    milli: i64,
    at: i64,
    except: Option<i64>,
) -> Result<Option<i64>, Fail> {
    Ok(conn
        .query_row(
            "SELECT id FROM entry WHERE deleted = 0 AND origin IN ('chat', 'web') AND id != ?4
               AND kind_id = ?1
               AND amount_milli = ?2 AND at BETWEEN ?3 - ?5 AND ?3 + ?5 ORDER BY id LIMIT 1",
            params![kind, milli, at, except.unwrap_or(0), DUPLICATE_SECONDS],
            |r| r.get(0),
        )
        .optional()?)
}

/// Opens a question of `kind_of` holding `draft`; answers it as the tools show it.
fn ask(
    conn: &Connection,
    ctx: &Ctx,
    kind_of: &str,
    question: &str,
    options: &[String],
    draft: &LogArgs,
) -> Result<Value, Fail> {
    let options_text =
        serde_json::to_string(options).map_err(|e| internal(format!("encode: {e}")))?;
    let draft_text = serde_json::to_string(draft).map_err(|e| internal(format!("encode: {e}")))?;
    conn.execute(
        "INSERT INTO waiting (created_at, kind_of, question, options, draft)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![ctx.now, kind_of, question, options_text, draft_text],
    )?;
    Ok(json!({
        "id": conn.last_insert_rowid().to_string(),
        "question": question,
        "options": options,
    }))
}

/// The options of a new kind's question.
fn new_kind_options(ctx: &Ctx) -> Vec<String> {
    vec![
        ctx.say("Создать и записать", "Create and log").to_owned(),
        ctx.say("Не создавать", "Don't create").to_owned(),
    ]
}

/// The question a kind the owner has not got becomes (ADR-0147 section 5).
fn ask_new_kind(conn: &Connection, ctx: &Ctx, draft: &LogArgs) -> Result<Value, Fail> {
    let name = draft.kind.split_whitespace().collect::<Vec<_>>().join(" ");
    let unit = crate::tools::unit_of(draft.unit.as_deref().unwrap_or(""));
    let unit = unit_label(&unit, ctx.ru);
    let words = draft.words.trim();
    let amount = draft
        .amount
        .as_ref()
        .and_then(|v| amount::parse_value(v).ok())
        .map(|m| amount::shown(m, ctx.ru));
    let question = match (&amount, ctx.ru) {
        (Some(a), true) => {
            format!("Новый вид активности: «{name}» ({unit})? Записать {a} — «{words}».")
        }
        (Some(a), false) => {
            format!("A new kind of activity: «{name}» ({unit})? Log {a} — «{words}».")
        }
        (None, true) => format!("Новый вид активности: «{name}» ({unit})? «{words}»"),
        (None, false) => format!("A new kind of activity: «{name}» ({unit})? «{words}»"),
    };
    ask(
        conn,
        ctx,
        "new_kind",
        &question,
        &new_kind_options(ctx),
        draft,
    )
}

/// The question an entry without its amount becomes.
fn ask_amount(conn: &Connection, ctx: &Ctx, k: &Kind, draft: &LogArgs) -> Result<Value, Fail> {
    let unit = unit_label(&k.unit, ctx.ru);
    let words = draft.words.trim();
    let question = if ctx.ru {
        format!("Сколько ({unit}): «{words}»?")
    } else {
        format!("How much ({unit}): «{words}»?")
    };
    ask(conn, ctx, "amount", &question, &[], draft)
}

/// What an entry of `k` on `day` did: the kind's value of the day and its goals in force then.
fn progress(conn: &Connection, ctx: &Ctx, k: &Kind, day: &str) -> Result<Value, Fail> {
    let entries = entries_between(conn, day, day)?;
    let goals: Vec<Value> = match time::parse_date(day) {
        Some(d) => judged_on(conn, d)?
            .iter()
            .filter(|j| j.kind.id == k.id)
            .map(|j| report::goal_item(j, ctx))
            .collect(),
        None => Vec::new(),
    };
    Ok(json!({
        "kind": k.name,
        "day": day,
        "value": amount::number(value_of(k, &entries)),
        "unit": unit_label(&k.unit, ctx.ru),
        "goals": goals,
    }))
}

/// How a log may treat what it lacks: open a question, or refuse (an answer that completes one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lacking {
    Ask,
    Refuse,
}

/// Logs `args` in the open transaction `conn`.
fn log_in(conn: &Connection, ctx: &Ctx, args: &LogArgs, lacking: Lacking) -> Result<Done, Fail> {
    let words = words_of(&args.words)?;
    if !ORIGINS.contains(&args.origin.as_str()) {
        return Err(invalid(format!(
            "origin {:?} is chat or web; devices come with their own plugins",
            args.origin
        )));
    }
    let when =
        time::when(args.at.as_deref(), ctx.now, ctx.offset, ctx.day_start).map_err(invalid)?;
    let mut draft = args.clone();
    draft.at = Some(when.local.clone());
    let nothing = |asked: Value, ru: &str, en: &str| {
        Done::only(json!({"logged": null, "asked": asked, "note": ctx.say(ru, en)}))
    };
    let Some(k) = find_kind(conn, &args.kind)? else {
        if lacking == Lacking::Refuse || args.kind.trim().is_empty() {
            return Err(not_found(format!(
                "no kind {:?}; the owner's are: {}",
                args.kind,
                kind_names(conn)?
            )));
        }
        let asked = ask_new_kind(conn, ctx, &draft)?;
        return Ok(nothing(
            asked,
            "Ничего не записано: такого вида у владельца нет. Спросите одной строкой, создать ли его; вид создаётся только после «да».",
            "Nothing stored: the owner has no such kind. Ask in one line whether to create it; a kind is created only after a yes.",
        ));
    };
    if k.archived {
        return Err(invalid(format!(
            "the kind {:?} is archived; bring it back with activity_kind_upsert when the owner asks",
            k.name
        )));
    }
    let milli = match &args.amount {
        None | Some(Value::Null) => {
            if lacking == Lacking::Refuse {
                return Err(invalid(
                    "the answer names no amount; the question stays open",
                ));
            }
            let asked = ask_amount(conn, ctx, &k, &draft)?;
            return Ok(nothing(
                asked,
                "Ничего не записано: количество не названо. Спросите владельца одной строкой.",
                "Nothing stored: the amount was not named. Ask the owner in one line.",
            ));
        }
        Some(v) => amount::parse_value(v).map_err(invalid)?,
    };
    if !args.force
        && let Some(id) = duplicate_of(conn, k.id, milli, when.at, None)?
    {
        return Err(Fail {
            code: RefusalCode::Duplicate,
            message: format!(
                "entry {id} has the same kind and amount within five minutes; log it again with \
                 force = true only when the owner says it is another one"
            ),
        });
    }
    conn.execute(
        "INSERT INTO entry (kind_id, amount_milli, at, local_at, day, words, origin, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            k.id,
            milli,
            when.at,
            when.local,
            when.day,
            words,
            args.origin,
            ctx.now
        ],
    )?;
    let id = conn.last_insert_rowid();
    let e = entry_by_id(conn, id)?.ok_or_else(|| internal("the entry just stored is gone"))?;
    // A device's entry of the kind and day may be the same thing: held, and one question.
    let conflict = crate::source::after_manual(conn, ctx, &k, &e.day)?;
    let mut result = json!({
        "logged": entry_json(&e, Some(&k), ctx),
        "progress": progress(conn, ctx, &k, &e.day)?,
    });
    if let Some(asked) = conflict {
        result["asked"] = json!({"id": asked});
        result["note"] = json!(ctx.say(
            "Записано. С часов за этот день уже есть запись того же вида: она пока не считается, пока владелец не ответит в «Ждёт вас», что оставить.",
            "Logged. The watch has an entry of the same kind that day: it does not count until the owner answers in «Waiting for you» which to keep.",
        ));
    }
    Ok(Done::only(result))
}

/// `activity_log`: one entry from the owner's words, or a question when the kind is new to the
/// owner or the amount is not named.
///
/// # Errors
/// The refusals of the checks, an archived kind, a duplicate within five minutes.
pub fn log(conn: &mut Connection, ctx: &Ctx, args: &LogArgs) -> Result<Done, Fail> {
    let tx = conn.transaction()?;
    let done = log_in(&tx, ctx, args, Lacking::Ask)?;
    tx.commit()?;
    Ok(done)
}

// ---------------------------------------------------------------------------------------------
// Corrections

/// The arguments of `activity_correct`: the entry, why, and each field to change.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrectArgs {
    id: i64,
    reason: String,
    #[serde(default)]
    delete: bool,
    #[serde(default)]
    amount: Option<Value>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    words: Option<String>,
}

fn previous_json(e: &Entry) -> String {
    json!({
        "kind_id": e.kind_id, "amount_milli": e.milli, "at": e.at, "local_at": e.local_at,
        "day": e.day, "words": e.words, "origin": e.origin,
    })
    .to_string()
}

/// `activity_correct`: changes an entry in place or deletes it, keeping its previous version.
///
/// # Errors
/// No such entry, no reason, an unknown or archived kind, the refusals of the checks.
pub fn correct(conn: &mut Connection, ctx: &Ctx, args: &CorrectArgs) -> Result<Done, Fail> {
    if args.reason.trim().is_empty() {
        return Err(invalid("a correction gives its reason"));
    }
    let tx = conn.transaction()?;
    let e = entry_by_id(&tx, args.id)?.ok_or_else(|| not_found(format!("no entry {}", args.id)))?;
    tx.execute(
        "INSERT INTO entry_revision (entry_id, revision, at, reason, previous)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            e.id,
            e.revision,
            ctx.now,
            args.reason.trim(),
            previous_json(&e)
        ],
    )?;
    if args.delete {
        tx.execute(
            "UPDATE entry SET deleted = 1, revision = revision + 1 WHERE id = ?1",
            params![e.id],
        )?;
    } else {
        let k = match &args.kind {
            Some(name) => find_kind(&tx, name)?.ok_or_else(|| {
                not_found(format!(
                    "no kind {name:?}; a correction never creates a kind"
                ))
            })?,
            None => {
                kind_by_id(&tx, e.kind_id)?.ok_or_else(|| internal("the entry's kind is gone"))?
            }
        };
        if k.archived && k.id != e.kind_id {
            return Err(invalid(format!("the kind {:?} is archived", k.name)));
        }
        let milli = match &args.amount {
            Some(v) => amount::parse_value(v).map_err(invalid)?,
            None => e.milli,
        };
        let when = match &args.at {
            Some(at) => {
                time::when(Some(at), ctx.now, ctx.offset, ctx.day_start).map_err(invalid)?
            }
            None => time::When {
                at: e.at,
                local: e.local_at.clone(),
                day: e.day.clone(),
            },
        };
        let words = match &args.words {
            Some(w) => words_of(w)?,
            None => e.words.clone(),
        };
        tx.execute(
            "UPDATE entry SET kind_id = ?2, amount_milli = ?3, at = ?4, local_at = ?5, day = ?6,
                              words = ?7, revision = revision + 1
             WHERE id = ?1",
            params![e.id, k.id, milli, when.at, when.local, when.day, words],
        )?;
    }
    let mut result = Map::new();
    match entry_by_id(&tx, e.id)? {
        Some(now) => {
            let k = kind_by_id(&tx, now.kind_id)?;
            result.insert("entry".to_owned(), entry_json(&now, k.as_ref(), ctx));
            if let Some(k) = &k {
                result.insert("progress".to_owned(), progress(&tx, ctx, k, &now.day)?);
            }
        }
        None => {
            result.insert("deleted".to_owned(), json!(e.id));
        }
    }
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

/// An answer: an option, the owner's text, or what the agent understood of it.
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
    name: Option<String>,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    force: bool,
}

/// The arguments of `activity_waiting`; none lists the open questions.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaitingArgs {
    #[serde(default)]
    ask: Option<Ask>,
    #[serde(default)]
    answer: Option<Answer>,
}

/// The open questions, oldest first, as the host's `waiting` reads them.
///
/// # Errors
/// A store error.
pub fn open_questions(conn: &Connection, ctx: &Ctx) -> Result<Vec<Value>, Fail> {
    let mut stmt = conn.prepare(
        "SELECT id, created_at, question, options, kind_of FROM waiting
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
            "about": r.get::<_, String>(4)?,
        }))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Whether the owner's text says yes (`Some(true)`), no (`Some(false)`) or neither.
fn yes_or_no(text: &str) -> Option<bool> {
    let lower = crate::store::key_of(text);
    let first = lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .find(|w| !w.is_empty())
        .unwrap_or("");
    match first {
        "да" | "yes" | "ок" | "ok" | "давай" | "создай" | "создать" | "конечно" | "ага" | "угу"
        | "sure" | "create" => Some(true),
        "нет" | "no" | "не" | "неа" | "отмена" | "cancel" | "don't" | "dont" => {
            Some(false)
        }
        _ => None,
    }
}

/// The first amount in the owner's text: `30`, `5,2 km`.
fn amount_in(text: &str) -> Option<Value> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .map(|w| w.trim_matches(['.', ',']))
        .find(|w| !w.is_empty() && amount::parse(w).is_ok())
        .map(|w| Value::String(w.to_owned()))
}

/// The answer's reply as it is recorded: the option, the text, or the amount given.
fn reply_of(answer: &Answer, options: &[String]) -> Result<String, Fail> {
    match (&answer.option, &answer.text) {
        (Some(option), _) if options.contains(option) => Ok(option.clone()),
        (Some(option), _) => Err(invalid(format!("{option:?} is not one of the options"))),
        (None, Some(said)) if !said.trim().is_empty() => Ok(said.trim().to_owned()),
        _ => match &answer.amount {
            Some(a) => Ok(amount::text_of(a).unwrap_or_default()),
            None => Err(invalid("an answer names an option, a text or an amount")),
        },
    }
}

/// Applies a new kind's answer: on yes creates the kind and logs the draft (asking its amount
/// when the draft has none), on no drops it.
fn apply_new_kind(
    conn: &Connection,
    ctx: &Ctx,
    answer: &Answer,
    reply: &str,
    options: &[String],
    mut draft: LogArgs,
) -> Result<Option<Done>, Fail> {
    let yes = match options.iter().position(|o| o == reply) {
        Some(0) => true,
        Some(_) => false,
        None => yes_or_no(reply).ok_or_else(|| {
            invalid("the answer to a new kind is yes (create it) or no; the question stays open")
        })?,
    };
    if !yes {
        return Ok(None);
    }
    let name = answer.name.clone().unwrap_or_else(|| draft.kind.clone());
    let unit = answer.unit.clone().or_else(|| draft.unit.clone());
    kind::create(
        conn,
        ctx,
        &name,
        unit.as_deref(),
        draft.aggregate.as_deref(),
    )?;
    draft.kind = name;
    if answer.amount.is_some() {
        draft.amount.clone_from(&answer.amount);
    }
    draft.force = draft.force || answer.force;
    log_in(conn, ctx, &draft, Lacking::Ask).map(Some)
}

fn answer_one(conn: &Connection, ctx: &Ctx, answer: &Answer) -> Result<Value, Fail> {
    let id = match &answer.id {
        Value::String(text) => text.parse::<i64>().ok(),
        Value::Number(num) => num.as_i64(),
        _ => None,
    }
    .ok_or_else(|| invalid("answer.id is a question id"))?;
    let row: Option<(String, String, Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT kind_of, options, draft, answer FROM waiting WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let (kind_of, options, draft, given) =
        row.ok_or_else(|| not_found(format!("no question {id}")))?;
    if given.is_some() {
        return Err(Fail {
            code: RefusalCode::Conflict,
            message: format!("question {id} is already answered"),
        });
    }
    let options: Vec<String> = serde_json::from_str(&options).unwrap_or_default();
    let reply = reply_of(answer, &options)?;
    if kind_of.starts_with("source_") {
        let done = crate::source::answer(
            conn,
            ctx,
            &kind_of,
            draft.as_deref().unwrap_or("{}"),
            &reply,
            &options,
        )?;
        conn.execute(
            "UPDATE waiting SET answer = ?1, answered_at = ?2 WHERE id = ?3",
            params![reply, ctx.now, id],
        )?;
        let mut answered = json!({"id": id.to_string(), "answer": reply, "applied": true});
        if let Value::Object(result) = &done.result {
            for (key, value) in result {
                answered[key.as_str()] = value.clone();
            }
        }
        return Ok(answered);
    }
    let draft: Option<LogArgs> = match draft {
        Some(text) => Some(
            serde_json::from_str(&text)
                .map_err(|e| internal(format!("question {id}: its draft: {e}")))?,
        ),
        None => None,
    };
    let done = match (kind_of.as_str(), draft) {
        ("new_kind", Some(draft)) => apply_new_kind(conn, ctx, answer, &reply, &options, draft)?,
        ("amount", Some(mut draft)) => {
            draft.amount = answer.amount.clone().or_else(|| amount_in(&reply));
            draft.force = draft.force || answer.force;
            Some(log_in(conn, ctx, &draft, Lacking::Refuse)?)
        }
        _ => None,
    };
    let entry = done
        .as_ref()
        .and_then(|d| d.result.pointer("/logged/id"))
        .and_then(Value::as_i64);
    conn.execute(
        "UPDATE waiting SET answer = ?1, answered_at = ?2, entry_id = ?3 WHERE id = ?4",
        params![reply, ctx.now, entry, id],
    )?;
    let mut answered = json!({"id": id.to_string(), "answer": reply, "applied": entry.is_some()});
    let done = done.unwrap_or_else(|| Done::only(Value::Null));
    if let Value::Object(result) = &done.result {
        for (key, value) in result {
            answered[key.as_str()] = value.clone();
        }
    }
    Ok(answered)
}

/// `activity_waiting`: the open questions; ask one; answer one (the first answer counts; an
/// answer to a new kind's question creates it and logs the entry, to an amount's logs it).
///
/// # Errors
/// An empty question, an unknown or answered question, an answer that does not fit it.
pub fn waiting(conn: &mut Connection, ctx: &Ctx, args: &WaitingArgs) -> Result<Done, Fail> {
    let tx = conn.transaction()?;
    let mut out = Map::new();
    // Steps and runs that waited before they were built in are filed; the questions about device
    // types read as they stand now (ADR-0152).
    crate::source::before_waiting(&tx, ctx)?;
    if let Some(ask) = &args.ask {
        if ask.question.trim().is_empty() {
            return Err(invalid("a question is not empty"));
        }
        tx.execute(
            "INSERT INTO waiting (created_at, kind_of, question, options) VALUES (?1, 'free', ?2, ?3)",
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
