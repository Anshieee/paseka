//! The day and the period against the dated targets, and the evening line.

use std::collections::BTreeMap;

use paseka_contracts::generated::c12::EventOut;
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::meal::{day_totals, meal_json};
use crate::russian;
use crate::time;
use crate::tools::{Ctx, Fail, invalid};
use crate::values::{self, SEVEN, Target, Total};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DayArgs {
    pub(crate) day: Option<String>,
}

/// The value of setting `key` in force on `day`: the dated history when it has one, else the
/// current value; none when it is empty. No target has a default of the program's own: a target
/// the owner did not set is not judged and is no goal (ADR-0143, amendment of 2026-12-06).
fn setting_on(ctx: &Ctx, key: &str, day: &str) -> Option<String> {
    let history: Vec<&(String, String, String)> =
        ctx.dated.iter().filter(|(k, _, _)| k == key).collect();
    let value = if history.is_empty() {
        ctx.settings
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

fn number(text: Option<String>) -> Option<f64> {
    text.and_then(|t| t.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
}

/// The target of a `range` setting (`min-max`) in force on `day`; none when it is empty.
fn range_target(ctx: &Ctx, key: &str, day: &str) -> Target {
    setting_on(ctx, key, day)
        .and_then(|r| r.split_once('-').map(|(a, b)| (a.to_owned(), b.to_owned())))
        .map_or_else(Target::default, |(lo, hi)| Target {
            min: number(Some(lo)),
            max: number(Some(hi)),
        })
}

/// The targets in force on `day`: only those the owner set; every other bound is absent.
pub(crate) fn targets(ctx: &Ctx, day: &str) -> BTreeMap<&'static str, Target> {
    let mut out = BTreeMap::new();
    out.insert("energy_kcal", range_target(ctx, "energy_kcal_range", day));
    out.insert(
        "protein_g",
        Target {
            min: number(setting_on(ctx, "protein_g_min", day)),
            max: None,
        },
    );
    out.insert("fat_g", range_target(ctx, "fat_g_range", day));
    out.insert("carbs_g", range_target(ctx, "carbs_g_range", day));
    out.insert(
        "free_sugar_share",
        Target {
            min: None,
            max: number(setting_on(ctx, "free_sugar_share_max", day)),
        },
    );
    out.insert(
        "sat_fat_share",
        Target {
            min: None,
            max: number(setting_on(ctx, "sat_fat_share_max", day)),
        },
    );
    out.insert(
        "fibre_g",
        Target {
            min: number(setting_on(ctx, "fibre_g_min", day)),
            max: None,
        },
    );
    out
}

fn targets_json(targets: &BTreeMap<&'static str, Target>) -> Value {
    let map: Map<String, Value> = targets
        .iter()
        .map(|(k, t)| ((*k).to_owned(), json!({"min": t.min, "max": t.max})))
        .collect();
    Value::Object(map)
}

/// The stats of totals against `targets`: energy, protein, fat, carbs, fibre,
/// caffeine, the shares.
pub(crate) fn stats(
    totals: &BTreeMap<String, Total>,
    targets: &BTreeMap<&'static str, Target>,
) -> Value {
    let none = Total {
        value: None,
        complete: false,
        estimated: false,
    };
    let get = |k: &str| totals.get(k).copied().unwrap_or(none);
    let target = |k: &str| targets.get(k).copied().unwrap_or_default();
    let mut out = Map::new();
    for key in [
        "energy_kcal",
        "protein_g",
        "fat_g",
        "carbs_g",
        "fibre_g",
        "caffeine_mg",
    ] {
        let t = get(key);
        out.insert(
            key.to_owned(),
            values::stat(t.value, t.complete, target(key), values::unit_of(key)),
        );
    }
    let energy = get("energy_kcal");
    for (key, nutrient, kcal_per_g) in [
        ("free_sugar_share", "free_sugar_g", 4.0),
        ("sat_fat_share", "sat_fat_g", 9.0),
    ] {
        let n = get(nutrient);
        let value = values::share(&n, kcal_per_g, &energy);
        out.insert(
            key.to_owned(),
            values::stat(value, value.is_some(), target(key), "%"),
        );
    }
    Value::Object(out)
}

/// The day: its meals, totals and stats against that day's targets.
pub(crate) fn day_view(conn: &Connection, ctx: &Ctx, day: &str) -> Result<Value, Fail> {
    let ids: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT id FROM meal WHERE day = ?1 ORDER BY at, id")?;
        let rows = stmt.query_map(params![day], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    let meals = ids
        .iter()
        .map(|id| meal_json(conn, *id))
        .collect::<Result<Vec<_>, _>>()?;
    let (totals, items) = day_totals(conn, day)?;
    let targets = targets(ctx, day);
    let complete = items > 0
        && SEVEN
            .iter()
            .all(|k| totals.get(*k).is_some_and(|t| t.complete));
    Ok(json!({
        "day": day,
        "meals": meals,
        "items": items,
        "totals": values::totals_json(&totals),
        "complete": complete,
        "stats": stats(&totals, &targets),
        "targets": targets_json(&targets),
    }))
}

/// The goals of `nutrition_goals`: the stat's key, its label and unit (the key in
/// `locale.ru.txt` and the English text), and the decimals it is shown with.
const GOALS: [(&str, &str, &str, &str, &str, i32); 7] = [
    (
        "energy_kcal",
        "goal.energy",
        "energy",
        "unit.kcal",
        "kcal",
        0,
    ),
    ("protein_g", "goal.protein", "protein", "unit.g", "g", 0),
    ("fat_g", "goal.fat", "fat", "unit.g", "g", 0),
    ("carbs_g", "goal.carbs", "carbs", "unit.g", "g", 0),
    ("fibre_g", "goal.fibre", "fibre", "unit.g", "g", 0),
    (
        "free_sugar_share",
        "goal.free_sugar",
        "free sugar",
        "unit.share",
        "% of energy",
        1,
    ),
    (
        "sat_fat_share",
        "goal.saturated_fat",
        "saturated fat",
        "unit.share",
        "% of energy",
        1,
    ),
];

pub(crate) fn shown(x: f64, decimals: i32) -> f64 {
    let scale = 10_f64.powi(decimals);
    (x * scale).round() / scale
}

/// The day's goals as C12 `GoalState` (ADR-0143 section 1): every target of `nutrition_day` in
/// force that day whose state is judged, with the same totals, targets and states, the numbers
/// rounded for display. Energy, fat and carbs are ranges (the lower bound is the minimum),
/// protein and fibre minimums, the shares maximums. A target the program cannot judge
/// (`unknown`), and so one the owner never set, is not a goal item: a fresh store has none.
pub(crate) fn goals_view(conn: &Connection, ctx: &Ctx, day: &str) -> Result<Value, Fail> {
    let (totals, _) = day_totals(conn, day)?;
    let judged = stats(&totals, &targets(ctx, day));
    let mut items = Vec::new();
    for (key, ru, en, unit_ru, unit_en, decimals) in GOALS {
        let stat = &judged[key];
        let state = stat["state"].as_str().unwrap_or("unknown");
        let Some(value) = stat["value"].as_f64() else {
            continue;
        };
        if !matches!(state, "met" | "under" | "over") {
            continue;
        }
        let min = stat["target"]["min"].as_f64();
        let max = stat["target"]["max"].as_f64();
        let mut item = Map::new();
        item.insert("id".into(), json!(key));
        item.insert(
            "label".into(),
            json!(if ctx.ru { russian::text(ru) } else { en }),
        );
        item.insert("period".into(), json!("day"));
        item.insert(
            "unit".into(),
            json!(if ctx.ru {
                russian::text(unit_ru)
            } else {
                unit_en
            }),
        );
        item.insert("value".into(), json!(shown(value, decimals)));
        if let Some(min) = min {
            item.insert("min".into(), json!(min));
            let left = if state == "under" { min - value } else { 0.0 };
            item.insert("remaining".into(), json!(shown(left.max(0.0), decimals)));
        }
        if let Some(max) = max {
            item.insert("max".into(), json!(max));
        }
        item.insert("state".into(), json!(state));
        items.push(Value::Object(item));
    }
    Ok(json!({"day": day, "items": items}))
}

/// The most characters of a `notify` text.
const NOTIFY_MAX: usize = 280;

/// A `notify` event of `text`, cut at a word to [`NOTIFY_MAX`] characters ending in "…".
pub(crate) fn notify(text: &str) -> EventOut {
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

/// The bounds of a target as the owner reads them: `1800–2200`, `≥120`, `≤10`; none without one.
pub(crate) fn bounds_text(min: Option<f64>, max: Option<f64>) -> Option<String> {
    match (min, max) {
        (Some(min), Some(max)) => Some(format!("{min}–{max}")),
        (Some(min), None) => Some(format!("≥{min}")),
        (None, Some(max)) => Some(format!("≤{max}")),
        (None, None) => None,
    }
}

/// The evening line of a `day_view`: its energy and protein against that day's targets, a total
/// it marks incomplete as unknown: `energy 1850 kcal (1800–2200), protein 95 g (≥120)`.
pub(crate) fn evening_line(view: &Value, ctx: &Ctx) -> String {
    let ru = ctx.ru;
    let mut parts = Vec::new();
    for (key, label_ru, label_en, unit_ru, unit_en, decimals) in GOALS {
        if !matches!(key, "energy_kcal" | "protein_g") {
            continue;
        }
        let stat = &view["stats"][key];
        let label = if ru {
            russian::text(label_ru)
        } else {
            label_en
        };
        let known = stat["value"]
            .as_f64()
            .filter(|_| stat["complete"].as_bool() == Some(true));
        let Some(value) = known else {
            parts.push(format!(
                "{label} {}",
                ctx.word("evening.unknown", "unknown")
            ));
            continue;
        };
        let unit = if ru { russian::text(unit_ru) } else { unit_en };
        let bounds = &stat["target"];
        let target = bounds_text(bounds["min"].as_f64(), bounds["max"].as_f64())
            .map_or_else(String::new, |text| format!(" ({text})"));
        parts.push(format!("{label} {} {unit}{target}", shown(value, decimals)));
    }
    parts.join(", ")
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PeriodArgs {
    to: Option<String>,
    days: Option<i64>,
    /// The ISO week (Monday to Sunday) that holds `to` instead of `days` up to `to`, ending at
    /// today while the week runs.
    #[serde(default)]
    week: bool,
    /// Sums and averages over the finished days only: today, while it runs, is left out of
    /// them (the tables' "average without today").
    #[serde(default)]
    exclude_today: bool,
}

/// The shares of energy the tables show beside the grams: key, nutrient, kcal per gram.
const SHARES: [(&str, &str, f64); 2] = [
    ("free_sugar_share", "free_sugar_g", 4.0),
    ("sat_fat_share", "sat_fat_g", 9.0),
];

/// The values and targets one average is made of: the sum and count of the counted days'
/// values, how many of them had a target, and the sums and counts of their bounds.
#[derive(Default)]
struct Mean {
    sum: f64,
    days: u32,
    judged: u32,
    min: (f64, u32),
    max: (f64, u32),
}

impl Mean {
    fn add(&mut self, value: f64, target: Target) {
        self.sum += value;
        self.days += 1;
        if target.is_none() {
            return;
        }
        self.judged += 1;
        if let Some(min) = target.min {
            self.min.0 += min;
            self.min.1 += 1;
        }
        if let Some(max) = target.max {
            self.max.0 += max;
            self.max.1 += 1;
        }
    }

    fn value(&self) -> f64 {
        values::round(self.sum / f64::from(self.days))
    }

    /// The target the average is judged against: the mean of the bounds of the days that had
    /// one, so a period of changed targets is judged against what was in force on its days.
    fn target(&self) -> Target {
        let mean = |(sum, n): (f64, u32)| (n > 0).then(|| values::round(sum / f64::from(n)));
        Target {
            min: mean(self.min),
            max: mean(self.max),
        }
    }

    /// The state of the shown average `value` against [`Mean::target`], so the number and its
    /// colour never disagree; none when no counted day had a target.
    fn state(&self, value: f64) -> Option<&'static str> {
        if self.judged == 0 {
            return None;
        }
        match values::state(Some(value), true, self.target()) {
            s @ ("met" | "under" | "over") => Some(s),
            _ => None,
        }
    }
}

/// `nutrition_period`: the days of a period with their totals, shares and target states, and
/// the sums and averages over the complete days. With `exclude_today` today stays out of the
/// sums and averages (`totals_without_today` says it was in the period). Each average is judged
/// against the mean target of its days (`averages_states`, `averages_goals`); a share's average
/// is the share of the summed grams in the summed energy, not a mean of the percents.
pub(crate) fn period(conn: &Connection, ctx: &Ctx, args: &PeriodArgs) -> Result<Value, Fail> {
    let asked = args.to.clone().unwrap_or_else(|| ctx.day.clone());
    let mut end = time::parse_date(&asked).ok_or_else(|| invalid("to must be YYYY-MM-DD"))?;
    let mut count = args.days.unwrap_or(7);
    if !(1..=92).contains(&count) {
        return Err(invalid("days must be from 1 to 92"));
    }
    if args.week {
        // Monday of the ISO week of `to` (1970-01-01 was a Thursday), up to Sunday or today.
        let monday = end - (end + 3).rem_euclid(7);
        let today = time::parse_date(&ctx.day).unwrap_or(end);
        end = (monday + 6).min(today.max(monday));
        count = end - monday + 1;
    }
    let to = time::date(end);
    let mut rows = Vec::new();
    let mut means: BTreeMap<String, Mean> = BTreeMap::new();
    // The summed grams and energy of each share over the days that know both.
    let mut shares: BTreeMap<&'static str, (f64, f64, Mean)> = BTreeMap::new();
    let mut without_today = false;
    for back in (0..count).rev() {
        let day = time::date(end - back);
        let (totals, items) = day_totals(conn, &day)?;
        let complete = items > 0
            && SEVEN
                .iter()
                .all(|k| totals.get(*k).is_some_and(|t| t.complete));
        let counted = !(args.exclude_today && day == ctx.day);
        without_today |= !counted;
        let day_targets = targets(ctx, &day);
        let mut row = Map::new();
        for (k, t) in &totals {
            row.insert(k.clone(), json!(t.value));
            if counted
                && items > 0
                && t.complete
                && let Some(v) = t.value
            {
                let target = day_targets.get(k.as_str()).copied().unwrap_or_default();
                means.entry(k.clone()).or_default().add(v, target);
            }
        }
        let none = Total {
            value: None,
            complete: false,
            estimated: false,
        };
        let energy = totals.get("energy_kcal").copied().unwrap_or(none);
        for (key, nutrient, kcal_per_g) in SHARES {
            let n = totals.get(nutrient).copied().unwrap_or(none);
            let share = if items > 0 {
                values::share(&n, kcal_per_g, &energy)
            } else {
                None
            };
            row.insert(key.to_owned(), json!(share));
            if counted && let (Some(v), Some(g), Some(e)) = (share, n.value, energy.value) {
                let slot = shares.entry(key).or_insert((0.0, 0.0, Mean::default()));
                slot.0 += g * kcal_per_g;
                slot.1 += e;
                let target = day_targets.get(key).copied().unwrap_or_default();
                slot.2.add(v, target);
            }
        }
        // Each target's state as `nutrition_day` judges it; a day without a meal marks none.
        let mut states = Map::new();
        if items > 0
            && let Value::Object(judged) = stats(&totals, &day_targets)
        {
            for (key, stat) in judged {
                if let Some(state @ ("met" | "under" | "over")) = stat["state"].as_str() {
                    states.insert(key, json!(state));
                }
            }
        }
        rows.push(json!({
            "day": day,
            "today": day == ctx.day,
            "items": items,
            "complete": complete,
            "totals": Value::Object(row),
            "states": Value::Object(states),
        }));
    }
    let mut out = averages_lines(&means, &shares);
    let totals: Map<String, Value> = means
        .iter()
        .map(|(k, mean)| {
            (
                k.clone(),
                json!({"sum": values::round(mean.sum), "complete_days": mean.days}),
            )
        })
        .collect();
    out.insert("from".to_owned(), json!(time::date(end - count + 1)));
    out.insert("to".to_owned(), json!(to));
    out.insert("days".to_owned(), json!(rows));
    out.insert("sums".to_owned(), Value::Object(totals));
    out.insert("averages_over".to_owned(), json!("complete days only"));
    out.insert("totals_without_today".to_owned(), json!(without_today));
    Ok(Value::Object(out))
}

/// The averages of a period with their days, states and goals (`averages`, `averages_days`,
/// `averages_states`, `averages_goals`): each nutrient's mean, and each share as the share of the
/// summed grams in the summed energy; each judged as shown against the mean target of its days.
fn averages_lines(
    means: &BTreeMap<String, Mean>,
    shares: &BTreeMap<&'static str, (f64, f64, Mean)>,
) -> Map<String, Value> {
    let mut averages = Map::new();
    let mut averages_days = Map::new();
    let mut averages_states = Map::new();
    let mut averages_goals = Map::new();
    let mut put = |key: &str, value: f64, mean: &Mean| {
        averages.insert(key.to_owned(), json!(value));
        averages_days.insert(key.to_owned(), json!(mean.days));
        if let Some(state) = mean.state(value) {
            averages_states.insert(key.to_owned(), json!(state));
            let target = mean.target();
            averages_goals.insert(
                key.to_owned(),
                json!({"min": target.min, "max": target.max, "days": mean.judged}),
            );
        }
    };
    for (k, mean) in means {
        put(k, mean.value(), mean);
    }
    for (key, (grams_kcal, energy, mean)) in shares {
        let value = if *energy > 0.0 {
            values::round(grams_kcal / energy * 100.0)
        } else {
            0.0
        };
        put(key, value, mean);
    }
    let mut out = Map::new();
    out.insert("averages".to_owned(), Value::Object(averages));
    out.insert("averages_days".to_owned(), Value::Object(averages_days));
    out.insert("averages_states".to_owned(), Value::Object(averages_states));
    out.insert("averages_goals".to_owned(), Value::Object(averages_goals));
    out
}
