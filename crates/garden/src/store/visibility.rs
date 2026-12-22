//! Who sees a fact (ADR-0181): its sources, the memberships and grants, the one SQL predicate of
//! them, and the links between versions of different visibility.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};

use super::entities::live_entity;
use super::rows::{HOLDS, JUDGED, exists};
use super::unit::Unit;
use super::{Store, StoreError, invalid};
use crate::model::{
    EntityId, EntityKind, FactId, GrantTarget, Posted, Source, Space, UnixTime, Viewer,
};

/// A public fact over alias `f` that the person `:viewer` may see: every one of its sources
/// was posted in a space while they were a member of it, or a grant names the fact or its
/// entity for them (ADR-0181 sections 5 and 8). Intervals are half-open, `[joined_at, left_at)`.
/// Queries read it through [`view`].
const SEEN_BY: &str = "f.sensitivity = 'public' AND (
    (EXISTS (SELECT 1 FROM fact_sources s WHERE s.fact = f.id)
     AND NOT EXISTS (
        SELECT 1 FROM fact_sources s WHERE s.fact = f.id AND NOT EXISTS (
            SELECT 1 FROM memberships m
            WHERE m.person = :viewer AND m.channel = s.channel AND m.chat = s.chat
              AND m.joined_at <= s.posted_at
              AND (m.left_at IS NULL OR s.posted_at < m.left_at))))
    OR EXISTS (
        SELECT 1 FROM grants g
        WHERE g.person = :viewer AND (g.fact = f.id OR g.entity = f.entity)))";

/// The SQL of a query made for one viewer, whose one parameter is `param`.
pub(super) struct View<'a> {
    /// The facts over alias `f` the viewer sees: every [`JUDGED`] fact for the owner, those of
    /// [`SEEN_BY`] for a person.
    pub(super) facts: String,
    /// True only for the owner: seedbed records and passages have no sources, so no person sees
    /// them.
    pub(super) owner: String,
    /// The person's entity id, `NULL` for the owner.
    pub(super) param: Option<&'a str>,
}

/// The [`View`] of `viewer` with its parameter at `?slot`.
pub(super) fn view(viewer: &Viewer, slot: u8) -> View<'_> {
    let at = format!("?{slot}");
    let owner = format!("{at} IS NULL");
    let (seen, param) = match viewer {
        Viewer::Owner => (owner.clone(), None),
        Viewer::Person(person) => (SEEN_BY.replace(":viewer", &at), Some(person.0.as_str())),
    };
    View {
        facts: format!("{seen} AND {JUDGED}"),
        owner,
        param,
    }
}

/// Which rows a candidate query reads.
pub(super) enum Over<'a> {
    /// The facts `viewer` sees, private ones only with `private`, and for the owner the records.
    All { viewer: &'a Viewer, private: bool },
    /// The facts about one entity, private ones and those waiting for the night's judge
    /// included, for the hints and the merges; no record.
    Entity(&'a EntityId),
}

impl Over<'_> {
    /// The query's `include_private`, its entity and its [`View`] at `?slot`.
    pub(super) fn split(&self, slot: u8) -> (bool, Option<&str>, View<'_>) {
        match self {
            Self::All { viewer, private } => (*private, None, view(viewer, slot)),
            Self::Entity(e) => {
                let owner = format!("?{slot} IS NULL");
                let every = View {
                    facts: owner.clone(),
                    owner,
                    param: None,
                };
                (true, Some(e.0.as_str()), every)
            }
        }
    }
}

/// The relation that would have joined two fact versions of different visibility into one, had
/// their visibility been the same (ADR-0181 section 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkReason {
    /// The same statement: a judge's `duplicate` or a duplicate proposal.
    Duplicate,
    /// A judge's `supersedes`.
    Supersedes,
    /// One attribute over overlapping validity in an entity merge.
    Clash,
}

impl LinkReason {
    /// The stored name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Duplicate => "duplicate",
            Self::Supersedes => "supersedes",
            Self::Clash => "clash",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        [Self::Duplicate, Self::Supersedes, Self::Clash]
            .into_iter()
            .find(|r| r.as_str() == s)
    }
}

/// A link of one fact version to another, as [`Store::links`] reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// The other fact version.
    pub other: FactId,
    /// Why they are linked.
    pub reason: LinkReason,
    /// When.
    pub at: UnixTime,
}

impl Store {
    /// The sources of the fact version `id`, in the order they were written.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown fact; SQLite errors.
    pub fn sources(&self, id: &FactId) -> Result<Vec<Source>, StoreError> {
        known_fact(&self.conn, id)?;
        let rows: Vec<SourceRow> = self
            .conn
            .prepare(
                "SELECT source_ref, observed_at, channel, chat, posted_at FROM fact_sources
                 WHERE fact = ?1 ORDER BY rowid",
            )?
            .query_map([&id.0], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .map(|(source_ref, observed_at, channel, chat, posted_at)| {
                let posted = match (channel, chat, posted_at) {
                    (None, None, None) => None,
                    (Some(channel), Some(chat), Some(at)) => Some(Posted {
                        space: Space { channel, chat },
                        at,
                    }),
                    _ => {
                        return Err(StoreError::Corrupt(format!(
                            "fact {}: source {source_ref} has part of a space",
                            id.0
                        )));
                    }
                };
                Ok(Source {
                    source_ref,
                    observed_at,
                    posted,
                })
            })
            .collect()
    }

    /// Opens an interval of `person` in `space` at `at`, as the channel reported them added or
    /// first seen.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown person; [`StoreError::Invalid`] for an entity
    /// that is not a live person, an empty space, an interval already open, or an `at` before
    /// the end of an earlier interval.
    pub fn join_space(
        &mut self,
        person: &EntityId,
        space: &Space,
        at: UnixTime,
    ) -> Result<(), StoreError> {
        space.validate()?;
        let tx = Unit::begin(&self.conn)?;
        live_person(&tx, person)?;
        let (open, last_left): (i64, Option<UnixTime>) = tx.query_row(
            "SELECT count(*) FILTER (WHERE left_at IS NULL), max(left_at) FROM memberships
             WHERE person = ?1 AND channel = ?2 AND chat = ?3",
            params![person.0, space.channel, space.chat],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if open > 0 {
            return invalid(format!(
                "{} is already a member of {}/{}",
                person.0, space.channel, space.chat
            ));
        }
        if let Some(left) = last_left
            && at < left
        {
            return invalid(format!(
                "{} joined {}/{} at {at}, before leaving it at {left}",
                person.0, space.channel, space.chat
            ));
        }
        tx.execute(
            "INSERT INTO memberships (person, channel, chat, joined_at) VALUES (?1, ?2, ?3, ?4)",
            params![person.0, space.channel, space.chat, at],
        )?;
        tx.commit()
    }

    /// Closes the open interval of `person` in `space` at `at`.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] when no interval is open or `at` precedes its start.
    pub fn leave_space(
        &mut self,
        person: &EntityId,
        space: &Space,
        at: UnixTime,
    ) -> Result<(), StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let open: Option<(i64, UnixTime)> = tx
            .query_row(
                "SELECT id, joined_at FROM memberships
                 WHERE person = ?1 AND channel = ?2 AND chat = ?3 AND left_at IS NULL",
                params![person.0, space.channel, space.chat],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((id, joined)) = open else {
            return invalid(format!(
                "{} is not a member of {}/{}",
                person.0, space.channel, space.chat
            ));
        };
        if at < joined {
            return invalid(format!(
                "{} left {}/{} at {at}, before joining it at {joined}",
                person.0, space.channel, space.chat
            ));
        }
        tx.execute(
            "UPDATE memberships SET left_at = ?2 WHERE id = ?1",
            params![id, at],
        )?;
        tx.commit()
    }

    /// Records the owner's grant of `target` to `person` at `at`; returns its row's id. Only an
    /// owner turn may call it (ADR-0181 section 8).
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown person, fact or entity; [`StoreError::Invalid`]
    /// for a person that is not a live person entity or a merged target entity.
    pub fn grant(
        &mut self,
        target: &GrantTarget,
        person: &EntityId,
        at: UnixTime,
    ) -> Result<i64, StoreError> {
        let tx = Unit::begin(&self.conn)?;
        live_person(&tx, person)?;
        let (fact, entity) = match target {
            GrantTarget::Fact(f) => {
                known_fact(&tx, f)?;
                (Some(f.0.as_str()), None)
            }
            GrantTarget::Entity(e) => {
                live_entity(&tx, e)?;
                (None, Some(e.0.as_str()))
            }
        };
        tx.execute(
            "INSERT INTO grants (person, fact, entity, granted_at) VALUES (?1, ?2, ?3, ?4)",
            params![person.0, fact, entity, at],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    /// Whether `viewer` may see the fact version `id`: nobody sees one waiting for the night's
    /// judge; the owner sees every other fact; a person sees a public one whose every source was
    /// posted in a space while they were a member of it, or one a grant names, by itself or by
    /// its entity, for them. The one visibility check.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown fact; SQLite errors.
    pub fn visible(&self, id: &FactId, viewer: &Viewer) -> Result<bool, StoreError> {
        known_fact(&self.conn, id)?;
        let view = view(viewer, 2);
        let sql = format!("SELECT {} FROM facts f WHERE f.id = ?1", view.facts);
        Ok(self
            .conn
            .query_row(&sql, params![id.0, view.param], |r| r.get(0))?)
    }

    /// The facts that hold at (`valid_at`, `known_at`) that `viewer` sees ([`Store::visible`]),
    /// in one query.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn visible_facts(
        &self,
        viewer: &Viewer,
        valid_at: UnixTime,
        known_at: UnixTime,
    ) -> Result<HashSet<FactId>, StoreError> {
        let view = view(viewer, 3);
        let sql = format!("SELECT f.id FROM facts f WHERE {HOLDS} AND {}", view.facts);
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(params![valid_at, known_at, view.param], |r| {
            r.get::<_, String>(0).map(FactId)
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Whether the fact versions `a` and `b` have the same visibility: one sensitivity, and the
    /// same people among those with a membership or a grant see both ([`Store::visible`], but
    /// for the night's judge, who compares waiting facts by it). The owner sees every fact and
    /// does not count. The one check of ADR-0181 section 6.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown fact; SQLite errors.
    pub fn same_visibility(&self, a: &FactId, b: &FactId) -> Result<bool, StoreError> {
        same_visibility(&self.conn, a, b)
    }

    /// The links of the fact version `id` to others of different visibility, oldest first.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown fact; SQLite errors or an unknown reason.
    pub fn links(&self, id: &FactId) -> Result<Vec<Link>, StoreError> {
        known_fact(&self.conn, id)?;
        let rows: Vec<(String, String, UnixTime)> = self
            .conn
            .prepare(
                "SELECT CASE WHEN a = ?1 THEN b ELSE a END, reason, at FROM fact_links
                 WHERE a = ?1 OR b = ?1 ORDER BY at, a, b",
            )?
            .query_map([&id.0], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .map(|(other, reason, at)| {
                let reason = LinkReason::parse(&reason).ok_or_else(|| {
                    StoreError::Corrupt(format!("fact {}: link reason {reason}", id.0))
                })?;
                Ok(Link {
                    other: FactId(other),
                    reason,
                    at,
                })
            })
            .collect()
    }
}

/// One `fact_sources` row: `source_ref`, `observed_at`, `channel`, `chat`, `posted_at`.
type SourceRow = (
    String,
    UnixTime,
    Option<String>,
    Option<String>,
    Option<UnixTime>,
);

/// [`Store::same_visibility`] over `c`, inside a caller's unit of work.
pub(crate) fn same_visibility(c: &Connection, a: &FactId, b: &FactId) -> Result<bool, StoreError> {
    known_fact(c, a)?;
    known_fact(c, b)?;
    let seen = SEEN_BY.replace(":viewer", "p.person");
    let sql = format!(
        "SELECT a.sensitivity = b.sensitivity AND NOT EXISTS (
             SELECT 1 FROM (SELECT person FROM memberships UNION SELECT person FROM grants) p
             WHERE (SELECT {seen} FROM facts f WHERE f.id = a.id)
                <> (SELECT {seen} FROM facts f WHERE f.id = b.id))
         FROM facts a, facts b WHERE a.id = ?1 AND b.id = ?2"
    );
    Ok(c.query_row(&sql, params![a.0, b.0], |r| r.get(0))?)
}

/// Links the fact versions `a` and `b` for `reason` at `at`; a pair already linked keeps its
/// first link.
///
/// # Errors
///
/// [`StoreError::Invalid`] for one version; SQLite errors.
pub(crate) fn link(
    c: &Connection,
    a: &FactId,
    b: &FactId,
    reason: LinkReason,
    at: UnixTime,
) -> Result<(), StoreError> {
    if a == b {
        return invalid(format!("fact {}: cannot link to itself", a.0));
    }
    let (a, b) = if a.0 < b.0 { (a, b) } else { (b, a) };
    c.execute(
        "INSERT OR IGNORE INTO fact_links (a, b, reason, at) VALUES (?1, ?2, ?3, ?4)",
        params![a.0, b.0, reason.as_str(), at],
    )?;
    Ok(())
}

/// Removes the link of `a` and `b`; whether there was one.
///
/// # Errors
///
/// SQLite errors.
pub(crate) fn unlink(c: &Connection, a: &FactId, b: &FactId) -> Result<bool, StoreError> {
    let (a, b) = if a.0 < b.0 { (a, b) } else { (b, a) };
    let n = c.execute(
        "DELETE FROM fact_links WHERE a = ?1 AND b = ?2",
        params![a.0, b.0],
    )?;
    Ok(n > 0)
}

/// Adds to the fact version `into` each source of `from` it does not have yet, so `into` holds
/// the union of both (ADR-0181 section 6).
///
/// # Errors
///
/// SQLite errors.
pub(crate) fn add_sources(c: &Connection, into: &FactId, from: &FactId) -> Result<(), StoreError> {
    c.execute(
        "INSERT INTO fact_sources (fact, source_ref, observed_at, channel, chat, posted_at)
         SELECT ?1, s.source_ref, s.observed_at, s.channel, s.chat, s.posted_at
         FROM fact_sources s
         WHERE s.fact = ?2 AND NOT EXISTS (
             SELECT 1 FROM fact_sources t
             WHERE t.fact = ?1 AND t.source_ref = s.source_ref AND t.channel IS s.channel
               AND t.chat IS s.chat AND t.posted_at IS s.posted_at)
         ORDER BY s.rowid",
        params![into.0, from.0],
    )?;
    Ok(())
}

/// Fails with [`StoreError::NotFound`] unless the fact version `id` exists.
fn known_fact(c: &Connection, id: &FactId) -> Result<(), StoreError> {
    if exists(c, "SELECT 1 FROM facts WHERE id = ?1", &id.0)? {
        Ok(())
    } else {
        Err(StoreError::NotFound(format!("fact {}", id.0)))
    }
}

/// Fails unless `id` is a live entity of kind person: [`StoreError::NotFound`] for an unknown
/// one, [`StoreError::Invalid`] for another kind or a merged one.
fn live_person(c: &Connection, id: &EntityId) -> Result<(), StoreError> {
    if live_entity(c, id)?.kind != EntityKind::Person {
        return invalid(format!("entity {} is not a person", id.0));
    }
    Ok(())
}
