//! Batches and the consent bound to their bytes (ADR-0127 sections 6 and 7): `digest` builds the
//! pending batch through [`crate::outward`], `approve` and `reject` take the owner's answer for
//! exactly one sha256, `export` writes the approved bytes, `sent` lists what left and `forget`
//! deletes. The same answers serve bug reports, which are documents of kind `report`.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use paseka_contracts::generated::{c13, c14};
use rusqlite::{Connection, OptionalExtension as _, Transaction, params};

use crate::collect;
use crate::config::Settings;
use crate::outward;
use crate::store::{Store, make_dir, sql};
use crate::time::{self, DAY_MS};

/// The C13 version this build writes.
pub const C13_VERSION: &str = "0.1.0";
/// Most bytes of a batch or a report.
pub const MAX_BYTES: usize = 64 * 1024;
/// Most cases of one day in a batch; the rest are only counted.
pub const CASES_PER_DAY: usize = 50;
/// A pending document expires after this long.
pub const EXPIRE_MS: i64 = 7 * DAY_MS;
/// The install id rotates after this long.
pub const INSTALL_ID_MS: i64 = 90 * DAY_MS;
/// Fewest hex digits of a hash the owner may answer with.
pub const MIN_PREFIX: usize = 8;

/// One stored batch or report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doc {
    /// Its row.
    pub id: i64,
    /// `batch` or `report`.
    pub kind: String,
    /// When it was built.
    pub created_ms: i64,
    /// Its exact bytes.
    pub bytes: Vec<u8>,
    /// Their sha256.
    pub sha256: String,
    /// `pending`, `approved`, `sent`, `rejected`, `expired` or `replaced`.
    pub state: String,
}

fn doc_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<Doc> {
    Ok(Doc {
        id: r.get(0)?,
        kind: r.get(1)?,
        created_ms: r.get(2)?,
        bytes: r.get(3)?,
        sha256: r.get(4)?,
        state: r.get(5)?,
    })
}

const DOC_COLUMNS: &str = "id, kind, created_ms, bytes, sha256, state";

/// The pending batch, if any.
pub fn pending_batch(conn: &Connection) -> Result<Option<Doc>, String> {
    conn.query_row(
        &format!(
            "SELECT {DOC_COLUMNS} FROM doc WHERE kind = 'batch' AND state = 'pending'
             ORDER BY id DESC LIMIT 1"
        ),
        [],
        doc_of,
    )
    .optional()
    .map_err(sql)
}

/// The document whose sha256 starts with `prefix`, newest first.
pub fn find(conn: &Connection, prefix: &str) -> Result<Option<Doc>, String> {
    let prefix = check_prefix(prefix)?;
    conn.query_row(
        &format!(
            "SELECT {DOC_COLUMNS} FROM doc WHERE substr(sha256, 1, ?2) = ?1
             ORDER BY id DESC LIMIT 1"
        ),
        params![prefix, prefix.len() as i64],
        doc_of,
    )
    .optional()
    .map_err(sql)
}

fn check_prefix(prefix: &str) -> Result<String, String> {
    let prefix = prefix.trim().to_ascii_lowercase();
    if prefix.len() < MIN_PREFIX
        || prefix.len() > 64
        || !prefix.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(format!(
            "a hash is {MIN_PREFIX} to 64 hex digits, the first ones of the sha256 shown"
        ));
    }
    Ok(prefix)
}

/// The install id, made on first use and again after [`INSTALL_ID_MS`].
pub fn install_id(store: &Store, now_ms: i64) -> Result<String, String> {
    let born = store
        .meta("install_id_born")?
        .and_then(|b| b.parse::<i64>().ok());
    if let (Some(id), Some(born)) = (store.meta("install_id")?, born)
        && now_ms - born < INSTALL_ID_MS
    {
        return Ok(id);
    }
    let id = crate::random_id()?;
    store.set_meta("install_id", &id)?;
    store.set_meta("install_id_born", &now_ms.to_string())?;
    Ok(id)
}

/// The bytes of `batch` as they are hashed and sent: compact JSON.
pub fn batch_bytes(batch: &c13::Batch) -> Result<Vec<u8>, String> {
    serde_json::to_vec(batch).map_err(|e| e.to_string())
}

/// What `digest` built.
#[derive(Debug, Clone, PartialEq)]
pub struct Built {
    /// The batch.
    pub batch: c13::Batch,
    /// Its bytes.
    pub bytes: Vec<u8>,
    /// Their sha256.
    pub sha256: String,
}

/// Builds the pending batch of the days since the last decided one, replacing an older pending
/// one; none when the period holds no turn and no case. Runs `collect` first.
pub fn digest(
    store: &mut Store,
    settings: &Settings,
    now_ms: i64,
) -> Result<Option<Built>, String> {
    collect::collect(store, settings, now_ms)?;
    let today = time::day_of(now_ms);
    let last_to: Option<String> = store
        .conn
        .query_row(
            "SELECT max(period_to) FROM doc WHERE kind = 'batch' AND state != 'pending'
             AND state != 'replaced'",
            [],
            |r| r.get(0),
        )
        .map_err(sql)?;
    let first_day: Option<String> = store
        .conn
        .query_row("SELECT min(date) FROM day", [], |r| r.get(0))
        .map_err(sql)?;
    let from = match last_to.as_deref().and_then(time::day_of_date) {
        Some(day) => day + 1,
        None => first_day
            .as_deref()
            .and_then(time::day_of_date)
            .unwrap_or(today),
    };
    if from > today {
        return Ok(None);
    }
    let (from_date, to_date) = (time::date_of_day(from), time::date_of_day(today));
    let mut days: Vec<c13::Day> = Vec::new();
    {
        let mut stmt = store
            .conn
            .prepare("SELECT data FROM day WHERE date >= ?1 AND date <= ?2 ORDER BY date, route")
            .map_err(sql)?;
        let rows = stmt
            .query_map(params![from_date, to_date], |r| r.get::<_, String>(0))
            .map_err(sql)?;
        for row in rows {
            let data = row.map_err(sql)?;
            days.push(serde_json::from_str(&data).map_err(|e| format!("day: {e}"))?);
        }
    }
    let candidates: Vec<i64> = {
        let mut stmt = store
            .conn
            .prepare(
                "SELECT c.turn FROM \"case\" c JOIN turn t ON t.id = c.turn
                 WHERE c.offered IS NULL AND t.date >= ?1 AND t.date <= ?2 ORDER BY t.at_ms, t.id",
            )
            .map_err(sql)?;
        stmt.query_map(params![from_date, to_date], |r| r.get(0))
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)?
    };
    let mut cases = Vec::new();
    let mut turns = Vec::new();
    let mut dropped = 0u64;
    let mut per_day: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for id in candidates {
        let turn = collect::load_turn(&store.conn, id)?;
        let signals = outward::effective(&collect::signals_of(&store.conn, id)?, turn.positive);
        if signals.is_empty() {
            continue;
        }
        let count = per_day.entry(time::date_of(turn.at_ms)).or_default();
        if *count >= CASES_PER_DAY {
            dropped += 1;
            continue;
        }
        *count += 1;
        cases.push(outward::case(cases.len() as u64 + 1, &turn, &signals));
        turns.push(id);
    }
    if days.iter().all(|d| d.turns == 0) && cases.is_empty() {
        return Ok(None);
    }
    let batch = c13::Batch {
        contract: c13::BatchContract::C13,
        version: C13_VERSION.to_owned(),
        header: c13::Header {
            batch_id: crate::random_id()?,
            install_id: install_id(store, now_ms)?,
            paseka: outward::build(paseka_contracts::BUILD_VERSION),
            language: match settings.language {
                crate::config::Language::Ru => c13::Language::Ru,
                crate::config::Language::En => c13::Language::En,
            },
            period_from: from_date,
            period_to: to_date,
            optional_signals: Vec::new(),
        },
        days,
        cases,
        cases_dropped: dropped,
    };
    let mut batch = outward::sanitize_batch(batch);
    let mut bytes = batch_bytes(&batch)?;
    while bytes.len() > MAX_BYTES && !batch.cases.is_empty() {
        batch.cases.pop();
        turns.pop();
        batch.cases_dropped += 1;
        bytes = batch_bytes(&batch)?;
    }
    if bytes.len() > MAX_BYTES {
        return Err(format!(
            "the batch is {} bytes, over {MAX_BYTES}",
            bytes.len()
        ));
    }
    let sha256 = crate::sha256_hex(&bytes);
    let tx = store.conn.transaction().map_err(sql)?;
    tx.execute(
        "UPDATE doc SET state = 'replaced', decided_ms = ?1 WHERE kind = 'batch' AND state = 'pending'",
        [now_ms],
    )
    .map_err(sql)?;
    tx.execute(
        "INSERT INTO doc(kind, created_ms, period_from, period_to, bytes, sha256, state, turns)
         VALUES('batch', ?1, ?2, ?3, ?4, ?5, 'pending', ?6)",
        params![
            now_ms,
            batch.header.period_from,
            batch.header.period_to,
            bytes,
            sha256,
            serde_json::to_string(&turns).map_err(|e| e.to_string())?,
        ],
    )
    .map_err(sql)?;
    tx.commit().map_err(sql)?;
    Ok(Some(Built {
        batch,
        bytes,
        sha256,
    }))
}

/// The stored bytes of `doc` parsed into their closed type and rebuilt through the projection;
/// `Err` when that gives other bytes, or when the bytes no longer have the sha256 the owner was
/// shown (consent is bound to the exact bytes, ADR-0127 section 7).
pub fn rebuilt(doc: &Doc) -> Result<(), String> {
    if crate::sha256_hex(&doc.bytes) != doc.sha256 {
        return Err(
            "the stored bytes do not have the hash that was shown; nothing was approved".to_owned(),
        );
    }
    let again = match doc.kind.as_str() {
        "batch" => {
            let batch: c13::Batch = serde_json::from_slice(&doc.bytes)
                .map_err(|e| format!("the stored batch is not a C13 batch: {e}"))?;
            batch_bytes(&outward::sanitize_batch(batch))?
        }
        "report" => {
            let report: c14::Report = serde_json::from_slice(&doc.bytes)
                .map_err(|e| format!("the stored report is not a C14 report: {e}"))?;
            crate::report::report_bytes(&outward::sanitize_report(report)?)?
        }
        other => return Err(format!("unknown document kind {other}")),
    };
    if again == doc.bytes {
        Ok(())
    } else {
        Err("the stored bytes do not pass the outward projection; nothing was approved".to_owned())
    }
}

/// Expires pending documents older than [`EXPIRE_MS`]: their cases are not offered again.
pub fn expire(tx: &Transaction<'_>, now_ms: i64) -> Result<(), String> {
    let old: Vec<(i64, String, String)> = {
        let mut stmt = tx
            .prepare("SELECT id, kind, turns FROM doc WHERE state = 'pending' AND created_ms < ?1")
            .map_err(sql)?;
        stmt.query_map([now_ms - EXPIRE_MS], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)?
    };
    for (id, kind, turns) in old {
        settle(tx, id, &kind, &turns, "expired", now_ms)?;
    }
    Ok(())
}

/// Sets document `id` to `state` and records it on its cases.
fn settle(
    tx: &Transaction<'_>,
    id: i64,
    kind: &str,
    turns: &str,
    state: &str,
    now_ms: i64,
) -> Result<(), String> {
    tx.execute(
        "UPDATE doc SET state = ?2, decided_ms = ?3 WHERE id = ?1",
        params![id, state, now_ms],
    )
    .map_err(sql)?;
    let turns: Vec<i64> = serde_json::from_str(turns).unwrap_or_default();
    for turn in turns {
        if kind == "batch" {
            tx.execute(
                "UPDATE \"case\" SET offered = ?2 WHERE turn = ?1 AND offered IS NULL",
                params![turn, id],
            )
            .map_err(sql)?;
        } else {
            tx.execute(
                "UPDATE \"case\" SET report = ?2 WHERE turn = ?1",
                params![turn, state],
            )
            .map_err(sql)?;
        }
    }
    Ok(())
}

/// The owner's yes or no.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// `approve`.
    Approve,
    /// `reject`.
    Reject,
}

/// The owner's answer for the pending document whose sha256 starts with `prefix`; returns it.
pub fn answer(store: &mut Store, prefix: &str, answer: Answer, now_ms: i64) -> Result<Doc, String> {
    {
        let tx = store.conn.transaction().map_err(sql)?;
        expire(&tx, now_ms)?;
        tx.commit().map_err(sql)?;
    }
    let Some(doc) = find(&store.conn, prefix)? else {
        let shown = pending_batch(&store.conn)?
            .map(|d| format!("; the pending batch is {}", &d.sha256[..16]))
            .unwrap_or_default();
        return Err(format!("no document has the hash {}{shown}", prefix.trim()));
    };
    // A retry of `/feedback send <hash>`: the yes was given; `upload` checks the bytes again.
    if doc.state == "approved" && answer == Answer::Approve {
        return Ok(doc);
    }
    match doc.state.as_str() {
        "pending" => {}
        "replaced" => {
            return Err(
                "that version was replaced by a newer one; nothing was approved: look at the new one first"
                    .to_owned(),
            );
        }
        "expired" => return Err("that document expired after 7 days; nothing was sent".to_owned()),
        state => return Err(format!("that document is already {state}")),
    }
    if answer == Answer::Approve {
        rebuilt(&doc)?;
    }
    let turns: String = store
        .conn
        .query_row("SELECT turns FROM doc WHERE id = ?1", [doc.id], |r| {
            r.get(0)
        })
        .map_err(sql)?;
    let state = match answer {
        Answer::Approve => "approved",
        Answer::Reject => "rejected",
    };
    let tx = store.conn.transaction().map_err(sql)?;
    settle(&tx, doc.id, &doc.kind, &turns, state, now_ms)?;
    tx.commit().map_err(sql)?;
    Ok(Doc {
        state: state.to_owned(),
        ..doc
    })
}

/// Writes `bytes` to `path` with mode 0600: a temporary file, fsync, rename.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{}: not a file name", path.display()))?;
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    let failed = |e: std::io::Error| format!("{}: {e}", tmp.display());
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(failed)?;
    file.write_all(bytes).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    drop(file);
    fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// The id a document's header names.
fn doc_id(doc: &Doc) -> String {
    let value: serde_json::Value = serde_json::from_slice(&doc.bytes).unwrap_or_default();
    let header = &value["header"];
    header["batch_id"]
        .as_str()
        .or_else(|| header["report_id"].as_str())
        .unwrap_or("")
        .to_owned()
}

/// Writes the approved document whose sha256 starts with `prefix`, else the newest approved
/// one, to `out` (by default `<dir>/out/<kind>-<date>-<8 hex>.json`) and returns the document and
/// the path. With `feedback.endpoint` off the file is how it leaves, so it is recorded in the sent
/// log and the document becomes `sent` (phase 1); with an endpoint the document stays `approved`
/// until `upload` delivers it (ADR-0137).
pub fn export(
    store: &mut Store,
    settings: &Settings,
    prefix: Option<&str>,
    out: Option<&Path>,
    now_ms: i64,
) -> Result<(Doc, PathBuf), String> {
    let doc = match prefix {
        Some(prefix) => find(&store.conn, prefix)?
            .ok_or_else(|| format!("no document has the hash {}", prefix.trim()))?,
        None => store
            .conn
            .query_row(
                &format!(
                    "SELECT {DOC_COLUMNS} FROM doc WHERE state = 'approved' ORDER BY id DESC LIMIT 1"
                ),
                [],
                doc_of,
            )
            .optional()
            .map_err(sql)?
            .ok_or("nothing is approved: approve a batch or a report by its hash first")?,
    };
    if doc.state != "approved" && doc.state != "sent" {
        return Err(format!(
            "that document is {}; only an approved one is exported",
            doc.state
        ));
    }
    let path = if let Some(path) = out {
        path.to_owned()
    } else {
        make_dir(&settings.out())?;
        settings.out().join(format!(
            "paseka-{}-{}-{}.json",
            doc.kind,
            time::date_of(now_ms),
            &doc.sha256[..8]
        ))
    };
    write_file(&path, &doc.bytes)?;
    if doc.state == "approved" && settings.endpoint.is_some() {
        return Ok((doc, path));
    }
    if doc.state == "approved" {
        let tx = store.conn.transaction().map_err(sql)?;
        tx.execute(
            "INSERT INTO sent(at_ms, kind, doc_id, size, sha256, bytes) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                now_ms,
                doc.kind,
                doc_id(&doc),
                doc.bytes.len() as i64,
                doc.sha256,
                doc.bytes,
            ],
        )
        .map_err(sql)?;
        tx.execute(
            "UPDATE doc SET state = 'sent', decided_ms = ?2 WHERE id = ?1",
            params![doc.id, now_ms],
        )
        .map_err(sql)?;
        tx.commit().map_err(sql)?;
    }
    Ok((
        Doc {
            state: "sent".to_owned(),
            ..doc
        },
        path,
    ))
}

/// The approved documents not sent yet, oldest first.
pub fn approved(conn: &Connection) -> Result<Vec<Doc>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {DOC_COLUMNS} FROM doc WHERE state = 'approved' ORDER BY created_ms, id"
        ))
        .map_err(sql)?;
    stmt.query_map([], doc_of)
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)
}

/// Records that the intake at `host` took `doc` as `intake_id`: the sent log, and the document
/// becomes `sent`.
pub fn record_upload(
    store: &mut Store,
    doc: &Doc,
    host: &str,
    intake_id: &str,
    now_ms: i64,
) -> Result<(), String> {
    let tx = store.conn.transaction().map_err(sql)?;
    tx.execute(
        "INSERT INTO sent(at_ms, kind, doc_id, size, sha256, bytes, answer)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            now_ms,
            doc.kind,
            doc_id(doc),
            doc.bytes.len() as i64,
            doc.sha256,
            doc.bytes,
            format!("{host} {intake_id}"),
        ],
    )
    .map_err(sql)?;
    tx.execute(
        "UPDATE doc SET state = 'sent', decided_ms = ?2 WHERE id = ?1",
        params![doc.id, now_ms],
    )
    .map_err(sql)?;
    tx.commit().map_err(sql)
}

/// One line per document that left: time, kind, id, size, sha256, and where it went: the
/// intake's host and id, or a file.
pub fn sent(conn: &Connection) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare("SELECT at_ms, kind, doc_id, size, sha256, answer FROM sent ORDER BY at_ms, id")
        .map_err(sql)?;
    stmt.query_map([], |r| {
        let to = match r.get::<_, Option<String>>(5)? {
            Some(answer) => match answer.split_once(' ') {
                Some((host, id)) => format!("sent to {host} as {id}"),
                None => format!("sent to {answer}"),
            },
            None => "exported to a file".to_owned(),
        };
        Ok(format!(
            "{}  {}  {}  {} B  sha256 {}  {to}",
            time::stamp(r.get(0)?),
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, String>(4)?,
        ))
    })
    .map_err(sql)?
    .collect::<Result<_, _>>()
    .map_err(sql)
}

/// Deletes the cases and the pending documents; with `all` also the turns, the aggregates, the
/// sent log, the marks, the offered unit failures and the install id. The cursors of the journal
/// and the inbox stay, so nothing is read again.
pub fn forget(store: &mut Store, all: bool) -> Result<(), String> {
    let tx = store.conn.transaction().map_err(sql)?;
    tx.execute_batch(
        "DELETE FROM \"case\"; DELETE FROM signal; DELETE FROM mark;
         DELETE FROM doc WHERE state = 'pending';",
    )
    .map_err(sql)?;
    if all {
        tx.execute_batch(
            "DELETE FROM turn; DELETE FROM day; DELETE FROM sent; DELETE FROM doc;
             DELETE FROM unit_offer;
             DELETE FROM meta WHERE key IN ('install_id', 'install_id_born');",
        )
        .map_err(sql)?;
    }
    tx.commit().map_err(sql)
}
