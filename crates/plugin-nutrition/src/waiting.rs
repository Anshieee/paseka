//! The questions that wait for the owner's answer, and an answer applied to the meal it is about.

use paseka_contracts::generated::c12::{EventOut, RefusalCode};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::layer;
use crate::meal::{Item, ItemArgs, meal_json};
use crate::report::day_view;
use crate::russian;
use crate::tools::{Ctx, Done, Fail, internal, invalid, json_text, not_found};
use crate::values::{self, Values};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    question: String,
    #[serde(default)]
    options: Vec<String>,
    meal_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    id: Value,
    option: Option<String>,
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WaitingArgs {
    ask: Option<Ask>,
    answer: Option<Answer>,
}

/// The multiples of a defaulted amount a question offers, with their labels for a piece and for a
/// portion: the key in `locale.ru.txt` and the English text.
const MULTIPLES: [(f64, &str, &str, &str, &str); 3] = [
    (
        0.5,
        "piece.half",
        "half a piece",
        "portion.half",
        "half a portion",
    ),
    (1.0, "piece.one", "one piece", "portion.one", "one portion"),
    (
        2.0,
        "piece.two",
        "two pieces",
        "portion.two",
        "two portions",
    ),
];

/// Grams as the owner reads them: whole grams.
fn grams_text(grams: f64) -> String {
    format!("{grams:.0}")
}

/// The question about `item`, logged with its default amount because the owner gave none: the
/// text and the options, each with its grams (ADR-0133, amendment of 2026-11-30).
fn portion_question(ru: bool, piece: bool, item: &Item) -> Option<(String, Vec<String>, Vec<f64>)> {
    let grams = item.grams.filter(|g| *g > 0.0)?;
    let name = &item.description;
    let g = grams_text(grams);
    let question = match (ru, piece) {
        (true, true) => russian::fill(russian::text("ask.piece"), &[("name", name), ("grams", &g)]),
        (true, false) => russian::fill(
            russian::text("ask.portion"),
            &[("name", name), ("grams", &g)],
        ),
        (false, true) => format!("How much {name} was it? I logged one piece ({g} g)."),
        (false, false) => format!("How much {name} was it? I logged the usual portion, {g} g."),
    };
    let unit = if ru { russian::text("unit.g") } else { "g" };
    let mut options = Vec::new();
    let mut amounts = Vec::new();
    for (factor, piece_ru, piece_en, portion_ru, portion_en) in MULTIPLES {
        let label = match (ru, piece) {
            (true, true) => russian::text(piece_ru),
            (false, true) => piece_en,
            (true, false) => russian::text(portion_ru),
            (false, false) => portion_en,
        };
        let amount = values::round(grams * factor);
        options.push(format!("{label} ({} {unit})", grams_text(amount)));
        amounts.push(amount);
    }
    Some((question, options, amounts))
}

/// Opens a question for each catalogue item of `meal` whose amount the owner did not give, so
/// the default portion or piece is confirmed or changed from the chat or the web; answers the
/// questions opened.
pub(crate) fn ask_defaulted(
    conn: &Connection,
    ctx: &Ctx,
    meal: i64,
    args: &[ItemArgs],
    items: &[Item],
) -> Result<Vec<Value>, Fail> {
    let mut asked = Vec::new();
    for (pos, (arg, item)) in args.iter().zip(items).enumerate() {
        if arg.amount.is_some() || item.product_id.is_none() {
            continue;
        }
        let piece = arg.unit.as_deref() == Some("piece");
        let Some((question, options, amounts)) = portion_question(ctx.ru, piece, item) else {
            continue;
        };
        let item_id: i64 = conn.query_row(
            "SELECT id FROM meal_item WHERE meal_id = ?1 AND pos = ?2",
            params![meal, i64::try_from(pos + 1).unwrap_or(i64::MAX)],
            |r| r.get(0),
        )?;
        conn.execute(
            "INSERT INTO waiting (created_at, question, options, meal_id, item_id, grams, meal_revision)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, (SELECT revision FROM meal WHERE id = ?4))",
            params![
                ctx.now,
                question,
                json_text(&options)?,
                meal,
                item_id,
                json_text(&amounts)?
            ],
        )?;
        asked.push(json!({
            "id": conn.last_insert_rowid().to_string(),
            "question": question,
            "options": options,
            "meal_id": meal,
        }));
    }
    Ok(asked)
}

/// The grams a free-text answer names: a positive number alone or followed by a gram or
/// millilitre unit ("150", "150g", "200 ml", in either language); none for anything else.
fn grams_in(text: &str) -> Option<f64> {
    let t = text.trim().to_lowercase().replace(',', ".");
    let end = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(t.len());
    let n: f64 = t.get(..end)?.parse().ok()?;
    let rest = t.get(end..)?.trim();
    let word = rest
        .split(|c: char| c.is_whitespace() || c == '.')
        .next()
        .unwrap_or_default();
    let unit = [
        "",
        "г",
        "гр",
        "грамм",
        "грамма",
        "граммов",
        "g",
        "gr",
        "gram",
        "grams",
        "мл",
        "ml",
    ]
    .contains(&word);
    (unit && n.is_finite() && n > 0.0).then_some(n)
}

/// What an answer may change: the meal, its item, its revision when the question was asked and
/// the grams the answer names.
#[derive(Debug, Clone, Copy)]
struct AnswerAt {
    meal: i64,
    item: i64,
    revision: i64,
    grams: f64,
}

/// Sets the item of `at` to its grams, the values scaled, as a revision of the meal; answers
/// the meal's day and events, or none when the meal is gone or was revised since the question
/// was asked (an item id may be reused by a correction).
fn apply_grams(
    conn: &Connection,
    ctx: &Ctx,
    at: &AnswerAt,
    question: i64,
) -> Result<Option<(String, Vec<EventOut>)>, Fail> {
    let AnswerAt {
        meal,
        item: item_id,
        revision: asked_revision,
        grams,
    } = *at;
    let current: Option<i64> = conn
        .query_row(
            "SELECT revision FROM meal WHERE id = ?1",
            params![meal],
            |r| r.get(0),
        )
        .optional()?;
    if current != Some(asked_revision) {
        return Ok(None);
    }
    let row: Option<(String, Option<f64>, String)> = conn
        .query_row(
            "SELECT nutrients, grams, source FROM meal_item WHERE id = ?1 AND meal_id = ?2",
            params![item_id, meal],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((nutrients, Some(old), source)) = row else {
        return Ok(None);
    };
    if old <= 0.0 {
        return Ok(None);
    }
    let values: Values =
        serde_json::from_str(&nutrients).map_err(|e| internal(format!("stored values: {e}")))?;
    let scaled = values::scaled(&values, grams / old);
    let previous = meal_json(conn, meal)?;
    let day = previous["day"].as_str().unwrap_or_default().to_owned();
    let revision = previous["revision"].as_i64().unwrap_or(0) + 1;
    conn.execute(
        "INSERT INTO meal_revision (meal_id, revision, at, reason, previous) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            meal,
            revision,
            ctx.now,
            format!("the owner's answer to question {question}"),
            previous.to_string()
        ],
    )?;
    conn.execute(
        "UPDATE meal_item SET amount = ?1, unit = 'g', grams = ?1, nutrients = ?2 WHERE id = ?3",
        params![values::round(grams), json_text(&scaled)?, item_id],
    )?;
    conn.execute(
        "UPDATE meal SET revision = ?1 WHERE id = ?2",
        params![revision, meal],
    )?;
    // The meal's fingerprint follows its new amount, as a correction's does.
    if let Some(key) = source
        .strip_prefix("catalogue:")
        .and_then(|rest| rest.split('@').next())
    {
        let print: String = conn.query_row(
            "SELECT fingerprint FROM meal WHERE id = ?1",
            params![meal],
            |r| r.get(0),
        )?;
        let (from, to) = (format!("p{key}:{old:.0}"), format!("p{key}:{grams:.0}"));
        let mut parts: Vec<String> = print.split('|').map(str::to_owned).collect();
        if let Some(part) = parts.iter_mut().find(|p| **p == from) {
            *part = to;
        }
        parts.sort_unstable();
        conn.execute(
            "UPDATE meal SET fingerprint = ?1 WHERE id = ?2",
            params![parts.join("|"), meal],
        )?;
    }
    Ok(Some((day, vec![layer::changed(conn, meal)?])))
}

fn open_questions(conn: &Connection) -> Result<Vec<Value>, Fail> {
    let mut stmt = conn.prepare(
        "SELECT id, created_at, question, options, meal_id FROM waiting
         WHERE answer IS NULL ORDER BY id",
    )?;
    let rows = stmt.query_map([], |r| {
        let options: String = r.get(3)?;
        Ok(json!({
            "id": r.get::<_, i64>(0)?.to_string(),
            "created_at": r.get::<_, i64>(1)?,
            "question": r.get::<_, String>(2)?,
            "options": serde_json::from_str::<Value>(&options).unwrap_or(Value::Null),
            "meal_id": r.get::<_, Option<i64>>(4)?,
        }))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// One stored question as the answer needs it: options, the answer given, the meal and item it
/// is about and the grams of each option.
type Asked = (
    String,
    Option<String>,
    Option<i64>,
    Option<i64>,
    String,
    Option<i64>,
);

pub(crate) fn waiting(conn: &mut Connection, ctx: &Ctx, args: &WaitingArgs) -> Result<Done, Fail> {
    let tx = conn.transaction()?;
    let mut out = Map::new();
    let mut events = Vec::new();
    if let Some(ask) = &args.ask {
        if ask.question.trim().is_empty() {
            return Err(invalid("a question is not empty"));
        }
        tx.execute(
            "INSERT INTO waiting (created_at, question, options, meal_id) VALUES (?1, ?2, ?3, ?4)",
            params![ctx.now, ask.question, json_text(&ask.options)?, ask.meal_id],
        )?;
        out.insert(
            "asked".to_owned(),
            json!(tx.last_insert_rowid().to_string()),
        );
    }
    if let Some(answer) = &args.answer {
        let id = match &answer.id {
            Value::String(s) => s.parse::<i64>().ok(),
            Value::Number(n) => n.as_i64(),
            _ => None,
        }
        .ok_or_else(|| invalid("answer.id is a question id"))?;
        let row: Option<Asked> = tx
            .query_row(
                "SELECT options, answer, meal_id, item_id, grams, meal_revision FROM waiting WHERE id = ?1",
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
            )
            .optional()?;
        let (options, given, meal, item, amounts, revision) =
            row.ok_or_else(|| not_found(format!("no question {id}")))?;
        if given.is_some() {
            return Err(Fail {
                code: RefusalCode::Conflict,
                message: format!("question {id} is already answered"),
            });
        }
        let options: Vec<String> = serde_json::from_str(&options).unwrap_or_default();
        let amounts: Vec<f64> = serde_json::from_str(&amounts).unwrap_or_default();
        let (text, grams) = match (&answer.option, &answer.text) {
            (Some(o), _) => match options.iter().position(|x| x == o) {
                Some(i) => (o.clone(), amounts.get(i).copied()),
                None => return Err(invalid(format!("{o:?} is not one of the options"))),
            },
            (None, Some(t)) if !t.trim().is_empty() => (t.clone(), grams_in(t)),
            _ => return Err(invalid("an answer names an option or a text")),
        };
        tx.execute(
            "UPDATE waiting SET answer = ?1, answered_at = ?2 WHERE id = ?3",
            params![text, ctx.now, id],
        )?;
        let mut answered = json!({"id": id.to_string(), "answer": text, "applied": false});
        let applied = match (meal, item, revision, grams) {
            (Some(meal), Some(item), Some(revision), Some(grams)) => {
                let at = AnswerAt {
                    meal,
                    item,
                    revision,
                    grams,
                };
                apply_grams(&tx, ctx, &at, id)?.map(|(day, more)| (meal, item, grams, day, more))
            }
            _ => None,
        };
        if let Some((meal, item, grams, day, more)) = applied {
            tx.execute(
                "UPDATE waiting SET applied = ?1 WHERE id = ?2",
                params![format!("item {item} = {} g", grams_text(grams)), id],
            )?;
            answered["applied"] = json!(true);
            answered["meal"] = meal_json(&tx, meal)?;
            answered["day"] = day_view(&tx, ctx, &day)?;
            events = more;
        }
        out.insert("answered".to_owned(), answered);
    }
    out.insert("open".to_owned(), Value::Array(open_questions(&tx)?));
    tx.commit()?;
    Ok(Done {
        result: Value::Object(out),
        events,
    })
}
