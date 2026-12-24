//! The owner's kinds and goals (ADR-0147 sections 4, 5 and 9): the list and the form of
//! Settings → Plugins, a kind created or changed only when the owner asks or saves it, and a goal
//! by day or week from a day on.

use rusqlite::{Connection, params};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};

use paseka_contracts::generated::c12::RefusalCode;

use crate::store::key_of;
use crate::tools::{
    Ctx, Fail, Goal, Kind, PERIODS, SHOWN, UNITS, all_kinds, find_kind, goal_on, internal, invalid,
    judged_on, kind_by_id, not_found, unit_label, unit_of,
};
use crate::{amount, report, russian, source, time};

/// The longest name of a kind.
const NAME_MAX: usize = 60;

/// Some(value) for a key that is present, null included; the default None for an absent one.
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

/// The arguments of `activity_kinds`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KindsArgs {
    #[serde(default)]
    query: Option<String>,
}

/// The arguments of `activity_kind_upsert`: the kind by its id or name, and each field to set.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpsertArgs {
    #[serde(default)]
    id: Option<i64>,
    name: String,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    aggregate: Option<String>,
    #[serde(default)]
    aliases: Option<Value>,
    #[serde(default)]
    one_go: Option<Value>,
    #[serde(default)]
    archived: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    goal_day: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    goal_week: Option<Value>,
    /// The form sends back the unit's label it showed; it is not stored.
    #[serde(default, rename = "unit_label")]
    _unit_label: Option<String>,
    /// The built-in kind (`steps`, `running`) the form offers to turn on (ADR-0152).
    #[serde(default)]
    builtin: Option<String>,
    /// Whether the tables show the kind: `auto`, `always` or `never`.
    #[serde(default)]
    shown: Option<String>,
}

/// The arguments of `activity_goal_set`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalArgs {
    kind: String,
    period: String,
    #[serde(default)]
    min: Option<Value>,
    #[serde(default)]
    max: Option<Value>,
    #[serde(default)]
    clear: bool,
    #[serde(default)]
    from: Option<String>,
}

/// A kind's name checked: trimmed, not empty, not too long.
fn name_of(name: &str) -> Result<String, Fail> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(invalid("a kind has a name in the owner's words"));
    }
    if name.chars().count() > NAME_MAX {
        return Err(invalid(format!(
            "a kind's name is at most {NAME_MAX} characters"
        )));
    }
    Ok(name)
}

/// How a day adds up, checked.
fn aggregate_of(text: &str) -> Result<String, Fail> {
    match text.trim() {
        "sum" | "" => Ok("sum".to_owned()),
        "max" => Ok("max".to_owned()),
        other => Err(invalid(format!(
            "aggregate {other:?} is sum (the day's entries add up) or max (the best one counts)"
        ))),
    }
}

/// Whether the tables show a kind, checked: one of [`SHOWN`].
fn shown_of(text: &str) -> Result<String, Fail> {
    let text = text.trim();
    if SHOWN.contains(&text) {
        Ok(text.to_owned())
    } else {
        Err(invalid(format!(
            "shown {text:?} is auto (shown while active: an entry in the last 30 days or a goal), \
             always or never (shown only in a period with its entries)"
        )))
    }
}

/// A unit checked: one of the known units or a free one of at most 30 characters.
fn unit_checked(word: &str) -> Result<String, Fail> {
    let unit = unit_of(word);
    if unit.chars().count() > 30 {
        return Err(invalid("a unit is at most 30 characters"));
    }
    Ok(unit)
}

/// A flag given as a boolean or its text.
fn flag_of(value: &Value, what: &str) -> Result<bool, Fail> {
    let wrong = || invalid(format!("{what} is true or false"));
    match value {
        Value::Null => Ok(false),
        Value::Bool(b) => Ok(*b),
        Value::String(s) => match s.as_str() {
            "true" => Ok(true),
            "false" | "" => Ok(false),
            _ => Err(wrong()),
        },
        _ => Err(wrong()),
    }
}

/// Aliases given as a list or as text separated by commas, as keys, without the name's own.
fn aliases_of(value: &Value, name_key: &str) -> Result<Vec<String>, Fail> {
    let words: Vec<String> = match value {
        Value::Null => Vec::new(),
        Value::String(text) => text.split([',', ';']).map(key_of).collect(),
        Value::Array(items) => items
            .iter()
            .map(|v| {
                v.as_str()
                    .map(key_of)
                    .ok_or_else(|| invalid("an alias is text"))
            })
            .collect::<Result<_, _>>()?,
        _ => return Err(invalid("aliases are a list or text separated by commas")),
    };
    let mut out: Vec<String> = Vec::new();
    for word in words {
        if !word.is_empty() && word != name_key && !out.contains(&word) {
            out.push(word);
        }
    }
    if out.len() > 20 {
        return Err(invalid("a kind has at most 20 aliases"));
    }
    Ok(out)
}

/// A name or alias of another kind than `except` that `key` takes.
fn taken_by(all: &[Kind], key: &str, except: Option<i64>) -> Option<String> {
    all.iter()
        .filter(|k| Some(k.id) != except)
        .find(|k| k.key == key || k.aliases.iter().any(|a| a == key))
        .map(|k| k.name.clone())
}

/// The labels of the form's fields in the asked language.
fn labels(ctx: &Ctx) -> Value {
    json!({
        "name": ctx.say("field.name", "Name"),
        "unit": ctx.say("field.unit", "Unit"),
        "aggregate": ctx.say("field.aggregate", "How a day adds up"),
        "goal_day": ctx.say("field.goal_day", "Daily goal"),
        "goal_week": ctx.say("field.goal_week", "Weekly goal"),
        "aliases": ctx.say("field.aliases", "Other names, comma-separated"),
        "one_go": ctx.say("field.one_go", "Goal done in one go"),
        "archived": ctx.say("field.archived", "Archived"),
        "shown": ctx.word("shown", "Show in tables"),
    })
}

/// The choices of the form's unit and aggregate, the kind's own free unit among them.
fn choices(ctx: &Ctx, unit: &str) -> Value {
    let names = |u: &str| -> String {
        match (u, ctx.ru) {
            ("count", true) => russian::text("units.count").to_owned(),
            ("steps", true) => russian::text("units.steps").to_owned(),
            ("min", true) => russian::text("units.min").to_owned(),
            ("km", true) => russian::text("units.km").to_owned(),
            ("m", true) => russian::text("units.m").to_owned(),
            ("count", false) => "times".to_owned(),
            ("min", false) => "minutes".to_owned(),
            ("km", false) => "kilometres".to_owned(),
            ("m", false) => "metres".to_owned(),
            _ => u.to_owned(),
        }
    };
    let mut units: Vec<Value> = UNITS
        .iter()
        .map(|u| json!({"value": u, "label": names(u)}))
        .collect();
    if !unit.is_empty() && !UNITS.contains(&unit) {
        units.push(json!({"value": unit, "label": unit}));
    }
    json!({
        "unit": units,
        "aggregate": [
            {"value": "sum", "label": ctx.say("aggregate.sum", "the day's total")},
            {"value": "max", "label": ctx.say("aggregate.max", "the best result")},
        ],
        "shown": [
            {"value": "auto", "label": ctx.word("shown_auto", "if active (an entry in 30 days)")},
            {"value": "always", "label": ctx.word("shown_always", "always")},
            {"value": "never", "label": ctx.word("shown_never", "only in a period with its entries")},
        ],
    })
}

/// The order of the form's fields.
const ORDER: [&str; 9] = [
    "name",
    "unit",
    "aggregate",
    "goal_day",
    "goal_week",
    "aliases",
    "shown",
    "one_go",
    "archived",
];

/// A kind as the list and the form of Settings → Plugins show it: its fields, its daily and weekly
/// minimum in force today, the labels, the choices and the order of the form.
///
/// # Errors
/// A store error.
pub fn kind_json(conn: &Connection, ctx: &Ctx, k: &Kind) -> Result<Value, Fail> {
    // The form sends every field back; `builtin` is shown by the name only.
    let goal = |period: &str| -> Result<Value, Fail> {
        Ok(goal_on(conn, k.id, period, &ctx.day)?
            .and_then(|g| g.min.or(g.max))
            .map_or(Value::Null, amount::number))
    };
    Ok(json!({
        "id": k.id,
        "name": k.name,
        "unit": k.unit,
        "unit_label": unit_label(&k.unit, ctx.ru),
        "aggregate": k.aggregate,
        "goal_day": goal("day")?,
        "goal_week": goal("week")?,
        "aliases": k.aliases.join(", "),
        "one_go": k.one_go,
        "archived": k.archived,
        "shown": k.shown,
        "builtin": k.builtin,
        "labels": labels(ctx),
        "choices": choices(ctx, &k.unit),
        "order": ORDER,
    }))
}

/// A kind the owner has not got, as the form offers it to fill in and save; a built-in kind's
/// name comes with its unit and its key.
fn new_kind_json(ctx: &Ctx, name: &str) -> Value {
    let builtin = source::builtin_of_name(name);
    let unit = builtin.map_or("count", |b| b.unit);
    json!({
        "id": null,
        "name": name,
        "unit": unit,
        "builtin": builtin.map(|b| b.key),
        "aggregate": "sum",
        "goal_day": null,
        "goal_week": null,
        "aliases": "",
        "one_go": false,
        "archived": false,
        "shown": "auto",
        "labels": labels(ctx),
        "choices": choices(ctx, unit),
        "order": ORDER,
    })
}

/// The built-in kinds the owner may turn on by hand and has not (ADR-0152): "Steps".
fn offers(conn: &Connection, ctx: &Ctx) -> Result<Vec<Value>, Fail> {
    let mut out = Vec::new();
    for b in source::BUILTINS.iter().filter(|b| b.manual) {
        if source::kind_of_builtin(conn, b.key)?.is_none()
            && find_kind(conn, b.name(ctx.ru))?.is_none()
        {
            out.push(new_kind_json(ctx, b.name(ctx.ru)));
        }
    }
    Ok(out)
}

/// A built-in kind's unit is kept: "Steps" stays in steps (or times).
fn builtin_unit_kept(found: Option<&Kind>, unit: Option<&str>) -> Result<(), Fail> {
    if let Some(k) = found
        && let Some(b) = k.builtin.as_deref().and_then(source::builtin)
        && let Some(unit) = unit
        && !b.fits(unit)
    {
        return Err(invalid(format!(
            "{:?} is built in: its unit is steps (or times)",
            k.name
        )));
    }
    Ok(())
}

/// Marks the new kind `id` named `name` as the built-in kind its name means, or `asked`, when
/// that built-in kind is not on yet and the kind's unit can hold it.
fn mark_builtin(conn: &Connection, id: i64, name: &str, asked: Option<&str>) -> Result<(), Fail> {
    let unit: String = conn.query_row("SELECT unit FROM kind WHERE id = ?1", params![id], |r| {
        r.get(0)
    })?;
    let Some(b) = asked
        .and_then(source::builtin)
        .or_else(|| source::builtin_of_name(name))
    else {
        return Ok(());
    };
    if b.fits(&unit) && source::kind_of_builtin(conn, b.key)?.is_none() {
        conn.execute(
            "UPDATE kind SET builtin = ?2 WHERE id = ?1",
            params![id, b.key],
        )?;
    }
    Ok(())
}

/// Every kind as [`kind_json`], archived ones last.
///
/// # Errors
/// A store error.
pub fn items(conn: &Connection, ctx: &Ctx) -> Result<Vec<Value>, Fail> {
    let mut all = all_kinds(conn)?;
    all.sort_by_key(|k| k.archived);
    all.iter().map(|k| kind_json(conn, ctx, k)).collect()
}

/// `activity_kinds`: the owner's kinds with their goals today; with `query`, those whose name or
/// alias holds it, and a kind of that name to create when the owner has none.
///
/// # Errors
/// A store error.
pub fn kinds(conn: &Connection, ctx: &Ctx, args: &KindsArgs) -> Result<Value, Fail> {
    let query = args.query.as_deref().map_or_else(String::new, key_of);
    let mut all = all_kinds(conn)?;
    all.sort_by_key(|k| k.archived);
    let mut out = Vec::new();
    let mut exact = false;
    for k in &all {
        let hit = query.is_empty()
            || k.key.contains(&query)
            || k.aliases.iter().any(|a| a.contains(&query));
        exact |= k.key == query || k.aliases.contains(&query);
        if hit {
            out.push(kind_json(conn, ctx, k)?);
        }
    }
    let mut hint = ctx.say(
        "hint.find",
        "Find a kind by its name, or type a new one to create it; the daily and weekly goals are under «Edit».",
    );
    if query.is_empty() {
        let offered = offers(conn, ctx)?;
        if !offered.is_empty() {
            hint = ctx.say(
                "hint.builtin",
                "«Steps» and «Running» are built in: they appear by themselves with a watch. Turn «Steps» on by hand with «Edit» → «Save». For a new kind, type its name in the search.",
            );
        }
        out.extend(offered);
    }
    if !query.is_empty() && !exact {
        let name = args.query.as_deref().map_or_else(String::new, |q| {
            q.split_whitespace().collect::<Vec<_>>().join(" ")
        });
        if name_of(&name).is_ok() {
            out.push(new_kind_json(ctx, &name));
            hint = ctx.say(
                "hint.new",
                "No such kind yet: press «Edit», fill it in and save to create it.",
            );
        }
    }
    let mut result = Map::new();
    result.insert("items".to_owned(), Value::Array(out));
    result.insert("hint".to_owned(), json!(hint));
    Ok(Value::Object(result))
}

/// Sets the goal of `kind` for `period` from `from` on: `bounds` none clears it.
fn set_goal(
    conn: &Connection,
    ctx: &Ctx,
    kind: i64,
    period: &str,
    bounds: Option<Goal>,
    from: &str,
) -> Result<(), Fail> {
    let (min, max) = bounds.map_or((None, None), |g| (g.min, g.max));
    conn.execute(
        "INSERT INTO goal (kind_id, period, min_milli, max_milli, valid_from, set_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![kind, period, min, max, from, ctx.now],
    )?;
    Ok(())
}

/// The minimum of a form's goal field over the goal in force: empty clears it, a number sets the
/// minimum and keeps a maximum.
fn form_goal(
    conn: &Connection,
    ctx: &Ctx,
    kind: i64,
    period: &str,
    value: &Value,
) -> Result<(), Fail> {
    let now = goal_on(conn, kind, period, &ctx.day)?;
    let text = amount::text_of(value).unwrap_or_default();
    if value.is_null() || text.trim().is_empty() {
        if now.is_some() {
            set_goal(conn, ctx, kind, period, None, &ctx.day)?;
        }
        return Ok(());
    }
    let min = amount::parse(&text).map_err(|e| invalid(format!("goal_{period}: {e}")))?;
    let max = now.and_then(|g| g.max).filter(|max| *max >= min);
    let next = Goal {
        min: Some(min),
        max,
    };
    if now != Some(next) {
        set_goal(conn, ctx, kind, period, Some(next), &ctx.day)?;
    }
    Ok(())
}

/// `activity_kind_upsert`: creates the kind the owner names or changes his kind by its id or
/// name; from the form also its daily and weekly goal.
///
/// # Errors
/// An empty or taken name or alias, an unknown aggregate, an invalid goal, no such id.
pub fn upsert(conn: &mut Connection, ctx: &Ctx, args: &UpsertArgs) -> Result<Value, Fail> {
    let given = name_of(&args.name)?;
    let tx = conn.transaction()?;
    let all = all_kinds(&tx)?;
    let found = match args.id {
        Some(id) => Some(kind_by_id(&tx, id)?.ok_or_else(|| not_found(format!("no kind {id}")))?),
        None => find_kind(&tx, &given)?,
    };
    // A kind found by one of its other names keeps its own name; only its id renames it.
    let (name, key) = match &found {
        Some(k) if args.id.is_none() && k.key != key_of(&given) => (k.name.clone(), k.key.clone()),
        _ => (given.clone(), key_of(&given)),
    };
    let except = found.as_ref().map(|k| k.id);
    if let Some(other) = taken_by(&all, &key, except) {
        return Err(Fail {
            code: RefusalCode::Duplicate,
            message: format!("{name:?} is already the kind {other:?} or one of its names"),
        });
    }
    let aliases = match &args.aliases {
        Some(v) => Some(aliases_of(v, &key)?),
        None => None,
    };
    for alias in aliases.iter().flatten() {
        if let Some(other) = taken_by(&all, alias, except) {
            return Err(Fail {
                code: RefusalCode::Duplicate,
                message: format!("the alias {alias:?} is already the kind {other:?}"),
            });
        }
    }
    let unit = args.unit.as_deref().map(unit_checked).transpose()?;
    let aggregate = args.aggregate.as_deref().map(aggregate_of).transpose()?;
    let one_go = args
        .one_go
        .as_ref()
        .map(|v| flag_of(v, "one_go"))
        .transpose()?;
    let archived = args
        .archived
        .as_ref()
        .map(|v| flag_of(v, "archived"))
        .transpose()?;
    let shown = args.shown.as_deref().map(shown_of).transpose()?;
    let encode =
        |a: &Vec<String>| serde_json::to_string(a).map_err(|e| internal(format!("encode: {e}")));
    builtin_unit_kept(found.as_ref(), unit.as_deref())?;
    let (id, created) = if let Some(k) = &found {
        tx.execute(
            "UPDATE kind SET key = ?2, name = ?3, unit = ?4, aggregate = ?5, aliases = ?6,
                             one_go = ?7, archived = ?8, shown = ?9 WHERE id = ?1",
            params![
                k.id,
                key,
                name,
                unit.unwrap_or_else(|| k.unit.clone()),
                aggregate.unwrap_or_else(|| k.aggregate.clone()),
                encode(aliases.as_ref().unwrap_or(&k.aliases))?,
                one_go.unwrap_or(k.one_go),
                archived.unwrap_or(k.archived),
                shown.unwrap_or_else(|| k.shown.clone()),
            ],
        )?;
        (k.id, false)
    } else {
        let position: i64 =
            tx.query_row("SELECT IFNULL(MAX(position), 0) + 1 FROM kind", [], |r| {
                r.get(0)
            })?;
        tx.execute(
            "INSERT INTO kind (key, name, aliases, unit, aggregate, one_go, archived, position,
                               origin, created_at, shown)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'owner', ?9, ?10)",
            params![
                key,
                name,
                encode(&aliases.unwrap_or_default())?,
                unit.unwrap_or_else(|| "count".to_owned()),
                aggregate.unwrap_or_else(|| "sum".to_owned()),
                one_go.unwrap_or(false),
                archived.unwrap_or(false),
                position,
                ctx.now,
                shown.unwrap_or_else(|| "auto".to_owned()),
            ],
        )?;
        let id = tx.last_insert_rowid();
        mark_builtin(&tx, id, &name, args.builtin.as_deref())?;
        (id, true)
    };
    if let Some(value) = &args.goal_day {
        form_goal(&tx, ctx, id, "day", value)?;
    }
    if let Some(value) = &args.goal_week {
        form_goal(&tx, ctx, id, "week", value)?;
    }
    let k = kind_by_id(&tx, id)?.ok_or_else(|| internal("the kind just saved is gone"))?;
    let saved = kind_json(&tx, ctx, &k)?;
    let all = items(&tx, ctx)?;
    tx.commit()?;
    Ok(json!({"saved": saved, "created": created, "items": all}))
}

/// `activity_goal_set`: the goal of a kind by day or week, a minimum and an optional maximum, from
/// a day on (today by default); `clear` removes it from that day. Past days keep the goal they had.
///
/// # Errors
/// No such kind, an archived one, a period other than day or week, no bound, bounds out of order.
pub fn goal_set(conn: &mut Connection, ctx: &Ctx, args: &GoalArgs) -> Result<Value, Fail> {
    if !PERIODS.contains(&args.period.as_str()) {
        return Err(invalid(format!(
            "period {:?} is day or week (the owner's choice: no month)",
            args.period
        )));
    }
    let from = match args.from.as_deref() {
        Some(day) => {
            time::parse_date(day)
                .ok_or_else(|| invalid(format!("from {day:?} is not YYYY-MM-DD")))?;
            day.to_owned()
        }
        None => ctx.day.clone(),
    };
    let tx = conn.transaction()?;
    let k = find_kind(&tx, &args.kind)?.ok_or_else(|| {
        not_found(format!(
            "no kind {:?}; the owner's are: {}. A new kind is created only when the owner says so",
            args.kind,
            crate::tools::kind_names(&tx).unwrap_or_default()
        ))
    })?;
    if k.archived {
        return Err(invalid(format!(
            "the kind {:?} is archived; bring it back with activity_kind_upsert first",
            k.name
        )));
    }
    let bound = |v: Option<&Value>, what: &str| -> Result<Option<i64>, Fail> {
        match v {
            None | Some(Value::Null) => Ok(None),
            Some(v) => amount::parse_value(v)
                .map(Some)
                .map_err(|e| invalid(format!("{what}: {e}"))),
        }
    };
    let bounds = if args.clear {
        None
    } else {
        let min = bound(args.min.as_ref(), "min")?;
        let max = bound(args.max.as_ref(), "max")?;
        if min.is_none() && max.is_none() {
            return Err(invalid(
                "a goal names min, max or both; clear = true removes it",
            ));
        }
        if let (Some(lo), Some(hi)) = (min, max)
            && lo > hi
        {
            return Err(invalid("min is above max"));
        }
        Some(Goal { min, max })
    };
    set_goal(&tx, ctx, k.id, &args.period, bounds, &from)?;
    let today: Vec<Value> = judged_on(&tx, ctx.today())?
        .iter()
        .filter(|j| j.kind.id == k.id)
        .map(|j| report::goal_item(j, ctx))
        .collect();
    tx.commit()?;
    Ok(json!({
        "goal": {
            "kind": k.name,
            "period": args.period,
            "min": bounds.and_then(|g| g.min).map(amount::number),
            "max": bounds.and_then(|g| g.max).map(amount::number),
            "valid_from": from,
            "cleared": bounds.is_none(),
        },
        "today": today,
    }))
}

/// Creates the kind `name` the owner said yes to, with `unit` (`count` by default) and
/// `aggregate` (`sum` by default); answers its id.
///
/// # Errors
/// An empty or taken name, an unknown aggregate, a unit too long.
pub fn create(
    conn: &Connection,
    ctx: &Ctx,
    name: &str,
    unit: Option<&str>,
    aggregate: Option<&str>,
) -> Result<i64, Fail> {
    let name = name_of(name)?;
    let key = key_of(&name);
    if let Some(other) = taken_by(&all_kinds(conn)?, &key, None) {
        return Err(Fail {
            code: RefusalCode::Duplicate,
            message: format!("{name:?} is already the kind {other:?} or one of its names"),
        });
    }
    let unit = unit_checked(unit.unwrap_or("count"))?;
    let aggregate = aggregate_of(aggregate.unwrap_or("sum"))?;
    let position: i64 =
        conn.query_row("SELECT IFNULL(MAX(position), 0) + 1 FROM kind", [], |r| {
            r.get(0)
        })?;
    conn.execute(
        "INSERT INTO kind (key, name, aliases, unit, aggregate, one_go, archived, position, origin,
                           created_at)
         VALUES (?1, ?2, '[]', ?3, ?4, 0, 0, ?5, 'owner', ?6)",
        params![key, name, unit, aggregate, position, ctx.now],
    )?;
    let id = conn.last_insert_rowid();
    mark_builtin(conn, id, &name, None)?;
    Ok(id)
}
