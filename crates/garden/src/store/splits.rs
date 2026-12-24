//! Splits of an entity that holds the facts of two: the facts that move to another entity, and
//! the journal that reverses one.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use super::entities::{Standing, live_entity, refs, standing};
use super::lexical::reindex_seeds;
use super::merges::{Moving, move_facts, of_the_bed, own_names, standing_copies, stored_attrs};
use super::rows::load_fact;
use super::unit::Unit;
use super::{Store, StoreError, invalid};
use crate::decisions::{DecisionKind, record, split_payload};
use crate::edge::free_id;
use crate::model::{Attrs, Entity, EntityId, FactId, UnixTime};

/// The entity a split moves its facts to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SplitInto {
    /// A stored entity of the kind of the one split.
    Existing(EntityId),
    /// A new entity of the kind of the one split, also when another bears its name.
    New {
        /// Its name.
        name: String,
        /// Its aliases.
        aliases: Vec<String>,
    },
}

/// A split as asked, for [`Store::split`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitOrder {
    /// The entity that holds the facts.
    pub entity: EntityId,
    /// The facts that move, current versions about `entity`.
    pub facts: Vec<FactId>,
    /// Where they move.
    pub into: SplitInto,
    /// Who asked: free text such as `night` or `owner`.
    pub by: String,
    /// Why the entity is two.
    pub reason: Option<String>,
}

/// What [`Store::split`] wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Split {
    /// The split's row of the journal.
    pub id: i64,
    /// The entity the facts are about now.
    pub into: EntityId,
    /// The copies of the facts on `into`, in the order asked.
    pub copies: Vec<FactId>,
    /// The live entities whose attributes name the entity split, by id.
    pub referring: Vec<EntityId>,
}

/// What [`Store::unsplit`] wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsplit {
    /// The entity that was split.
    pub entity: EntityId,
    /// The entity its facts had moved to.
    pub into: EntityId,
    /// Whether `into`, created by a split, held nothing else and now stands for `entity`.
    pub gone: bool,
    /// The facts written back on `entity`.
    pub copies: Vec<FactId>,
}

impl Store {
    /// Moves the facts of `order` off its entity at transaction time `at`: each is closed and its
    /// copy written on the target with its sources, vectors, pin and place in the judge's queue.
    /// The attributes that name the entity, its names and the owner's mark stay as they are. The
    /// split gets a row of the journal, which [`Store::unsplit`] reverses and which makes the two
    /// a judged pair ([`Store::judged_pairs`]), and an entry of the decision journal.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown entity or fact; [`StoreError::Invalid`] for no
    /// facts, one listed twice or that is no current version about the entity, a target that is
    /// the entity, was merged away or is of another kind, a new one without a name, a place of
    /// the bed on either side, a fact recorded after `at`, or facts that set an attribute the
    /// target's set over overlapping validity with the same visibility, every pair named. Nothing
    /// is written then.
    pub fn split(&mut self, order: &SplitOrder, at: UnixTime) -> Result<Split, StoreError> {
        self.split_as(order, None, at)
    }

    /// [`Store::split`] whose entry of the decision journal carries `payload`, that of the split
    /// it repeats, instead of its own.
    pub(crate) fn split_as(
        &mut self,
        order: &SplitOrder,
        payload: Option<&Value>,
        at: UnixTime,
    ) -> Result<Split, StoreError> {
        self.atomically(|s| {
            let from = live_entity(&s.conn, &order.entity)?;
            let moving = listed(&s.conn, &from.id, &order.facts)?;
            let (into, namesakes) = match &order.into {
                SplitInto::Existing(id) => (live_entity(&s.conn, id)?, None),
                SplitInto::New { name, aliases } => {
                    let namesakes = s
                        .find_entities(name)?
                        .iter()
                        .filter(|e| e.kind == from.kind && e.id != from.id)
                        .count();
                    let new = Entity {
                        id: free_id(s, name)?,
                        kind: from.kind,
                        name: name.trim().to_owned(),
                        aliases: aliases.clone(),
                        domain: None,
                        attrs: Attrs::None,
                    };
                    s.upsert_entity_unresolved(&new)?;
                    (new, Some(namesakes))
                }
            };
            check_sides(&s.conn, &from, &into)?;
            let copies = move_facts(&s.conn, &moving, &from.id, &into.id, at)?;
            let payload = match payload {
                Some(p) => p.clone(),
                None => {
                    split_payload(s, &from, &into, namesakes, &moving, order.reason.as_deref())?
                }
            };
            let pairs: Vec<(&str, &str)> = moving
                .iter()
                .zip(&copies)
                .map(|((f, _), c)| (f.0.as_str(), c.0.as_str()))
                .collect();
            s.conn.execute(
                "INSERT INTO split_journal (entity, into_entity, created, at, asked_by, reason,
                     copies, payload)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    from.id.0,
                    into.id.0,
                    namesakes.is_some(),
                    at,
                    order.by,
                    order.reason,
                    json!(pairs).to_string(),
                    payload.to_string()
                ],
            )?;
            let id = s.conn.last_insert_rowid();
            record(&s.conn, at, &order.by, DecisionKind::Split, &payload)?;
            Ok(Split {
                id,
                into: into.id,
                copies,
                referring: referring(&s.conn, &from.id)?,
            })
        })
    }

    /// Reverses the split `id` of the journal at transaction time `at` for `by`: each copy that
    /// still stands on the target is closed and written back on the entity with its sources,
    /// vectors and pin; one closed since stays in the target's history, and the target's own
    /// facts stay there. A target a split created that holds nothing else then stands for the
    /// entity, as one merged into it, so no reader answers it. The split no longer keeps the pair
    /// from a merge.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown id; [`StoreError::Invalid`] for a split already
    /// undone, one with a side merged away since, `at` before the split, or a fact that sets an
    /// attribute the entity got since, as [`Store::split`] refuses it. Nothing is written then.
    pub fn unsplit(&mut self, id: i64, by: &str, at: UnixTime) -> Result<Unsplit, StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let j = load_split(&tx, id)?;
        if let Some(t) = j.undone_at {
            return invalid(format!("split {id}: undone at {t}"));
        }
        for e in [&j.entity, &j.into] {
            if let Standing::Merged(next) = standing(&tx, e)? {
                return invalid(format!(
                    "split {id}: entity {} was merged into {next} since; unmerge that first",
                    e.0
                ));
            }
        }
        if at < j.at {
            return invalid(format!(
                "split {id}: transaction time {at} precedes the split at {}",
                j.at
            ));
        }
        let back = standing_copies(&tx, &j.copies, &j.into)?;
        let copies = move_facts(&tx, &back, &j.into, &j.entity, at)?;
        tx.execute(
            "UPDATE split_journal SET undone_at = ?2, undone_by = ?3 WHERE id = ?1",
            params![id, at, by],
        )?;
        let gone = left_empty(&tx, &j.into)?;
        if gone {
            tx.execute(
                "UPDATE entities SET merged_into = ?2 WHERE id = ?1",
                params![j.into.0, j.entity.0],
            )?;
            reindex_seeds(&tx, &j.into, &j.entity)?;
        }
        record(&tx, at, by, DecisionKind::Unsplit, &j.payload)?;
        tx.commit()?;
        Ok(Unsplit {
            entity: j.entity,
            into: j.into,
            gone,
            copies,
        })
    }
}

/// The current versions `ids` about `e`, in that order.
fn listed(c: &Connection, e: &EntityId, ids: &[FactId]) -> Result<Vec<Moving>, StoreError> {
    if ids.is_empty() {
        return invalid(format!("entity {}: a split moves at least one fact", e.0));
    }
    let mut out = Vec::with_capacity(ids.len());
    for (n, id) in ids.iter().enumerate() {
        if ids[..n].contains(id) {
            return invalid(format!("fact {}: listed twice", id.0));
        }
        let f = load_fact(c, id)?.ok_or_else(|| StoreError::NotFound(format!("fact {}", id.0)))?;
        if f.entity != *e || f.superseded_at.is_some() {
            return invalid(format!(
                "fact {}: not a current version about entity {}",
                id.0, e.0
            ));
        }
        out.push(f);
    }
    Ok(own_names(out))
}

/// Refuses a split of `from` into itself or an entity of another kind, or with a place of the bed
/// on either side.
fn check_sides(c: &Connection, from: &Entity, into: &Entity) -> Result<(), StoreError> {
    if from.id == into.id {
        return invalid(format!("entity {}: cannot split into itself", from.id.0));
    }
    if from.kind != into.kind {
        return invalid(format!(
            "entity {} is a {}, entity {} a {}: a split keeps the kind",
            from.id.0, from.kind, into.id.0, into.kind
        ));
    }
    for e in [&from.id, &into.id] {
        if of_the_bed(c, e)? {
            return invalid(format!("entity {} is a place of the bed: no split", e.0));
        }
    }
    Ok(())
}

/// The live entities whose attributes name `e`, by id.
fn referring(c: &Connection, e: &EntityId) -> Result<Vec<EntityId>, StoreError> {
    let mut out = Vec::new();
    for (id, _, attrs) in stored_attrs(c)? {
        let id = EntityId(id);
        if refs(&attrs).iter().any(|(_, target, _)| *target == e)
            && standing(c, &id)? == Standing::Live
        {
            out.push(id);
        }
    }
    Ok(out)
}

/// Whether `e` was created by a split now undone and holds nothing of its own: no current fact, no
/// waiting record, no entity merged into it, no mark, membership, grant or place of the bed, and
/// no attribute that names it.
fn left_empty(c: &Connection, e: &EntityId) -> Result<bool, StoreError> {
    let bare: bool = c.query_row(
        "SELECT EXISTS (SELECT 1 FROM split_journal
                 WHERE into_entity = ?1 AND created AND undone_at IS NOT NULL)
             AND NOT EXISTS (SELECT 1 FROM facts WHERE entity = ?1 AND superseded_at IS NULL)
             AND NOT EXISTS (SELECT 1 FROM seedbed WHERE entity = ?1 AND processed_at IS NULL)
             AND NOT EXISTS (SELECT 1 FROM entities WHERE merged_into = ?1)
             AND NOT EXISTS (SELECT 1 FROM important_people WHERE entity = ?1)
             AND NOT EXISTS (SELECT 1 FROM memberships WHERE person = ?1)
             AND NOT EXISTS (SELECT 1 FROM grants WHERE person = ?1 OR entity = ?1)
             AND NOT EXISTS (SELECT 1 FROM bed_entity WHERE entity = ?1)",
        [&e.0],
        |r| r.get(0),
    )?;
    Ok(bare && referring(c, e)?.is_empty())
}

/// A row of the split journal as its undo reads it.
struct Journal {
    entity: EntityId,
    into: EntityId,
    at: UnixTime,
    /// Each fact the split closed and the copy it wrote on `into`.
    copies: Vec<(FactId, FactId)>,
    payload: Value,
    undone_at: Option<UnixTime>,
}

/// The row `id` of the split journal.
fn load_split(c: &Connection, id: i64) -> Result<Journal, StoreError> {
    type Raw = (String, String, UnixTime, String, String, Option<UnixTime>);
    let row: Option<Raw> = c
        .query_row(
            "SELECT entity, into_entity, at, copies, payload, undone_at FROM split_journal
             WHERE id = ?1",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((entity, into, at, copies, payload, undone_at)) = row else {
        return Err(StoreError::NotFound(format!("split {id}")));
    };
    let bad = |what: &str| StoreError::Corrupt(format!("split {id}: {what}"));
    let copies: Vec<(String, String)> =
        serde_json::from_slice(copies.as_bytes()).map_err(|_| bad("copies"))?;
    Ok(Journal {
        entity: EntityId(entity),
        into: EntityId(into),
        at,
        copies: copies
            .into_iter()
            .map(|(f, c)| (FactId(f), FactId(c)))
            .collect(),
        payload: serde_json::from_slice(payload.as_bytes()).map_err(|_| bad("payload"))?,
        undone_at,
    })
}
