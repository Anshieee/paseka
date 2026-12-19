//! The plugin's days of C12 1.2.0 (ADR-0187): the layer `food`, each day's energy judged against
//! the energy target in force that day exactly as `nutrition_period` judges it, so the shared
//! calendar and the plugin's own week never disagree.

use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::meal::day_totals;
use crate::report::{shown, stats, targets};
use crate::time;
use crate::tools::{Ctx, Fail, invalid};

/// The most days one call covers: a month grid of six weeks.
const MOST_DAYS: i64 = 42;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DaysArgs {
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

/// A layer's totals over its finished days: the summed values, how many days had one, and the
/// days met and judged.
#[derive(Default)]
struct Tally {
    sum: f64,
    valued: u32,
    met: u32,
    judged: u32,
}

impl Tally {
    fn add(&mut self, value: Option<f64>, state: &str) {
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

    /// C12 `DayTotal`: the sum and the mean, rounded to whole kilocalories, only when a finished
    /// day has a value.
    fn json(&self) -> Value {
        let mut out = Map::new();
        if self.valued > 0 {
            out.insert("sum".to_owned(), json!(shown(self.sum, 0)));
            out.insert(
                "average".to_owned(),
                json!(shown(self.sum / f64::from(self.valued), 0)),
            );
        }
        out.insert("met".to_owned(), json!(self.met));
        out.insert("judged".to_owned(), json!(self.judged));
        Value::Object(out)
    }
}

/// C12 `DayCell`.
fn cell(day: &str, state: &str, value: Option<f64>, lines: &[String]) -> Value {
    let mut out = Map::new();
    out.insert("day".to_owned(), json!(day));
    out.insert("state".to_owned(), json!(state));
    if let Some(v) = value {
        out.insert("value".to_owned(), json!(v));
    }
    if !lines.is_empty() {
        out.insert("lines".to_owned(), json!(lines));
    }
    Value::Object(out)
}

/// The text of locale `key` in the asked language with each `{name}` replaced by its value.
fn said(ctx: &Ctx, key: &str, en: &str, values: &[(&str, f64)]) -> String {
    let mut text = ctx.word(key, en).to_owned();
    for (name, value) in values {
        text = text.replace(&format!("{{{name}}}"), &value.to_string());
    }
    text
}

/// The lines of a day with meals: its protein (against its minimum when one is set), how many
/// meals, and how far the energy missed its target.
fn food_lines(ctx: &Ctx, judged: &Value, meals: u32, state: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let protein = &judged["protein_g"];
    if let Some(value) = protein["value"].as_f64().map(|v| shown(v, 0)) {
        lines.push(match protein["target"]["min"].as_f64() {
            Some(min) => said(
                ctx,
                "days.food.protein_of",
                "protein {value} of {min} g",
                &[("value", value), ("min", shown(min, 0))],
            ),
            None => said(
                ctx,
                "days.food.protein",
                "protein {value} g",
                &[("value", value)],
            ),
        });
    }
    lines.push(said(
        ctx,
        "days.food.meals",
        "meals: {n}",
        &[("n", f64::from(meals))],
    ));
    let energy = &judged["energy_kcal"];
    if state == "missed"
        && let Some(value) = energy["value"].as_f64()
    {
        let target = &energy["target"];
        let gap = match energy["state"].as_str() {
            Some("over") => target["max"]
                .as_f64()
                .map(|max| ("days.food.over", "over by {n} kcal", value - max)),
            Some("under") => target["min"]
                .as_f64()
                .map(|min| ("days.food.under", "under by {n} kcal", min - value)),
            _ => None,
        };
        if let Some((key, en, by)) = gap {
            lines.push(said(ctx, key, en, &[("n", shown(by, 0))]));
        }
    }
    lines
}

/// `nutrition_days`: C12 `Days` of `from` to `to` with the one layer `food`. A day without a meal
/// is `no_data`, a day after `today` too; a finished day is `met` when its energy is met and
/// `missed` when it is over or under the target it had, and `open` when no energy target was in
/// force or its total is not complete; today, while it runs, is `open`. The total counts the
/// finished days only.
pub(crate) fn days(conn: &Connection, ctx: &Ctx, args: &DaysArgs) -> Result<Value, Fail> {
    let (from, to, today) = range(args)?;
    let mut cells = Vec::new();
    let mut tally = Tally::default();
    for n in from..=to {
        let day = time::date(n);
        let meals: u32 = conn.query_row(
            "SELECT COUNT(*) FROM meal WHERE day = ?1",
            params![day],
            |r| r.get(0),
        )?;
        if n > today || meals == 0 {
            cells.push(cell(&day, "no_data", None, &[]));
            continue;
        }
        let (totals, _) = day_totals(conn, &day)?;
        let judged = stats(&totals, &targets(ctx, &day));
        let energy = &judged["energy_kcal"];
        let value = energy["value"].as_f64().map(|v| shown(v, 0));
        let state = if n == today {
            "open"
        } else {
            match energy["state"].as_str() {
                Some("met") => "met",
                Some("under" | "over") => "missed",
                _ => "open",
            }
        };
        if n < today {
            // As `nutrition_period` averages: only a day whose energy total is complete counts,
            // with its exact value, so the calendar and the plugin's own week agree.
            let counted = totals
                .get("energy_kcal")
                .filter(|t| t.complete)
                .and_then(|t| t.value);
            tally.add(counted, state);
        }
        let lines = food_lines(ctx, &judged, meals, state);
        cells.push(cell(&day, state, value, &lines));
    }
    Ok(json!({
        "from": args.from,
        "to": args.to,
        "layers": [{
            "id": "food",
            "label": ctx.word("days.food.label", "Food"),
            "unit": ctx.word("days.food.unit", "kcal"),
            "days": cells,
            "total": tally.json(),
        }],
    }))
}
