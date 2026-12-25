//! The views (ADR-0147 sections 6 and 8): a day with one stat per goal in force, its entries and
//! the value of every kind (0 when none); a period or an ISO week of days by kind with its
//! totals; and the goals of a day as C12 `GoalState` for the core's goal nudges (ADR-0143).

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::source::STEPS;
use crate::tools::{
    Ctx, Done, Entry, Fail, Goal, Judged, Kind, all_kinds, capital, entries_between, entry_json,
    goal_on, invalid, judged_on, notify, state_of, unit_label, value_of,
};
use crate::{amount, entry, russian, time};

/// The arguments of a tool of one day: `day` (today by default).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DayArgs {
    #[serde(default)]
    day: Option<String>,
}

/// The arguments of `activity_period`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeriodArgs {
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    days: Option<i64>,
    #[serde(default)]
    week: bool,
    /// Sums and averages over the finished days only: today, while it runs, is left out of
    /// them (the tables' "average without today").
    #[serde(default)]
    exclude_today: bool,
}

/// The longest period a view asks, days.
const PERIOD_MAX: i64 = 92;

/// How recent the last entry of an `auto` kind is for it to be active, days.
pub const ACTIVE_DAYS: i64 = 30;

/// The ids of the active kinds on `today`: archived ones never; `always` ones; and `auto` ones
/// with an entry in the last [`ACTIVE_DAYS`] days, a goal in force, or created in that time and
/// still without an entry (a kind just made, before its first one). An import of old history
/// creates kinds with old entries only, so they are not active.
///
/// # Errors
/// A store error.
pub fn active_kinds(conn: &Connection, ctx: &Ctx) -> Result<HashSet<i64>, Fail> {
    let today = ctx.today();
    let since = time::date(today - ACTIVE_DAYS + 1);
    let mut last: HashMap<i64, String> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT kind_id, MAX(day) FROM entry WHERE deleted = 0 AND held = 0 GROUP BY kind_id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (kind, day) = row?;
            last.insert(kind, day);
        }
    }
    let with_goal: HashSet<i64> = judged_on(conn, today)?.iter().map(|j| j.kind.id).collect();
    let recent = ctx.now - ACTIVE_DAYS * 86_400;
    Ok(all_kinds(conn)?
        .into_iter()
        .filter(|k| !k.archived)
        .filter(|k| match k.shown.as_str() {
            "always" => true,
            "never" => false,
            _ => match last.get(&k.id) {
                Some(day) => *day >= since || with_goal.contains(&k.id),
                None => k.created_at >= recent || with_goal.contains(&k.id),
            },
        })
        .map(|k| k.id)
        .collect())
}

/// A judged goal as C12 `GoalState` reads one item (ADR-0143 section 1): its id, the kind's name,
/// the period, the unit, the value so far, the bounds, the state, what remains, and whether pace
/// through the day applies.
pub fn goal_item(j: &Judged, ctx: &Ctx) -> Value {
    let mut out = Map::new();
    out.insert("id".to_owned(), json!(j.id()));
    out.insert("label".to_owned(), json!(j.kind.name));
    out.insert("period".to_owned(), json!(j.period));
    // C12 `GoalItem.unit` is at most 16 characters; a free unit longer than that is cut.
    let unit: String = unit_label(&j.kind.unit, ctx.ru).chars().take(16).collect();
    out.insert("unit".to_owned(), json!(unit));
    out.insert("value".to_owned(), amount::number(j.value));
    if let Some(min) = j.goal.min {
        out.insert("min".to_owned(), amount::number(min));
    }
    if let Some(max) = j.goal.max {
        out.insert("max".to_owned(), amount::number(max));
    }
    out.insert("state".to_owned(), json!(j.state));
    if let Some(left) = j.remaining() {
        out.insert("remaining".to_owned(), amount::number(left));
    }
    out.insert("pace".to_owned(), json!(!j.kind.one_go));
    Value::Object(out)
}

/// The title of a judged goal: its kind and period.
fn title(j: &Judged, ctx: &Ctx) -> String {
    let name = capital(&j.kind.name);
    match (j.period, ctx.ru) {
        ("week", true) => russian::fill(russian::text("goal.week"), &[("name", &name)]),
        ("week", false) => format!("{name}, this week"),
        (_, true) => russian::fill(russian::text("goal.day"), &[("name", &name)]),
        (_, false) => format!("{name}, day"),
    }
}

/// What the day says when no goal is in force.
fn no_goals(ctx: &Ctx) -> &'static str {
    ctx.say(
        "no_goals",
        "No goals yet: set them in Settings → Plugins → «Sport and movement», or say one in the chat, such as \"goal 50 push-ups a day\".",
    )
}

/// A judged goal as one stat of the tab: `{id, title, stat}` (ADR-0147 section 9).
fn stat_item(j: &Judged, ctx: &Ctx) -> Value {
    json!({
        "id": j.id(),
        "title": title(j, ctx),
        "stat": {
            "value": amount::number(j.value),
            "target": j.target(),
            "state": j.state,
            "unit": unit_label(&j.kind.unit, ctx.ru),
        },
    })
}

/// `activity_day`: one stat per goal in force on the day, the day's entries, the value of every
/// live kind (0 without an entry), the goals as `GoalState` items and the open questions' count.
/// The tab's stats and ledger and the evening summary's block read it.
///
/// # Errors
/// A day that is not `YYYY-MM-DD`, a store error.
pub fn day(conn: &Connection, ctx: &Ctx, args: &DayArgs) -> Result<Value, Fail> {
    let d = ctx.day_or_today(args.day.as_deref())?;
    let day = time::date(d);
    let judged = judged_on(conn, d)?;
    let all = all_kinds(conn)?;
    let kinds: HashMap<i64, &Kind> = all.iter().map(|k| (k.id, k)).collect();
    let entries = entries_between(conn, &day, &day)?;
    let values: Vec<Value> = all
        .iter()
        .filter(|k| !k.archived)
        .map(|k| {
            json!({
                "kind": k.name,
                "value": amount::number(value_of(k, &entries)),
                "unit": unit_label(&k.unit, ctx.ru),
            })
        })
        .collect();
    let waiting = entry::open_questions(conn, ctx)?.len();
    Ok(json!({
        "day": day,
        "stats": judged.iter().map(|j| stat_item(j, ctx)).collect::<Vec<_>>(),
        "stats_empty": no_goals(ctx),
        "entries": entries
            .iter()
            .map(|e| entry_json(e, kinds.get(&e.kind_id).copied(), ctx))
            .collect::<Vec<_>>(),
        "values": values,
        "goals": judged.iter().map(|j| goal_item(j, ctx)).collect::<Vec<_>>(),
        "waiting": waiting,
    }))
}

/// `activity_evening`: the evening summary's line of the day `activity_day` reads, one `notify`
/// event: each goal in force with the period's value against its bounds; with no goal the day's
/// steps when a steps kind is live, else what the day says without goals. It writes nothing.
///
/// # Errors
/// A day that is not `YYYY-MM-DD`, a store error.
pub fn evening(conn: &Connection, ctx: &Ctx, args: &DayArgs) -> Result<Done, Fail> {
    let d = ctx.day_or_today(args.day.as_deref())?;
    let mut parts: Vec<String> = judged_on(conn, d)?
        .iter()
        .map(|j| goal_line(j, ctx))
        .collect();
    if parts.is_empty() {
        let steps = all_kinds(conn)?
            .into_iter()
            .find(|k| !k.archived && k.builtin.as_deref() == Some(STEPS));
        if let Some(k) = steps {
            let day = time::date(d);
            let value = value_of(&k, &entries_between(conn, &day, &day)?);
            parts.push(format!(
                "{}: {} {}",
                capital(&k.name),
                amount::shown(value, ctx.ru),
                unit_label(&k.unit, ctx.ru)
            ));
        } else {
            parts.push(no_goals(ctx).to_owned());
        }
    }
    Ok(Done {
        result: json!({}),
        events: vec![notify(&parts.join("; "))],
    })
}

/// The shown bounds of a goal as the owner reads them: `40–90`, `≥40`, `≤90`; none without one.
pub fn bounds_text(min: Option<&str>, max: Option<&str>) -> Option<String> {
    match (min, max) {
        (Some(min), Some(max)) => Some(format!("{min}–{max}")),
        (Some(min), None) => Some(format!("≥{min}")),
        (None, Some(max)) => Some(format!("≤{max}")),
        (None, None) => None,
    }
}

/// A judged goal as the evening reads it: `Push-ups, day: 35 times (40–90)`.
fn goal_line(j: &Judged, ctx: &Ctx) -> String {
    let shown = |milli| amount::shown(milli, ctx.ru);
    let (min, max) = (j.goal.min.map(shown), j.goal.max.map(shown));
    let bounds = bounds_text(min.as_deref(), max.as_deref())
        .map_or_else(String::new, |text| format!(" ({text})"));
    format!(
        "{}: {} {}{bounds}",
        title(j, ctx),
        shown(j.value),
        unit_label(&j.kind.unit, ctx.ru)
    )
}

/// `activity_goals`: the goals in force on the day as C12 `GoalState` (ADR-0143 section 1).
///
/// # Errors
/// A day that is not `YYYY-MM-DD`, a store error.
pub fn goals(conn: &Connection, ctx: &Ctx, args: &DayArgs) -> Result<Value, Fail> {
    let d = ctx.day_or_today(args.day.as_deref())?;
    let items: Vec<Value> = within_goal_state(judged_on(conn, d)?)
        .iter()
        .map(|j| goal_item(j, ctx))
        .collect();
    Ok(json!({"day": time::date(d), "items": items}))
}

/// The most items of a C12 `GoalState` (`items.maxItems`).
pub const GOAL_ITEMS_MAX: usize = 64;

/// At most [`GOAL_ITEMS_MAX`] of `judged`, in their order: the `under` ones first, as only they can
/// be a nudge (ADR-0143 section 3), then the others. The kinds have no limit of their own, and a
/// day and a week goal of 33 kinds would already break the contract.
fn within_goal_state(judged: Vec<Judged>) -> Vec<Judged> {
    if judged.len() <= GOAL_ITEMS_MAX {
        return judged;
    }
    let mut kept: Vec<usize> = (0..judged.len())
        .filter(|&i| judged[i].state == "under")
        .chain((0..judged.len()).filter(|&i| judged[i].state != "under"))
        .take(GOAL_ITEMS_MAX)
        .collect();
    kept.sort_unstable();
    judged
        .into_iter()
        .enumerate()
        .filter(|(i, _)| kept.binary_search(i).is_ok())
        .map(|(_, j)| j)
        .collect()
}

/// The value of `k` on each of `days` over `entries`, thousandths.
fn per_day(k: &Kind, days: &[String], entries: &[Entry]) -> Vec<i64> {
    days.iter()
        .map(|d| {
            let of_day: Vec<Entry> = entries.iter().filter(|e| e.day == *d).cloned().collect();
            value_of(k, &of_day)
        })
        .collect()
}

/// `activity_period`: the value of each shown kind on each day of a period, 30 days to `to` by
/// default, or with `week` the ISO week of `to` from Monday, up to today; the period's total of
/// each (a `max` kind's best day). A day without an entry is 0. A kind is shown when it is
/// active ([`active_kinds`]) or has an entry in the period, so an old week shows its kinds.
///
/// # Errors
/// A day that is not `YYYY-MM-DD`, a period out of range, a store error.
pub fn period(conn: &Connection, ctx: &Ctx, args: &PeriodArgs) -> Result<Value, Fail> {
    let to = ctx.day_or_today(args.to.as_deref())?;
    let today = ctx.today();
    let (from, last) = if args.week {
        let monday = time::monday_of(to);
        (monday, (monday + 6).min(today.max(monday)))
    } else {
        let n = args.days.unwrap_or(30);
        if !(1..=PERIOD_MAX).contains(&n) {
            return Err(invalid(format!("days is 1 to {PERIOD_MAX}")));
        }
        (to - n + 1, to)
    };
    let days = time::days_between(from, last);
    let first = time::date(from);
    let end = time::date(last);
    let entries = entries_between(conn, &first, &end)?;
    let active = active_kinds(conn, ctx)?;
    let kinds: Vec<Kind> = all_kinds(conn)?
        .into_iter()
        .filter(|k| active.contains(&k.id) || entries.iter().any(|e| e.kind_id == k.id))
        .collect();
    if kinds.is_empty() {
        return Ok(json!({"from": first, "to": end, "metrics": [], "days": [], "sums": {}}));
    }
    let labels: Vec<String> = kinds.iter().map(|k| k.label(ctx.ru)).collect();
    let columns: Vec<Vec<i64>> = kinds.iter().map(|k| per_day(k, &days, &entries)).collect();
    let mut rows: Vec<Value> = Vec::with_capacity(days.len());
    for (i, (n, d)) in (from..).zip(&days).enumerate() {
        let totals: Map<String, Value> = labels
            .iter()
            .zip(&columns)
            .map(|(label, column)| (label.clone(), amount::number(column[i])))
            .collect();
        let states = goal_states(conn, ctx, n, "day", &kinds)?;
        rows.push(json!({"day": d, "totals": totals, "states": states}));
    }
    // The days the sums and averages cover: all, or without today while it runs.
    let counted: Vec<usize> = (from..)
        .take(days.len())
        .enumerate()
        .filter(|&(_, n)| !(args.exclude_today && n == today))
        .map(|(i, _)| i)
        .collect();
    let without_today = counted.len() < days.len();
    let mut sums = Map::new();
    let mut averages = Map::new();
    let mut averages_days = Map::new();
    let mut averages_states = Map::new();
    let mut averages_goals = Map::new();
    for ((k, label), column) in kinds.iter().zip(&labels).zip(&columns) {
        let values: Vec<i64> = counted.iter().map(|&i| column[i]).collect();
        if values.is_empty() {
            continue;
        }
        sums.insert(label.clone(), amount::number(total_of(k, &values)));
        averages.insert(label.clone(), amount::number(mean(&values)));
        averages_days.insert(label.clone(), json!(values.len()));
        if let Some((state, goal)) = judged_average(conn, k, &days, &counted, mean(&values))? {
            averages_states.insert(label.clone(), json!(state));
            averages_goals.insert(label.clone(), goal);
        }
    }
    let mut out = json!({
        "from": first,
        "to": end,
        "week": args.week,
        "metrics": labels,
        "days": rows,
        "sums": sums,
        "averages": averages,
        "averages_days": averages_days,
        "averages_states": averages_states,
        "averages_goals": averages_goals,
        "totals_without_today": without_today,
    });
    if args.week {
        // The week's goals judged on the sums line's value: the week up to the last day shown,
        // or to yesterday when today is left out.
        let mut states = Map::new();
        if let Some(&i) = counted.last() {
            let on = time::date(from + i64::try_from(i).unwrap_or(0));
            for ((k, label), column) in kinds.iter().zip(&labels).zip(&columns) {
                if let Some(goal) = goal_on(conn, k.id, "week", &on)? {
                    let values: Vec<i64> = counted.iter().map(|&i| column[i]).collect();
                    states.insert(label.clone(), json!(state_of(total_of(k, &values), goal)));
                }
            }
        }
        out["sums_states"] = Value::Object(states);
    }
    Ok(out)
}

/// The state of `average`, the shown average of `k` over the `counted` of `days`, and the goal it
/// is judged against: the mean of the day goals of the counted days that had one, so a period of
/// changed goals is judged against what was in force on its days and the number and its colour never
/// disagree. None when no counted day had a day goal.
fn judged_average(
    conn: &Connection,
    k: &Kind,
    days: &[String],
    counted: &[usize],
    average: i64,
) -> Result<Option<(&'static str, Value)>, Fail> {
    let mut judged: Vec<Goal> = Vec::new();
    for &i in counted {
        if let Some(goal) = goal_on(conn, k.id, "day", &days[i])? {
            judged.push(goal);
        }
    }
    if judged.is_empty() {
        return Ok(None);
    }
    let bound = |pick: fn(&Goal) -> Option<i64>| {
        let of: Vec<i64> = judged.iter().filter_map(pick).collect();
        (!of.is_empty()).then(|| mean(&of))
    };
    let goal = Goal {
        min: bound(|g| g.min),
        max: bound(|g| g.max),
    };
    let mut target = Map::new();
    if let Some(min) = goal.min {
        target.insert("min".to_owned(), amount::number(min));
    }
    if let Some(max) = goal.max {
        target.insert("max".to_owned(), amount::number(max));
    }
    target.insert("days".to_owned(), json!(judged.len()));
    Ok(Some((state_of(average, goal), Value::Object(target))))
}

/// The total of `k` over the values of days: their sum, or a `max` kind's best day.
fn total_of(k: &Kind, values: &[i64]) -> i64 {
    if k.is_max() {
        values.iter().copied().max().unwrap_or(0)
    } else {
        values.iter().sum()
    }
}

/// The mean of `values`, thousandths, rounded to the nearest; 0 of none.
fn mean(values: &[i64]) -> i64 {
    let n = i64::try_from(values.len()).unwrap_or(1).max(1);
    let sum: i64 = values.iter().sum();
    (sum + n / 2).div_euclid(n)
}

/// The state (`met`, `under` or `over`) of each goal of `period` in force on `day`, by the label
/// of its kind among `kinds`, judged as `activity_day` judges it ([`judged_on`]); a kind without
/// such a goal has no key. The tables mark their cells by it (C12 `matrix`, ADR-0147 section 9).
fn goal_states(
    conn: &Connection,
    ctx: &Ctx,
    day: i64,
    period: &str,
    kinds: &[Kind],
) -> Result<Map<String, Value>, Fail> {
    Ok(judged_on(conn, day)?
        .into_iter()
        .filter(|j| j.period == period)
        .filter_map(|j| {
            kinds
                .iter()
                .find(|k| k.id == j.kind.id)
                .map(|k| (k.label(ctx.ru), json!(j.state)))
        })
        .collect())
}
