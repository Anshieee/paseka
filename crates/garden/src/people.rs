//! The people of the garden (C7 `people` and `person_important`, ADR-0178 section 10): a page of
//! the live person entities with the facts a reader of the owner's sees about each, and the
//! owner's mark `important`. A mark stays on the entity it was set on, and a person is important
//! when they or an entity merged into them carry one, so a merge keeps it and an undo gives it
//! back to the side that had it.

use rusqlite::{Connection, params};
use serde_json::Value;

use crate::api::{ApiError, as_f64, json_len};
use crate::dated::clip;
use crate::decisions::{self, DecisionKind, important_payload};
use crate::model::{Entity, EntityId, EntityKind, UnixTime};
use crate::store::{self, HOLDS, JUDGED, Store, StoreError, norm};
use crate::summary;
use crate::wire::c7;

/// Entries of a page without `limit`.
const PAGE: i64 = 50;
/// The most entries of one page.
pub const MAX_PAGE: i64 = 200;
/// The most bytes of one answer.
pub const MAX_PAGE_BYTES: usize = 512 * 1024;
/// The most bytes of a person without aliases; a longer name is cut.
pub(crate) const MAX_BARE_BYTES: usize = MAX_PAGE_BYTES / 2;
/// Bytes kept for an answer's fields around its list.
pub(crate) const ENVELOPE: usize = 64;

/// The live entities that carry a mark, their own or one of an entity merged into them.
pub(crate) const IMPORTANT: &str = "SELECT coalesce(g.merged_into, g.id) FROM important_people m
    JOIN entities g ON g.id = m.entity";

/// The order of the people: SQLite sorts the missing `last_at` of a person without facts last.
const ORDER: &str = "important DESC, facts DESC, last_at DESC, name, id";

/// The bounds of a page asked for with `limit` and `offset`.
pub(crate) fn page_bounds(limit: Option<u64>, offset: Option<u64>) -> (i64, i64) {
    let limit = limit.map_or(PAGE, |l| i64::try_from(l).unwrap_or(MAX_PAGE));
    let offset = i64::try_from(offset.unwrap_or(0)).unwrap_or(i64::MAX);
    (limit.clamp(1, MAX_PAGE), offset)
}

/// The page of people `req` asks for at `now`, in the order its schema states, each with the
/// summary that stands. It ends before the person that would take the answer over
/// [`MAX_PAGE_BYTES`]; a person who would alone keeps the aliases that fit.
///
/// # Errors
///
/// Failures of the store or the edge table.
pub fn people(
    store: &Store,
    req: &c7::PeopleRequest,
    now: UnixTime,
) -> Result<c7::PeopleResponse, ApiError> {
    let q = req.q.as_deref().map_or_else(String::new, norm);
    let (limit, offset) = page_bounds(req.limit, req.offset);
    let mut st = store.conn().prepare(&format!(
        "WITH person AS (
             SELECT e.id, e.name, e.id IN ({IMPORTANT}) AS important, count(f.id) AS facts,
                 max(f.observed_at) AS last_at
             FROM entities e LEFT JOIN facts f
                 ON f.entity = e.id AND f.sensitivity <> 'secret' AND {HOLDS} AND {JUDGED}
             WHERE e.kind = 'person' AND e.merged_into IS NULL
               AND (instr(e.name_norm, ?3) OR EXISTS (SELECT 1 FROM entity_aliases n
                    WHERE n.entity = e.id AND instr(n.alias_norm, ?3)))
             GROUP BY e.id),
         page AS (SELECT * FROM person ORDER BY {ORDER} LIMIT ?4 OFFSET ?5)
         SELECT t.total, p.id, p.name, p.important, p.facts, p.last_at, a.alias
         FROM (SELECT count(*) AS total FROM person) t
         LEFT JOIN page p ON 1
         LEFT JOIN entity_aliases a ON a.entity = p.id
         ORDER BY {ORDER}, a.ord"
    ))?;
    let mut rows = st.query(params![now, now, q, limit, offset])?;
    let (mut people, mut total, mut bytes) = (Vec::<c7::Person>::new(), 0, ENVELOPE);
    while let Some(r) = rows.next()? {
        total = r.get::<_, i64>(0)?.unsigned_abs();
        let Some(entity) = r.get::<_, Option<String>>(1)? else {
            break;
        };
        if people.last().is_none_or(|p| p.entity != entity) {
            let id = EntityId(entity);
            let mut person = c7::Person {
                owner: id.0 == store::OWNER,
                name: r.get(2)?,
                aliases: Vec::new(),
                important: r.get(3)?,
                facts: r.get::<_, i64>(4)?.unsigned_abs(),
                last_fact_at: r.get::<_, Option<UnixTime>>(5)?.map(as_f64),
                summary: summary::shown(store, &id, now)?,
                entity: id.0,
            };
            if json_len(serde_json::to_vec(&person))? > MAX_BARE_BYTES {
                person.name = clip(&person.name);
            }
            bytes += json_len(serde_json::to_vec(&person))? + 1;
            people.push(person);
        }
        if let Some(alias) = r.get::<_, Option<String>>(6)?
            && let Some(person) = people.last_mut()
        {
            bytes += json_len(serde_json::to_vec(&alias))? + 1;
            person.aliases.push(alias);
        }
        if bytes > MAX_PAGE_BYTES {
            if let [alone] = people.as_mut_slice() {
                alone.aliases.pop();
            } else {
                people.pop();
            }
            break;
        }
    }
    let shown = u64::try_from(people.len()).unwrap_or(u64::MAX);
    Ok(c7::PeopleResponse {
        more: offset.unsigned_abs().saturating_add(shown) < total,
        people,
        total,
    })
}

/// The live person `id` stands for now.
///
/// # Errors
///
/// [`StoreError::NotFound`] for an unknown id, [`StoreError::Invalid`] for an entity that is not
/// a person; SQLite errors.
pub(crate) fn live_person(store: &Store, id: &EntityId) -> Result<Entity, StoreError> {
    let e = store
        .survivor(id)?
        .ok_or_else(|| StoreError::NotFound(format!("entity {}", id.0)))?;
    if e.kind != EntityKind::Person {
        return Err(StoreError::Invalid(format!(
            "entity {} is a {}, not a person",
            e.id.0, e.kind
        )));
    }
    Ok(e)
}

/// Sets or clears the owner's mark on the person `id` stands for now, in one unit of work with
/// its entry of the decision journal; returns the live entity. A mark that already stands as
/// asked writes nothing.
///
/// # Errors
///
/// Those of [`Store::survivor`], [`StoreError::NotFound`] for an unknown id and
/// [`StoreError::Invalid`] for an entity that is not a person. Nothing is written then.
pub fn set_important(
    store: &mut Store,
    id: &EntityId,
    important: bool,
    at: UnixTime,
) -> Result<EntityId, StoreError> {
    store.atomically(|s| {
        let e = live_person(s, id)?;
        if is_important(s.conn(), &e.id)? != important {
            let payload = important_payload(&e, important)?;
            mark(s.conn(), &e.id, important, decisions::OWNER, at, &payload)?;
        }
        Ok(e.id)
    })
}

/// Whether the live entity `id`, or one merged into it, carries the mark.
pub(crate) fn is_important(c: &Connection, id: &EntityId) -> Result<bool, StoreError> {
    let sql = format!("SELECT ?1 IN ({IMPORTANT})");
    Ok(c.query_row(&sql, [&id.0], |r| r.get(0))?)
}

/// Marks the person `id`, or clears the marks of the live person `id` and of everything merged
/// into them, and journals `payload` as the decision of `by`, in the caller's unit of work.
pub(crate) fn mark(
    c: &Connection,
    id: &EntityId,
    important: bool,
    by: &str,
    at: UnixTime,
    payload: &Value,
) -> Result<(), StoreError> {
    c.execute(
        if important {
            "INSERT OR IGNORE INTO important_people (entity) VALUES (?1)"
        } else {
            "DELETE FROM important_people WHERE entity IN
                 (SELECT id FROM entities WHERE id = ?1 OR merged_into = ?1)"
        },
        [&id.0],
    )?;
    decisions::record(c, at, by, DecisionKind::PersonImportant, payload)
}
