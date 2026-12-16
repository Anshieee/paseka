//! Bug reports of failed paseka units (ADR-0127 section 8.10): [`offer`] reads the C1
//! `unit_failed` events of the owner inbox's store read-only and stores one anonymous report per
//! error signature and build not offered before as a pending document, built through
//! [`crate::outward`]. Nothing of an event's journal or host leaves; the journal only picks the
//! error class.

use std::path::Path;
use std::time::Duration;

use paseka_contracts::generated::{c1, c14};
use rusqlite::{Connection, OpenFlags, OptionalExtension as _, params};
use serde_json::Value;

use crate::batch::{Doc, EXPIRE_MS};
use crate::config::{Language, Settings, Share};
use crate::report::{C14_VERSION, report_bytes};
use crate::store::{Store, sql};
use crate::{outward, time};

/// The inbox's database in `inbox.root`.
pub const INBOX_DB: &str = "events.sqlite3";
/// Most reports one run offers, so each fits the owner's reply; later failures wait for the next
/// run.
pub const OFFERS_PER_RUN: usize = 2;
/// The key of table `meta` holding the last inbox row read.
const CURSOR: &str = "inbox_rowid";
const BUSY: Duration = Duration::from_secs(5);

/// The fields of a `unit_failed` payload a report is built from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Failure {
    unit: String,
    result: String,
    journal: String,
}

/// The failure a `unit_failed` packet names; none for another kind or a payload that does not
/// parse into the strings `unit`, `result` and `journal`.
fn failure_of(packet: &Value) -> Option<Failure> {
    if packet["kind"].as_str() != Some(c1::Kind::UnitFailed.as_str()) {
        return None;
    }
    let payload: Value = serde_json::from_str(packet["payload"].as_str()?).ok()?;
    let field = |key: &str| payload[key].as_str().map(str::to_owned);
    Some(Failure {
        unit: field("unit")?,
        result: field("result")?,
        journal: field("journal")?,
    })
}

/// The `unit_failed` events of the inbox database `db` stored after row `after` and not before
/// Unix time `since_s`, each with its row, oldest first, and the last row read. A row that does
/// not parse is passed over, so it never blocks the rows after it.
fn read(db: &Path, after: i64, since_s: f64) -> Result<(Vec<(i64, Failure)>, i64), String> {
    let failed = |e: rusqlite::Error| format!("{}: {e}", db.display());
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(failed)?;
    conn.busy_timeout(BUSY).map_err(failed)?;
    let mut stmt = conn
        .prepare("SELECT rowid, packet, created FROM events WHERE rowid > ?1 ORDER BY rowid")
        .map_err(failed)?;
    let mut rows = stmt.query([after]).map_err(failed)?;
    let mut out = Vec::new();
    let mut last = after;
    while let Some(row) = rows.next().map_err(failed)? {
        last = row.get(0).map_err(failed)?;
        let created: f64 = row.get(2).map_err(failed)?;
        let packet: Option<Value> = row
            .get_ref(1)
            .map_err(failed)?
            .as_bytes()
            .ok()
            .and_then(|b| serde_json::from_slice(b).ok());
        if let Some(failure) = packet
            .filter(|_| created >= since_s)
            .and_then(|p| failure_of(&p))
        {
            out.push((last, failure));
        }
    }
    Ok((out, last))
}

/// Offers the reports of the unit failures the inbox took since the last run, of the last
/// [`EXPIRE_MS`] only and at most [`OFFERS_PER_RUN`]: one per error signature and build `paseka`
/// never offered before, each stored as a pending report. It reads nothing unless
/// `feedback.share = ask`, `inbox.root` is set and the report could only leave to
/// `feedback.endpoint`: the endpoint on and `feedback.issue_link` off.
pub fn offer(
    store: &mut Store,
    settings: &Settings,
    paseka: &str,
    now_ms: i64,
) -> Result<Vec<(Doc, c14::Report)>, String> {
    let Some(root) = settings
        .inbox
        .as_deref()
        .filter(|_| settings.share == Share::Ask && !settings.gives_issue_link())
    else {
        return Ok(Vec::new());
    };
    let after = match store.meta(CURSOR)? {
        Some(v) => v
            .parse()
            .map_err(|_| format!("feedback.sqlite: meta {CURSOR} {v:?} is not a row"))?,
        None => 0,
    };
    let since_s = (now_ms - EXPIRE_MS) as f64 / 1000.0;
    let (failures, last) = read(&root.join(INBOX_DB), after, since_s)?;
    let mut cursor = last;
    let mut offered = Vec::new();
    for (row, failure) in failures {
        if offered.len() == OFFERS_PER_RUN {
            cursor = row - 1;
            break;
        }
        if let Some(one) = offer_one(store, settings, &failure, paseka, now_ms)? {
            offered.push(one);
        }
    }
    store.set_meta(CURSOR, &cursor.to_string())?;
    Ok(offered)
}

/// The pending report of `failure` under build `paseka`; none when its signature was offered
/// under that build before.
fn offer_one(
    store: &mut Store,
    settings: &Settings,
    failure: &Failure,
    paseka: &str,
    now_ms: i64,
) -> Result<Option<(Doc, c14::Report)>, String> {
    let result = outward::unit_result(&failure.result);
    let unit = outward::unit_failure(
        &failure.unit,
        result,
        outward::unit_class(result, &failure.journal),
    );
    let paseka = outward::build(paseka);
    let seen: Option<i64> = store
        .conn
        .query_row(
            "SELECT doc FROM unit_offer WHERE signature = ?1 AND paseka = ?2",
            params![unit.signature, paseka],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql)?;
    if seen.is_some() {
        return Ok(None);
    }
    let signature = unit.signature.clone();
    let report = outward::sanitize_report(c14::Report {
        contract: c14::ReportContract::C14,
        version: C14_VERSION.to_owned(),
        header: c14::Header {
            report_id: crate::random_id()?,
            install_id: None,
            paseka: paseka.clone(),
            language: match settings.language {
                Language::Ru => c14::Language::Ru,
                Language::En => c14::Language::En,
            },
            date: time::date_of(now_ms),
        },
        story: outward::unit_story(&unit),
        context: c14::Context {
            case: None,
            unit: Some(unit),
            journal: Vec::new(),
            errors: Vec::new(),
        },
        messages: Vec::new(),
    })?;
    let bytes = report_bytes(&report)?;
    let sha256 = crate::sha256_hex(&bytes);
    let tx = store.conn.transaction().map_err(sql)?;
    tx.execute(
        "INSERT INTO doc(kind, created_ms, bytes, sha256, state) VALUES('report', ?1, ?2, ?3, 'pending')",
        params![now_ms, bytes, sha256],
    )
    .map_err(sql)?;
    let id = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO unit_offer(signature, paseka, doc, at_ms) VALUES(?1, ?2, ?3, ?4)",
        params![signature, paseka, id, now_ms],
    )
    .map_err(sql)?;
    tx.commit().map_err(sql)?;
    Ok(Some((
        Doc {
            id,
            kind: "report".to_owned(),
            created_ms: now_ms,
            bytes,
            sha256,
            state: "pending".to_owned(),
        },
        report,
    )))
}
