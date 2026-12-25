//! The views (ADR-0144 section 8): a month's stats, records and categories, the open deposits
//! and debts, daily expenses over a period, months by category and the evening's day. Every
//! total is computed here, in whole units of the main currency for the tab and exact for the
//! agent; a part without a rate is named, never guessed.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::money;
use crate::record::group_of;
use crate::russian;
use crate::store::key_of;
use crate::time;
use crate::tools::{
    Ctx, Done, Fail, Rates, Sum, Txn, exact_json, invalid, kind_label, missing_json, notify,
    open_questions, stat, txn_json, txns_between, txns_of_kinds,
};

fn expense_kind() -> String {
    "expense".to_owned()
}

/// The arguments of `finances_month`: a day of the month or the month; today's by default.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MonthArgs {
    #[serde(default)]
    day: Option<String>,
    #[serde(default)]
    month: Option<String>,
}

/// The arguments of `finances_by_category`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ByCategoryArgs {
    #[serde(default)]
    day: Option<String>,
    #[serde(default)]
    month: Option<String>,
    #[serde(default = "expense_kind")]
    kind: String,
}

/// The arguments of `finances_balances` (none).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BalancesArgs {}

/// The arguments of `finances_period`: the last day and how many days.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeriodArgs {
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    days: Option<i64>,
}

/// The arguments of `finances_months`: the last month (or a day of it) and how many months.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MonthsArgs {
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    months: Option<i64>,
}

/// The arguments of `finances_day`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DayArgs {
    #[serde(default)]
    day: Option<String>,
}

fn month_from(ctx: &Ctx, day: Option<&str>, month: Option<&str>) -> Result<(i64, i64), Fail> {
    match (month, day) {
        (Some(mon), _) => {
            time::parse_month(mon).ok_or_else(|| invalid(format!("month {mon:?} is not YYYY-MM")))
        }
        (None, Some(d)) => {
            time::month_of(d).ok_or_else(|| invalid(format!("day {d:?} is not YYYY-MM-DD")))
        }
        (None, None) => {
            time::month_of(&ctx.day).ok_or_else(|| invalid("the host's day is malformed"))
        }
    }
}

/// The expenses and income of some records, in all and by category.
#[derive(Debug, Default)]
struct Totals {
    expenses: Sum,
    income: Sum,
    by_expense: BTreeMap<String, Sum>,
    by_income: BTreeMap<String, Sum>,
}

fn totals(rates: &mut Rates<'_>, main: &str, txns: &[Txn]) -> Result<Totals, Fail> {
    let mut out = Totals::default();
    for t in txns {
        let (all, by) = match t.kind.as_str() {
            "expense" => (&mut out.expenses, &mut out.by_expense),
            "income" => (&mut out.income, &mut out.by_income),
            _ => continue,
        };
        all.add(rates, t.amount, &t.currency, &t.day, main)?;
        let name = t.category.clone().unwrap_or_default();
        by.entry(name)
            .or_default()
            .add(rates, t.amount, &t.currency, &t.day, main)?;
    }
    Ok(out)
}

/// The expense and income stats of the month of `day`, as `finances_log` answers them.
///
/// # Errors
/// A store error.
pub fn month_stats(
    conn: &Connection,
    rates: &mut Rates<'_>,
    ctx: &Ctx,
    day: &str,
) -> Result<Value, Fail> {
    let (year, mon) = time::month_of(day).ok_or_else(|| invalid("a record's day is malformed"))?;
    let (from, to) = time::month_bounds(year, mon);
    let main = ctx.main();
    let t = totals(rates, &main, &txns_between(conn, &from, &to)?)?;
    let label = time::month_label(year, mon, ctx.ru);
    Ok(json!({
        "month": time::month_text(year, mon),
        "expenses": stat(&t.expenses, &main, ctx, &label),
        "income": stat(&t.income, &main, ctx, &label),
        "expenses_exact": exact_json(&t.expenses),
        "rates_missing": missing_json([&t.expenses, &t.income]),
    }))
}

fn percent(part: i64, total: i64) -> i64 {
    if total <= 0 {
        0
    } else {
        (part * 100 + total / 2) / total
    }
}

fn category_items(by: &BTreeMap<String, Sum>, main: &str, ctx: &Ctx) -> Vec<Value> {
    let total: i64 = by.values().map(|s| s.converted).sum();
    let mut rows: Vec<(&String, &Sum)> = by.iter().collect();
    rows.sort_by(|a, b| b.1.converted.cmp(&a.1.converted).then_with(|| a.0.cmp(b.0)));
    let exp = money::exponent(main).unwrap_or(2);
    rows.into_iter()
        .map(|(name, s)| {
            let permille = if total > 0 {
                s.converted * 1000 / total
            } else {
                0
            };
            let share = f64::from(i32::try_from(permille).unwrap_or(0)) / 1000.0;
            let mut detail = format!(
                "{} · {} %",
                money::shown(s.converted, main, ctx.ru),
                percent(s.converted, total)
            );
            if !s.left.is_empty() {
                let _ = write!(
                    detail,
                    " · {} {}",
                    ctx.say("no_rate", "no rate:"),
                    s.left_text(ctx.ru)
                );
            }
            json!({
                "name": name,
                "value": s.whole(main),
                "amount": money::exact(s.converted, exp),
                "share": share,
                "detail": detail,
            })
        })
        .collect()
}

/// An open deposit or debt: what is still owed with one counterparty in one currency.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Open {
    group: &'static str,
    counterparty: String,
    currency: String,
    amount: i64,
    since: String,
}

fn open_balances(conn: &Connection) -> Result<Vec<Open>, Fail> {
    let txns = txns_of_kinds(conn, &["deposit", "deposit_back", "debt", "debt_back"])?;
    let mut by: BTreeMap<(&'static str, String, String), Open> = BTreeMap::new();
    for t in &txns {
        let Some(group) = group_of(&t.kind, t.direction.as_deref()) else {
            continue;
        };
        let name = t.counterparty.clone().unwrap_or_default();
        let entry = by
            .entry((group, key_of(&name), t.currency.clone()))
            .or_insert_with(|| Open {
                group,
                counterparty: name,
                currency: t.currency.clone(),
                amount: 0,
                since: t.day.clone(),
            });
        if t.kind.ends_with("_back") {
            entry.amount -= t.amount;
        } else {
            if entry.amount <= 0 {
                entry.since.clone_from(&t.day);
            }
            entry.amount += t.amount;
        }
    }
    Ok(by.into_values().filter(|o| o.amount > 0).collect())
}

fn group_label(group: &str, ru: bool) -> &'static str {
    match (group, ru) {
        ("deposit", true) => russian::text("group.deposit"),
        ("deposit", false) => "deposit, owed back to me",
        ("lent", true) => russian::text("group.lent"),
        ("lent", false) => "lent, owed to me",
        (_, true) => russian::text("group.borrowed"),
        (_, false) => "borrowed, I owe",
    }
}

/// The open balances as items, and what is owed to the owner and by him in the main currency
/// at today's rate.
fn balances_of(
    conn: &Connection,
    rates: &mut Rates<'_>,
    ctx: &Ctx,
) -> Result<(Vec<Value>, Sum, Sum), Fail> {
    let main = ctx.main();
    let mut owed_to_me = Sum::default();
    let mut i_owe = Sum::default();
    let mut items = Vec::new();
    for o in open_balances(conn)? {
        let sum = if o.group == "borrowed" {
            &mut i_owe
        } else {
            &mut owed_to_me
        };
        sum.add(rates, o.amount, &o.currency, &ctx.day, &main)?;
        let exp = money::exponent(&o.currency).unwrap_or(2);
        items.push(json!({
            "name": o.counterparty,
            "group": o.group,
            "amount": money::exact(o.amount, exp),
            "currency": o.currency,
            "since": o.since,
            "detail": format!(
                "{} · {} · {} {}",
                money::shown(o.amount, &o.currency, ctx.ru),
                group_label(o.group, ctx.ru),
                ctx.say("since", "since"),
                o.since
            ),
        }));
    }
    Ok((items, owed_to_me, i_owe))
}

/// `finances_month`: the month's stats, its records, its expenses by category, the open
/// balances and the rates missing.
///
/// # Errors
/// A malformed day or month, a store error.
pub fn month(conn: &Connection, ctx: &Ctx, args: &MonthArgs) -> Result<Value, Fail> {
    let (year, mon) = month_from(ctx, args.day.as_deref(), args.month.as_deref())?;
    let (from, to) = time::month_bounds(year, mon);
    let main = ctx.main();
    let mut rates = Rates::new(conn);
    let txns = txns_between(conn, &from, &to)?;
    let t = totals(&mut rates, &main, &txns)?;
    let (balances, owed_to_me, i_owe) = balances_of(conn, &mut rates, ctx)?;
    let label = time::month_label(year, mon, ctx.ru);
    let records = txns
        .iter()
        .map(|x| txn_json(conn, &mut rates, ctx, x))
        .collect::<Result<Vec<_>, _>>()?;
    let open_note = ctx.say("open", "open");
    Ok(json!({
        "month": time::month_text(year, mon),
        "label": label,
        "main_currency": main,
        "expenses": stat(&t.expenses, &main, ctx, &label),
        "income": stat(&t.income, &main, ctx, &label),
        "owed_to_me": stat(&owed_to_me, &main, ctx, open_note),
        "i_owe": stat(&i_owe, &main, ctx, open_note),
        "exact": {"expenses": exact_json(&t.expenses), "income": exact_json(&t.income)},
        "records": records,
        "by_category": category_items(&t.by_expense, &main, ctx),
        "balances": balances,
        "rates_missing": missing_json([&t.expenses, &t.income, &owed_to_me, &i_owe]),
        "waiting": open_questions(conn, ctx)?.len(),
    }))
}

/// `finances_by_category`: the month's expenses (or income) per category, largest first, each
/// with its share.
///
/// # Errors
/// A malformed day, month or kind, a store error.
pub fn by_category(conn: &Connection, ctx: &Ctx, args: &ByCategoryArgs) -> Result<Value, Fail> {
    let (year, mon) = month_from(ctx, args.day.as_deref(), args.month.as_deref())?;
    let (from, to) = time::month_bounds(year, mon);
    let main = ctx.main();
    let mut rates = Rates::new(conn);
    let t = totals(&mut rates, &main, &txns_between(conn, &from, &to)?)?;
    let (by, sum) = match args.kind.as_str() {
        "expense" => (&t.by_expense, &t.expenses),
        "income" => (&t.by_income, &t.income),
        other => return Err(invalid(format!("kind {other:?} is expense or income"))),
    };
    Ok(json!({
        "month": time::month_text(year, mon),
        "label": time::month_label(year, mon, ctx.ru),
        "kind": args.kind,
        "total": stat(sum, &main, ctx, &time::month_label(year, mon, ctx.ru)),
        "items": category_items(by, &main, ctx),
        "rates_missing": missing_json([sum]),
    }))
}

/// `finances_balances`: the open deposits and debts, apart from any expense.
///
/// # Errors
/// A store error.
pub fn balances(conn: &Connection, ctx: &Ctx, _args: &BalancesArgs) -> Result<Value, Fail> {
    let mut rates = Rates::new(conn);
    let (items, owed_to_me, i_owe) = balances_of(conn, &mut rates, ctx)?;
    let main = ctx.main();
    let open_note = ctx.say("open", "open");
    Ok(json!({
        "items": items,
        "owed_to_me": stat(&owed_to_me, &main, ctx, open_note),
        "i_owe": stat(&i_owe, &main, ctx, open_note),
        "rates_missing": missing_json([&owed_to_me, &i_owe]),
    }))
}

fn day_or_today(ctx: &Ctx, day: Option<&str>) -> Result<String, Fail> {
    let day = day.map_or_else(|| ctx.day.clone(), str::to_owned);
    if time::parse_date(&day).is_none() {
        return Err(invalid(format!("day {day:?} is not YYYY-MM-DD")));
    }
    Ok(day)
}

/// The title of the expenses in the asked language.
fn expenses_word(ctx: &Ctx) -> &'static str {
    ctx.say("expenses", "Expenses")
}

/// `finances_period`: the expenses of each day over a period (30 days to `to` by default).
///
/// # Errors
/// A malformed day, a period outside 1 to 92 days, a store error.
pub fn period(conn: &Connection, ctx: &Ctx, args: &PeriodArgs) -> Result<Value, Fail> {
    let to = day_or_today(ctx, args.to.as_deref())?;
    let count = args.days.unwrap_or(30);
    if !(1..=92).contains(&count) {
        return Err(invalid("days is 1 to 92"));
    }
    let last = time::parse_date(&to).unwrap_or_default();
    let from = time::date(last - count + 1);
    let main = ctx.main();
    let mut rates = Rates::new(conn);
    let mut by_day: BTreeMap<String, Sum> = BTreeMap::new();
    let mut all = Sum::default();
    for t in txns_between(conn, &from, &to)? {
        if t.kind != "expense" {
            continue;
        }
        by_day.entry(t.day.clone()).or_default().add(
            &mut rates,
            t.amount,
            &t.currency,
            &t.day,
            &main,
        )?;
        all.add(&mut rates, t.amount, &t.currency, &t.day, &main)?;
    }
    let key = format!("{}, {main}", expenses_word(ctx));
    let empty = Sum::default();
    let days: Vec<Value> = (last - count + 1..=last)
        .map(|d| {
            let day = time::date(d);
            let s = by_day.get(&day).unwrap_or(&empty);
            json!({"day": day, "totals": {key.clone(): s.whole(&main)}})
        })
        .collect();
    Ok(json!({
        "from": from,
        "to": to,
        "main_currency": main,
        "metrics": [key.clone()],
        "days": days,
        "sums": {key: all.whole(&main)},
        "rates_missing": missing_json([&all]),
    }))
}

/// `finances_months`: the expenses of each month by category over months to `to` (six by
/// default), the largest categories first, and their total.
///
/// # Errors
/// A malformed month, a count outside 1 to 24, a store error.
pub fn months(conn: &Connection, ctx: &Ctx, args: &MonthsArgs) -> Result<Value, Fail> {
    let (year, mon) = match args.to.as_deref() {
        Some(t) if t.len() == 7 => month_from(ctx, None, Some(t))?,
        other => month_from(ctx, other, None)?,
    };
    let count = args.months.unwrap_or(6);
    if !(1..=24).contains(&count) {
        return Err(invalid("months is 1 to 24"));
    }
    let (first_y, first_m) = time::add_months(year, mon, 1 - count);
    let from = time::month_bounds(first_y, first_m).0;
    let to = time::month_bounds(year, mon).1;
    let main = ctx.main();
    let mut rates = Rates::new(conn);
    let mut cells: BTreeMap<(String, String), Sum> = BTreeMap::new();
    let mut per_cat: BTreeMap<String, Sum> = BTreeMap::new();
    let mut per_month: BTreeMap<String, Sum> = BTreeMap::new();
    let mut all = Sum::default();
    for t in txns_between(conn, &from, &to)? {
        if t.kind != "expense" {
            continue;
        }
        let month = t.day.get(..7).unwrap_or_default().to_owned();
        let cat = t.category.clone().unwrap_or_default();
        for s in [
            cells.entry((month.clone(), cat.clone())).or_default(),
            per_cat.entry(cat).or_default(),
            per_month.entry(month).or_default(),
            &mut all,
        ] {
            s.add(&mut rates, t.amount, &t.currency, &t.day, &main)?;
        }
    }
    let mut columns: Vec<(&String, &Sum)> = per_cat.iter().collect();
    columns.sort_by(|a, b| b.1.converted.cmp(&a.1.converted).then_with(|| a.0.cmp(b.0)));
    let total_key = ctx.say("total", "Total").to_owned();
    let empty = Sum::default();
    let mut rows = Vec::new();
    for i in 0..count {
        let (row_y, row_m) = time::add_months(first_y, first_m, i);
        let month = time::month_text(row_y, row_m);
        let mut row = Map::new();
        for (cat, _) in &columns {
            let s = cells
                .get(&(month.clone(), (*cat).clone()))
                .unwrap_or(&empty);
            row.insert((*cat).clone(), json!(s.whole(&main)));
        }
        let s = per_month.get(&month).unwrap_or(&empty);
        row.insert(total_key.clone(), json!(s.whole(&main)));
        rows.push(
            json!({"day": time::month_label(row_y, row_m, ctx.ru), "month": month, "totals": row}),
        );
    }
    let mut sums = Map::new();
    let mut metrics: Vec<String> = Vec::new();
    for (cat, s) in &columns {
        sums.insert((*cat).clone(), json!(s.whole(&main)));
        metrics.push((*cat).clone());
    }
    sums.insert(total_key.clone(), json!(all.whole(&main)));
    metrics.push(total_key);
    Ok(json!({
        "from": time::month_text(first_y, first_m),
        "to": time::month_text(year, mon),
        "main_currency": main,
        "metrics": metrics,
        "days": rows,
        "sums": sums,
        "rates_missing": missing_json([&all]),
    }))
}

/// `finances_day`: a day's records, expenses and income, and the open questions; the block of
/// the evening summary (ADR-0139).
///
/// # Errors
/// A malformed day, a store error.
pub fn day(conn: &Connection, ctx: &Ctx, args: &DayArgs) -> Result<Value, Fail> {
    let DayRecords {
        day,
        main,
        mut rates,
        txns,
        sums: t,
    } = day_records(conn, ctx, args)?;
    let records = txns
        .iter()
        .map(|x| txn_json(conn, &mut rates, ctx, x))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({
        "day": day,
        "main_currency": main,
        "expenses": stat(&t.expenses, &main, ctx, &day),
        "income": stat(&t.income, &main, ctx, &day),
        "exact": {"expenses": exact_json(&t.expenses), "income": exact_json(&t.income)},
        "records": records,
        "by_category": category_items(&t.by_expense, &main, ctx),
        "open": open_questions(conn, ctx)?,
        "rates_missing": missing_json([&t.expenses, &t.income]),
    }))
}

/// A day's records and their expense and income totals in the main currency.
struct DayRecords<'c> {
    day: String,
    main: String,
    rates: Rates<'c>,
    txns: Vec<Txn>,
    sums: Totals,
}

fn day_records<'c>(
    conn: &'c Connection,
    ctx: &Ctx,
    args: &DayArgs,
) -> Result<DayRecords<'c>, Fail> {
    let day = day_or_today(ctx, args.day.as_deref())?;
    let main = ctx.main();
    let mut rates = Rates::new(conn);
    let txns = txns_between(conn, &day, &day)?;
    let sums = totals(&mut rates, &main, &txns)?;
    Ok(DayRecords {
        day,
        main,
        rates,
        txns,
        sums,
    })
}

/// `finances_evening`: the evening summary's line of the day `finances_day` reads, one `notify`
/// event: the expenses and the income when any, each in the main currency with what lacked a
/// rate, and the count of open questions when any. It writes nothing.
///
/// # Errors
/// A malformed day, a store error.
pub fn evening(conn: &Connection, ctx: &Ctx, args: &DayArgs) -> Result<Done, Fail> {
    let d = day_records(conn, ctx, args)?;
    let mut line = format!(
        "{}: {}",
        expenses_word(ctx),
        sum_text(&d.sums.expenses, &d.main, ctx)
    );
    if !d.sums.income.is_empty() {
        let income = sum_text(&d.sums.income, &d.main, ctx);
        let _ = write!(line, ", {} {income}", kind_label("income", None, ctx.ru));
    }
    let open = open_questions(conn, ctx)?.len();
    if open > 0 {
        let questions = ctx.word("evening.open_questions", "open questions");
        let _ = write!(line, ", {questions}: {open}");
    }
    Ok(Done {
        result: json!({}),
        events: vec![notify(&line)],
    })
}

/// A sum as the owner reads it: the converted part in `main`, then what lacked a rate.
fn sum_text(sum: &Sum, main: &str, ctx: &Ctx) -> String {
    let mut text = money::shown(sum.converted, main, ctx.ru);
    if let Some(note) = stat(sum, main, ctx, "")["note"].as_str() {
        let _ = write!(text, " ({note})");
    }
    text
}

/// The rates the records of this month and the last one lack, for `finances_rate`.
///
/// # Errors
/// A store error.
pub fn missing_rates(conn: &Connection, ctx: &Ctx) -> Result<Value, Fail> {
    let (year, mon) =
        time::month_of(&ctx.day).ok_or_else(|| invalid("the host's day is malformed"))?;
    let (prev_y, prev_m) = time::add_months(year, mon, -1);
    let from = time::month_bounds(prev_y, prev_m).0;
    let main = ctx.main();
    let mut rates = Rates::new(conn);
    let mut all = Sum::default();
    for t in txns_between(conn, &from, &ctx.day)? {
        all.add(&mut rates, t.amount, &t.currency, &t.day, &main)?;
    }
    Ok(missing_json([&all]))
}
