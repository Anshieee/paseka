//! Dishes: named recipes with their ingredients and cooked weight.

use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::meal::{ItemArgs, resolve_all};
use crate::tools::{Ctx, Fail, invalid, json_text, not_found};
use crate::values::{self, Values};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DishArgs {
    dish_id: Option<i64>,
    name: Option<String>,
    ingredients: Option<Vec<ItemArgs>>,
    cooked_g: Option<f64>,
    #[serde(default)]
    close: bool,
}

fn dish_json(conn: &Connection, id: i64) -> Result<Value, Fail> {
    let view = conn
        .query_row(
            "SELECT name, day, ingredients, totals, cooked_g, eaten_share, closed FROM dish WHERE id = ?1",
            params![id],
            |r| {
                let ingredients: String = r.get(2)?;
                let totals: String = r.get(3)?;
                let totals: Values = serde_json::from_str(&totals).unwrap_or_default();
                let cooked: Option<f64> = r.get(4)?;
                let per_100 = cooked
                    .filter(|c| *c > 0.0)
                    .map(|c| values::scaled(&totals, 100.0 / c));
                Ok(json!({
                    "dish_id": id,
                    "name": r.get::<_, String>(0)?,
                    "day": r.get::<_, String>(1)?,
                    "ingredients": serde_json::from_str::<Value>(&ingredients).unwrap_or(Value::Null),
                    "totals": totals,
                    "cooked_g": cooked,
                    "per_100_cooked": per_100,
                    "eaten_share": values::round(r.get::<_, f64>(5)?),
                    "closed": r.get::<_, bool>(6)?,
                }))
            },
        )
        .optional()?;
    view.ok_or_else(|| not_found(format!("no dish {id}")))
}

pub(crate) fn dish(conn: &mut Connection, ctx: &Ctx, args: &DishArgs) -> Result<Value, Fail> {
    if let Some(c) = args.cooked_g
        && !(c.is_finite() && c > 0.0)
    {
        return Err(invalid("cooked_g must be above 0"));
    }
    let tx = conn.transaction()?;
    let id = if let Some(id) = args.dish_id {
        let found: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM dish WHERE id = ?1)",
            params![id],
            |r| r.get(0),
        )?;
        if !found {
            return Err(not_found(format!("no dish {id}")));
        }
        if args.ingredients.is_some() {
            return Err(invalid("a dish's ingredients are fixed; make a new dish"));
        }
        if let Some(c) = args.cooked_g {
            tx.execute(
                "UPDATE dish SET cooked_g = ?1 WHERE id = ?2",
                params![c, id],
            )?;
        }
        if args.close {
            tx.execute("UPDATE dish SET closed = 1 WHERE id = ?1", params![id])?;
        }
        id
    } else {
        let name = args
            .name
            .clone()
            .filter(|n| !n.trim().is_empty())
            .ok_or_else(|| invalid("a new dish needs a name"))?;
        let ingredients = args
            .ingredients
            .as_deref()
            .ok_or_else(|| invalid("a new dish needs its ingredients with raw amounts"))?;
        let items = resolve_all(&tx, ingredients)?;
        if items.iter().any(|i| i.dish_id.is_some()) {
            return Err(invalid("a dish is not made of another dish"));
        }
        let totals = values::totals(items.iter().map(|i| (&i.values, &i.estimates)));
        let total_values: Values = totals
            .iter()
            .map(|(k, t)| (k.clone(), if t.complete { t.value } else { None }))
            .collect();
        let estimates: Vec<&String> = totals
            .iter()
            .filter(|(_, t)| t.estimated)
            .map(|(k, _)| k)
            .collect();
        let listed: Vec<Value> = items
            .iter()
            .map(|i| json!({"description": i.description, "grams": i.grams, "values": i.values, "source": i.source}))
            .collect();
        tx.execute(
            "INSERT INTO dish (name, created_at, day, ingredients, totals, estimates, cooked_g, closed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                name,
                ctx.now,
                ctx.day,
                json_text(&listed)?,
                json_text(&total_values)?,
                json_text(&estimates)?,
                args.cooked_g,
                args.close
            ],
        )?;
        tx.last_insert_rowid()
    };
    let view = dish_json(&tx, id)?;
    tx.commit()?;
    Ok(view)
}
