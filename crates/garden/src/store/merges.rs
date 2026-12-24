//! Merges of two entities: the journal that reverses one, and the verdicts on pairs.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use super::entities::{
    Standing, decode_attrs, encode_attrs, live_entity, load_entity, norm, refs, standing,
    write_aliases,
};
use super::facts::{close, copy_id, overlap, write_copy};
use super::lexical::{reindex_entity, reindex_seeds};
use super::rows::{FACT_COLS, exists, load_fact, query_facts};
use super::unit::Unit;
use super::visibility::{LinkReason, link, same_visibility};
use super::{OWNER, Store, StoreError, invalid};
use crate::decisions::{DecisionKind, merge_payload, owner_asked, record};
use crate::model::{Attrs, Entity, EntityId, EntityKind, Fact, FactId, UnixTime};
use crate::summary;

/// Who asked for a merge and why, as its journal row records it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeOrigin {
    /// Who asked: free text such as `night`, `pass` or `owner`.
    pub by: String,
    /// The judge whose verdict the merge follows.
    pub judge: Option<String>,
    /// Why the entities are one.
    pub reason: Option<String>,
}

impl MergeOrigin {
    /// A merge `by` asked for, with no judge and no reason.
    pub fn new(by: impl Into<String>) -> Self {
        Self {
            by: by.into(),
            judge: None,
            reason: None,
        }
    }
}

/// What [`Store::merge_entities`] wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merged {
    /// The merge's row of the journal.
    pub id: i64,
    /// The copies of the current facts of `from` written on `into`.
    pub copies: Vec<FactId>,
}

/// A row of the merge journal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeRecord {
    /// Its key from 1.
    pub id: i64,
    /// The entity merged away.
    pub from: EntityId,
    /// The entity it was merged into.
    pub into: EntityId,
    /// The kind of `from`, which `into` shares unless [`Store::merge_across_kinds`] wrote it.
    pub kind: EntityKind,
    /// The transaction time of the merge.
    pub at: UnixTime,
    /// Who asked for it and why.
    pub origin: MergeOrigin,
    /// When it was unmerged.
    pub undone_at: Option<UnixTime>,
}

/// A judge's answer on whether two entities are one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sameness {
    /// One entity.
    Same,
    /// Two entities.
    Different,
    /// The judge cannot tell.
    Unsure,
}

impl Sameness {
    /// The stored name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Same => "same",
            Self::Different => "different",
            Self::Unsure => "unsure",
        }
    }
}

/// A verdict on a pair of entities, for [`Store::record_merge_verdict`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeVerdict {
    /// One entity of the pair.
    pub a: EntityId,
    /// The other one.
    pub b: EntityId,
    /// The answer.
    pub verdict: Sameness,
    /// Why.
    pub reason: Option<String>,
    /// The judge: a model, or `owner`.
    pub judge: String,
    /// The version of the judge's prompt.
    pub prompt_version: Option<String>,
    /// Who asked for the verdict.
    pub by: String,
    /// When it was given.
    pub at: UnixTime,
    /// The merge that followed it.
    pub merge: Option<i64>,
}

impl Store {
    /// Merges entity `from` into `into` of the same kind at transaction time `at`: the name
    /// and aliases of `from` become aliases of `into`, every current version about `from` is
    /// closed at `at` and rewritten on `into` (vectors and sources included) with
    /// `superseded_by` naming the copy, a copy that sets an attribute a current version of
    /// `into` sets over overlapping validity with a different visibility
    /// ([`Store::same_visibility`]) is linked to it, attributes that name `from` name `into`,
    /// and the unprocessed records resolved to `from` are indexed under the names of `into`.
    /// `from` keeps its row and its history but is no longer found by name. The merge gets a
    /// row of the journal, which [`Store::unmerge`] reverses; returns its id and the ids of the
    /// copies. The owner's entity [`OWNER`] is never merged away: asked as `from`, it takes
    /// `into` instead, and the owner's decision journal keeps the entities as asked.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown id; [`StoreError::Invalid`] for one entity, two
    /// kinds, a merged entity, a current version of `from` recorded after `at`, or a
    /// single-valued attribute both hold now over overlapping validity with the same visibility.
    pub fn merge_entities(
        &mut self,
        from: &EntityId,
        into: &EntityId,
        origin: &MergeOrigin,
        at: UnixTime,
    ) -> Result<Merged, StoreError> {
        self.merge_pair(from, into, origin, at, false)
    }

    /// Merges `from` into `into` as [`Store::merge_entities`] does, also when they are of two
    /// kinds; `into` keeps its kind and `from` its own, so [`Store::unmerge`] restores it as it
    /// was. A merge of two kinds is an entry of the owner's decision journal whoever asked for
    /// it.
    ///
    /// # Errors
    ///
    /// As [`Store::merge_entities`], but two kinds are [`StoreError::Invalid`] only when `from`
    /// is [`OWNER`], is a place of the bed or has one merged into it, or is named by an attribute
    /// that takes its kind and not that of `into`.
    pub fn merge_across_kinds(
        &mut self,
        from: &EntityId,
        into: &EntityId,
        origin: &MergeOrigin,
        at: UnixTime,
    ) -> Result<Merged, StoreError> {
        self.merge_pair(from, into, origin, at, true)
    }

    /// Whether the kinds of the live entities `from` and `into` let [`Store::merge_across_kinds`]
    /// merge them: its [`StoreError::Invalid`] when they do not.
    pub(crate) fn check_kinds(&self, from: &EntityId, into: &EntityId) -> Result<(), StoreError> {
        let (gone, kept) = (
            live_entity(&self.conn, from)?,
            live_entity(&self.conn, into)?,
        );
        check_kinds(&self.conn, &gone, &kept)
    }

    fn merge_pair(
        &mut self,
        from: &EntityId,
        into: &EntityId,
        origin: &MergeOrigin,
        at: UnixTime,
        across_kinds: bool,
    ) -> Result<Merged, StoreError> {
        if from == into {
            return invalid(format!("entity {}: cannot merge into itself", from.0));
        }
        let tx = Unit::begin(&self.conn)?;
        let (asked_from, asked_into) = (live_entity(&tx, from)?, live_entity(&tx, into)?);
        let two_kinds = asked_from.kind != asked_into.kind;
        if two_kinds && !across_kinds {
            return invalid(format!(
                "entity {} is a {}, entity {} a {}: only one kind merges",
                from.0, asked_from.kind, into.0, asked_into.kind
            ));
        }
        check_kinds(&tx, &asked_from, &asked_into)?;
        let decision = (two_kinds || owner_asked(origin))
            .then(|| decided(&asked_from, &asked_into, origin))
            .transpose()?;
        let (from, into, gone, kept) = if from.0 == OWNER {
            (into, from, asked_into, asked_from)
        } else {
            (from, into, asked_from, asked_into)
        };
        let moving = own_names(current_versions(&tx, from)?);
        tx.execute("DELETE FROM entity_aliases WHERE entity = ?1", [&from.0])?;
        write_aliases(&tx, into, &merged_aliases(&kept, &gone))?;
        let repointed: Vec<String> = tx
            .prepare("SELECT id FROM entities WHERE merged_into = ?1 ORDER BY id")?
            .query_map([&from.0], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        tx.execute(
            "UPDATE entities SET merged_into = ?2 WHERE id = ?1 OR merged_into = ?1",
            params![from.0, into.0],
        )?;
        let rewritten = redirect_refs(&tx, from, into)?;
        let copies = move_facts(&tx, &moving, from, into, at)?;
        reindex_entity(&tx, into)?;
        reindex_seeds(&tx, from, into)?;
        let id = write_journal(
            &tx,
            &Journal {
                record: MergeRecord {
                    id: 0,
                    from: from.clone(),
                    into: into.clone(),
                    kind: gone.kind,
                    at,
                    origin: origin.clone(),
                    undone_at: None,
                },
                from_name: gone.name,
                from_aliases: gone.aliases,
                into_aliases: kept.aliases,
                repointed,
                rewritten,
                copies: moving
                    .into_iter()
                    .map(|(id, _)| id)
                    .zip(copies.clone())
                    .collect(),
            },
        )?;
        if let Some(payload) = &decision {
            record(&tx, at, &origin.by, DecisionKind::Merge, payload)?;
        }
        tx.commit()?;
        Ok(Merged { id, copies })
    }

    /// The pairs of current versions, one of `from` and one of `into`, that set one attribute
    /// over overlapping validity with the same visibility: what keeps
    /// [`Store::merge_entities`] from merging `from` into `into`, in the order it reports them.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn merge_clashes(
        &self,
        from: &EntityId,
        into: &EntityId,
    ) -> Result<Vec<(Fact, Fact)>, StoreError> {
        let moving = own_names(current_versions(&self.conn, from)?);
        let staying = current_versions(&self.conn, into)?;
        Ok(clashes(&self.conn, &moving, &staying)?.0)
    }

    /// Reverses the merge `id` of the journal at transaction time `at`: `from` is live again
    /// with its aliases before the merge, and the entities the merge re-pointed point to it.
    /// `into` keeps its aliases before the merge and those added since that are not names of
    /// `from`. Each copy the merge wrote that still stands on `into`, also after a later merge or
    /// split took it away and its undo brought it back, is closed at `at` and written back on
    /// `from` (vectors included); a copy closed since stays in the history of `into`, and facts
    /// added to `into` since stay there. The attrs the merge rewrote name `from` again: as before
    /// the merge when unchanged since. The pair gets the verdict `different` of the judge `owner`,
    /// asked `by`, so it is not offered again.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown id; [`StoreError::Invalid`] for a merge already
    /// undone, one whose `into` was merged away since, or `at` before the merge.
    pub fn unmerge(&mut self, id: i64, by: &str, at: UnixTime) -> Result<(), StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let j = load_merge(&tx, id)?;
        if let Some(t) = j.record.undone_at {
            return invalid(format!("merge {id}: undone at {t}"));
        }
        let (from, into) = (&j.record.from, &j.record.into);
        if let Standing::Merged(next) = standing(&tx, into)? {
            return invalid(format!(
                "merge {id}: entity {} was merged into {next} since; unmerge that first",
                into.0
            ));
        }
        if standing(&tx, from)? != Standing::Merged(into.0.clone()) {
            return Err(StoreError::Corrupt(format!(
                "merge {id}: entity {} is not merged into {}",
                from.0, into.0
            )));
        }
        if at < j.record.at {
            return invalid(format!(
                "merge {id}: transaction time {at} precedes the merge at {}",
                j.record.at
            ));
        }
        let decision = journal_keys(&tx, &j)?;
        tx.execute(
            "UPDATE entities SET merged_into = NULL WHERE id = ?1",
            [&from.0],
        )?;
        for e in &j.repointed {
            tx.execute(
                "UPDATE entities SET merged_into = ?2 WHERE id = ?1 AND merged_into = ?3",
                params![e, from.0, into.0],
            )?;
        }
        write_aliases(&tx, from, &j.from_aliases)?;
        write_aliases(&tx, into, &unmerged_aliases(&tx, &j)?)?;
        restore_refs(&tx, &j.rewritten, into, from)?;
        let back = standing_copies(&tx, &j.copies, into)?;
        move_facts(&tx, &back, into, from, at)?;
        reindex_entity(&tx, from)?;
        reindex_entity(&tx, into)?;
        tx.execute(
            "UPDATE merge_journal SET undone_at = ?2 WHERE id = ?1",
            params![id, at],
        )?;
        insert_verdict(
            &tx,
            &MergeVerdict {
                a: from.clone(),
                b: into.clone(),
                verdict: Sameness::Different,
                reason: None,
                judge: "owner".into(),
                prompt_version: None,
                by: by.into(),
                at,
                merge: Some(id),
            },
        )?;
        record(&tx, at, by, DecisionKind::Unmerge, &decision)?;
        tx.commit()?;
        Ok(())
    }

    /// The row `id` of the merge journal.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown id; SQLite errors or an undecodable row.
    pub fn merge(&self, id: i64) -> Result<MergeRecord, StoreError> {
        load_merge(&self.conn, id).map(|j| j.record)
    }

    /// Rows of the merge journal with ids below `before` (all with `None`), newest first, at
    /// most `limit`.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn merges(
        &self,
        before: Option<i64>,
        limit: usize,
    ) -> Result<Vec<MergeRecord>, StoreError> {
        let ids: Vec<i64> = self
            .conn
            .prepare(
                "SELECT id FROM merge_journal WHERE ?1 IS NULL OR id < ?1
                 ORDER BY id DESC LIMIT ?2",
            )?
            .query_map(
                params![before, i64::try_from(limit).unwrap_or(i64::MAX)],
                |r| r.get(0),
            )?
            .collect::<Result<_, _>>()?;
        ids.into_iter()
            .map(|id| load_merge(&self.conn, id).map(|j| j.record))
            .collect()
    }

    /// Writes one verdict on the pair `v.a`, `v.b`; returns its row's id. Verdicts are never
    /// replaced: a later one adds a row.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown entity or merge; [`StoreError::Invalid`] for a
    /// pair of one entity.
    pub fn record_merge_verdict(&mut self, v: &MergeVerdict) -> Result<i64, StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let id = insert_verdict(&tx, v)?;
        tx.commit()?;
        Ok(id)
    }

    /// Every pair of entities with a verdict or with a split between them that is not undone, the
    /// smaller id first, as [`crate::merge::CandidateOptions::exclude`] takes them.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn judged_pairs(&self) -> Result<HashSet<(EntityId, EntityId)>, StoreError> {
        let rows: Vec<(String, String)> = self
            .conn
            .prepare(
                "SELECT a, b FROM merge_verdicts
                 UNION
                 SELECT min(entity, into_entity), max(entity, into_entity) FROM split_journal
                 WHERE undone_at IS NULL",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(rows
            .into_iter()
            .map(|(a, b)| (EntityId(a), EntityId(b)))
            .collect())
    }
}

/// Refuses the merge of `gone` into `kept` of another kind when it would end the owner's entity,
/// leave a place of the bed standing for no place, or make an attribute name an entity of a kind
/// it does not take.
fn check_kinds(c: &Connection, gone: &Entity, kept: &Entity) -> Result<(), StoreError> {
    let (from, into) = (&gone.id.0, &kept.id.0);
    if gone.kind == kept.kind {
        return Ok(());
    }
    if from == OWNER {
        return invalid(format!(
            "entity {from}: the owner's entity is never merged away"
        ));
    }
    if of_the_bed(c, &gone.id)? {
        return invalid(format!(
            "entity {from} is a place of the bed, entity {into} a {}: it merges only into a place",
            kept.kind
        ));
    }
    for (id, _, attrs) in stored_attrs(c)? {
        for (field, target, want) in refs(&attrs) {
            if let Some(want) = want.filter(|w| *target == gone.id && *w != kept.kind) {
                return invalid(format!(
                    "entity {id}: {field} {from} must be a {want}, entity {into} is a {}",
                    kept.kind
                ));
            }
        }
    }
    Ok(())
}

/// Whether `e`, or an entity merged into it, is a place of the bed.
pub(super) fn of_the_bed(c: &Connection, e: &EntityId) -> Result<bool, StoreError> {
    let bedded = "SELECT 1 FROM bed_entity b JOIN entities e ON e.id = b.entity
         WHERE e.id = ?1 OR e.merged_into = ?1";
    exists(c, bedded, &e.0)
}

/// The decision journal's payload of the merge of `from` into `into` as asked: their keys and,
/// for two kinds, the judge and the reason of `origin`, which any judge may have given.
fn decided(from: &Entity, into: &Entity, origin: &MergeOrigin) -> Result<Value, StoreError> {
    let mut payload = merge_payload(
        (from.kind, from.name.as_str(), from.aliases.as_slice()),
        (into.kind, into.name.as_str(), into.aliases.as_slice()),
    )?;
    if from.kind != into.kind {
        payload["judge"] = json!(origin.judge);
        payload["reason"] = json!(origin.reason);
    }
    Ok(payload)
}

/// Every stored entity with attributes, merged ones included, by id: its id and its attributes
/// as stored and decoded.
pub(super) fn stored_attrs(c: &Connection) -> Result<Vec<(String, String, Attrs)>, StoreError> {
    let rows: Vec<(String, String)> = c
        .prepare("SELECT id, attrs FROM entities WHERE attrs IS NOT NULL ORDER BY id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    rows.into_iter()
        .map(|(id, raw)| {
            let attrs = decode_attrs(&raw)
                .ok_or_else(|| StoreError::Corrupt(format!("entity {id}: attrs")))?;
            Ok((id, raw, attrs))
        })
        .collect()
}

/// Rewrites every attribute that names `from` to name `into`; returns what it rewrote.
fn redirect_refs(
    tx: &Connection,
    from: &EntityId,
    into: &EntityId,
) -> Result<Vec<Rewrite>, StoreError> {
    let mut rewritten = Vec::new();
    for (id, raw, mut attrs) in stored_attrs(tx)? {
        if swap_refs(&mut attrs, from, into) {
            let after = encode_attrs(&attrs);
            tx.execute(
                "UPDATE entities SET attrs = ?2 WHERE id = ?1",
                params![id, after],
            )?;
            rewritten.push((id, raw, after));
        }
    }
    Ok(rewritten)
}

/// Makes the references of `attrs`, changed since the merge, name `from` again where the merge
/// turned `from` into `into`: a reference to `into` returns to `from` only where `before`, the
/// attrs as the merge left them, named `from`. A reference to `into` that `before` already had
/// stays, and so does `from` when the merge only deduplicated it into one `into`. Returns
/// whether one changed.
fn restore_changed(attrs: &mut Attrs, before: &Attrs, from: &EntityId, into: &EntityId) -> bool {
    let back = |e: &mut EntityId, was: &EntityId| {
        let hit = e == into && was == from;
        if hit {
            e.clone_from(from);
        }
        hit
    };
    match (attrs, before) {
        (Attrs::Preference(p), Attrs::Preference(b)) => {
            back(&mut p.holder, &b.holder) | back(&mut p.object, &b.object)
        }
        (Attrs::Visit(v), Attrs::Visit(b)) => {
            let mut hit = back(&mut v.place, &b.place);
            if b.with.contains(from) {
                let had_into = b.with.contains(into);
                for w in &mut v.with {
                    if w == into && !had_into {
                        w.clone_from(from);
                        hit = true;
                    }
                }
                if had_into && !v.with.contains(from) {
                    v.with.push(from.clone());
                    hit = true;
                }
                let mut seen: Vec<EntityId> = Vec::new();
                v.with.retain(|w| {
                    let fresh = !seen.contains(w);
                    seen.push(w.clone());
                    fresh
                });
            }
            hit
        }
        _ => false,
    }
}

/// Makes every reference of `attrs` to `from` name `into`, a visit's `with` naming each entity
/// once; returns whether one did.
fn swap_refs(attrs: &mut Attrs, from: &EntityId, into: &EntityId) -> bool {
    let swap = |e: &mut EntityId| {
        let hit = e == from;
        if hit {
            e.clone_from(into);
        }
        hit
    };
    match attrs {
        Attrs::None | Attrs::Place(_) => false,
        Attrs::Preference(p) => swap(&mut p.holder) | swap(&mut p.object),
        Attrs::Visit(v) => {
            let mut hit = swap(&mut v.place);
            for w in &mut v.with {
                hit |= swap(w);
            }
            let mut seen = Vec::new();
            v.with.retain(|w| {
                let fresh = !seen.contains(w);
                seen.push(w.clone());
                fresh
            });
            hit
        }
    }
}

/// The aliases of `kept` after `gone` merges into it: its own, then each name of `gone` that
/// none of its names already is.
fn merged_aliases(kept: &Entity, gone: &Entity) -> Vec<String> {
    let mut taken: Vec<String> = std::iter::once(&kept.name)
        .chain(&kept.aliases)
        .map(|n| norm(n))
        .collect();
    let mut aliases = kept.aliases.clone();
    for n in std::iter::once(&gone.name).chain(&gone.aliases) {
        if !taken.contains(&norm(n)) {
            taken.push(norm(n));
            aliases.push(n.clone());
        }
    }
    aliases
}

/// The aliases of `into` after the merge `j` is reversed: those before the merge, then those
/// added since that are not names of `from`.
fn unmerged_aliases(c: &Connection, j: &Journal) -> Result<Vec<String>, StoreError> {
    let into = &j.record.into;
    let now =
        load_entity(c, into)?.ok_or_else(|| StoreError::NotFound(format!("entity {}", into.0)))?;
    let skip: Vec<String> = std::iter::once(&j.from_name)
        .chain(&j.from_aliases)
        .chain(&j.into_aliases)
        .map(|n| norm(n))
        .collect();
    let mut aliases = j.into_aliases.clone();
    aliases.extend(now.aliases.into_iter().filter(|a| !skip.contains(&norm(a))));
    Ok(aliases)
}

/// An entity whose attrs a merge rewrote: its id and its attrs before and after the merge.
type Rewrite = (String, String, Option<String>);

/// A row of the merge journal with what an unmerge restores.
struct Journal {
    record: MergeRecord,
    from_name: String,
    from_aliases: Vec<String>,
    into_aliases: Vec<String>,
    repointed: Vec<String>,
    rewritten: Vec<Rewrite>,
    /// Each fact the merge closed and the copy it wrote on `into`.
    copies: Vec<(FactId, FactId)>,
}

/// Writes `j` as a new row of the merge journal, ignoring its `id` and `undone_at`; returns the
/// row's id.
fn write_journal(tx: &Connection, j: &Journal) -> Result<i64, StoreError> {
    let r = &j.record;
    let copies: Vec<(&str, &str)> = j
        .copies
        .iter()
        .map(|(f, c)| (f.0.as_str(), c.0.as_str()))
        .collect();
    tx.execute(
        "INSERT INTO merge_journal (from_entity, into_entity, kind, at, asked_by, judge, reason,
             from_name, from_aliases, into_aliases, repointed, rewritten, copies)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            r.from.0,
            r.into.0,
            r.kind.as_str(),
            r.at,
            r.origin.by,
            r.origin.judge,
            r.origin.reason,
            j.from_name,
            json!(j.from_aliases).to_string(),
            json!(j.into_aliases).to_string(),
            json!(j.repointed).to_string(),
            json!(j.rewritten).to_string(),
            json!(copies).to_string()
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

/// The row `id` of the merge journal.
fn load_merge(c: &Connection, id: i64) -> Result<Journal, StoreError> {
    type Raw = (
        String,
        String,
        String,
        UnixTime,
        String,
        Option<String>,
        Option<String>,
        String,
        [String; 5],
        Option<UnixTime>,
    );
    let row: Option<Raw> = c
        .query_row(
            "SELECT from_entity, into_entity, kind, at, asked_by, judge, reason, from_name,
                 from_aliases, into_aliases, repointed, rewritten, copies, undone_at
             FROM merge_journal WHERE id = ?1",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    [r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?, r.get(12)?],
                    r.get(13)?,
                ))
            },
        )
        .optional()?;
    let Some((from, into, kind, at, by, judge, reason, from_name, lists, undone_at)) = row else {
        return Err(StoreError::NotFound(format!("merge {id}")));
    };
    let bad = |what: &str| StoreError::Corrupt(format!("merge {id}: {what}"));
    let [from_aliases, into_aliases, repointed, rewritten, copies] = lists;
    let copies: Vec<(String, String)> =
        serde_json::from_slice(copies.as_bytes()).map_err(|_| bad("copies"))?;
    Ok(Journal {
        record: MergeRecord {
            id,
            from: EntityId(from),
            into: EntityId(into),
            kind: EntityKind::parse(&kind).ok_or_else(|| bad("kind"))?,
            at,
            origin: MergeOrigin { by, judge, reason },
            undone_at,
        },
        from_name,
        from_aliases: serde_json::from_slice(from_aliases.as_bytes())
            .map_err(|_| bad("from_aliases"))?,
        into_aliases: serde_json::from_slice(into_aliases.as_bytes())
            .map_err(|_| bad("into_aliases"))?,
        repointed: serde_json::from_slice(repointed.as_bytes()).map_err(|_| bad("repointed"))?,
        rewritten: serde_json::from_slice(rewritten.as_bytes()).map_err(|_| bad("rewritten"))?,
        copies: copies
            .into_iter()
            .map(|(f, c)| (FactId(f), FactId(c)))
            .collect(),
    })
}

/// The `from` and `into` keys of the merge `j` as the decision journal records them, each
/// entity's names before the merge.
fn journal_keys(c: &Connection, j: &Journal) -> Result<Value, StoreError> {
    let into = &j.record.into;
    let now =
        load_entity(c, into)?.ok_or_else(|| StoreError::NotFound(format!("entity {}", into.0)))?;
    merge_payload(
        (
            j.record.kind,
            j.from_name.as_str(),
            j.from_aliases.as_slice(),
        ),
        (now.kind, now.name.as_str(), j.into_aliases.as_slice()),
    )
}

/// The decision journal's keys of the row `id` of the merge journal.
pub(crate) fn merge_keys(c: &Connection, id: i64) -> Result<Value, StoreError> {
    journal_keys(c, &load_merge(c, id)?)
}

/// Writes one row of `merge_verdicts` for `v`, the smaller id first; returns its id.
fn insert_verdict(tx: &Connection, v: &MergeVerdict) -> Result<i64, StoreError> {
    let (a, b) = match v.a.0.cmp(&v.b.0) {
        std::cmp::Ordering::Less => (&v.a, &v.b),
        std::cmp::Ordering::Greater => (&v.b, &v.a),
        std::cmp::Ordering::Equal => {
            return invalid(format!("entity {}: a verdict needs two entities", v.a.0));
        }
    };
    for e in [a, b] {
        if standing(tx, e)? == Standing::Unknown {
            return Err(StoreError::NotFound(format!("entity {}", e.0)));
        }
    }
    if let Some(m) = v.merge {
        let found = tx
            .query_row("SELECT 1 FROM merge_journal WHERE id = ?1", [m], |_| Ok(()))
            .optional()?;
        found.ok_or_else(|| StoreError::NotFound(format!("merge {m}")))?;
    }
    tx.execute(
        "INSERT INTO merge_verdicts (a, b, verdict, reason, judge, prompt_version, asked_by, at,
             merge)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            a.0,
            b.0,
            v.verdict.as_str(),
            v.reason,
            v.judge,
            v.prompt_version,
            v.by,
            v.at,
            v.merge
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

/// Points the attrs a merge rewrote from `from` to `into` back at `from`: as they were before
/// the merge when unchanged since, else by naming `from` where they name `into`.
fn restore_refs(
    tx: &Connection,
    rewritten: &[Rewrite],
    into: &EntityId,
    from: &EntityId,
) -> Result<(), StoreError> {
    for (id, before, after) in rewritten {
        let now: Option<String> =
            tx.query_row("SELECT attrs FROM entities WHERE id = ?1", [id], |r| {
                r.get(0)
            })?;
        let restored = if now == *after {
            Some(before.clone())
        } else {
            let Some(raw) = now else { continue };
            let mut attrs = decode_attrs(&raw)
                .ok_or_else(|| StoreError::Corrupt(format!("entity {id}: attrs")))?;
            let previous = decode_attrs(before)
                .ok_or_else(|| StoreError::Corrupt(format!("entity {id}: attrs")))?;
            if !restore_changed(&mut attrs, &previous, from, into) {
                continue;
            }
            encode_attrs(&attrs)
        };
        tx.execute(
            "UPDATE entities SET attrs = ?2 WHERE id = ?1",
            params![id, restored],
        )?;
    }
    Ok(())
}

/// The current versions about `e`, in the order they were written.
fn current_versions(c: &Connection, e: &EntityId) -> Result<Vec<Fact>, StoreError> {
    let sql = format!(
        "SELECT {FACT_COLS} FROM facts f WHERE f.entity = ?1 AND f.superseded_at IS NULL
         ORDER BY f.seq"
    );
    query_facts(c, &sql, [&e.0])
}

/// Pairs of a fact that moves and a fact of the entity it moves to.
type Pairs = Vec<(Fact, Fact)>;

/// A current version that moves to another entity, after the id its copy is named by.
pub(super) type Moving = (FactId, Fact);

/// `facts`, each copy to be named by the version it is made of.
pub(super) fn own_names(facts: Vec<Fact>) -> Vec<Moving> {
    facts.into_iter().map(|f| (f.id.clone(), f)).collect()
}

/// The versions the copies of a journal's `pairs` (original, copy) stand as on `on` now, each to
/// be named by its original again. A copy that later merges, splits and their undos moved on and
/// back is followed by its ids; one closed since, or standing on another entity, is left out.
pub(super) fn standing_copies(
    c: &Connection,
    pairs: &[(FactId, FactId)],
    on: &EntityId,
) -> Result<Vec<Moving>, StoreError> {
    let stored = |id: &FactId| {
        load_fact(c, id)?.ok_or_else(|| StoreError::Corrupt(format!("journaled copy {}", id.0)))
    };
    let stem = |f: &Fact| f.id.0.split('~').next().map(str::to_owned);
    let mut out = Vec::with_capacity(pairs.len());
    for (original, copy) in pairs {
        let mut f = stored(copy)?;
        while let Some(by) = &f.superseded_by {
            let next = stored(by)?;
            if next.entity == f.entity || stem(&next) != stem(&f) {
                break;
            }
            f = next;
        }
        if f.superseded_at.is_none() && f.entity == *on {
            out.push((original.clone(), f));
        }
    }
    Ok(out)
}

/// The pairs of `moving` and `staying` with one attribute over overlapping validity, by
/// `moving`, then `staying`: those of the same visibility ([`same_visibility`]), which keep the
/// entities apart, and the others, which the merge links.
fn clashes(
    c: &Connection,
    moving: &[Moving],
    staying: &[Fact],
) -> Result<(Pairs, Pairs), StoreError> {
    let (mut clashing, mut linked) = (Vec::new(), Vec::new());
    for (_, f) in moving.iter().filter(|(_, f)| f.attribute.is_some()) {
        for k in staying {
            if k.attribute == f.attribute && overlap(f, k) {
                let pairs = if same_visibility(c, &f.id, &k.id)? {
                    &mut clashing
                } else {
                    &mut linked
                };
                pairs.push((f.clone(), k.clone()));
            }
        }
    }
    Ok((clashing, linked))
}

/// Closes each of `moving`, current versions about `from`, at `at` and writes its copy on `into`
/// with its sources, vectors, pin and place in the judge's queue; the copies, in order. The stored
/// summaries of both entities are dropped, also when no fact moves. A copy is linked to each current fact of `into` with its attribute, overlapping validity and another
/// visibility; [`StoreError::Invalid`] naming every pair of the same visibility.
pub(super) fn move_facts(
    tx: &Connection,
    moving: &[Moving],
    from: &EntityId,
    into: &EntityId,
    at: UnixTime,
) -> Result<Vec<FactId>, StoreError> {
    let (clashing, linked) = clashes(tx, moving, &current_versions(tx, into)?)?;
    if !clashing.is_empty() {
        let pairs: Vec<String> = clashing
            .iter()
            .map(|(f, k)| {
                let attribute = k.attribute.as_deref().unwrap_or_default();
                format!("{} and {} set {attribute}", f.id.0, k.id.0)
            })
            .collect();
        return invalid(format!(
            "entities {} and {}: current facts {} over overlapping validity; supersede one first",
            from.0,
            into.0,
            pairs.join(", ")
        ));
    }
    summary::drop_of(tx, [from, into])?;
    let mut copies = Vec::with_capacity(moving.len());
    for (name, f) in moving {
        let mut c = f.clone();
        c.id = copy_id(tx, name, at)?;
        c.entity = into.clone();
        c.recorded_at = at;
        close(tx, f, at, Some(&c.id))?;
        let copy = write_copy(tx, &f.id, c)?;
        for (_, k) in linked.iter().filter(|(m, _)| m.id == f.id) {
            link(tx, &copy, &k.id, LinkReason::Clash, at)?;
        }
        copies.push(copy);
    }
    Ok(copies)
}
