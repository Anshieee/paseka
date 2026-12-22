//! The day's candidates as records until the night processes them, the marks that forget them and
//! the queue of facts a forgotten ref reaches.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};

use super::facts::close;
use super::lexical::index_seed;
use super::rows::{SEED_COLS, SEED_KEPT, load_fact, query_queue, query_seeds};
use super::unit::Unit;
use super::{Store, StoreError, invalid};
use crate::decisions::{DecisionKind, forget_payload, record};
use crate::edge::{secs, seed_ref, ttl_kind};
use crate::model::{EntityId, FactId, Sensitivity, Ttl, UnixTime};
use crate::wire::c7;

/// The `source_ref` prefix of evidence that is an item of the history archive (C10): what the
/// night lifted from past conversations rather than what the owner curated.
pub const HISTORY_REF_PREFIX: &str = "archive:";

/// The `source_ref` prefixes of evidence that is no curated document: the history archive, the
/// session journal, the seedbed, a message, a chat, an import and an internet page.
const NOT_DOCUMENT_PREFIXES: [&str; 8] = [
    HISTORY_REF_PREFIX,
    "c8:",
    "seed:",
    "msg:",
    "chat:",
    "import:",
    "http:",
    "https:",
];

/// SQL over the seedbed record alias `s`: true when its candidate comes from a curated document,
/// a `source_ref` that starts with none of `NOT_DOCUMENT_PREFIXES`.
pub(super) fn document_record() -> String {
    NOT_DOCUMENT_PREFIXES.map(evidence_outside).join(" AND ")
}

/// SQL over the seedbed record alias `s`: true when its evidence is no item of the history
/// archive.
pub(super) fn day_record() -> String {
    evidence_outside(HISTORY_REF_PREFIX)
}

/// SQL over the seedbed record alias `s`: true when its candidate's `source_ref` does not start
/// with `prefix`.
fn evidence_outside(prefix: &str) -> String {
    // SQLite is built without JSON functions; serde writes the candidate's field as
    // `"source_ref":"<ref>`, which a quote escaped inside another string never forms.
    format!("instr(s.candidate, '\"source_ref\":\"{prefix}') = 0")
}

/// What a row of `fact_fts` indexes.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Indexed {
    /// A fact version, at the rowid of its `seq`.
    Fact(FactId),
    /// The seedbed record with this `seq`, at rowid `-seq`.
    Seed(i64),
}

impl Indexed {
    /// The fact version, when this is one.
    pub fn as_fact(&self) -> Option<&FactId> {
        match self {
            Self::Fact(id) => Some(id),
            Self::Seed(_) => None,
        }
    }
}

/// A record of the seedbed: one candidate as it was written (ADR-0055 section 1).
#[derive(Clone, Debug, PartialEq)]
pub struct SeedRecord {
    /// Its key from 1; its ref is `seed:<seq>`.
    pub seq: i64,
    /// The candidate as written.
    pub candidate: c7::ProposeRequest,
    /// The one entity the write resolved the candidate's name to.
    pub entity: Option<EntityId>,
    /// The current fact the record disputes.
    pub conflicts_with: Option<FactId>,
    /// Private with the candidate's `private`, a secret pointer with its `secret_ref`.
    pub sensitivity: Sensitivity,
    /// The garden's time of the write.
    pub written_at: UnixTime,
    /// The candidate's `valid_from`, else its `observed_at`, else `written_at`.
    pub valid_from: UnixTime,
    /// The candidate's `valid_to`.
    pub valid_to: Option<UnixTime>,
    /// The candidate's expiry by the TTL table; `None` = no expiry.
    pub expires_at: Option<UnixTime>,
    /// When the night stage processed it and the edge's answers.
    pub processed: Option<(UnixTime, Vec<c7::ProposeResponse>)>,
    /// Whether a fact its processing wrote or answered as a duplicate waits for the night's judge
    /// now.
    pub waits: bool,
}

impl SeedRecord {
    /// Whether the night processed it at or before `known_at` and no fact of it waits for the
    /// judge: a record [`Store::lexical`] returns then is a passage of a curated document.
    pub fn settled_by(&self, known_at: UnixTime) -> bool {
        !self.waits
            && self
                .processed
                .as_ref()
                .is_some_and(|(at, _)| *at <= known_at)
    }
}

/// A ref `forget` takes (ADR-0051 section 5). Each reaches the current facts whose
/// `source_ref` is its text; a record also reaches those its accepted proposals wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgetRef {
    /// The seedbed record with this `seq`, which the garden marks.
    Seed(i64),
    /// A `c8:` ref, as given; the session journal holds its marks.
    Journal(String),
}

impl ForgetRef {
    /// The ref as written.
    pub fn text(&self) -> String {
        match self {
            Self::Seed(seq) => seed_ref(*seq),
            Self::Journal(r) => r.clone(),
        }
    }

    fn seed(&self) -> Option<i64> {
        match self {
            Self::Seed(seq) => Some(*seq),
            Self::Journal(_) => None,
        }
    }
}

/// What [`Store::clear_forgotten`] did with one row of the forget queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cleared {
    /// The row's fact version.
    pub fact: FactId,
    /// True when this call closed the version.
    pub closed: bool,
}

/// What a `forget` or its undo changed for one ref.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Changed {
    /// Marks written or lifted.
    pub marks: usize,
    /// Queue rows written or removed.
    pub queue: usize,
}

/// A forget mark of a seedbed record; never deleted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeedMark {
    /// Its key.
    pub id: i64,
    /// The record's `seq`.
    pub seed: i64,
    /// When it was made.
    pub at: UnixTime,
    /// Why the owner asked.
    pub reason: String,
    /// The owner's command that made it.
    pub provenance: String,
    /// When it was lifted and by which command; `None` while it is live.
    pub lifted: Option<(UnixTime, String)>,
}

/// A row of the forget queue: a current fact a forgotten ref reached, for the night.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgetQueued {
    /// Its key from 1.
    pub id: i64,
    /// The fact version.
    pub fact: FactId,
    /// The ref that reached it.
    pub r#ref: String,
    /// The time of the mark.
    pub marked_at: UnixTime,
    /// The reason of the mark.
    pub reason: String,
    /// When it was queued.
    pub queued_at: UnixTime,
    /// When the night took it.
    pub taken_at: Option<UnixTime>,
}

impl Store {
    /// Writes `candidate` as a seedbed record at `written_at`, with its index row unless it is a
    /// secret pointer, and returns its `seq`. `entity` is the entity the write resolved its name
    /// to and `conflicts_with` the current fact it disputes. Its expiry is the TTL table's for its
    /// `ttl_kind`, else the edge's default for its source, from its `observed_at`, else
    /// `written_at`.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] for a never-cached kind, an expiry at or before `written_at` or a
    /// valid interval that ends at or before it starts; SQLite errors, an unknown `entity` or
    /// `conflicts_with` among them. Nothing is written then.
    pub fn write_seed(
        &mut self,
        candidate: &c7::ProposeRequest,
        entity: Option<&EntityId>,
        conflicts_with: Option<&FactId>,
        written_at: UnixTime,
    ) -> Result<i64, StoreError> {
        let kind = ttl_kind(candidate);
        if self.ttl.rule(kind).ttl == Ttl::NeverCache {
            return invalid(format!("record: kind {kind} is never cached"));
        }
        let observed_at = candidate.observed_at.map(secs);
        let expires_at = self.ttl.expiry(kind, observed_at.unwrap_or(written_at));
        if let Some(x) = expires_at
            && x <= written_at
        {
            return invalid(format!("record: expired at {x}, before it was written"));
        }
        let valid_from = candidate
            .valid_from
            .map(secs)
            .or(observed_at)
            .unwrap_or(written_at);
        let valid_to = candidate.valid_to.map(secs);
        if valid_to.is_some_and(|t| t <= valid_from) {
            return invalid(format!(
                "record: valid from {valid_from} to {valid_to:?} is empty"
            ));
        }
        let sensitivity = match (&candidate.secret_ref, candidate.private) {
            (Some(_), _) => "secret",
            (None, Some(true)) => "private",
            (None, _) => "public",
        };
        let json = serde_json::to_string(candidate)
            .map_err(|e| StoreError::Invalid(format!("record: {e}")))?;
        let tx = Unit::begin(&self.conn)?;
        let seq: i64 = tx.query_row(
            "INSERT INTO seedbed (candidate, entity, conflicts_with, sensitivity, written_at,
                 valid_from, valid_to, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) RETURNING seq",
            params![
                json,
                entity.map(|e| e.0.as_str()),
                conflicts_with.map(|f| f.0.as_str()),
                sensitivity,
                written_at,
                valid_from,
                valid_to,
                expires_at
            ],
            |r| r.get(0),
        )?;
        if candidate.secret_ref.is_none() {
            index_seed(&tx, seq, candidate, entity)?;
        }
        tx.commit()?;
        Ok(seq)
    }

    /// The seedbed record `seq`, if any.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn seed(&self, seq: i64) -> Result<Option<SeedRecord>, StoreError> {
        let sql = format!("SELECT {SEED_COLS} FROM seedbed s WHERE s.seq = ?1");
        Ok(query_seeds(&self.conn, &sql, [seq])?.pop())
    }

    /// The records not expired or forgotten at `now` whose candidate may have the `source_ref`
    /// and `entity` of `candidate`, oldest first, processed or not; the caller compares the
    /// candidates.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn seeds_said(
        &self,
        candidate: &c7::ProposeRequest,
        now: UnixTime,
    ) -> Result<Vec<SeedRecord>, StoreError> {
        // SQLite is built without JSON functions: a stored candidate holds these fields as
        // serde writes them, so their text narrows the scan.
        let field = |name: &str, value: &str| {
            serde_json::to_string(value)
                .map(|v| format!("\"{name}\":{v}"))
                .map_err(|e| StoreError::Invalid(format!("record: {e}")))
        };
        let source = field("source_ref", &candidate.source_ref)?;
        let entity = candidate
            .entity
            .as_deref()
            .map(|e| field("entity", e))
            .transpose()?;
        let sql = format!(
            "SELECT {SEED_COLS} FROM seedbed s
             WHERE instr(s.candidate, ?1) AND (?2 IS NULL OR instr(s.candidate, ?2))
               AND (s.expires_at IS NULL OR ?3 < s.expires_at) AND {SEED_KEPT}
             ORDER BY s.seq"
        );
        query_seeds(&self.conn, &sql, params![source, entity, now])
    }

    /// The items of `ids` whose evidence is a history archive item: a fact whose `source_ref`
    /// starts with [`HISTORY_REF_PREFIX`], a record whose candidate's does. One query.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn history_evidence(&self, ids: &[Indexed]) -> Result<HashSet<Indexed>, StoreError> {
        let mut facts: Vec<&str> = Vec::new();
        let mut seeds: Vec<i64> = Vec::new();
        for id in ids {
            match id {
                Indexed::Fact(f) => facts.push(&f.0),
                Indexed::Seed(seq) => seeds.push(*seq),
            }
        }
        let mut out = HashSet::new();
        if facts.is_empty() && seeds.is_empty() {
            return Ok(out);
        }
        // SQLite is built without JSON functions; serde writes the candidate's field as
        // `"source_ref":"archive:...`, which a quote escaped inside another string never forms.
        let seed_marker = format!("\"source_ref\":\"{HISTORY_REF_PREFIX}");
        let list = |n: usize, from: usize| {
            (from..from + n)
                .map(|i| format!("?{i}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        let sql = format!(
            "SELECT id, NULL FROM facts WHERE id IN ({}) AND substr(source_ref, 1, ?1) = ?2
             UNION ALL
             SELECT NULL, seq FROM seedbed WHERE seq IN ({}) AND instr(candidate, ?3)",
            list(facts.len(), 4),
            list(seeds.len(), 4 + facts.len()),
        );
        let mut values: Vec<rusqlite::types::Value> = vec![
            i64::try_from(HISTORY_REF_PREFIX.len())
                .unwrap_or(i64::MAX)
                .into(),
            HISTORY_REF_PREFIX.to_owned().into(),
            seed_marker.into(),
        ];
        values.extend(facts.iter().map(|f| (*f).to_owned().into()));
        values.extend(seeds.iter().map(|s| (*s).into()));
        let mut st = self.conn.prepare(&sql)?;
        let mut rows = st.query(rusqlite::params_from_iter(values))?;
        while let Some(row) = rows.next()? {
            match (
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<i64>>(1)?,
            ) {
                (Some(f), _) => out.insert(Indexed::Fact(FactId(f))),
                (None, Some(seq)) => out.insert(Indexed::Seed(seq)),
                (None, None) => false,
            };
        }
        Ok(out)
    }

    /// The first `limit` unprocessed records not forgotten written at or before `until`, oldest
    /// first.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn unprocessed_seeds(
        &self,
        until: UnixTime,
        limit: usize,
    ) -> Result<Vec<SeedRecord>, StoreError> {
        self.unprocessed_seeds_after(0, until, limit)
    }

    /// As [`Store::unprocessed_seeds`], among the records whose `seq` is greater than `after`.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn unprocessed_seeds_after(
        &self,
        after: i64,
        until: UnixTime,
        limit: usize,
    ) -> Result<Vec<SeedRecord>, StoreError> {
        let sql = format!(
            "SELECT {SEED_COLS} FROM seedbed s
             WHERE s.processed_at IS NULL AND s.written_at <= ?1 AND s.seq > ?3 AND {SEED_KEPT}
             ORDER BY s.written_at, s.seq LIMIT ?2"
        );
        query_seeds(
            &self.conn,
            &sql,
            params![until, i64::try_from(limit).unwrap_or(i64::MAX), after],
        )
    }

    /// Marks the record `seq` processed at `at` with the edge's answers `outcome`; once only.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown record; [`StoreError::Invalid`] for one already
    /// processed or an `at` before its writing.
    pub fn mark_seed_processed(
        &mut self,
        seq: i64,
        at: UnixTime,
        outcome: &[c7::ProposeResponse],
    ) -> Result<(), StoreError> {
        let json = serde_json::to_string(outcome)
            .map_err(|e| StoreError::Invalid(format!("record {seq}: {e}")))?;
        let tx = Unit::begin(&self.conn)?;
        let row: Option<(UnixTime, Option<UnixTime>)> = tx
            .query_row(
                "SELECT written_at, processed_at FROM seedbed WHERE seq = ?1",
                [seq],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match row {
            None => return Err(StoreError::NotFound(format!("record {seq}"))),
            Some((_, Some(done))) => {
                return invalid(format!("record {seq}: already processed at {done}"));
            }
            Some((written, None)) if at < written => {
                return invalid(format!(
                    "record {seq}: processed at {at}, before it was written at {written}"
                ));
            }
            Some(_) => {}
        }
        tx.execute(
            "UPDATE seedbed SET processed_at = ?2, outcome = ?3 WHERE seq = ?1",
            params![seq, at, json],
        )?;
        tx.commit()
    }

    /// Forgets `refs` at `at` for `reason` by the owner's command `provenance`, in one unit of
    /// work, and answers per ref the marks and queue rows written. A record without a live mark
    /// gets one. Every current fact a ref reaches ([`ForgetRef`]) that is not waiting in the
    /// queue under that ref is queued with the time and reason of the record's live mark, else
    /// `at` and `reason`.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] with the ref of an unknown record; SQLite errors. Nothing is
    /// written then.
    pub fn forget(
        &mut self,
        refs: &[ForgetRef],
        reason: &str,
        provenance: &str,
        at: UnixTime,
    ) -> Result<Vec<Changed>, StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let mut out = Vec::with_capacity(refs.len());
        for r in refs {
            let (marks, marked_at, why) = match r {
                ForgetRef::Seed(seq) => {
                    known_seed(&tx, *seq)?;
                    let live: Option<(UnixTime, String)> = tx
                        .query_row(
                            "SELECT at, reason FROM seed_marks WHERE seed = ?1 AND lifted_at IS NULL",
                            [seq],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    if let Some((marked_at, why)) = live {
                        (0, marked_at, why)
                    } else {
                        tx.execute(
                            "INSERT INTO seed_marks (seed, at, reason, provenance)
                             VALUES (?1, ?2, ?3, ?4)",
                            params![seq, at, reason, provenance],
                        )?;
                        (1, at, reason.to_owned())
                    }
                }
                ForgetRef::Journal(_) => (0, at, reason.to_owned()),
            };
            let queue = tx.execute(
                "INSERT OR IGNORE INTO forget_queue (fact_id, ref, marked_at, reason, queued_at)
                 SELECT f.id, ?1, ?2, ?3, ?4 FROM facts f
                 WHERE f.superseded_at IS NULL
                   AND (f.source_ref = ?1
                     OR f.id IN (SELECT p.fact_id FROM edge_proposal p
                                 WHERE p.seed = ?5 AND p.status = 'accepted'))
                 ORDER BY f.seq",
                params![r.text(), marked_at, why, at, r.seed()],
            )?;
            out.push(Changed { marks, queue });
        }
        let decision = forget_payload(&tx, refs, Some(reason), false)?;
        record(&tx, at, provenance, DecisionKind::Forget, &decision)?;
        tx.commit()?;
        Ok(out)
    }

    /// Brings `refs` back at `at` by the owner's command `provenance`, in one unit of work, and
    /// answers per ref the marks lifted and queue rows removed: lifts the live mark of each
    /// record and removes the rows queued under each ref that the night has not taken.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] with the ref of an unknown record; SQLite errors. Nothing is
    /// changed then.
    pub fn unforget(
        &mut self,
        refs: &[ForgetRef],
        provenance: &str,
        at: UnixTime,
    ) -> Result<Vec<Changed>, StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let mut out = Vec::with_capacity(refs.len());
        for r in refs {
            let marks = match r {
                ForgetRef::Seed(seq) => {
                    known_seed(&tx, *seq)?;
                    tx.execute(
                        "UPDATE seed_marks SET lifted_at = ?2, lifted_provenance = ?3
                         WHERE seed = ?1 AND lifted_at IS NULL",
                        params![seq, at, provenance],
                    )?
                }
                ForgetRef::Journal(_) => 0,
            };
            let queue = tx.execute(
                "DELETE FROM forget_queue WHERE ref = ?1 AND taken_at IS NULL",
                [r.text()],
            )?;
            out.push(Changed { marks, queue });
        }
        let decision = forget_payload(&tx, refs, None, true)?;
        record(&tx, at, provenance, DecisionKind::Forget, &decision)?;
        tx.commit()?;
        Ok(out)
    }

    /// Whether the record `seq` has a live mark.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn seed_forgotten(&self, seq: i64) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM seed_marks WHERE seed = ?1 AND lifted_at IS NULL",
                [seq],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Every mark of the record `seq`, lifted or not, oldest first.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn seed_marks(&self, seq: i64) -> Result<Vec<SeedMark>, StoreError> {
        let mut st = self.conn.prepare(
            "SELECT id, seed, at, reason, provenance, lifted_at, lifted_provenance
             FROM seed_marks WHERE seed = ?1 ORDER BY id",
        )?;
        let rows = st.query_map([seq], |r| {
            let lifted_at: Option<UnixTime> = r.get(5)?;
            let lifted_provenance: Option<String> = r.get(6)?;
            Ok(SeedMark {
                id: r.get(0)?,
                seed: r.get(1)?,
                at: r.get(2)?,
                reason: r.get(3)?,
                provenance: r.get(4)?,
                lifted: lifted_at.zip(lifted_provenance),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every row of the forget queue, taken or not, in the order queued.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn forget_queue(&self) -> Result<Vec<ForgetQueued>, StoreError> {
        query_queue(&self.conn, "ORDER BY id", [])
    }

    /// The first `limit` rows of the forget queue the night has not taken whose id is greater
    /// than `after`, by id.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn forget_waiting(
        &self,
        after: i64,
        limit: usize,
    ) -> Result<Vec<ForgetQueued>, StoreError> {
        query_queue(
            &self.conn,
            "WHERE taken_at IS NULL AND id > ?1 ORDER BY id LIMIT ?2",
            params![after, i64::try_from(limit).unwrap_or(i64::MAX)],
        )
    }

    /// Whether the forget queue holds the row `id`, taken or not.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn forget_row_exists(&self, id: i64) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT 1 FROM forget_queue WHERE id = ?1", [id], |_| Ok(()))
            .optional()?
            .is_some())
    }

    /// Clears the row `id` of the forget queue at `at` in one unit of work (ADR-0051 section
    /// 5): a row already taken changes nothing. Otherwise its fact version, when still
    /// current, is closed on the transaction axis at `at`, or at its recording when that is
    /// later, with no version replacing it; the row is marked taken at `at`, and a re-check
    /// of the version is dropped, so the forgotten fact is not looked up again. The version
    /// keeps its pin, vectors and index row for `as_of`; the worker drops it from the
    /// resident matrix and from `reconcile_queue` as any closed version.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown row; [`StoreError::Corrupt`] for a row whose
    /// fact is missing; SQLite errors. Nothing is changed then.
    pub fn clear_forgotten(&mut self, id: i64, at: UnixTime) -> Result<Cleared, StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let row: Option<(String, Option<UnixTime>)> = tx
            .query_row(
                "SELECT fact_id, taken_at FROM forget_queue WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (fact, taken) =
            row.ok_or_else(|| StoreError::NotFound(format!("forget queue row {id}")))?;
        let fact = FactId(fact);
        if taken.is_some() {
            return Ok(Cleared {
                fact,
                closed: false,
            });
        }
        let f = load_fact(&tx, &fact)?.ok_or_else(|| {
            StoreError::Corrupt(format!("forget queue row {id}: missing fact {}", fact.0))
        })?;
        let closed = f.superseded_at.is_none();
        if closed {
            close(&tx, &f, at.max(f.recorded_at), None)?;
        }
        tx.execute("DELETE FROM rechecks WHERE fact = ?1", [&fact.0])?;
        tx.execute(
            "UPDATE forget_queue SET taken_at = ?2 WHERE id = ?1",
            params![id, at],
        )?;
        tx.commit()?;
        Ok(Cleared { fact, closed })
    }
}

/// Fails with [`StoreError::NotFound`] naming `seed:<seq>` unless the record exists.
fn known_seed(c: &Connection, seq: i64) -> Result<(), StoreError> {
    let found = c
        .query_row("SELECT 1 FROM seedbed WHERE seq = ?1", [seq], |_| Ok(()))
        .optional()?;
    found.ok_or_else(|| StoreError::NotFound(seed_ref(seq)))
}
