//! The salary of ADR-0142 phase 3 (ADR-0150): the plan is three settings of the plugin (the day
//! of the month, the currency, the time of the question), the host's monthly schedule calls
//! `finances_salary` on that day and the two after it, and the tool opens one question per month
//! holding a draft income without an amount. The owner's answer logs the income; the amount is
//! never guessed and never carried over from a month before.

use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::money;
use crate::record::{LogArgs, categories};
use crate::time;
use crate::tools::{Ctx, Done, Fail, Rates, internal, invalid, txn_by_id, txn_json};

/// The most times one month's salary is asked.
pub const MAX_ASKS: i64 = 3;
/// The days after the planned day the question may still be asked (a late reminder).
pub const LATE_DAYS: i64 = 6;
/// The days before the planned day a salary logged already counts for the month.
pub const EARLY_DAYS: i64 = 7;

/// The arguments of `finances_salary`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaydayArgs {
    /// Only the plan and this month's state; nothing is asked or counted.
    #[serde(default)]
    status: bool,
}

/// The salary plan of the settings: the day of the month (1 to 28) and the currency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The expected day of the month.
    pub day: i64,
    /// The ISO 4217 currency it comes in.
    pub currency: String,
    /// The amount the owner said it usually is, as he said it; a hint in the question only.
    pub usual: Option<String>,
}

fn setting<'a>(ctx: &'a Ctx, key: &str) -> Option<&'a str> {
    ctx.settings
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

/// The plan of the settings `salary_day`, `salary_currency` and `salary_usual`; none while the
/// day is empty or not 1 to 28.
pub fn plan(ctx: &Ctx) -> Option<Plan> {
    let day = setting(ctx, "salary_day")?.parse::<i64>().ok()?;
    if !(1..=28).contains(&day) {
        return None;
    }
    let currency = setting(ctx, "salary_currency")
        .and_then(|c| money::currency(c).ok())
        .unwrap_or_else(|| ctx.main());
    let usual = setting(ctx, "salary_usual")
        .filter(|u| money::parse_amount(u, money::exponent(&currency).unwrap_or(2)).is_ok())
        .map(str::to_owned);
    Some(Plan {
        day,
        currency,
        usual,
    })
}

/// The planned salary day of the month `today` falls in, or of the month before when `today` is
/// earlier than the planned day: `(month "YYYY-MM", the day count of the planned day)`.
pub fn cycle(plan_day: i64, today: i64) -> (String, i64) {
    let (y, m) = time::month_of(&time::date(today)).unwrap_or((1970, 1));
    let this = time::days_from_civil(y, m, plan_day);
    if this <= today {
        (time::month_text(y, m), this)
    } else {
        let (y, m) = time::add_months(y, m, -1);
        (
            time::month_text(y, m),
            time::days_from_civil(y, m, plan_day),
        )
    }
}

/// The name of the owner's salary category: the live income category named or aliased
/// "salary" or a Russian word for it, else the first live income category.
fn payday_category(conn: &Connection) -> Result<String, Fail> {
    let all = categories(conn)?;
    let live: Vec<_> = all
        .iter()
        .filter(|c| c.kind == "income" && !c.archived)
        .collect();
    let named = ["зарплата", "зп", "salary", "wage"];
    live.iter()
        .find(|c| named.contains(&c.key.as_str()))
        .or_else(|| {
            live.iter()
                .find(|c| c.aliases.iter().any(|a| named.contains(&a.as_str())))
        })
        .or_else(|| live.first())
        .map(|c| c.name.clone())
        .ok_or_else(|| invalid("the owner has no income category; add one with finances_category"))
}

/// The salary already logged for the cycle that starts on `start`: an income from the salary
/// question, or one in the salary category, from [`EARLY_DAYS`] before it to `today`.
fn logged(conn: &Connection, start: i64, today: i64) -> Result<Option<i64>, Fail> {
    let category = payday_category(conn).ok();
    Ok(conn
        .query_row(
            "SELECT t.id FROM txn t LEFT JOIN category c ON c.id = t.category_id
             WHERE t.deleted = 0 AND t.kind = 'income' AND t.day >= ?1 AND t.day <= ?2
               AND (t.origin = 'salary' OR c.name = ?3)
             ORDER BY t.day, t.id LIMIT 1",
            params![
                time::date(start - EARLY_DAYS),
                time::date(today),
                category.unwrap_or_default()
            ],
            |r| r.get(0),
        )
        .optional()?)
}

/// The question of `plan` in the asked language.
fn question(ctx: &Ctx, plan: &Plan) -> String {
    let usual = plan
        .usual
        .as_ref()
        .map(|u| (u.as_str(), plan.currency.as_str()));
    match (ctx.ru, usual) {
        (true, Some((u, c))) => format!(
            "Пришла зарплата? Сколько пришло на руки и какого числа? (обычно около {u} {c}; \
             записываю только сумму, которую вы назовёте)"
        ),
        (true, None) => "Пришла зарплата? Сколько пришло на руки и какого числа?".to_owned(),
        (false, Some((u, c))) => format!(
            "Has your salary come in? How much arrived, and on which day? (usually about {u} \
             {c}; only the amount you name is stored)"
        ),
        (false, None) => "Has your salary come in? How much arrived, and on which day?".to_owned(),
    }
}

/// `finances_salary`: on a salary day the question of the month, at most [`MAX_ASKS`] times and
/// only while the salary is not logged; with `status`, only the state.
///
/// # Errors
/// A store error, or no income category to log the salary in.
pub fn due(conn: &mut Connection, ctx: &Ctx, args: &PaydayArgs) -> Result<Done, Fail> {
    let Some(plan) = plan(ctx) else {
        return Ok(Done::only(json!({
            "ask": false,
            "why": "no_plan",
            "note": ctx.say(
                "Плана зарплаты нет: день не задан (Настройки → Плагины → «Финансы»). Ничего не спрашивайте.",
                "No salary plan: its day is not set (Settings → Plugins → Finances). Ask nothing."
            ),
        })));
    };
    let today = time::parse_date(&ctx.day).ok_or_else(|| internal("context.day is not a date"))?;
    let (month, start) = cycle(plan.day, today);
    let tx = conn.transaction()?;
    let row: Option<(i64, Option<i64>)> = tx
        .query_row(
            "SELECT asks, waiting_id FROM salary_ask WHERE month = ?1",
            params![month],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (asks, waiting) = row.unwrap_or((0, None));
    let open = match waiting {
        Some(id) => tx
            .query_row(
                "SELECT id FROM waiting WHERE id = ?1 AND answer IS NULL",
                params![id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?,
        None => None,
    };
    let mut out = json!({
        "plan": {"day": plan.day, "currency": plan.currency, "usual": plan.usual},
        "month": month,
        "planned_day": time::date(start),
        "asks": asks,
        "max_asks": MAX_ASKS,
    });
    let stop = |out: &mut Value, why: &str, ru: &str, en: &str| {
        out["ask"] = json!(false);
        out["why"] = json!(why);
        out["note"] = json!(ctx.say(ru, en));
    };
    if let Some(id) = logged(&tx, start, today)? {
        if let Some(q) = open {
            // The salary was logged another way (the chat): its question is closed by it.
            tx.execute(
                "UPDATE waiting SET answer = ?1, answered_at = ?2, txn_id = ?3 WHERE id = ?4",
                params![format!("record {id}"), ctx.now, id, q],
            )?;
        }
        let t = txn_by_id(&tx, id)?.ok_or_else(|| internal("the salary record is gone"))?;
        let mut rates = Rates::new(&tx);
        out["logged"] = txn_json(&tx, &mut rates, ctx, &t)?;
        stop(
            &mut out,
            "logged",
            "Зарплата этого месяца уже записана. Не спрашивайте.",
            "This month's salary is logged already. Do not ask.",
        );
    } else if args.status {
        out["ask"] = json!(false);
        out["why"] = json!("status");
        out["question_id"] = json!(open.map(|q| q.to_string()));
    } else if today > start + LATE_DAYS {
        stop(
            &mut out,
            "not_due",
            "Сегодня не день зарплаты. Не спрашивайте.",
            "Today is not a salary day. Do not ask.",
        );
    } else if asks >= MAX_ASKS {
        stop(
            &mut out,
            "asked_enough",
            "Уже спрошено три раза в этом месяце. Больше не спрашивайте; вопрос остаётся в «Ждёт вас».",
            "Asked three times this month already. Do not ask again; the question stays in «Ждёт вас».",
        );
        out["question_id"] = json!(open.map(|q| q.to_string()));
    } else {
        ask(&tx, ctx, &plan, &month, open, asks, &mut out)?;
    }
    tx.commit()?;
    Ok(Done::only(out))
}

/// Opens the month's question, or repeats the open one, and counts the ask into `out`.
fn ask(
    tx: &Connection,
    ctx: &Ctx,
    plan: &Plan,
    month: &str,
    open: Option<i64>,
    asks: i64,
    out: &mut Value,
) -> Result<(), Fail> {
    let text = question(ctx, plan);
    let id = if let Some(q) = open {
        q
    } else {
        let draft = LogArgs {
            words: String::new(),
            kind: "income".to_owned(),
            amount: None,
            currency: Some(plan.currency.clone()),
            category: Some(payday_category(tx)?),
            what: Some(ctx.say("зарплата", "salary").to_owned()),
            counterparty: None,
            direction: None,
            at: None,
            origin: "salary".to_owned(),
            source_ref: Some(format!("salary:{month}")),
            photo_ref: None,
            items: Vec::new(),
            force: false,
        };
        let draft = serde_json::to_string(&draft).map_err(|e| internal(format!("encode: {e}")))?;
        tx.execute(
            "INSERT INTO waiting (created_at, question, options, draft) VALUES (?1, ?2, '[]', ?3)",
            params![ctx.now, text, draft],
        )?;
        tx.last_insert_rowid()
    };
    tx.execute(
        "INSERT INTO salary_ask (month, asks, waiting_id, first_at, last_at)
         VALUES (?1, 1, ?2, ?3, ?3)
         ON CONFLICT(month) DO UPDATE SET asks = asks + 1, waiting_id = ?2, last_at = ?3",
        params![month, id, ctx.now],
    )?;
    out["ask"] = json!(true);
    out["asks"] = json!(asks + 1);
    out["question"] = json!(text);
    out["question_id"] = json!(id.to_string());
    out["note"] = json!(ctx.say(
        "Задайте владельцу этот вопрос одной строкой. Его ответ — finances_waiting answer с id вопроса и словами владельца (text) или amount и at. Сумму не подставляйте сами и не берите из прошлого месяца.",
        "Put this question to the owner in one line. His answer is finances_waiting answer with the question's id and his words (text), or amount and at. Never fill in the amount yourself or take last month's."
    ));
    Ok(())
}

const MONTHS: [(&str, i64); 26] = [
    ("янв", 1),
    ("фев", 2),
    ("мар", 3),
    ("апр", 4),
    ("мая", 5),
    ("май", 5),
    ("июн", 6),
    ("июл", 7),
    ("авг", 8),
    ("сен", 9),
    ("окт", 10),
    ("ноя", 11),
    ("дек", 12),
    ("jan", 1),
    ("feb", 2),
    ("mar", 3),
    ("apr", 4),
    ("may", 5),
    ("jun", 6),
    ("jul", 7),
    ("aug", 8),
    ("sep", 9),
    ("oct", 10),
    ("nov", 11),
    ("dec", 12),
    ("числ", 0),
];

fn month_word(word: &str) -> Option<i64> {
    let w = word.to_lowercase();
    MONTHS
        .iter()
        .find(|(prefix, _)| w.starts_with(prefix))
        .map(|(_, m)| *m)
}

/// The latest day count not after `today` of month `m` (0: the latest month) and day `d`.
fn latest(today: i64, m: i64, d: i64) -> Option<i64> {
    let (y, this) = time::month_of(&time::date(today))?;
    let candidates: Vec<(i64, i64)> = if m == 0 {
        vec![(y, this), time::add_months(y, this, -1)]
    } else {
        vec![(y, m), (y - 1, m)]
    };
    candidates.into_iter().find_map(|(y, m)| {
        let text = format!("{y:04}-{m:02}-{d:02}");
        time::parse_date(&text).filter(|day| *day <= today)
    })
}

fn day_month(token: &str) -> Option<(i64, i64, Option<i64>)> {
    let parts: Vec<&str> = token.split(['.', '/']).collect();
    if !(2..=3).contains(&parts.len()) || parts[..2].iter().any(|p| p.is_empty() || p.len() > 2) {
        return None;
    }
    let d: i64 = parts[0].parse().ok()?;
    let m: i64 = parts[1].parse().ok()?;
    let y = match parts.get(2) {
        None => None,
        Some(y) if y.len() == 4 => Some(y.parse().ok()?),
        Some(y) if y.len() == 2 => Some(2000 + y.parse::<i64>().ok()?),
        Some(_) => return None,
    };
    ((1..=12).contains(&m) && (1..=31).contains(&d)).then_some((d, m, y))
}

/// The day an answer such as "4500 euro, 27.11", "came 27 November 4500", "4480, on the
/// 27th", "yesterday 4480" (in either language) or `2026-11-27 4500 EUR` names, and the answer without it; `today` is the logical day. A date
/// later than today, or an impossible one, is no date.
pub fn date_in(text: &str, today: &str) -> (Option<String>, String) {
    let Some(today) = time::parse_date(today) else {
        return (None, text.to_owned());
    };
    let tokens: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|t| !t.is_empty())
        .collect();
    let mut found: Option<i64> = None;
    let mut used = vec![false; tokens.len()];
    for (i, raw) in tokens.iter().enumerate() {
        if found.is_some() {
            break;
        }
        let token = raw.trim_end_matches(['.', ')', '(']).to_lowercase();
        let relative = match token.as_str() {
            "сегодня" | "today" => Some(0),
            "вчера" | "yesterday" => Some(1),
            "позавчера" => Some(2),
            _ => None,
        };
        if let Some(back) = relative {
            found = Some(today - back);
            used[i] = true;
        } else if let Some(day) = time::parse_date(&token).filter(|d| *d <= today) {
            found = Some(day);
            used[i] = true;
        } else if let Some((d, m, y)) = day_month(raw.trim_end_matches(['.', ')'])) {
            found = match y {
                Some(y) => {
                    time::parse_date(&format!("{y:04}-{m:02}-{d:02}")).filter(|x| *x <= today)
                }
                None => latest(today, m, d),
            };
            used[i] = found.is_some();
        } else if let Some(m) = tokens.get(i + 1).copied().and_then(month_word) {
            let digits = token.trim_end_matches(['-', 'г', 'о']);
            if let Ok(d) = digits.parse::<i64>()
                && (1..=31).contains(&d)
                && digits.len() <= 2
            {
                found = latest(today, m, d);
                if found.is_some() {
                    used[i] = true;
                    used[i + 1] = true;
                }
            }
        } else if let Some(digits) = token
            .strip_suffix("-го")
            .or_else(|| token.strip_suffix("го"))
            .filter(|d| (1..=2).contains(&d.len()))
            && let Ok(d) = digits.parse::<i64>()
        {
            // "The 27th" alone: that day of this month, or of the last one when it is still ahead.
            found = latest(today, 0, d);
            used[i] = found.is_some();
        }
    }
    let rest: Vec<&str> = tokens
        .iter()
        .zip(&used)
        .filter(|(_, u)| !**u)
        .map(|(t, _)| *t)
        .collect();
    (found.map(time::date), rest.join(" "))
}

/// How many numbers `text` holds (a thousands space makes two: «4 500»).
pub fn numbers_in(text: &str) -> usize {
    let mut count = 0;
    let mut inside = false;
    for c in text.chars() {
        let digit = c.is_ascii_digit() || (inside && (c == '.' || c == ','));
        if digit && !inside {
            count += 1;
        }
        inside = digit;
    }
    count
}

/// The `at` of a salary on `day` (`YYYY-MM-DD`): none (now) for today, noon of an earlier day.
///
/// # Errors
/// `day` is not a date, or it is later than today.
pub fn at_of(day: &str, today: &str) -> Result<Option<String>, Fail> {
    let text = day.trim();
    if text.len() == 16 && text.is_ascii() && time::parse_date(&text[..10]).is_some() {
        return Ok(Some(text.to_owned()));
    }
    let parsed = time::parse_date(text)
        .or_else(|| {
            day_month(text).and_then(|(d, m, y)| match y {
                Some(y) => time::parse_date(&format!("{y:04}-{m:02}-{d:02}")),
                None => time::parse_date(today).and_then(|t| latest(t, m, d)),
            })
        })
        .ok_or_else(|| invalid(format!("at {text:?} is not YYYY-MM-DD or DD.MM")))?;
    let today = time::parse_date(today).ok_or_else(|| internal("context.day is not a date"))?;
    if parsed > today {
        return Err(invalid(format!(
            "the salary day {} is in the future",
            time::date(parsed)
        )));
    }
    Ok((parsed != today).then(|| format!("{} 12:00", time::date(parsed))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> i64 {
        time::parse_date(text).unwrap()
    }

    #[test]
    fn the_cycle_is_the_latest_planned_day() {
        assert_eq!(
            cycle(27, day("2026-12-27")),
            ("2026-12".to_owned(), day("2026-12-27"))
        );
        assert_eq!(
            cycle(27, day("2026-12-29")),
            ("2026-12".to_owned(), day("2026-12-27"))
        );
        assert_eq!(
            cycle(27, day("2027-01-02")),
            ("2026-12".to_owned(), day("2026-12-27"))
        );
        assert_eq!(
            cycle(1, day("2027-01-01")),
            ("2027-01".to_owned(), day("2027-01-01"))
        );
    }

    #[test]
    fn a_date_in_the_answer_is_found_and_taken_out() {
        let today = "2026-12-28";
        assert_eq!(
            date_in("4500 евро, 27.12", today),
            (Some("2026-12-27".to_owned()), "4500 евро".to_owned())
        );
        assert_eq!(
            date_in("пришла 27 декабря 4480", today),
            (Some("2026-12-27".to_owned()), "пришла 4480".to_owned())
        );
        assert_eq!(
            date_in("вчера 4500", today),
            (Some("2026-12-27".to_owned()), "4500".to_owned())
        );
        assert_eq!(
            date_in("2026-12-26 4500 EUR", today),
            (Some("2026-12-26".to_owned()), "4500 EUR".to_owned())
        );
        assert_eq!(
            date_in("27-го числа 4500", today),
            (Some("2026-12-27".to_owned()), "4500".to_owned())
        );
        // The skill's own example: a bare "the 27th" is the day of this month (or the last one).
        assert_eq!(
            date_in("пришла 4480, 27-го", today),
            (Some("2026-12-27".to_owned()), "пришла 4480".to_owned())
        );
        assert_eq!(
            date_in("4480 30-го", today),
            (Some("2026-11-30".to_owned()), "4480".to_owned())
        );
        assert_eq!(date_in("4480-го", today).0, None);
        // A day later than today is of the year before: 30.12 on 2026-12-28 is 2025-12-30.
        assert_eq!(
            date_in("30.12 4500", today).0.as_deref(),
            Some("2025-12-30")
        );
        assert_eq!(date_in("4500 евро", today), (None, "4500 евро".to_owned()));
        assert_eq!(date_in("12.50 EUR", today).0, None);
    }

    #[test]
    fn numbers_and_the_salary_time() {
        assert_eq!(numbers_in("4500 евро"), 1);
        assert_eq!(numbers_in("4 500 евро"), 2);
        assert_eq!(numbers_in("4500,50"), 1);
        assert_eq!(numbers_in("пришла"), 0);
        assert_eq!(at_of("2026-12-28", "2026-12-28").unwrap(), None);
        assert_eq!(
            at_of("27.12", "2026-12-28").unwrap().as_deref(),
            Some("2026-12-27 12:00")
        );
        assert!(at_of("2026-12-29", "2026-12-28").is_err());
        assert!(at_of("завтра", "2026-12-28").is_err());
    }
}
