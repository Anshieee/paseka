//! Fact versions: writing one, closing one and copying a slice, with the expiry, the rechecks and
//! the pins.

use rusqlite::{Connection, OptionalExtension, params};

use super::entities::{Standing, standing};
use super::lexical::{entity_names, index_row};
use super::rows::{FACT_COLS, HOLDS, JUDGED, exists, load_fact, query_facts, source_kind_str};
use super::unit::Unit;
use super::{Store, StoreError, invalid};
use crate::model::{EntityId, Fact, FactId, Sensitivity, Source, Ttl, UnixTime};

impl Store {
    /// Records a new current version (`superseded_at` must be `None`). A missing `expires_at`
    /// is filled from the TTL table. With an `attribute`, an open-ended version that starts
    /// before a current version of the same entity and attribute is stored with `valid_to` at
    /// the earliest such start (a backfill never replaces a later version); then every current
    /// version whose validity overlaps it is superseded at `recorded_at` by it, and the parts
    /// of its validity outside the new one are written back as closed copies. Without an
    /// attribute the fact only adds.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] if [`Fact::validate`] fails, for a superseded version, a
    /// duplicate id, an unknown entity or domain, a never-cached kind, an expiry not after both
    /// the observation and the recording, or a version older than the one it would replace.
    pub fn insert_fact(&mut self, f: &Fact) -> Result<(), StoreError> {
        self.insert_sourced_fact(f, &[Source::unposted(&f.provenance)])
    }

    /// [`Store::insert_fact`] with the fact's `sources` as resolved by its writer, written in
    /// the same unit of work.
    ///
    /// # Errors
    ///
    /// As [`Store::insert_fact`]; [`StoreError::Invalid`] also when `sources` lacks the fact's
    /// own `source_ref` or holds an empty `source_ref` or space.
    pub fn insert_sourced_fact(&mut self, f: &Fact, sources: &[Source]) -> Result<(), StoreError> {
        let f = self.prepare_fact(f)?;
        if !sources
            .iter()
            .any(|s| s.source_ref == f.provenance.source_ref)
        {
            return invalid(format!(
                "fact {}: its source {} is not among its sources",
                f.id.0, f.provenance.source_ref
            ));
        }
        for s in sources {
            s.validate()?;
        }
        let tx = Unit::begin(&self.conn)?;
        insert_version(&tx, &f, sources)?;
        tx.commit()?;
        Ok(())
    }

    /// [`Store::insert_fact`] for many facts in one transaction: all or none are stored.
    ///
    /// # Errors
    ///
    /// As [`Store::insert_fact`], for the first failing fact.
    pub fn insert_facts(&mut self, facts: &[Fact]) -> Result<(), StoreError> {
        let facts = facts
            .iter()
            .map(|f| self.prepare_fact(f))
            .collect::<Result<Vec<_>, _>>()?;
        let tx = Unit::begin(&self.conn)?;
        for f in &facts {
            insert_version(&tx, f, &[Source::unposted(&f.provenance)])?;
        }
        tx.commit()?;
        Ok(())
    }

    fn prepare_fact(&self, f: &Fact) -> Result<Fact, StoreError> {
        f.validate()?;
        if f.superseded_at.is_some() {
            return invalid(format!(
                "fact {}: a new version cannot be superseded",
                f.id.0
            ));
        }
        if self.ttl.rule(f.ttl).ttl == Ttl::NeverCache {
            return invalid(format!("fact {}: kind {} is never cached", f.id.0, f.ttl));
        }
        let mut f = f.clone();
        if f.expires_at.is_none() {
            f.expires_at = self.ttl.expiry(f.ttl, f.provenance.observed_at);
        }
        if let Some(x) = f.expires_at
            && (x <= f.recorded_at || x <= f.provenance.observed_at)
        {
            return invalid(format!(
                "fact {}: expired at {x}, before it was observed or recorded",
                f.id.0
            ));
        }
        Ok(f)
    }

    /// Retracts the current version `id` at transaction time `known_at`.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown id; [`StoreError::Invalid`] if it is already
    /// superseded or `known_at` precedes its `recorded_at`.
    pub fn supersede(&mut self, id: &FactId, known_at: UnixTime) -> Result<(), StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let f =
            load_fact(&tx, id)?.ok_or_else(|| StoreError::NotFound(format!("fact {}", id.0)))?;
        close(&tx, &f, known_at, None)?;
        tx.commit()?;
        Ok(())
    }

    /// Retracts the current version `id` at `known_at` in favour of `by`, keeping copies of it
    /// (vectors included) over the valid-time slices `keep`; returns the copies' ids.
    ///
    /// # Errors
    ///
    /// As [`Store::supersede`], and [`StoreError::Invalid`] for an empty slice.
    pub fn supersede_by(
        &mut self,
        id: &FactId,
        known_at: UnixTime,
        by: &FactId,
        keep: &[(UnixTime, Option<UnixTime>)],
    ) -> Result<Vec<FactId>, StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let f =
            load_fact(&tx, id)?.ok_or_else(|| StoreError::NotFound(format!("fact {}", id.0)))?;
        close(&tx, &f, known_at, Some(by))?;
        let mut copies = Vec::with_capacity(keep.len());
        for &(from, to) in keep {
            if to.is_some_and(|t| t <= from) {
                return invalid(format!("fact {}: empty slice [{from}, {to:?})", id.0));
            }
            let mut c = f.clone();
            c.id = copy_id(&tx, &f.id, known_at)?;
            c.valid_from = from;
            c.valid_to = to;
            c.recorded_at = known_at;
            copies.push(write_copy(&tx, &f.id, c)?);
        }
        tx.commit()?;
        Ok(copies)
    }

    /// Writes the closed version `id` back as a current copy recorded at `at`, with its valid
    /// interval, vectors and pin (an undo of the night's judge, ADR-0096 section 4), on the
    /// entity its entity stands for now; returns the copy's id. The closed version stays as it
    /// was, so `as_of` before `at` answers as before.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown id; [`StoreError::Invalid`] for a current one.
    pub fn restore(&mut self, id: &FactId, at: UnixTime) -> Result<FactId, StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let f =
            load_fact(&tx, id)?.ok_or_else(|| StoreError::NotFound(format!("fact {}", id.0)))?;
        if f.superseded_at.is_none() {
            return invalid(format!("fact {}: still current", id.0));
        }
        let mut c = f.clone();
        c.id = copy_id(&tx, &f.id, at)?;
        c.recorded_at = at;
        c.superseded_at = None;
        c.superseded_by = None;
        if let Standing::Merged(into) = standing(&tx, &f.entity)? {
            c.entity = EntityId(into);
        }
        let copy = write_copy(&tx, &f.id, c)?;
        tx.commit()?;
        Ok(copy)
    }

    /// The fact version with `id`, if any.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn fact(&self, id: &FactId) -> Result<Option<Fact>, StoreError> {
        load_fact(&self.conn, id)
    }

    /// Facts about `e` that hold at (`valid_at`, `known_at`), secrets and private ones
    /// included, by `valid_from`. The caller gates visibility.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn facts_of(
        &self,
        e: &EntityId,
        valid_at: UnixTime,
        known_at: UnixTime,
    ) -> Result<Vec<Fact>, StoreError> {
        let sql = format!(
            "SELECT {FACT_COLS} FROM facts f WHERE f.entity = ?3 AND {HOLDS}
             ORDER BY f.valid_from, f.seq"
        );
        query_facts(&self.conn, &sql, params![valid_at, known_at, e.0])
    }

    /// How many facts about `e` hold at (`valid_at`, `known_at`), secrets and private ones
    /// included.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn count_of(
        &self,
        e: &EntityId,
        valid_at: UnixTime,
        known_at: UnixTime,
    ) -> Result<usize, StoreError> {
        let sql = format!("SELECT count(*) FROM facts f WHERE f.entity = ?3 AND {HOLDS}");
        let n: i64 = self
            .conn
            .query_row(&sql, params![valid_at, known_at, e.0], |r| r.get(0))?;
        Ok(usize::try_from(n).unwrap_or(0))
    }

    /// How many current versions `e` has, whatever their validity: the facts
    /// [`Store::merge_entities`] moves off it.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn current_count(&self, e: &EntityId) -> Result<usize, StoreError> {
        let n: i64 = self.conn.query_row(
            "SELECT count(*) FROM facts WHERE entity = ?1 AND superseded_at IS NULL",
            [&e.0],
            |r| r.get(0),
        )?;
        usize::try_from(n).map_err(|_| StoreError::Corrupt(format!("fact count of {}", e.0)))
    }

    /// Every version of every fact about `e`, oldest recorded first.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn history(&self, e: &EntityId) -> Result<Vec<Fact>, StoreError> {
        let sql = format!(
            "SELECT {FACT_COLS} FROM facts f WHERE f.entity = ?1
             ORDER BY f.recorded_at, f.valid_from, f.seq"
        );
        query_facts(&self.conn, &sql, params![e.0])
    }

    /// Current-belief facts recorded and expired at or before `now`, oldest expiry first.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn expired(&self, now: UnixTime) -> Result<Vec<Fact>, StoreError> {
        let sql = format!(
            "SELECT {FACT_COLS} FROM facts f
             WHERE f.superseded_at IS NULL AND f.expires_at IS NOT NULL AND f.expires_at <= ?1
               AND f.recorded_at <= ?1
             ORDER BY f.expires_at, f.seq"
        );
        query_facts(&self.conn, &sql, params![now])
    }

    /// Closes every fact returned by [`Store::expired`]: the version is superseded at `now`, a
    /// history copy (without expiry) with `valid_to` at the old expiry keeps what was known for
    /// the past, and the old version is queued for re-check ([`Store::rechecks`]). Returns the
    /// ids of the expired versions.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn mark_expired(&mut self, now: UnixTime) -> Result<Vec<FactId>, StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let expired = self.expired(now)?;
        for f in &expired {
            close(&tx, f, now, None)?;
            let end = f
                .expires_at
                .map_or(f.valid_to, |x| Some(f.valid_to.map_or(x, |t| t.min(x))));
            if end.is_none_or(|t| t > f.valid_from) {
                let mut copy = f.clone();
                copy.id = copy_id(&tx, &f.id, now)?;
                copy.valid_to = end;
                copy.recorded_at = now;
                write_copy(&tx, &f.id, copy)?;
            }
            tx.execute(
                "INSERT OR IGNORE INTO rechecks (fact, marked_at) VALUES (?1, ?2)",
                params![f.id.0, now],
            )?;
        }
        tx.commit()?;
        Ok(expired.into_iter().map(|f| f.id).collect())
    }

    /// The `limit` expired versions waiting longest for a re-check at their source, oldest mark
    /// first.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn rechecks(&self, limit: usize) -> Result<Vec<Fact>, StoreError> {
        let sql = format!(
            "SELECT {FACT_COLS} FROM rechecks r JOIN facts f ON f.id = r.fact
             ORDER BY r.marked_at, f.seq LIMIT ?1"
        );
        query_facts(&self.conn, &sql, [i64::try_from(limit).unwrap_or(i64::MAX)])
    }

    /// The earliest `expires_at` of a current-belief fact, if any fact expires.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn next_expiry(&self) -> Result<Option<UnixTime>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT MIN(expires_at) FROM facts
             WHERE superseded_at IS NULL AND expires_at IS NOT NULL",
            [],
            |r| r.get(0),
        )?)
    }

    /// The maintenance pass at `now`: merges the FTS5 index into one segment, lets SQLite
    /// refresh its planner statistics and records `now` as the last pass. Only vectors of a
    /// replaced model are ever deleted, and new vectors reuse their pages, so `VACUUM` is not
    /// run.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn maintain(&mut self, now: UnixTime) -> Result<(), StoreError> {
        let tx = Unit::begin(&self.conn)?;
        tx.execute_batch("INSERT INTO fact_fts (fact_fts) VALUES ('optimize'); PRAGMA optimize;")?;
        tx.execute(
            "INSERT INTO maintenance (id, last_pass) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET last_pass = ?1",
            [now],
        )?;
        tx.commit()
    }

    /// The time of the last committed maintenance pass, if the store ever had one.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn last_maintenance(&self) -> Result<Option<UnixTime>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT last_pass FROM maintenance WHERE id = 1", [], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// Pins the version `id` into the core profile, as first pinned at `pinned_at`.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown id; [`StoreError::Invalid`] for a secret pointer
    /// or a version already pinned.
    pub fn pin(&mut self, id: &FactId, pinned_at: UnixTime) -> Result<(), StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let f =
            load_fact(&tx, id)?.ok_or_else(|| StoreError::NotFound(format!("fact {}", id.0)))?;
        if matches!(f.sensitivity, Sensitivity::Secret { .. }) {
            return invalid(format!("fact {}: a secret pointer is never pinned", id.0));
        }
        if exists(&tx, "SELECT 1 FROM pins WHERE fact = ?1", &id.0)? {
            return invalid(format!("fact {}: already pinned", id.0));
        }
        tx.execute(
            "INSERT INTO pins (fact, pinned_at) VALUES (?1, ?2)",
            params![id.0, pinned_at],
        )?;
        tx.commit()
    }

    /// When the chain of the version `id` was first pinned; `None` when it is not pinned.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn pinned_at(&self, id: &FactId) -> Result<Option<UnixTime>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT pinned_at FROM pins WHERE fact = ?1", [&id.0], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// The earliest first-pin time of the pinned versions of the entity and attribute of `id`
    /// (none for both) that `id` superseded: the pin a new version inherits.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn inherited_pin(&self, id: &FactId) -> Result<Option<UnixTime>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT MIN(p.pinned_at) FROM facts n
             JOIN facts f ON f.entity = n.entity AND f.attribute IS n.attribute
                AND f.superseded_by = n.id
             JOIN pins p ON p.fact = f.id
             WHERE n.id = ?1",
            [&id.0],
            |r| r.get(0),
        )?)
    }

    /// The pinned versions that hold at `now`, are no secret pointers and do not wait for the
    /// night's judge, as their entity's name and their text, ordered by entity name, case
    /// folded, then by first-pin time.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn pinned(&self, now: UnixTime) -> Result<Vec<(String, String)>, StoreError> {
        let sql = format!(
            "SELECT e.name, f.text FROM pins p
             JOIN facts f ON f.id = p.fact JOIN entities e ON e.id = f.entity
             WHERE f.sensitivity <> 'secret' AND {HOLDS} AND {JUDGED}
             ORDER BY e.name_norm, e.name, p.pinned_at, f.seq"
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(params![now, now], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The first time after `now` at which a current pinned version starts, ends or expires:
    /// the set [`Store::pinned`] answers changes then without a write.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn next_pinned_change(&self, now: UnixTime) -> Result<Option<UnixTime>, StoreError> {
        Ok(self.conn.query_row(
            "WITH c AS (
                SELECT f.valid_from, f.valid_to, f.expires_at FROM pins p
                JOIN facts f ON f.id = p.fact
                WHERE f.superseded_at IS NULL AND f.sensitivity <> 'secret'
             )
             SELECT MIN(t) FROM (
                SELECT valid_from AS t FROM c UNION ALL SELECT valid_to FROM c
                UNION ALL SELECT expires_at FROM c
             ) WHERE t > ?1",
            [now],
            |r| r.get(0),
        )?)
    }

    /// Removes `id` from the re-check queue (the source was checked).
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] if it is not queued.
    pub fn clear_recheck(&mut self, id: &FactId) -> Result<(), StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let n = tx.execute("DELETE FROM rechecks WHERE fact = ?1", [&id.0])?;
        if n == 0 {
            return Err(StoreError::NotFound(format!("re-check of fact {}", id.0)));
        }
        tx.commit()
    }
}

/// Whether the valid times of `a` and `b` overlap.
pub(super) fn overlap(a: &Fact, b: &Fact) -> bool {
    a.valid_to.is_none_or(|t| b.valid_from < t) && b.valid_to.is_none_or(|t| a.valid_from < t)
}

fn insert_version(tx: &Connection, f: &Fact, sources: &[Source]) -> Result<(), StoreError> {
    let id = &f.id.0;
    if exists(tx, "SELECT 1 FROM facts WHERE id = ?1", id)? {
        return invalid(format!("fact {id}: id already exists"));
    }
    match standing(tx, &f.entity)? {
        Standing::Unknown => return invalid(format!("fact {id}: unknown entity {}", f.entity.0)),
        Standing::Merged(into) => {
            return invalid(format!(
                "fact {id}: entity {} was merged into {into}",
                f.entity.0
            ));
        }
        Standing::Live => {}
    }
    if let Some(d) = &f.domain
        && !exists(tx, "SELECT 1 FROM domains WHERE slug = ?1", d)?
    {
        return invalid(format!("fact {id}: unknown domain {d}"));
    }
    let mut clipped = None;
    if let Some(attr) = &f.attribute {
        // A backfilled open-ended version (it starts before a current one, learned later)
        // ends where the later version starts; it never replaces a later valid one.
        if f.valid_to.is_none() {
            let later: Option<UnixTime> = tx.query_row(
                "SELECT min(valid_from) FROM facts
                 WHERE entity = ?1 AND attribute = ?2 AND superseded_at IS NULL
                   AND valid_from > ?3",
                params![f.entity.0, attr, f.valid_from],
                |r| r.get(0),
            )?;
            if let Some(end) = later {
                let mut c = f.clone();
                c.valid_to = Some(end);
                clipped = Some(c);
            }
        }
        let f = clipped.as_ref().unwrap_or(f);
        let sql = format!(
            "SELECT {FACT_COLS} FROM facts f
             WHERE f.entity = ?1 AND f.attribute = ?2 AND f.superseded_at IS NULL
               AND (?4 IS NULL OR f.valid_from < ?4) AND (f.valid_to IS NULL OR f.valid_to > ?3)
             ORDER BY f.seq"
        );
        let old = query_facts(
            tx,
            &sql,
            params![f.entity.0, attr, f.valid_from, f.valid_to],
        )?;
        for o in &old {
            close(tx, o, f.recorded_at, Some(&f.id))?;
            let mut slices = Vec::new();
            if o.valid_from < f.valid_from {
                slices.push((o.valid_from, Some(f.valid_from)));
            }
            if let Some(end) = f.valid_to
                && o.valid_to.is_none_or(|t| t > end)
            {
                slices.push((end, o.valid_to));
            }
            for (from, to) in slices {
                let mut c = o.clone();
                c.id = copy_id(tx, &o.id, f.recorded_at)?;
                c.valid_from = from;
                c.valid_to = to;
                c.recorded_at = f.recorded_at;
                write_copy(tx, &o.id, c)?;
            }
        }
    }
    write_row(tx, clipped.as_ref().unwrap_or(f))?;
    for src in sources {
        let posted = src.posted.as_ref();
        tx.execute(
            "INSERT INTO fact_sources (fact, source_ref, observed_at, channel, chat, posted_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                f.id.0,
                src.source_ref,
                src.observed_at,
                posted.map(|p| p.space.channel.as_str()),
                posted.map(|p| p.space.chat.as_str()),
                posted.map(|p| p.at)
            ],
        )?;
    }
    Ok(())
}

/// Sets `superseded_at` of the current version `f`, and `superseded_by` if a version replaces it.
pub(super) fn close(
    tx: &Connection,
    f: &Fact,
    at: UnixTime,
    by: Option<&FactId>,
) -> Result<(), StoreError> {
    if f.superseded_at.is_some() {
        return invalid(format!("fact {}: already superseded", f.id.0));
    }
    if at < f.recorded_at {
        return invalid(format!(
            "fact {}: transaction time {at} precedes its recording at {}",
            f.id.0, f.recorded_at
        ));
    }
    tx.execute(
        "UPDATE facts SET superseded_at = ?2, superseded_by = ?3
         WHERE id = ?1 AND superseded_at IS NULL",
        params![f.id.0, at, by.map(|b| b.0.as_str())],
    )?;
    Ok(())
}

/// A fresh id for a closed copy of `id` written at `at`.
pub(super) fn copy_id(tx: &Connection, id: &FactId, at: UnixTime) -> Result<FactId, StoreError> {
    let base = format!("{}~{at}", id.0);
    let mut cand = base.clone();
    let mut n = 1;
    while exists(tx, "SELECT 1 FROM facts WHERE id = ?1", &cand)? {
        n += 1;
        cand = format!("{base}.{n}");
    }
    Ok(FactId(cand))
}

/// Writes `c`, a closed copy of version `from`, with the vectors and the pin of `from`, waiting
/// for the night's judge when `from` does; returns its id. A copy that is history when recorded
/// (`valid_to` at or before `recorded_at`) has no expiry.
pub(super) fn write_copy(
    tx: &Connection,
    from: &FactId,
    mut c: Fact,
) -> Result<FactId, StoreError> {
    if c.valid_to.is_some_and(|t| t <= c.recorded_at) {
        c.expires_at = None;
    }
    write_row(tx, &c)?;
    copy_vectors(tx, from, &c.id)?;
    tx.execute(
        "INSERT INTO fact_sources (fact, source_ref, observed_at, channel, chat, posted_at)
         SELECT ?2, source_ref, observed_at, channel, chat, posted_at FROM fact_sources
         WHERE fact = ?1 ORDER BY rowid",
        params![from.0, c.id.0],
    )?;
    tx.execute(
        "INSERT INTO pins (fact, pinned_at) SELECT ?2, pinned_at FROM pins WHERE fact = ?1",
        params![from.0, c.id.0],
    )?;
    tx.execute(
        "INSERT INTO reconcile_queue (fact, candidate)
         SELECT ?2, candidate FROM reconcile_queue WHERE fact = ?1",
        params![from.0, c.id.0],
    )?;
    Ok(c.id)
}

fn copy_vectors(tx: &Connection, from: &FactId, to: &FactId) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO fact_vectors (model, fact, dim, v, computed_at)
         SELECT v.model, (SELECT seq FROM facts WHERE id = ?2), v.dim, v.v, v.computed_at
         FROM fact_vectors v JOIN facts f ON f.seq = v.fact WHERE f.id = ?1",
        params![from.0, to.0],
    )?;
    Ok(())
}

fn write_row(tx: &Connection, f: &Fact) -> Result<(), StoreError> {
    let (sens, vault) = match &f.sensitivity {
        Sensitivity::Public => ("public", None),
        Sensitivity::Private => ("private", None),
        Sensitivity::Secret { vault_ref } => ("secret", Some(vault_ref.as_str())),
    };
    tx.execute(
        "INSERT INTO facts (id, entity, text, domain, attribute, ttl_kind, valid_from, valid_to,
             recorded_at, superseded_at, source_kind, source_ref, observed_at, expires_at,
             sensitivity, vault_ref, superseded_by, quote, proof_count, confidence)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
             ?19, ?20)",
        params![
            f.id.0,
            f.entity.0,
            f.text,
            f.domain,
            f.attribute,
            f.ttl.as_str(),
            f.valid_from,
            f.valid_to,
            f.recorded_at,
            f.superseded_at,
            source_kind_str(f.provenance.kind),
            f.provenance.source_ref,
            f.provenance.observed_at,
            f.expires_at,
            sens,
            vault,
            f.superseded_by.as_ref().map(|b| b.0.as_str()),
            f.provenance.quote,
            f.provenance.proof_count,
            f64::from(f.confidence)
        ],
    )?;
    if vault.is_none() {
        index_row(
            tx,
            tx.last_insert_rowid(),
            &f.text,
            &entity_names(tx, &f.entity)?,
        )?;
    }
    Ok(())
}
