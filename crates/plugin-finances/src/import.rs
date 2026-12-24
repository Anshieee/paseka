//! `finances_import` (ADR-0142 section 6, phase 4; ADR-0144 section 9): the assistant's own
//! ledger kept in its notes before the plugin, one record per line in the format
//! `- YYYY-MM-DD | kind | amount | category | what | words`, read once into the store.
//!
//! Without `confirm` it is a preview: every line is checked and stored inside a transaction that
//! is rolled back, and the answer lists the records, their kinds and currencies, the lines it
//! could not read, and a digest of exactly what would be written. With `confirm` and that digest
//! the same import is committed; a different digest means the text, the fixes or the store
//! changed since the owner saw the preview, and nothing is written. A line already imported
//! (its `source_ref` is the hash of the line) is never written again.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use paseka_contracts::generated::c12::RefusalCode;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::money;
use crate::record::{self, Checked, LogArgs};
use crate::tools::{Ctx, Done, Fail, kind_label};

/// The time of a record whose line names no `HH:MM`: midday, far from any day boundary.
const NOON: &str = "12:00";

/// What the owner or the agent changes in one line before it is imported.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fix {
    /// Leave the line out.
    #[serde(default)]
    pub skip: bool,
    /// The kind instead of the line's.
    #[serde(default)]
    pub kind: Option<String>,
    /// The amount instead of the line's, decimal text or a number.
    #[serde(default)]
    pub amount: Option<Value>,
    /// The currency instead of the line's.
    #[serde(default)]
    pub currency: Option<String>,
    /// The category instead of the line's.
    #[serde(default)]
    pub category: Option<String>,
    /// The counterparty of a deposit or a debt.
    #[serde(default)]
    pub counterparty: Option<String>,
    /// `borrowed` or `lent`, for a debt.
    #[serde(default)]
    pub direction: Option<String>,
    /// What it was, instead of the line's.
    #[serde(default)]
    pub what: Option<String>,
    /// Local `HH:MM` or `YYYY-MM-DD HH:MM` instead of the line's day at its time or noon.
    #[serde(default)]
    pub at: Option<String>,
    /// Import it even when it looks like a record already in the store.
    #[serde(default)]
    pub force: bool,
}

/// The arguments of `finances_import`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportArgs {
    /// The ledger's text, whole or in part.
    pub text: String,
    /// The currency of an amount that names none; the main currency by default.
    #[serde(default)]
    pub default_currency: Option<String>,
    /// The ledger's category names mapped to the owner's categories.
    #[serde(default)]
    pub categories: BTreeMap<String, String>,
    /// Changes by line number (1-based, as text).
    #[serde(default)]
    pub fixes: BTreeMap<String, Fix>,
    /// Write: only with the digest of the preview the owner confirmed.
    #[serde(default)]
    pub confirm: bool,
    /// The preview's digest.
    #[serde(default)]
    pub digest: Option<String>,
}

/// The kind and direction of a ledger kind word.
fn kind_of(word: &str) -> Option<(&'static str, Option<&'static str>)> {
    let w = word.trim().to_lowercase();
    Some(match w.as_str() {
        "расход" | "трата" | "expense" => ("expense", None),
        "доход" | "income" => ("income", None),
        "залог" | "deposit" => ("deposit", None),
        "возврат залога" | "deposit_back" | "deposit returned" => {
            ("deposit_back", None)
        }
        "долг" | "займ" | "занял" | "debt" | "borrowed" => ("debt", Some("borrowed")),
        "дал в долг" | "одолжил" | "lent" => ("debt", Some("lent")),
        "вернул долг" | "debt_back" | "debt repaid" => ("debt_back", Some("borrowed")),
        "вернули долг" | "loan repaid to me" => ("debt_back", Some("lent")),
        "перевод" | "transfer" => ("transfer", None),
        _ => return None,
    })
}

/// The amount and currency of a ledger amount field: one number, at most one currency word or
/// sign, nothing else (`11`, `17.77`, `35000 RSD`, `€ 12`, `12,50 euro`).
fn amount_of(field: &str) -> Result<(String, Option<&'static str>), String> {
    let mut spaced = String::new();
    for c in field.chars() {
        if matches!(c, '€' | '$' | '£') {
            let _ = write!(spaced, " {c} ");
        } else {
            spaced.push(c);
        }
    }
    let mut number = None;
    let mut code = None;
    for token in spaced.split_whitespace() {
        let is_number = token.bytes().next().is_some_and(|b| b.is_ascii_digit())
            && token
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'.' || b == b',');
        if is_number && number.is_none() {
            number = Some(token.to_owned());
        } else if let (None, Some(c)) = (code, money::currency_word(token)) {
            code = Some(c);
        } else {
            return Err(format!(
                "the amount «{}» is not one number with its currency",
                field.trim()
            ));
        }
    }
    number
        .map(|n| (n, code))
        .ok_or_else(|| format!("the amount «{}» names no number", field.trim()))
}

/// The first `HH:MM` of `text` (one or two hour digits, not part of a longer number), as `HH:MM`.
fn time_in(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    for (i, _) in text.match_indices(':') {
        if i == 0 || !digit(i - 1) || !digit(i + 1) || !digit(i + 2) || digit(i + 3) {
            continue;
        }
        let start = if i >= 2 && digit(i - 2) { i - 2 } else { i - 1 };
        if start > 0 && digit(start - 1) {
            continue;
        }
        let h: u32 = text[start..i].parse().ok()?;
        let m: u32 = text[i + 1..i + 3].parse().ok()?;
        if h < 24 && m < 60 {
            return Some(format!("{h:02}:{m:02}"));
        }
    }
    None
}

/// FNV-1a, 64 bits, as hex: the stable hash of a ledger line and of a preview.
fn fnv(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Whether a line that is not a record still looks like one the owner meant as a record: a list
/// line that starts with a date or holds the column separator.
fn looks_like_record(rest: &str) -> bool {
    let head: String = rest.chars().take(10).collect();
    let dated = head.len() >= 5
        && head.as_bytes()[0].is_ascii_digit()
        && head.as_bytes()[1].is_ascii_digit()
        && matches!(head.as_bytes()[2], b'.' | b'-' | b'/');
    let iso = rest.starts_with("20") && head.as_bytes().get(4) == Some(&b'-');
    dated || iso || rest.contains('|')
}

/// One record line of the ledger, read.
struct Parsed {
    line: usize,
    raw: String,
    args: LogArgs,
    force: bool,
    currency_from_default: bool,
}

/// What one line of the text is.
enum Read {
    Record(Box<Parsed>),
    Unread {
        line: usize,
        text: String,
        reason: String,
    },
    Skipped {
        line: usize,
        text: String,
    },
    Other,
}

fn unread(line: usize, text: &str, reason: impl Into<String>) -> Read {
    Read::Unread {
        line,
        text: text.to_owned(),
        reason: reason.into(),
    }
}

fn non_empty(text: &str) -> Option<String> {
    let t = text.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

#[allow(clippy::too_many_lines)]
fn read_line(n: usize, raw: &str, args: &ImportArgs, default: &str) -> Read {
    let trimmed = raw.trim();
    let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .map(str::trim)
    else {
        return Read::Other;
    };
    let fields: Vec<&str> = rest.split('|').map(str::trim).collect();
    let dated = fields
        .first()
        .is_some_and(|d| d.len() == 10 && crate::time::parse_date(d).is_some());
    if !dated || fields.len() < 5 {
        return if looks_like_record(rest) {
            unread(
                n,
                trimmed,
                "not in the ledger's format «date | kind | amount | category | what | words»",
            )
        } else {
            Read::Other
        };
    }
    let fix = args.fixes.get(&n.to_string()).cloned().unwrap_or_default();
    if fix.skip {
        return Read::Skipped {
            line: n,
            text: trimmed.to_owned(),
        };
    }
    let (kind, direction) = match &fix.kind {
        Some(k) => (k.clone(), fix.direction.clone()),
        None => match kind_of(fields[1]) {
            Some((k, d)) => (
                k.to_owned(),
                fix.direction.clone().or_else(|| d.map(str::to_owned)),
            ),
            None => {
                return unread(n, trimmed, format!("the kind «{}» is not known", fields[1]));
            }
        },
    };
    let (amount, line_currency) = if let Some(a) = &fix.amount {
        let Some(text) = money::amount_text(a) else {
            return unread(n, trimmed, "the fix's amount is not decimal text");
        };
        (text, None)
    } else {
        match amount_of(fields[2]) {
            Ok((a, c)) => (a, c.map(str::to_owned)),
            Err(e) => return unread(n, trimmed, e),
        }
    };
    let named = fix.currency.clone().or(line_currency);
    let from_default = named.is_none();
    let currency = named.unwrap_or_else(|| default.to_owned());
    let balance = kind.starts_with("deposit") || kind.starts_with("debt") || kind == "transfer";
    let category = match &fix.category {
        Some(c) => Some(c.clone()),
        None if balance => None,
        None => non_empty(fields[3]).map(|c| {
            args.categories
                .iter()
                .find(|(k, _)| crate::store::key_of(k) == crate::store::key_of(&c))
                .map_or(c, |(_, v)| v.clone())
        }),
    };
    let what = fix.what.clone().or_else(|| non_empty(fields[4]));
    let words_field = fields.get(5..).map_or_else(String::new, |w| w.join(" | "));
    let words = non_empty(&words_field).unwrap_or_else(|| trimmed.to_owned());
    let at = fix.at.clone().unwrap_or_else(|| {
        let time = what
            .as_deref()
            .and_then(time_in)
            .unwrap_or_else(|| NOON.to_owned());
        format!("{} {time}", fields[0])
    });
    Read::Record(Box::new(Parsed {
        line: n,
        raw: trimmed.to_owned(),
        args: LogArgs {
            words,
            kind,
            amount: Some(Value::String(amount)),
            currency: Some(currency),
            category,
            what,
            counterparty: fix.counterparty.clone(),
            direction,
            at: Some(at),
            origin: "import".to_owned(),
            source_ref: Some(format!("ledger:{}", fnv(trimmed))),
            photo_ref: None,
            items: Vec::new(),
            force: fix.force,
        },
        force: fix.force,
        currency_from_default: from_default,
    }))
}

/// A record of the store with the same day, kind, amount and currency, not from an import.
fn same_day(conn: &Connection, r: &record::Ready) -> Result<Option<i64>, Fail> {
    Ok(conn
        .query_row(
            "SELECT id FROM txn WHERE deleted = 0 AND origin != 'import' AND day = ?1 AND kind = ?2
               AND amount_minor = ?3 AND currency = ?4 ORDER BY id LIMIT 1",
            params![r.when.day, r.kind, r.amount, r.currency],
            |row| row.get(0),
        )
        .optional()?)
}

/// The import already stored for a line.
fn imported(conn: &Connection, source_ref: &str) -> Result<Option<i64>, Fail> {
    Ok(conn
        .query_row(
            "SELECT id FROM txn WHERE deleted = 0 AND origin = 'import' AND source_ref = ?1
             ORDER BY id LIMIT 1",
            params![source_ref],
            |row| row.get(0),
        )
        .optional()?)
}

/// `finances_import`: the preview, or the write of the preview the owner confirmed.
///
/// # Errors
/// An empty text, an invalid default currency, a confirm without the preview's digest or with
/// another one (`conflict`), a store error.
#[allow(clippy::too_many_lines)]
pub fn import(conn: &mut Connection, ctx: &Ctx, args: &ImportArgs) -> Result<Done, Fail> {
    if args.text.trim().is_empty() {
        return Err(crate::tools::invalid(
            "text is the ledger's lines, never empty",
        ));
    }
    let default = match &args.default_currency {
        Some(c) => money::currency(c).map_err(crate::tools::invalid)?,
        None => ctx.main(),
    };
    let mut parsed = Vec::new();
    let mut unread_lines = Vec::new();
    let mut skipped = Vec::new();
    for (i, raw) in args.text.lines().enumerate() {
        match read_line(i + 1, raw, args, &default) {
            Read::Record(p) => parsed.push(*p),
            Read::Unread { line, text, reason } => {
                unread_lines.push(json!({"line": line, "text": text, "reason": reason}));
            }
            Read::Skipped { line, text } => skipped.push(json!({"line": line, "text": text})),
            Read::Other => {}
        }
    }
    let tx = conn.transaction()?;
    let mut ready = Vec::new();
    for p in parsed {
        match record::check(&tx, ctx, &p.args) {
            Ok(Checked::Ready(r)) => ready.push((p, r)),
            Ok(Checked::Missing { .. }) => unread_lines.push(json!({
                "line": p.line, "text": p.raw, "reason": "no amount or no currency"
            })),
            Err(fail) => unread_lines.push(json!({
                "line": p.line, "text": p.raw, "reason": fail.message
            })),
        }
    }
    // Deposits before their returns, debts before theirs: by time, then by line.
    ready.sort_by_key(|(p, r)| (r.when.at, p.line));
    let mut records = Vec::new();
    let mut already = Vec::new();
    let mut duplicates = Vec::new();
    let mut written: Vec<(usize, i64)> = Vec::new();
    for (p, r) in ready {
        let source = r.source_ref.clone().unwrap_or_default();
        if let Some(id) = imported(&tx, &source)? {
            already.push(json!({"line": p.line, "txn_id": id}));
            continue;
        }
        if !p.force {
            let near = record::duplicate_of(&tx, &r, None, false)?.map(|(id, _)| id);
            let same = same_day(&tx, &r)?;
            if let Some(id) = near.or(same) {
                let line = written.iter().find(|w| w.1 == id).map(|w| w.0);
                duplicates.push(json!({
                    "line": p.line, "text": p.raw, "txn_id": id, "repeats_line": line,
                }));
                continue;
            }
        }
        if let Err(fail) = record::check_back(&tx, ctx, &r, None) {
            unread_lines.push(json!({"line": p.line, "text": p.raw, "reason": fail.message}));
            continue;
        }
        let id = record::insert(&tx, ctx, &r)?;
        written.push((p.line, id));
        let exp = money::exponent(&r.currency).unwrap_or(2);
        records.push(json!({
            "line": p.line,
            "day": r.when.day,
            "at": r.when.local,
            "kind": r.kind,
            "direction": r.direction,
            "kind_label": kind_label(&r.kind, r.direction.as_deref(), ctx.ru),
            "amount": money::exact(r.amount, exp),
            "currency": r.currency,
            "currency_from_default": p.currency_from_default,
            "shown": money::shown(r.amount, &r.currency, ctx.ru),
            "category": r.category.as_ref().map(|c| c.name.clone()),
            "counterparty": r.counterparty,
            "what": r.what,
            "words": r.words,
        }));
    }
    unread_lines.sort_by_key(|u| u["line"].as_u64());
    let digest =
        fnv(&serde_json::to_string(&records).map_err(|e| crate::tools::internal(e.to_string()))?);
    let mut kinds: BTreeMap<String, (usize, BTreeMap<String, i64>)> = BTreeMap::new();
    let mut currencies: BTreeMap<String, usize> = BTreeMap::new();
    for r in &records {
        let label = r["kind_label"].as_str().unwrap_or_default().to_owned();
        let code = r["currency"].as_str().unwrap_or_default().to_owned();
        let exp = money::exponent(&code).unwrap_or(2);
        let minor = money::parse_amount(r["amount"].as_str().unwrap_or("0"), exp).unwrap_or(0);
        let e = kinds.entry(label).or_default();
        e.0 += 1;
        *e.1.entry(code.clone()).or_default() += minor;
        *currencies.entry(code).or_default() += 1;
    }
    let by_kind: Vec<Value> = kinds
        .iter()
        .map(|(label, (count, sums))| {
            json!({
                "kind": label,
                "count": count,
                "totals": sums.iter().map(|(c, m)| money::shown(*m, c, ctx.ru)).collect::<Vec<_>>(),
            })
        })
        .collect();
    let currencies: Vec<Value> = currencies
        .iter()
        .map(|(c, n)| json!({"currency": c, "count": n}))
        .collect();
    let mut result = json!({
        "written": false,
        "records": records,
        "by_kind": by_kind,
        "currencies": currencies,
        "unread": unread_lines,
        "possible_duplicates": duplicates,
        "already_imported": already,
        "skipped": skipped,
        "default_currency": default,
        "digest": digest,
    });
    if !args.confirm {
        drop(tx);
        result["note"] = json!(ctx.say(
            "Предпросмотр: ничего не записано. Покажите владельцу записи, виды, валюты и непрочитанные строки; \
             запись — только после его «да», тем же текстом и правками, с confirm = true и этим digest.",
            "Preview: nothing stored. Show the owner the records, kinds, currencies and unread lines; write only \
             after his yes, with the same text and fixes, confirm = true and this digest."
        ));
        return Ok(Done::only(result));
    }
    if args.digest.as_deref() != Some(digest.as_str()) {
        drop(tx);
        return Err(Fail {
            code: RefusalCode::Conflict,
            message: format!(
                "the preview the owner confirmed is not this one (digest {}, now {digest}): the text, \
                 the fixes or the store changed; show the new preview and ask again",
                args.digest.as_deref().unwrap_or("none")
            ),
        });
    }
    tx.commit()?;
    result["written"] = json!(true);
    Ok(Done::only(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_amount_field_is_one_number_and_a_currency() {
        assert_eq!(amount_of("11").unwrap(), ("11".to_owned(), None));
        assert_eq!(amount_of("17.77").unwrap(), ("17.77".to_owned(), None));
        assert_eq!(
            amount_of("35000 RSD").unwrap(),
            ("35000".to_owned(), Some("RSD"))
        );
        assert_eq!(
            amount_of("€12,50").unwrap(),
            ("12,50".to_owned(), Some("EUR"))
        );
        assert!(amount_of("остаток 700 €").is_err());
        assert!(amount_of("около 5").is_err());
        assert!(amount_of("").is_err());
    }

    #[test]
    fn the_time_of_a_line_is_its_first_clock() {
        assert_eq!(
            time_in("Coopcity, 13:06, наличными").as_deref(),
            Some("13:06")
        );
        assert_eq!(
            time_in("доставлен ~16:47: сковородка").as_deref(),
            Some("16:47")
        );
        assert_eq!(time_in("Wolt, 9:05").as_deref(), Some("09:05"));
        assert_eq!(time_in("PF-911605 счёт 1:2"), None);
        assert_eq!(time_in("курс 25:99"), None);
        assert_eq!(time_in("без времени"), None);
    }

    #[test]
    fn kinds_are_the_ledgers_words() {
        assert_eq!(kind_of("расход"), Some(("expense", None)));
        assert_eq!(kind_of("Залог"), Some(("deposit", None)));
        assert_eq!(kind_of("долг"), Some(("debt", Some("borrowed"))));
        assert_eq!(kind_of("подарок"), None);
    }
}
