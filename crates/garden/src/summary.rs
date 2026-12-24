//! The summaries of people (C7 `summary_take` and `summary_done`, ADR-0199 section 7): who is due
//! one with the facts it may rest on, the store of what the night wrote, and the one rule by which
//! `people` and `person` show it. A summary is derived data in `person_summaries`: no fact, record,
//! index row, vector or journal entry comes from it.

use std::cmp::Reverse;

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::api::{ApiError, as_f64, json_len};
use crate::dated::clip;
use crate::judge;
use crate::miss::lower_hex;
use crate::model::{EntityId, EntityKind, FactId, UnixTime};
use crate::people::{ENVELOPE, IMPORTANT, MAX_BARE_BYTES, MAX_PAGE_BYTES};
use crate::person::{self, NEWEST, takes};
use crate::sort;
use crate::store::{self, HOLDS, JUDGED, Store, StoreError};
use crate::wire::c7;

/// People of a page without `limit`.
const PAGE: usize = 20;
/// Most people of one `summary_take` page and most summaries of one `summary_done` call.
pub(crate) const MAX_BATCH: usize = 100;
/// Most statements of a summary.
const MAX_STATEMENTS: usize = 10;
/// Most characters of the statements of a summary together.
const MAX_CHARS: usize = 2_000;
/// Most citations of a summary.
const MAX_CITATIONS: usize = 100;

/// A fact over alias `f` that waits in the forget queue, itself or as the copy a merge, a split or
/// the undo of one moved it to, since a queue row keeps the id it was queued with.
const FORGOTTEN: &str = "f.id IN (
    WITH RECURSIVE gone(id, entity, by, text) AS (
        SELECT g.id, g.entity, g.superseded_by, g.text FROM forget_queue q
        JOIN facts g ON g.id = q.fact_id WHERE q.taken_at IS NULL
        UNION
        SELECT g.id, g.entity, g.superseded_by, g.text FROM gone w
        JOIN facts g ON g.id = w.by AND g.entity <> w.entity AND g.text = w.text)
    SELECT id FROM gone)";

/// A person due a summary: their place (the owner, then important ones, then more facts to rest
/// on, then the id) and the basis of those facts.
type Due = (Reverse<(bool, bool, usize)>, EntityId, String);

/// A fact over alias `f` that a summary may rest on at `?1` = `?2`, but for the label of its
/// attribute, which [`grounds`] checks.
fn usable() -> String {
    format!("f.sensitivity <> 'secret' AND {HOLDS} AND {JUDGED} AND NOT {FORGOTTEN}")
}

/// The facts a summary of the live person `id` may rest on at `now`, newest first: the current ones
/// the owner's readers see, without those waiting in the forget queue and those of an attribute the
/// card labels `unconfirmed`.
fn grounds(store: &Store, id: &EntityId, now: UnixTime) -> Result<Vec<FactId>, ApiError> {
    let sql = format!(
        "SELECT f.id FROM facts f WHERE f.entity = ?3 AND {} ORDER BY {NEWEST}",
        usable()
    );
    let mut facts = person::ids(store, &sql, params![now, now, id.0])?;
    let doubtful = person::unconfirmed_facts(store, &id.0, now)?;
    facts.retain(|f| !doubtful.contains(f));
    Ok(facts)
}

/// The opaque mark of the set `facts` of the person `id`, whatever its order.
fn basis(id: &EntityId, facts: &[FactId]) -> String {
    let mut ids: Vec<&str> = facts.iter().map(|f| f.0.as_str()).collect();
    sort::sort(&mut ids);
    let mut hash = Sha256::new();
    for part in std::iter::once(id.0.as_str()).chain(ids) {
        hash.update(part);
        hash.update([0u8]);
    }
    lower_hex(&hash.finalize())
}

/// The summary of the live person `id` as `people` and `person` show it at `now`: none when none is
/// stored or a fact it cites is no longer one it may rest on.
///
/// # Errors
///
/// Failures of the store or the edge table.
pub(crate) fn shown(
    store: &Store,
    id: &EntityId,
    now: UnixTime,
) -> Result<Option<c7::PersonSummary>, ApiError> {
    let Some((mut summary, statements)) = stored(store.conn(), id)? else {
        return Ok(None);
    };
    summary.statements = serde_json::from_slice(statements.as_bytes())
        .map_err(|_| StoreError::Corrupt(format!("summary of {}: statements", id.0)))?;
    let facts = grounds(store, id, now)?;
    let mut cited = summary.statements.iter().flat_map(|s| &s.facts);
    let stands = cited.all(|c| facts.iter().any(|f| f.0 == *c));
    Ok(stands.then_some(summary))
}

/// The stored summary of `id` without its statements, and their JSON.
fn stored(
    c: &Connection,
    id: &EntityId,
) -> Result<Option<(c7::PersonSummary, String)>, StoreError> {
    let sql = "SELECT statements, written_at, model, prompt_version FROM person_summaries
         WHERE entity = ?1";
    let row = c.query_row(sql, [&id.0], |r| {
        let summary = c7::PersonSummary {
            statements: Vec::new(),
            written_at: as_f64(r.get(1)?),
            model: r.get(2)?,
            prompt_version: r.get(3)?,
        };
        Ok((summary, r.get(0)?))
    });
    Ok(row.optional()?)
}

/// Drops the summaries of `entities`, whose facts move, in the caller's unit of work.
pub(crate) fn drop_of(c: &Connection, entities: [&EntityId; 2]) -> Result<(), StoreError> {
    c.execute(
        "DELETE FROM person_summaries WHERE entity IN (?1, ?2)",
        entities.map(|e| &e.0),
    )?;
    Ok(())
}

/// The people due a summary at `now` but those of `skip`, in the order of [`Due`].
fn due(
    store: &Store,
    min_facts: u64,
    skip: &[String],
    now: UnixTime,
) -> Result<Vec<Due>, ApiError> {
    let least = usize::try_from(min_facts).unwrap_or(usize::MAX);
    let mut due = Vec::new();
    for (id, important) in candidates(store.conn(), min_facts, now)? {
        if skip.contains(&id.0) {
            continue;
        }
        let owner = id.0 == store::OWNER;
        let facts = grounds(store, &id, now)?;
        let wanted = owner || important || facts.len() >= least;
        if facts.is_empty() || !wanted {
            continue;
        }
        let basis = basis(&id, &facts);
        if stored_basis(store.conn(), &id)?.as_ref() != Some(&basis) {
            due.push((Reverse((owner, important, facts.len())), id, basis));
        }
    }
    sort::sort(&mut due);
    Ok(due)
}

/// The live people with a fact of [`usable`] who are the owner, important or have at least
/// `min_facts` of them, each with whether they are important.
fn candidates(
    c: &Connection,
    min_facts: u64,
    now: UnixTime,
) -> Result<Vec<(EntityId, bool)>, StoreError> {
    let mut st = c.prepare(&format!(
        "SELECT e.id, e.id IN ({IMPORTANT}) AS important
         FROM entities e JOIN facts f ON f.entity = e.id AND {}
         WHERE e.kind = 'person' AND e.merged_into IS NULL
         GROUP BY e.id
         HAVING e.id = ?3 OR important OR count(*) >= ?4",
        usable()
    ))?;
    let least = i64::try_from(min_facts).unwrap_or(i64::MAX);
    let rows = st.query_map(params![now, now, store::OWNER, least], |r| {
        Ok((EntityId(r.get(0)?), r.get(1)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The basis the stored summary of `id` was written from.
fn stored_basis(c: &Connection, id: &EntityId) -> Result<Option<String>, StoreError> {
    let sql = "SELECT basis FROM person_summaries WHERE entity = ?1";
    Ok(c.query_row(sql, [&id.0], |r| r.get(0)).optional()?)
}

/// The page of people `req` asks for at `now`, in the order its schema states. It ends before the
/// person who would take it over [`MAX_PAGE_BYTES`]; one who would alone is cut under the flags.
///
/// # Errors
///
/// Failures of the store or the edge table.
pub(crate) fn take(
    store: &Store,
    req: &c7::SummaryTakeRequest,
    now: UnixTime,
) -> Result<c7::SummaryTakeResponse, ApiError> {
    let limit = req
        .limit
        .map_or(PAGE, |l| usize::try_from(l).unwrap_or(MAX_BATCH))
        .clamp(1, MAX_BATCH);
    let due = due(
        store,
        req.min_facts,
        req.skip.as_deref().unwrap_or_default(),
        now,
    )?;
    let conflicts = judge::any_open_conflict(store)?;
    let (total, mut people) = (due.len(), Vec::new());
    let mut room = MAX_PAGE_BYTES - ENVELOPE;
    for (_, id, basis) in due.into_iter().take(limit) {
        let Some((person, left)) = offer(store, &id, basis, conflicts, room, now)? else {
            break;
        };
        if !people.is_empty() && (person.aliases_cut || person.facts_cut) {
            break;
        }
        room = left;
        people.push(person);
    }
    Ok(c7::SummaryTakeResponse {
        more: people.len() < total,
        people,
    })
}

/// The entry of the live person `id` in at most `room` bytes, its lists cut to them, and the bytes
/// left; none when not even its name fits.
fn offer(
    store: &Store,
    id: &EntityId,
    basis: String,
    conflicts: bool,
    mut room: usize,
    now: UnixTime,
) -> Result<Option<(c7::SummaryPerson, usize)>, ApiError> {
    let e = store
        .entity(id)?
        .ok_or_else(|| StoreError::Corrupt(format!("entity {}: gone", id.0)))?;
    let mut person = c7::SummaryPerson {
        owner: e.id.0 == store::OWNER,
        entity: e.id.0,
        name: e.name,
        aliases: Vec::new(),
        aliases_cut: false,
        facts: Vec::new(),
        facts_cut: false,
        basis,
    };
    if json_len(serde_json::to_vec(&person))? > MAX_BARE_BYTES {
        person.name = clip(&person.name);
    }
    if !takes(&mut room, serde_json::to_vec(&person))? {
        return Ok(None);
    }
    (person.aliases, person.aliases_cut) = person::aliases(&mut room, e.aliases)?;
    for fact in grounds(store, id, now)? {
        let fact = person::wired(store, person::found(store, &fact)?, conflicts)?;
        if !takes(&mut room, serde_json::to_vec(&fact))? {
            person.facts_cut = true;
            break;
        }
        person.facts.push(fact);
    }
    Ok(Some((person, room)))
}

/// Stores the summary `item` written by `model` with `prompt_version` at `now` in place of the
/// person's previous one, or refuses it and leaves that one, in one unit of work.
///
/// # Errors
///
/// Failures of the store or the edge table; nothing is written then.
pub(crate) fn write(
    store: &mut Store,
    item: &c7::SummaryWritten,
    (model, prompt_version): (&str, &str),
    now: UnixTime,
) -> Result<c7::SummaryDoneItem, ApiError> {
    let reason = store.atomically(|s| -> Result<_, ApiError> {
        let id = match check(s, item, now)? {
            Ok(id) => id,
            Err(reason) => return Ok(Some(reason)),
        };
        let statements = serde_json::to_string(&item.statements)
            .map_err(|e| StoreError::Invalid(format!("summary does not serialize: {e}")))?;
        s.conn().execute(
            "INSERT OR REPLACE INTO person_summaries
                 (entity, basis, statements, model, prompt_version, written_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id.0, item.basis, statements, model, prompt_version, now],
        )?;
        Ok(None)
    })?;
    Ok(c7::SummaryDoneItem {
        entity: item.entity.clone(),
        outcome: if reason.is_none() {
            c7::SummaryOutcome::Stored
        } else {
            c7::SummaryOutcome::Refused
        },
        reason,
    })
}

/// The live person `item` is about, or why it is refused at `now`.
fn check(
    store: &Store,
    item: &c7::SummaryWritten,
    now: UnixTime,
) -> Result<Result<EntityId, c7::SummaryRefusal>, ApiError> {
    if let Some(reason) = malformed(&item.statements) {
        return Ok(Err(reason));
    }
    let asked = store.survivor(&EntityId(item.entity.clone()))?;
    let Some(person) = asked.filter(|e| e.kind == EntityKind::Person) else {
        return Ok(Err(c7::SummaryRefusal::UnknownPerson));
    };
    let facts = grounds(store, &person.id, now)?;
    if basis(&person.id, &facts) != item.basis {
        return Ok(Err(c7::SummaryRefusal::OutdatedBasis));
    }
    let mut cited = item.statements.iter().flat_map(|s| &s.facts);
    let Some(outside) = cited.find(|c| !facts.iter().any(|f| f.0 == **c)) else {
        return Ok(Ok(person.id));
    };
    let Some(fact) = store.fact(&FactId(outside.clone()))? else {
        return Ok(Err(c7::SummaryRefusal::UnknownFact));
    };
    let about = store.survivor(&fact.entity)?;
    Ok(Err(if about.is_some_and(|e| e.id == person.id) {
        c7::SummaryRefusal::ExcludedFact
    } else {
        c7::SummaryRefusal::OtherPerson
    }))
}

/// Why `statements` are no summary, whatever facts they cite.
fn malformed(statements: &[c7::SummaryStatement]) -> Option<c7::SummaryRefusal> {
    if statements.is_empty() || statements.iter().any(|s| s.text.trim().is_empty()) {
        return Some(c7::SummaryRefusal::Empty);
    }
    let chars: usize = statements.iter().map(|s| s.text.chars().count()).sum();
    let citations: usize = statements.iter().map(|s| s.facts.len()).sum();
    if statements.len() > MAX_STATEMENTS || chars > MAX_CHARS || citations > MAX_CITATIONS {
        return Some(c7::SummaryRefusal::TooLong);
    }
    let uncited = statements.iter().any(|s| s.facts.is_empty());
    uncited.then_some(c7::SummaryRefusal::Uncited)
}
