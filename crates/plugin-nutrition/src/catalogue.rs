//! The catalogue: products with their versions, the search, the barcode lookup and the merge of
//! sources.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::tools::{Ctx, Fail, internal, invalid, json_text};
use crate::values::{self, SEVEN, Values};

/// One version of a product.
#[derive(Debug, Clone, PartialEq)]
pub struct Product {
    /// The row id of this version.
    pub id: i64,
    /// The stable key across versions.
    pub key: String,
    /// The version, from 1.
    pub version: i64,
    /// The name.
    pub name: String,
    /// Lower-case aliases.
    pub aliases: Vec<String>,
    /// The brand.
    pub brand: Option<String>,
    /// The barcode.
    pub barcode: Option<String>,
    /// `g` or `ml`.
    pub unit: String,
    /// Grams (or ml) of one piece.
    pub piece_g: Option<f64>,
    /// The default portion in grams (or ml).
    pub portion: Option<f64>,
    /// Values per 100 g (or ml).
    pub per_100: Values,
    /// The source of each value.
    pub sources: BTreeMap<String, String>,
    /// Whether it is archived.
    pub archived: bool,
}

const PRODUCT_COLUMNS: &str = "id, key, version, name, aliases, brand, barcode, unit, piece_g, portion, per_100, sources, archived";

fn product_row(r: &Row<'_>) -> rusqlite::Result<Product> {
    let aliases: String = r.get(4)?;
    let per_100: String = r.get(10)?;
    let sources: String = r.get(11)?;
    Ok(Product {
        id: r.get(0)?,
        key: r.get(1)?,
        version: r.get(2)?,
        name: r.get(3)?,
        aliases: serde_json::from_str(&aliases).unwrap_or_default(),
        brand: r.get(5)?,
        barcode: r.get(6)?,
        unit: r.get(7)?,
        piece_g: r.get(8)?,
        portion: r.get(9)?,
        per_100: serde_json::from_str(&per_100).unwrap_or_default(),
        sources: serde_json::from_str(&sources).unwrap_or_default(),
        archived: r.get(12)?,
    })
}

fn product_json(p: &Product) -> Value {
    json!({
        "product_id": p.id,
        "key": p.key,
        "version": p.version,
        "name": p.name,
        "aliases": p.aliases,
        "brand": p.brand,
        "barcode": p.barcode,
        "unit": p.unit,
        "piece_g": p.piece_g,
        "portion": p.portion,
        "per_100": p.per_100,
        "sources": p.sources,
        "archived": p.archived,
    })
}

/// The current version of every product, archived ones too.
fn current_products(conn: &Connection) -> Result<Vec<Product>, Fail> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {PRODUCT_COLUMNS} FROM product WHERE valid_to IS NULL ORDER BY key"
    ))?;
    let rows = stmt.query_map([], product_row)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub(crate) fn product_by_id(conn: &Connection, id: i64) -> Result<Option<Product>, Fail> {
    Ok(conn
        .query_row(
            &format!("SELECT {PRODUCT_COLUMNS} FROM product WHERE id = ?1"),
            params![id],
            product_row,
        )
        .optional()?)
}

fn current_by_key(conn: &Connection, key: &str) -> Result<Option<Product>, Fail> {
    Ok(conn
        .query_row(
            &format!("SELECT {PRODUCT_COLUMNS} FROM product WHERE key = ?1 AND valid_to IS NULL"),
            params![key],
            product_row,
        )
        .optional()?)
}

/// How well `p` matches `query` (lower case): 0 exact, 1 prefix, 2 substring, none.
fn rank(p: &Product, query: &str) -> Option<u8> {
    let mut names: Vec<String> = vec![p.name.to_lowercase(), p.key.clone()];
    names.extend(p.aliases.iter().cloned());
    if p.barcode.as_deref() == Some(query) || names.iter().any(|n| n == query) {
        return Some(0);
    }
    if names.iter().any(|n| n.starts_with(query)) {
        return Some(1);
    }
    names.iter().any(|n| n.contains(query)).then_some(2)
}

/// The current, not archived product named exactly `name` (name, key, alias or barcode).
pub(crate) fn resolve_product(conn: &Connection, name: &str) -> Result<Option<Product>, Fail> {
    let query = name.trim().to_lowercase();
    Ok(current_products(conn)?
        .into_iter()
        .find(|p| !p.archived && rank(p, &query) == Some(0)))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FindArgs {
    query: String,
    limit: Option<usize>,
}

pub(crate) fn find(conn: &Connection, args: &FindArgs) -> Result<Value, Fail> {
    let query = args.query.trim().to_lowercase();
    if query.is_empty() {
        return Err(invalid("query is empty"));
    }
    let mut hits: Vec<(u8, Product)> = current_products(conn)?
        .into_iter()
        .filter(|p| !p.archived)
        .filter_map(|p| rank(&p, &query).map(|r| (r, p)))
        .collect();
    hits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    let limit = args.limit.unwrap_or(5).clamp(1, 20);
    let candidates: Vec<Value> = hits
        .iter()
        .take(limit)
        .map(|(r, p)| {
            let mut v = product_json(p);
            v["match"] = json!(match r {
                0 => "exact",
                1 => "prefix",
                _ => "partial",
            });
            v
        })
        .collect();
    Ok(json!({ "query": args.query, "candidates": candidates }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BarcodeArgs {
    barcode: String,
}

pub(crate) fn lookup_barcode(conn: &Connection, args: &BarcodeArgs) -> Result<Value, Fail> {
    let barcode = args.barcode.trim();
    if barcode.is_empty() || !barcode.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid("barcode must be digits"));
    }
    let hit = current_products(conn)?
        .into_iter()
        .find(|p| p.barcode.as_deref() == Some(barcode));
    Ok(match hit {
        Some(p) => json!({"barcode": barcode, "found": "local", "product": product_json(&p)}),
        None => json!({
            "barcode": barcode,
            "found": null,
            "message": "not found locally; online lookup unavailable",
        }),
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProductArgs {
    name: String,
    key: Option<String>,
    #[serde(default)]
    aliases: Vec<String>,
    brand: Option<String>,
    barcode: Option<String>,
    unit: Option<String>,
    piece_g: Option<f64>,
    portion: Option<f64>,
    #[serde(default)]
    per_100: Values,
    source: Option<String>,
    #[serde(default)]
    sources: BTreeMap<String, String>,
    archived: Option<bool>,
}

/// The rank of a value's source: the owner over a label over Open Food Facts over an estimate.
fn source_rank(source: &str) -> u8 {
    match source {
        "owner" => 4,
        "label" => 3,
        s if s.starts_with("off") => 2,
        "estimate" => 1,
        _ => 0,
    }
}

pub(crate) fn valid_source(source: &str) -> bool {
    matches!(source, "owner" | "label" | "estimate")
        || source == "off"
        || source.starts_with("off:")
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_owned()
}

fn differs(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => (x - y).abs() > 1e-9,
        (None, None) => false,
        _ => true,
    }
}

/// The source a value of `args` claims: its own, the call's, or the owner.
fn given_source(args: &ProductArgs, key: &str) -> String {
    args.sources
        .get(key)
        .cloned()
        .or_else(|| args.source.clone())
        .unwrap_or_else(|| "owner".to_owned())
}

/// `current` (or a new product) with `args` merged in: a value is kept when its source ranks
/// above the new one's. Answers the merged product and the keys kept.
fn merged(
    current: Option<&Product>,
    args: &ProductArgs,
    key: &str,
) -> Result<(Product, Vec<String>), Fail> {
    let mut next = current.cloned().unwrap_or_else(|| Product {
        id: 0,
        key: key.to_owned(),
        version: 0,
        name: args.name.clone(),
        aliases: Vec::new(),
        brand: None,
        barcode: None,
        unit: "g".to_owned(),
        piece_g: None,
        portion: None,
        per_100: Values::new(),
        sources: BTreeMap::new(),
        archived: false,
    });
    let mut kept = Vec::new();
    for (k, v) in &args.per_100 {
        let source = given_source(args, k);
        let theirs = next.sources.get(k).map_or(0, |s| source_rank(s));
        let has_value = next.per_100.get(k).copied().flatten().is_some();
        if current.is_some() && has_value && theirs > source_rank(&source) {
            kept.push(k.clone());
            continue;
        }
        next.per_100.insert(k.clone(), *v);
        next.sources.insert(k.clone(), source);
    }
    let missing = values::missing(&next.per_100);
    if !missing.is_empty() {
        return Err(invalid(format!(
            "a product needs the seven values per 100, each a number (a best guess marked an estimate when the label lacks it, never null); missing {}",
            missing.join(", ")
        )));
    }
    let mut aliases: BTreeSet<String> = next.aliases.iter().cloned().collect();
    aliases.extend(args.aliases.iter().map(|a| a.trim().to_lowercase()));
    next.aliases = aliases.into_iter().filter(|a| !a.is_empty()).collect();
    next.name.clone_from(&args.name);
    if let Some(brand) = &args.brand {
        next.brand = Some(brand.clone());
    }
    if let Some(barcode) = &args.barcode {
        next.barcode = Some(barcode.clone());
    }
    if let Some(unit) = &args.unit {
        next.unit.clone_from(unit);
    }
    next.piece_g = args.piece_g.or(next.piece_g);
    next.portion = args.portion.or(next.portion);
    next.archived = args.archived.unwrap_or(next.archived);
    Ok((next, kept))
}

/// Whether `next` differs from `current` in what makes a new version: brand, barcode, unit or
/// a value.
fn new_version(current: &Product, next: &Product) -> bool {
    current.brand != next.brand
        || current.barcode != next.barcode
        || current.unit != next.unit
        || SEVEN.iter().copied().chain(values::OPTIONAL).any(|k| {
            differs(
                current.per_100.get(k).copied().flatten(),
                next.per_100.get(k).copied().flatten(),
            )
        })
}

pub(crate) fn product_upsert(
    conn: &mut Connection,
    ctx: &Ctx,
    args: &ProductArgs,
) -> Result<Value, Fail> {
    values::check(&args.per_100, "per_100").map_err(invalid)?;
    let key = args.key.clone().unwrap_or_else(|| slug(&args.name));
    if key.is_empty() {
        return Err(invalid("the product needs a name"));
    }
    if args.unit.as_deref().is_some_and(|u| u != "g" && u != "ml") {
        return Err(invalid("unit must be g or ml"));
    }
    for k in args.per_100.keys() {
        if !valid_source(&given_source(args, k)) {
            return Err(invalid(format!(
                "source of {k} must be owner, label, off:<barcode> or estimate"
            )));
        }
    }
    let tx = conn.transaction()?;
    let current = current_by_key(&tx, &key)?;
    let (next, kept) = merged(current.as_ref(), args, &key)?;
    let versioned = current.as_ref().is_none_or(|p| new_version(p, &next));
    if versioned {
        if let Some(p) = &current {
            tx.execute(
                "UPDATE product SET valid_to = ?1 WHERE id = ?2",
                params![ctx.now, p.id],
            )?;
        }
        tx.execute(
            "INSERT INTO product (key, version, name, aliases, brand, barcode, unit, piece_g,
                                  portion, per_100, sources, valid_from, archived, origin)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 'owner')",
            params![
                key,
                next.version + 1,
                next.name,
                json_text(&next.aliases)?,
                next.brand,
                next.barcode,
                next.unit,
                next.piece_g,
                next.portion,
                json_text(&next.per_100)?,
                json_text(&next.sources)?,
                ctx.now,
                next.archived
            ],
        )?;
    } else {
        tx.execute(
            "UPDATE product SET name = ?1, aliases = ?2, piece_g = ?3, portion = ?4, archived = ?5,
                                sources = ?6 WHERE id = ?7",
            params![
                next.name,
                json_text(&next.aliases)?,
                next.piece_g,
                next.portion,
                next.archived,
                json_text(&next.sources)?,
                next.id
            ],
        )?;
    }
    let stored = current_by_key(&tx, &key)?.ok_or_else(|| internal("the product vanished"))?;
    tx.commit()?;
    Ok(json!({
        "product": product_json(&stored),
        "created": current.is_none(),
        "new_version": versioned && current.is_some(),
        "kept_values": kept,
    }))
}
