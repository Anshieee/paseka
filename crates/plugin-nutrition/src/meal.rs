//! Meals: the items of one resolved to grams and nutrients, its record and its corrections.

use std::collections::{BTreeMap, BTreeSet};

use paseka_contracts::generated::c12::RefusalCode;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::catalogue::{Product, product_by_id, resolve_product, valid_source};
use crate::report::day_view;
use crate::tools::{Ctx, Done, Fail, internal, invalid, json_text, not_found};
use crate::values::{self, Total, Values};
use crate::waiting::ask_defaulted;
use crate::{layer, time};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ItemArgs {
    product: Option<String>,
    product_id: Option<i64>,
    dish_id: Option<i64>,
    description: Option<String>,
    pub(crate) amount: Option<f64>,
    pub(crate) unit: Option<String>,
    #[serde(default)]
    values: Values,
    #[serde(default)]
    estimate: bool,
    #[serde(default)]
    estimates: Vec<String>,
    source: Option<String>,
}

/// One resolved item of a meal or a dish.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Item {
    pub(crate) product_id: Option<i64>,
    pub(crate) dish_id: Option<i64>,
    pub(crate) description: String,
    amount: Option<f64>,
    unit: Option<String>,
    pub(crate) grams: Option<f64>,
    share: Option<f64>,
    pub(crate) values: Values,
    pub(crate) estimates: BTreeSet<String>,
    pub(crate) source: String,
    fingerprint: String,
}

/// The grams of `amount` `unit` of `product`.
fn grams_of(
    n: usize,
    product: &Product,
    amount: Option<f64>,
    unit: Option<&str>,
) -> Result<f64, Fail> {
    let need = |what: Option<f64>, name: &str| {
        what.ok_or_else(|| {
            invalid(format!(
                "item {n}: {} has no {name}; give the amount in g",
                product.name
            ))
        })
    };
    let grams = match unit {
        None | Some("g" | "ml") => match amount {
            Some(a) => a,
            None => need(product.portion, "default portion")?,
        },
        Some("piece") => amount.unwrap_or(1.0) * need(product.piece_g, "piece weight")?,
        Some("portion") => amount.unwrap_or(1.0) * need(product.portion, "default portion")?,
        Some(other) => {
            return Err(invalid(format!(
                "item {n}: unit {other} is not g, ml, piece or portion"
            )));
        }
    };
    if !(grams.is_finite() && grams > 0.0) {
        return Err(invalid(format!("item {n}: the amount must be above 0")));
    }
    Ok(grams)
}

fn resolve_catalogue(conn: &Connection, n: usize, arg: &ItemArgs) -> Result<Item, Fail> {
    let product = match (arg.product_id, arg.product.as_deref()) {
        (Some(id), _) => product_by_id(conn, id)?
            .ok_or_else(|| not_found(format!("item {n}: no product {id}")))?,
        (None, Some(name)) => resolve_product(conn, name)?.ok_or_else(|| {
            not_found(format!(
                "item {n}: no product {name:?} in the catalogue; find it with nutrition_find, add it with nutrition_product_upsert, or log it with a description and its values"
            ))
        })?,
        (None, None) => return Err(internal("no product")),
    };
    let grams = grams_of(n, &product, arg.amount, arg.unit.as_deref())?;
    let mut values = values::scaled(&product.per_100, grams / 100.0);
    let mut estimates: BTreeSet<String> = product
        .sources
        .iter()
        .filter(|(k, s)| s.as_str() == "estimate" && values.contains_key(*k))
        .map(|(k, _)| k.clone())
        .collect();
    for (k, v) in &arg.values {
        values.insert(k.clone(), *v);
        estimates.remove(k);
    }
    if arg.estimate {
        estimates.extend(
            arg.values
                .iter()
                .filter(|(_, v)| v.is_some())
                .map(|(k, _)| k.clone()),
        );
    }
    estimates.extend(arg.estimates.iter().cloned());
    Ok(Item {
        product_id: Some(product.id),
        dish_id: None,
        description: arg
            .description
            .clone()
            .unwrap_or_else(|| product.name.clone()),
        amount: arg.amount,
        unit: Some(arg.unit.clone().unwrap_or_else(|| product.unit.clone())),
        grams: Some(values::round(grams)),
        share: None,
        values,
        estimates,
        source: format!("catalogue:{}@{}", product.key, product.version),
        fingerprint: format!("p{}:{grams:.0}", product.key),
    })
}

fn resolve_dish(conn: &Connection, n: usize, id: i64, arg: &ItemArgs) -> Result<Item, Fail> {
    let row = conn
        .query_row(
            "SELECT name, totals, estimates, cooked_g FROM dish WHERE id = ?1",
            params![id],
            |r| {
                let totals: String = r.get(1)?;
                let estimates: String = r.get(2)?;
                let totals: Values = serde_json::from_str(&totals).unwrap_or_default();
                let estimates: BTreeSet<String> =
                    serde_json::from_str(&estimates).unwrap_or_default();
                Ok((r.get::<_, String>(0)?, totals, estimates))
            },
        )
        .optional()?;
    let (name, totals, estimates) =
        row.ok_or_else(|| not_found(format!("item {n}: no dish {id}")))?;
    let cooked: Option<f64> = conn.query_row(
        "SELECT cooked_g FROM dish WHERE id = ?1",
        params![id],
        |r| r.get(0),
    )?;
    let amount = arg
        .amount
        .ok_or_else(|| invalid(format!("item {n}: a dish item needs an amount")))?;
    let (share, grams) = match arg.unit.as_deref() {
        Some("share") => (amount, cooked.map(|c| c * amount)),
        None | Some("g") => {
            let cooked = cooked.ok_or_else(|| {
                invalid(format!(
                    "item {n}: dish {id} has no cooked weight; give the amount as unit share (0-1) or set cooked_g"
                ))
            })?;
            (amount / cooked, Some(amount))
        }
        Some(other) => return Err(invalid(format!("item {n}: unit {other} is not g or share"))),
    };
    if !(share.is_finite() && share > 0.0 && share <= 1.0) {
        return Err(invalid(format!(
            "item {n}: the share of a dish must be above 0 and at most 1"
        )));
    }
    Ok(Item {
        product_id: None,
        dish_id: Some(id),
        description: arg.description.clone().unwrap_or(name),
        amount: Some(amount),
        unit: Some(arg.unit.clone().unwrap_or_else(|| "g".to_owned())),
        grams: grams.map(values::round),
        share: Some(share),
        values: values::scaled(&totals, share),
        estimates,
        source: format!("dish:{id}"),
        fingerprint: format!("d{id}:{share:.3}"),
    })
}

fn resolve_free(n: usize, arg: &ItemArgs) -> Result<Item, Fail> {
    let description = arg
        .description
        .clone()
        .filter(|d| !d.trim().is_empty())
        .ok_or_else(|| {
            invalid(format!(
                "item {n}: name a product, a dish or give a description"
            ))
        })?;
    let missing = values::missing(&arg.values);
    if !missing.is_empty() {
        return Err(invalid(format!(
            "item {n}: {} missing; give each of the seven values as a number (a best guess marked an estimate when not known, never null)",
            missing.join(", ")
        )));
    }
    let mut estimates: BTreeSet<String> = arg.estimates.iter().cloned().collect();
    if arg.estimate {
        estimates.extend(
            arg.values
                .iter()
                .filter(|(_, v)| v.is_some())
                .map(|(k, _)| k.clone()),
        );
    }
    let source = arg
        .source
        .clone()
        .unwrap_or_else(|| if arg.estimate { "estimate" } else { "owner" }.to_owned());
    if !valid_source(&source) {
        return Err(invalid(format!(
            "item {n}: source must be owner, label, off:<barcode> or estimate"
        )));
    }
    let energy = arg
        .values
        .get("energy_kcal")
        .copied()
        .flatten()
        .unwrap_or(-1.0);
    Ok(Item {
        product_id: None,
        dish_id: None,
        fingerprint: format!("f{}:{energy:.0}", description.trim().to_lowercase()),
        description,
        amount: arg.amount,
        unit: arg.unit.clone(),
        grams: arg
            .amount
            .filter(|_| matches!(arg.unit.as_deref(), None | Some("g" | "ml"))),
        share: None,
        values: arg.values.clone(),
        estimates,
        source,
    })
}

fn resolve(conn: &Connection, n: usize, arg: &ItemArgs) -> Result<Item, Fail> {
    let what = format!("item {n}");
    values::check(&arg.values, &what).map_err(invalid)?;
    for k in &arg.estimates {
        if !values::is_nutrient(k) {
            return Err(invalid(format!("{what}: estimate {k} is not a nutrient")));
        }
    }
    if let Some(a) = arg.amount
        && !(a.is_finite() && a > 0.0)
    {
        return Err(invalid(format!("{what}: the amount must be above 0")));
    }
    match (
        arg.product_id.is_some() || arg.product.is_some(),
        arg.dish_id,
    ) {
        (true, Some(_)) => Err(invalid(format!("{what}: a product or a dish, not both"))),
        (true, None) => resolve_catalogue(conn, n, arg),
        (false, Some(id)) => resolve_dish(conn, n, id, arg),
        (false, None) => resolve_free(n, arg),
    }
}

pub(crate) fn resolve_all(conn: &Connection, args: &[ItemArgs]) -> Result<Vec<Item>, Fail> {
    if args.is_empty() {
        return Err(invalid("a meal needs at least one item"));
    }
    args.iter()
        .enumerate()
        .map(|(i, arg)| resolve(conn, i + 1, arg))
        .collect()
}

fn fingerprint(items: &[Item]) -> String {
    let mut parts: Vec<&str> = items.iter().map(|i| i.fingerprint.as_str()).collect();
    parts.sort_unstable();
    parts.join("|")
}

fn insert_items(conn: &Connection, meal: i64, items: &[Item]) -> Result<(), Fail> {
    for (pos, item) in items.iter().enumerate() {
        let estimates: Vec<&String> = item.estimates.iter().collect();
        conn.execute(
            "INSERT INTO meal_item (meal_id, pos, product_id, dish_id, description, amount, unit,
                                    grams, share, nutrients, estimates, source)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                meal,
                i64::try_from(pos + 1).unwrap_or(i64::MAX),
                item.product_id,
                item.dish_id,
                item.description,
                item.amount,
                item.unit,
                item.grams,
                item.share,
                json_text(&item.values)?,
                json_text(&estimates)?,
                item.source
            ],
        )?;
        if let (Some(dish), Some(share)) = (item.dish_id, item.share) {
            conn.execute(
                "UPDATE dish SET eaten_share = eaten_share + ?1 WHERE id = ?2",
                params![share, dish],
            )?;
        }
    }
    Ok(())
}

/// Removes a meal's items, giving their dish shares back.
fn delete_items(conn: &Connection, meal: i64) -> Result<(), Fail> {
    conn.execute(
        "UPDATE dish SET eaten_share = MAX(0, eaten_share - COALESCE(
           (SELECT SUM(share) FROM meal_item WHERE meal_item.meal_id = ?1 AND meal_item.dish_id = dish.id), 0))
         WHERE id IN (SELECT dish_id FROM meal_item WHERE meal_id = ?1 AND dish_id IS NOT NULL)",
        params![meal],
    )?;
    conn.execute("DELETE FROM meal_item WHERE meal_id = ?1", params![meal])?;
    Ok(())
}

/// The values and estimates of every item of `day`.
fn day_items(conn: &Connection, day: &str) -> Result<Vec<(Values, BTreeSet<String>)>, Fail> {
    let mut stmt = conn.prepare(
        "SELECT i.nutrients, i.estimates FROM meal_item i JOIN meal m ON m.id = i.meal_id
         WHERE m.day = ?1 ORDER BY m.at, i.pos",
    )?;
    let rows = stmt.query_map(params![day], |r| {
        let values: String = r.get(0)?;
        let estimates: String = r.get(1)?;
        Ok((values, estimates))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (values, estimates) = row?;
        out.push((
            serde_json::from_str(&values).unwrap_or_default(),
            serde_json::from_str(&estimates).unwrap_or_default(),
        ));
    }
    Ok(out)
}

pub(crate) fn day_totals(
    conn: &Connection,
    day: &str,
) -> Result<(BTreeMap<String, Total>, usize), Fail> {
    let items = day_items(conn, day)?;
    let totals = values::totals(items.iter().map(|(v, e)| (v, e)));
    Ok((totals, items.len()))
}

/// A meal with its items.
pub(crate) fn meal_json(conn: &Connection, meal: i64) -> Result<Value, Fail> {
    let head = conn
        .query_row(
            "SELECT at, local_at, logged_at, day, words, origin, archive_ids, revision
             FROM meal WHERE id = ?1",
            params![meal],
            |r| {
                let archive_ids: String = r.get(6)?;
                Ok(json!({
                    "meal_id": meal,
                    "at": r.get::<_, i64>(0)?,
                    "local_at": r.get::<_, String>(1)?,
                    "logged_at": r.get::<_, i64>(2)?,
                    "day": r.get::<_, String>(3)?,
                    "words": r.get::<_, String>(4)?,
                    "origin": r.get::<_, String>(5)?,
                    "archive_ids": serde_json::from_str::<Value>(&archive_ids).unwrap_or(Value::Null),
                    "revision": r.get::<_, i64>(7)?,
                }))
            },
        )
        .optional()?;
    let mut view = head.ok_or_else(|| not_found(format!("no meal {meal}")))?;
    let mut stmt = conn.prepare(
        "SELECT pos, product_id, dish_id, description, amount, unit, grams, share, nutrients,
                estimates, source
         FROM meal_item WHERE meal_id = ?1 ORDER BY pos",
    )?;
    let rows = stmt.query_map(params![meal], |r| {
        let nutrients: String = r.get(8)?;
        let estimates: String = r.get(9)?;
        Ok(json!({
            "pos": r.get::<_, i64>(0)?,
            "product_id": r.get::<_, Option<i64>>(1)?,
            "dish_id": r.get::<_, Option<i64>>(2)?,
            "description": r.get::<_, String>(3)?,
            "amount": r.get::<_, Option<f64>>(4)?,
            "unit": r.get::<_, Option<String>>(5)?,
            "grams": r.get::<_, Option<f64>>(6)?,
            "share": r.get::<_, Option<f64>>(7)?,
            "values": serde_json::from_str::<Value>(&nutrients).unwrap_or(Value::Null),
            "estimates": serde_json::from_str::<Value>(&estimates).unwrap_or(Value::Null),
            "source": r.get::<_, String>(10)?,
        }))
    })?;
    let items: Vec<Value> = rows.collect::<Result<_, _>>()?;
    let item_values: Vec<(Values, BTreeSet<String>)> = items
        .iter()
        .map(|i| {
            (
                serde_json::from_value(i["values"].clone()).unwrap_or_default(),
                serde_json::from_value(i["estimates"].clone()).unwrap_or_default(),
            )
        })
        .collect();
    let totals = values::totals(item_values.iter().map(|(v, e)| (v, e)));
    view["items"] = Value::Array(items);
    view["totals"] = values::totals_json(&totals);
    Ok(view)
}

const ORIGINS: [&str; 6] = ["chat", "photo", "barcode", "receipt", "backfill", "import"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LogArgs {
    words: String,
    items: Vec<ItemArgs>,
    at: Option<String>,
    origin: Option<String>,
    #[serde(default)]
    archive_ids: Vec<String>,
    #[serde(default)]
    force: bool,
}

pub(crate) fn log(conn: &mut Connection, ctx: &Ctx, args: &LogArgs) -> Result<Done, Fail> {
    let origin = args.origin.clone().unwrap_or_else(|| "chat".to_owned());
    if !ORIGINS.contains(&origin.as_str()) {
        return Err(invalid(format!(
            "origin must be one of {}",
            ORIGINS.join(", ")
        )));
    }
    let when = match args.at.as_deref() {
        None => time::When {
            at: ctx.now,
            local: time::when(None, ctx.now, ctx.offset, ctx.day_start)
                .map(|w| w.local)
                .map_err(invalid)?,
            day: ctx.day.clone(),
        },
        Some(at) => time::when(Some(at), ctx.now, ctx.offset, ctx.day_start).map_err(invalid)?,
    };
    let tx = conn.transaction()?;
    let items = resolve_all(&tx, &args.items)?;
    let print = fingerprint(&items);
    if !args.force {
        let twin: Option<i64> = tx
            .query_row(
                "SELECT id FROM meal WHERE fingerprint = ?1 AND logged_at >= ?2 ORDER BY id DESC LIMIT 1",
                params![print, ctx.now - 3600],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(twin) = twin {
            return Err(Fail {
                code: RefusalCode::Duplicate,
                message: format!(
                    "meal {twin} with the same items was logged within the last hour; correct it with nutrition_correct, or log again with force if it was eaten twice"
                ),
            });
        }
    }
    tx.execute(
        "INSERT INTO meal (at, local_at, logged_at, day, words, origin, archive_ids, fingerprint)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            when.at,
            when.local,
            ctx.now,
            when.day,
            args.words,
            origin,
            json_text(&args.archive_ids)?,
            print
        ],
    )?;
    let meal = tx.last_insert_rowid();
    insert_items(&tx, meal, &items)?;
    let asked = ask_defaulted(&tx, ctx, meal, &args.items, &items)?;
    let meal_view = meal_json(&tx, meal)?;
    let day = day_view(&tx, ctx, &when.day)?;
    let published = layer::changed(&tx, meal)?;
    tx.commit()?;
    let mut result = json!({"meal": meal_view, "day": day});
    if !asked.is_empty() {
        result["asked"] = Value::Array(asked);
    }
    Ok(Done {
        result,
        events: vec![published],
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CorrectArgs {
    meal_id: i64,
    reason: String,
    items: Option<Vec<ItemArgs>>,
    at: Option<String>,
    words: Option<String>,
    #[serde(default)]
    delete: bool,
}

pub(crate) fn correct(conn: &mut Connection, ctx: &Ctx, args: &CorrectArgs) -> Result<Done, Fail> {
    if args.reason.trim().is_empty() {
        return Err(invalid("a correction needs a reason"));
    }
    if args.items.is_none() && args.at.is_none() && args.words.is_none() && !args.delete {
        return Err(invalid(
            "a correction changes items, at, words or deletes the meal",
        ));
    }
    let tx = conn.transaction()?;
    let previous = meal_json(&tx, args.meal_id)?;
    let old_day = previous["day"].as_str().unwrap_or_default().to_owned();
    let revision = previous["revision"].as_i64().unwrap_or(0) + 1;
    tx.execute(
        "INSERT INTO meal_revision (meal_id, revision, at, reason, previous) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![args.meal_id, revision, ctx.now, args.reason, previous.to_string()],
    )?;
    let mut new_day = old_day.clone();
    let mut published = None;
    if args.delete {
        let mut gone = layer::record_of(&tx, args.meal_id)?;
        gone.deleted = Some(true);
        published = Some(layer::one(gone)?);
        delete_items(&tx, args.meal_id)?;
        tx.execute("DELETE FROM meal WHERE id = ?1", params![args.meal_id])?;
    } else {
        if let Some(at) = args.at.as_deref() {
            let when = time::when(Some(at), ctx.now, ctx.offset, ctx.day_start).map_err(invalid)?;
            tx.execute(
                "UPDATE meal SET at = ?1, local_at = ?2, day = ?3 WHERE id = ?4",
                params![when.at, when.local, when.day, args.meal_id],
            )?;
            new_day = when.day;
        }
        if let Some(words) = &args.words {
            tx.execute(
                "UPDATE meal SET words = ?1 WHERE id = ?2",
                params![words, args.meal_id],
            )?;
        }
        if let Some(items) = &args.items {
            delete_items(&tx, args.meal_id)?;
            let items = resolve_all(&tx, items)?;
            insert_items(&tx, args.meal_id, &items)?;
            tx.execute(
                "UPDATE meal SET fingerprint = ?1 WHERE id = ?2",
                params![fingerprint(&items), args.meal_id],
            )?;
        }
        tx.execute(
            "UPDATE meal SET revision = ?1 WHERE id = ?2",
            params![revision, args.meal_id],
        )?;
        // The words are not published: a correction of only them leaves the record as it is.
        if args.items.is_some() || args.at.is_some() {
            published = Some(layer::changed(&tx, args.meal_id)?);
        }
    }
    let meal_view = if args.delete {
        Value::Null
    } else {
        meal_json(&tx, args.meal_id)?
    };
    let day = day_view(&tx, ctx, &new_day)?;
    let old = if old_day == new_day {
        Value::Null
    } else {
        day_view(&tx, ctx, &old_day)?
    };
    tx.commit()?;
    Ok(Done {
        result: json!({
            "meal": meal_view,
            "deleted": args.delete,
            "revision": revision,
            "day": day,
            "previous_day": old,
        }),
        events: published.into_iter().collect(),
    })
}
