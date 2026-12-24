//! One person of the garden (C7 `person` and `person_facts`, ADR-0199): the card with the value
//! each attribute has now, chosen from the facts at the read, and the facts in pages. Only the
//! facts a reader of the owner's sees are in either; nothing is written.

use std::cmp::Reverse;

use paseka_lasting::{Nature, STALE_SECONDS, nature};
use rusqlite::{Params, params};

use crate::api::{ApiError, as_f64, json_len, wire_fact};
use crate::dated::clip;
use crate::edge::{digest_item, source_rank, stated_at};
use crate::judge;
use crate::model::{Entity, EntityId, Fact, FactId, SourceKind, UnixTime};
use crate::people::{ENVELOPE, MAX_BARE_BYTES, MAX_PAGE_BYTES, is_important};
use crate::sort;
use crate::store::{self, JUDGED, Store, StoreError};
use crate::summary;
use crate::wire::c7;

/// The most bytes of one fact, whose texts are cut when it is longer, and of the other
/// candidates of one attribute.
const MAX_PART_BYTES: usize = 64 * 1024;

/// A fact over alias `f` of the person `?2` that the garden believes at `?1` and that is no
/// secret, whatever its validity; every query adds [`JUDGED`].
const BELIEVED: &str = "f.entity = ?2 AND f.sensitivity <> 'secret' AND f.recorded_at <= ?1
    AND (f.superseded_at IS NULL OR ?1 < f.superseded_at)
    AND (f.expires_at IS NULL OR ?1 < f.expires_at)";

/// The open contradictions that name a fact of the person `?1` and no secret one, oldest first.
/// `held` follows a fact to the copy an entity merge or its undo moved it to, since a digest item
/// keeps the id it was queued with.
const DISPUTES: &str = "
SELECT p.id FROM edge_proposal p
WHERE p.status = 'queued' AND p.reason = 'contradiction'
  AND NOT EXISTS (SELECT 1 FROM facts f
      WHERE f.id IN (p.fact_id, p.conflicts_with) AND f.sensitivity = 'secret')
  AND EXISTS (
      WITH RECURSIVE held(id, entity, by, text) AS (
          SELECT id, entity, superseded_by, text FROM facts
          WHERE id IN (p.fact_id, p.conflicts_with)
          UNION
          SELECT f.id, f.entity, f.superseded_by, f.text FROM held h
          JOIN facts f ON f.id = h.by AND f.entity <> h.entity AND f.text = h.text)
      SELECT 1 FROM held h JOIN entities e ON e.id = h.entity
      WHERE coalesce(e.merged_into, e.id) = ?1 AND NOT EXISTS (
          SELECT 1 FROM facts f
          WHERE f.id = h.by AND f.entity <> h.entity AND f.text = h.text))
ORDER BY p.id";

/// The place of a fact among those of its attribute, the least first: a source of the rank `raw`
/// or higher, the newest statement, the higher source rank, the later `valid_from`, the later
/// `recorded_at`, the id.
type Place = (Reverse<(bool, UnixTime, u8, UnixTime, UnixTime)>, FactId);

/// The order of a person's current and past facts over alias `f`.
pub(crate) const NEWEST: &str = "f.valid_from DESC, f.recorded_at DESC, f.id";

/// The condition of `part` over alias `f` at `?1`, and the order of its facts.
fn range(part: c7::FactsPart) -> (&'static str, &'static str) {
    match part {
        c7::FactsPart::Current => (
            "f.valid_from <= ?1 AND (f.valid_to IS NULL OR ?1 < f.valid_to)",
            NEWEST,
        ),
        c7::FactsPart::Past => ("f.valid_to <= ?1", NEWEST),
        c7::FactsPart::Upcoming => ("f.valid_from > ?1", "f.valid_from, f.recorded_at, f.id"),
    }
}

/// How many facts of the person `id` are in `part` at `now`.
fn count(
    store: &Store,
    id: &EntityId,
    part: c7::FactsPart,
    now: UnixTime,
) -> Result<u64, StoreError> {
    let (within, _) = range(part);
    let sql = format!("SELECT count(*) FROM facts f WHERE {BELIEVED} AND {JUDGED} AND {within}");
    let n: i64 = store
        .conn()
        .query_row(&sql, params![now, id.0], |r| r.get(0))?;
    Ok(n.unsigned_abs())
}

/// The facts whose ids `sql` selects.
pub(crate) fn ids(store: &Store, sql: &str, p: impl Params) -> Result<Vec<FactId>, StoreError> {
    let mut st = store.conn().prepare(sql)?;
    let rows = st.query_map(p, |r| r.get(0).map(FactId))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The fact `id`, which a query just found.
pub(crate) fn found(store: &Store, id: &FactId) -> Result<Fact, StoreError> {
    store
        .fact(id)?
        .ok_or_else(|| StoreError::Corrupt(format!("fact {}: gone", id.0)))
}

/// Takes the bytes of `json` and its comma from `room`; whether they fit.
pub(crate) fn takes(
    room: &mut usize,
    json: serde_json::Result<Vec<u8>>,
) -> Result<bool, StoreError> {
    let left = room.checked_sub(json_len(json)? + 1);
    *room = left.unwrap_or(*room);
    Ok(left.is_some())
}

/// Those of `aliases` that fit into a quarter of `room`, whose bytes they take, and whether some do
/// not.
pub(crate) fn aliases(
    room: &mut usize,
    aliases: Vec<String>,
) -> Result<(Vec<String>, bool), StoreError> {
    let (mut fitting, mut cut) = (Vec::new(), false);
    let mut share = *room / 4;
    *room -= share;
    for alias in aliases {
        if takes(&mut share, serde_json::to_vec(&alias))? {
            fitting.push(alias);
        } else {
            cut = true;
        }
    }
    *room += share;
    Ok((fitting, cut))
}

/// `fact` as the answers carry it, its texts cut when it takes more than [`MAX_PART_BYTES`].
pub(crate) fn wired(store: &Store, fact: Fact, conflicts: bool) -> Result<c7::Fact, ApiError> {
    let mut out = wire_fact(store, fact, 0.0, conflicts)?;
    if json_len(serde_json::to_vec(&out))? > MAX_PART_BYTES {
        out.fact = clip(&out.fact);
        out.source_ref = clip(&out.source_ref);
        out.quote = out.quote.as_deref().map(clip);
    }
    Ok(out)
}

/// The card of the live person `e` at `now`, at most [`MAX_PAGE_BYTES`]: the aliases may take a
/// quarter of what the names and the summary leave, the contradictions a third of the rest and the
/// attributes what is left then, and an entry that does not fit is left out under the flag of its
/// list.
///
/// # Errors
///
/// Failures of the store or the edge table.
pub(crate) fn card(
    store: &Store,
    e: Entity,
    now: UnixTime,
) -> Result<c7::PersonResponse, ApiError> {
    let mut card = c7::PersonResponse {
        owner: e.id.0 == store::OWNER,
        important: is_important(store.conn(), &e.id)?,
        current: count(store, &e.id, c7::FactsPart::Current, now)?,
        past: count(store, &e.id, c7::FactsPart::Past, now)?,
        upcoming: count(store, &e.id, c7::FactsPart::Upcoming, now)?,
        name: e.name,
        aliases: Vec::new(),
        aliases_cut: false,
        attributes: Vec::new(),
        attributes_cut: false,
        contradictions: Vec::new(),
        contradictions_cut: false,
        summary: summary::shown(store, &e.id, now)?,
        entity: e.id.0,
    };
    if json_len(serde_json::to_vec(&card))? > MAX_BARE_BYTES {
        card.name = clip(&card.name);
    }
    let mut room = MAX_PAGE_BYTES.saturating_sub(json_len(serde_json::to_vec(&card))?);
    (card.aliases, card.aliases_cut) = aliases(&mut room, e.aliases)?;
    let mut share = room / 3;
    room -= share;
    for id in disputes(store, &card.entity)? {
        let Some(item) = digest_item(store, id)? else {
            continue;
        };
        if item.candidate.secret_ref.is_some() {
            continue;
        }
        if takes(&mut share, serde_json::to_vec(&item))? {
            card.contradictions.push(item);
        } else {
            card.contradictions_cut = true;
        }
    }
    room += share;
    let conflicts = judge::any_open_conflict(store)?;
    for (attribute, places) in attributes(store, &card.entity, now)? {
        let Some(item) = value(store, attribute, places, conflicts, now)? else {
            continue;
        };
        if takes(&mut room, serde_json::to_vec(&item))? {
            card.attributes.push(item);
        } else {
            card.attributes_cut = true;
        }
    }
    Ok(card)
}

/// The rows of [`DISPUTES`] for the person `entity`.
fn disputes(store: &Store, entity: &str) -> Result<Vec<i64>, StoreError> {
    let mut st = store.conn().prepare(DISPUTES)?;
    let rows = st.query_map([entity], |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The attributes of the person `entity` with a current fact at `now`, by name, each with the
/// places of those facts, the value's first.
fn attributes(
    store: &Store,
    entity: &str,
    now: UnixTime,
) -> Result<Vec<(String, Vec<Place>)>, ApiError> {
    let (within, _) = range(c7::FactsPart::Current);
    let sql = format!(
        "SELECT f.id FROM facts f
         WHERE {BELIEVED} AND {JUDGED} AND {within} AND f.attribute IS NOT NULL
         ORDER BY f.attribute"
    );
    let mut out: Vec<(String, Vec<Place>)> = Vec::new();
    for id in ids(store, &sql, params![now, entity])? {
        let fact = found(store, &id)?;
        let Some(attribute) = fact.attribute else {
            continue;
        };
        let rank = source_rank(fact.provenance.kind);
        let order = (
            rank >= source_rank(SourceKind::Raw),
            stated_at(store, &id)?,
            rank,
            fact.valid_from,
            fact.recorded_at,
        );
        let place = (Reverse(order), id);
        match out.last_mut() {
            Some((last, places)) if *last == attribute => places.push(place),
            _ => out.push((attribute, vec![place])),
        }
    }
    for (_, places) in &mut out {
        sort::sort(places);
    }
    Ok(out)
}

/// Whether the value of `attribute`, the first of `places`, may be out of date at `now`.
fn unconfirmed(attribute: &str, places: &[Place], now: UnixTime) -> bool {
    let stale = places.first().is_some_and(|(Reverse((_, stated, ..)), _)| {
        now.saturating_sub(*stated) > i64::from(STALE_SECONDS)
    });
    stale && nature(attribute) != Nature::Lasting
}

/// The current facts of the person `entity` at `now` under an attribute the card labels
/// `unconfirmed`: its value and the other candidates, which are less trusted or older.
pub(crate) fn unconfirmed_facts(
    store: &Store,
    entity: &str,
    now: UnixTime,
) -> Result<Vec<FactId>, ApiError> {
    let mut out = Vec::new();
    for (attribute, places) in attributes(store, entity, now)? {
        if unconfirmed(&attribute, &places, now) {
            out.extend(places.into_iter().map(|(_, id)| id));
        }
    }
    Ok(out)
}

/// The item of `attribute`: the fact of the first of `places`, the others after it as candidates;
/// none without places.
fn value(
    store: &Store,
    attribute: String,
    places: Vec<Place>,
    conflicts: bool,
    now: UnixTime,
) -> Result<Option<c7::PersonAttribute>, ApiError> {
    let unconfirmed = unconfirmed(&attribute, &places, now);
    let mut places = places.into_iter();
    let Some((Reverse((_, stated, ..)), first)) = places.next() else {
        return Ok(None);
    };
    let mut item = c7::PersonAttribute {
        fact: wired(store, found(store, &first)?, conflicts)?,
        stated_at: as_f64(stated),
        unconfirmed,
        attribute,
        others: Vec::new(),
        others_cut: false,
    };
    let mut room = MAX_PART_BYTES;
    for (_, id) in places {
        if takes(&mut room, serde_json::to_vec(&id.0))? {
            item.others.push(id.0);
        } else {
            item.others_cut = true;
        }
    }
    Ok(Some(item))
}

/// The facts of the live person `id` in `part` at `now`, at most `limit` after `offset`, in the
/// order its schema states. The page ends before the fact that would take it over
/// [`MAX_PAGE_BYTES`], and one fact always fits.
///
/// # Errors
///
/// Failures of the store or the edge table.
pub(crate) fn facts(
    store: &Store,
    id: &EntityId,
    part: c7::FactsPart,
    (limit, offset): (i64, i64),
    now: UnixTime,
) -> Result<c7::PersonFactsResponse, ApiError> {
    let (within, order) = range(part);
    let sql = format!(
        "SELECT f.id FROM facts f WHERE {BELIEVED} AND {JUDGED} AND {within}
         ORDER BY {order} LIMIT ?3 OFFSET ?4"
    );
    let conflicts = judge::any_open_conflict(store)?;
    let mut facts = Vec::new();
    let mut room = MAX_PAGE_BYTES - ENVELOPE;
    for id in ids(store, &sql, params![now, id.0, limit, offset])? {
        let fact = wired(store, found(store, &id)?, conflicts)?;
        if !takes(&mut room, serde_json::to_vec(&fact))? {
            break;
        }
        facts.push(fact);
    }
    let total = count(store, id, part, now)?;
    let shown = u64::try_from(facts.len()).unwrap_or(u64::MAX);
    Ok(c7::PersonFactsResponse {
        more: offset.unsigned_abs().saturating_add(shown) < total,
        facts,
        total,
    })
}
