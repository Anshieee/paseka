//! The plugin's days of C12 1.4.0 (ADR-0187): the layer `money`, each day's expenses in the main
//! currency, converted at the stored rates exactly as `finances_day` sums them, judged against the
//! optional setting `daily_budget` (in the main currency): a finished day is `met` at or under it
//! and `missed` over it.

use std::collections::BTreeMap;

use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::money;
use crate::time;
use crate::tools::{Ctx, Fail, Rates, Sum, invalid, txns_between};

/// The most days one call covers: a month grid of six weeks.
const MOST_DAYS: i64 = 42;

/// The most characters of a cell's line (C12 `DayCell.lines`).
const LINE_MAX: usize = 120;

/// The arguments of `finances_days`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DaysArgs {
    from: String,
    to: String,
    today: String,
}

/// The day counts of `from`, `to` and `today`.
fn range(args: &DaysArgs) -> Result<(i64, i64, i64), Fail> {
    let day = |text: &str, what: &str| {
        time::parse_date(text).ok_or_else(|| invalid(format!("{what} must be YYYY-MM-DD")))
    };
    let from = day(&args.from, "from")?;
    let to = day(&args.to, "to")?;
    let today = day(&args.today, "today")?;
    if to < from {
        return Err(invalid("to must not be before from"));
    }
    if to - from + 1 > MOST_DAYS {
        return Err(invalid(format!("at most {MOST_DAYS} days")));
    }
    Ok((from, to, today))
}

/// The setting `daily_budget` in force on `day` in minor units of `main`; none when it is empty
/// or not an amount.
fn budget(ctx: &Ctx, main: &str, day: &str) -> Option<i64> {
    ctx.setting_on("daily_budget", day)
        .and_then(|v| money::parse_amount(v.trim(), money::exponent(main).unwrap_or(2)).ok())
}

/// A day's expenses: in all and by category.
#[derive(Default)]
struct Spent {
    all: Sum,
    by_category: BTreeMap<String, Sum>,
}

/// A layer's totals over its finished days: the summed converted expenses (minor units of the
/// main currency), how many days had a value, and the days met and judged.
#[derive(Default)]
struct Tally {
    sum: i64,
    valued: i64,
    met: u32,
    judged: u32,
}

impl Tally {
    fn add(&mut self, converted: Option<i64>, state: &str) {
        if let Some(v) = converted {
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

    /// C12 `DayTotal`: the sum and the mean in whole units of `main`, only when a finished day
    /// has a value.
    fn json(&self, exp: u32, ru: bool) -> Value {
        let mut out = Map::new();
        if self.valued > 0 {
            let sum = money::whole(self.sum, exp);
            let mean = money::whole((self.sum + self.valued / 2).div_euclid(self.valued), exp);
            out.insert("sum".to_owned(), json!(sum));
            out.insert("sum_text".to_owned(), json!(money::grouped(sum, ru)));
            out.insert("average".to_owned(), json!(mean));
            out.insert("average_text".to_owned(), json!(money::grouped(mean, ru)));
        }
        out.insert("met".to_owned(), json!(self.met));
        out.insert("judged".to_owned(), json!(self.judged));
        Value::Object(out)
    }
}

/// C12 `DayGoal` of a budget of `max` minor units of the main currency, in whole units as the
/// day's value is.
fn goal(max: i64, exp: u32, ru: bool) -> Value {
    let whole = money::whole(max, exp);
    json!({"max": whole, "text": format!("≤{}", money::grouped(whole, ru))})
}

/// C12 `DayCell`.
fn cell(
    day: &str,
    state: &str,
    value: Option<i64>,
    text: Option<String>,
    goal: Option<Value>,
    lines: &[String],
) -> Value {
    let mut out = Map::new();
    out.insert("day".to_owned(), json!(day));
    out.insert("state".to_owned(), json!(state));
    if let Some(v) = value {
        out.insert("value".to_owned(), json!(v));
    }
    if let Some(t) = text {
        out.insert("text".to_owned(), Value::String(t));
    }
    if let Some(goal) = goal {
        out.insert("goal".to_owned(), goal);
    }
    if !lines.is_empty() {
        out.insert("lines".to_owned(), json!(lines));
    }
    Value::Object(out)
}

/// `line` cut to [`LINE_MAX`] characters, ending in "…" when cut.
fn fitted(line: &str) -> String {
    if line.chars().count() <= LINE_MAX {
        return line.to_owned();
    }
    let head: String = line.chars().take(LINE_MAX - 1).collect();
    format!("{}…", head.trim_end())
}

/// The lines of a day with expenses: its two largest categories with their amounts, and what
/// was left out for want of a rate.
fn money_lines(ctx: &Ctx, spent: &Spent, exp: u32) -> Vec<String> {
    let mut rows: Vec<(&String, &Sum)> = spent.by_category.iter().collect();
    rows.sort_by(|a, b| b.1.converted.cmp(&a.1.converted).then_with(|| a.0.cmp(b.0)));
    let top: Vec<String> = rows
        .iter()
        .take(2)
        .map(|(name, s)| {
            let name = if name.is_empty() {
                ctx.word("days.money.no_category", "no category")
            } else {
                name.as_str()
            };
            format!(
                "{name} {}",
                money::grouped(money::whole(s.converted, exp), ctx.ru)
            )
        })
        .collect();
    let mut lines = Vec::new();
    if !top.is_empty() {
        lines.push(fitted(&top.join(", ")));
    }
    if !spent.all.left.is_empty() {
        let no_rate = ctx.word("days.money.no_rate", "no rate: {left}");
        lines.push(fitted(
            &no_rate.replace("{left}", &spent.all.left_text(ctx.ru)),
        ));
    }
    lines
}

/// `finances_days`: C12 `Days` of `from` to `to` with the one layer `money`. A day without an
/// expense is `no_data`, a day after `today` too; a finished day with expenses is `met` when
/// they are at most `daily_budget` and `missed` over it, and `open` without a budget or while a
/// part without a rate leaves it unknown; today, while it runs, is `open`. Every day up to today
/// carries the budget in force on it as its goal. Deposits, debts, transfers and income are no
/// spending. The total counts the finished days only.
///
/// # Errors
/// A malformed or reversed range, more than 42 days, a store error.
pub fn days(conn: &Connection, ctx: &Ctx, args: &DaysArgs) -> Result<Value, Fail> {
    let (from, to, today) = range(args)?;
    let main = ctx.main();
    let exp = money::exponent(&main).unwrap_or(2);
    let mut rates = Rates::new(conn);
    let mut by_day: BTreeMap<String, Spent> = BTreeMap::new();
    for t in txns_between(conn, &time::date(from), &time::date(to))? {
        if t.kind != "expense" {
            continue;
        }
        let spent = by_day.entry(t.day.clone()).or_default();
        spent
            .all
            .add(&mut rates, t.amount, &t.currency, &t.day, &main)?;
        spent
            .by_category
            .entry(t.category.clone().unwrap_or_default())
            .or_default()
            .add(&mut rates, t.amount, &t.currency, &t.day, &main)?;
    }
    let mut cells = Vec::new();
    let mut tally = Tally::default();
    for n in from..=to {
        let day = time::date(n);
        if n > today {
            cells.push(cell(&day, "no_data", None, None, None, &[]));
            continue;
        }
        let budget = budget(ctx, &main, &day);
        let goal = budget.map(|max| goal(max, exp, ctx.ru));
        let Some(spent) = by_day.get(&day) else {
            cells.push(cell(&day, "no_data", None, None, goal, &[]));
            continue;
        };
        let whole = spent.all.whole(&main);
        // Only a part without a rate: the day's spending is unknown, never 0.
        let converted = whole.map(|_| spent.all.converted);
        let complete = spent.all.left.is_empty();
        let state = if n == today {
            "open"
        } else {
            match budget {
                Some(max) if spent.all.converted > max => "missed",
                Some(_) if complete => "met",
                _ => "open",
            }
        };
        if n < today {
            tally.add(converted, state);
        }
        // Whole units grouped as the tab shows them, without the code the layer's unit names.
        let text = whole.map(|w| money::grouped(w, ctx.ru));
        let lines = money_lines(ctx, spent, exp);
        cells.push(cell(&day, state, whole, text, goal, &lines));
    }
    let unit: String = main.chars().take(16).collect();
    Ok(json!({
        "from": args.from,
        "to": args.to,
        "layers": [{
            "id": "money",
            "label": ctx.word("days.money.label", "Finances"),
            "unit": unit,
            "days": cells,
            "total": tally.json(exp, ctx.ru),
        }],
    }))
}
