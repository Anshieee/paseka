//! Embedding vectors of the facts, the passages still without one and the content checks of the
//! model file.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};

use super::rows::{HOLDS, JUDGED, VISIBLE, decode_vector, decode_vector_into, encode_vector};
use super::unit::Unit;
use super::visibility::Over;
use super::{Store, StoreError, invalid};
use crate::model::{EntityId, FactId, Times, UnixTime, Viewer};

/// The query of [`Store::each_vector_where`] with `?1` = `valid_at`, `?2` = `known_at`, `?3` =
/// `include_private`, `?4` = the model, `?5` = the entity and the view's `facts` predicate at
/// `?6`. Over one entity it starts from that entity's facts (index `facts_entity`) and joins their
/// vectors: the form `?5 IS NULL OR f.entity = ?5` leaves SQLite no index but the model's, so each
/// call read every vector of the model, and a hint over the thousands of entities that share a
/// name held the store's write lock for most of a minute.
fn vectors_sql(one_entity: bool, facts: &str) -> String {
    let (from, entity) = if one_entity {
        (
            "facts f CROSS JOIN fact_vectors v ON v.fact = f.seq",
            "f.entity = ?5",
        )
    } else {
        (
            "fact_vectors v JOIN facts f ON f.seq = v.fact",
            "?5 IS NULL",
        )
    };
    format!(
        "SELECT f.id, v.v FROM {from}
         WHERE v.model = ?4 AND {HOLDS} AND {VISIBLE} AND {entity} AND {facts}
         ORDER BY f.seq"
    )
}

/// Takes a fact's id and its vector as a pass over the stored vectors reads them; its error ends
/// the pass.
type EachVector<'a> = dyn FnMut(&str, &[f32]) -> Result<(), StoreError> + 'a;

/// Failed embeddings after which a passage is skipped: a helper that crashed on or refused the
/// same text this often will do it again, and each crash costs a restart.
pub const PASSAGE_TRIES: i64 = 3;

/// The last content checks of the model file on record (ADR-0087 open question 15).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelChecks {
    /// When the last passed check began and the content digest it found.
    pub passed: Option<(UnixTime, String)>,
    /// When the last failed check began and why, unless a check passed since.
    pub failed: Option<(UnixTime, String)>,
}

/// A stored vector with the times and the visibility of its version.
#[derive(Clone, Debug, PartialEq)]
pub struct ResidentVector {
    /// The version's row in `facts`.
    pub seq: i64,
    /// The version.
    pub fact: FactId,
    /// The version's times.
    pub times: Times,
    /// Whether it is private.
    pub private: bool,
    /// The vector.
    pub vector: Vec<f32>,
}

impl Store {
    /// Stores the embedding of fact `id` under `model`, computed at `computed_at`, replacing an
    /// earlier one.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown fact; [`StoreError::Invalid`] for a secret fact,
    /// an empty or non-finite vector, or a dimension other than the model's earlier vectors.
    pub fn put_vector(
        &mut self,
        id: &FactId,
        model: &str,
        v: &[f32],
        computed_at: UnixTime,
    ) -> Result<(), StoreError> {
        if model.is_empty() {
            return invalid("empty model name");
        }
        if v.is_empty() || v.iter().any(|x| !x.is_finite()) {
            return invalid(format!("fact {}: empty or non-finite vector", id.0));
        }
        let tx = Unit::begin(&self.conn)?;
        let row: Option<(i64, String)> = tx
            .query_row(
                "SELECT seq, sensitivity FROM facts WHERE id = ?1",
                [&id.0],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((seq, sens)) = row else {
            return Err(StoreError::NotFound(format!("fact {}", id.0)));
        };
        if sens == "secret" {
            return invalid(format!("fact {}: secret facts are not embedded", id.0));
        }
        let dim = i64::try_from(v.len()).unwrap_or(i64::MAX);
        let other: Option<i64> = tx
            .query_row(
                "SELECT dim FROM fact_vectors WHERE model = ?1 AND dim != ?2 LIMIT 1",
                params![model, dim],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(d) = other {
            return invalid(format!(
                "model {model}: dimension {dim}, stored vectors have {d}"
            ));
        }
        tx.execute(
            "INSERT INTO fact_vectors (model, fact, dim, v, computed_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(model, fact) DO UPDATE SET dim = ?3, v = ?4, computed_at = ?5",
            params![model, seq, dim, encode_vector(v), computed_at],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Vectors of `model` of the facts that hold at (`valid_at`, `known_at`) and do not wait for
    /// the night's judge, by insertion order. Private facts only with `include_private`; secrets
    /// never.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable blob.
    pub fn vectors(
        &self,
        model: &str,
        valid_at: UnixTime,
        known_at: UnixTime,
        include_private: bool,
    ) -> Result<Vec<(FactId, Vec<f32>)>, StoreError> {
        self.vectors_for(model, valid_at, known_at, include_private, &Viewer::Owner)
    }

    /// [`Store::vectors`] made for `viewer`: for a person, only of the facts they see
    /// ([`Store::visible`]), filtered in the query.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable blob.
    pub fn vectors_for(
        &self,
        model: &str,
        valid_at: UnixTime,
        known_at: UnixTime,
        include_private: bool,
        viewer: &Viewer,
    ) -> Result<Vec<(FactId, Vec<f32>)>, StoreError> {
        let mut all = Vec::new();
        self.each_vector_for(
            model,
            (valid_at, known_at),
            include_private,
            viewer,
            &mut |id, v| {
                all.push((FactId(id.to_owned()), v.to_vec()));
                Ok(())
            },
        )?;
        Ok(all)
    }

    /// Hands `each` the vectors of [`Store::vectors_for`] at `times`, valid and known, one after the other, only
    /// the one it reads in memory.
    ///
    /// # Errors
    ///
    /// SQLite errors, an undecodable blob or the error of `each`.
    pub fn each_vector_for(
        &self,
        model: &str,
        times: (UnixTime, UnixTime),
        include_private: bool,
        viewer: &Viewer,
        each: &mut EachVector<'_>,
    ) -> Result<(), StoreError> {
        let over = Over::All {
            viewer,
            private: include_private,
        };
        self.each_vector_where(model, times, &over, each)
    }

    /// [`Store::vectors`] of the facts about `e` only, private ones and those waiting for the
    /// night's judge included.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable blob.
    pub fn vectors_of(
        &self,
        e: &EntityId,
        model: &str,
        valid_at: UnixTime,
        known_at: UnixTime,
    ) -> Result<Vec<(FactId, Vec<f32>)>, StoreError> {
        let mut all = Vec::new();
        self.each_vector_of(e, model, (valid_at, known_at), &mut |id, v| {
            all.push((FactId(id.to_owned()), v.to_vec()));
            Ok(())
        })?;
        Ok(all)
    }

    /// Hands `each` the vectors of [`Store::vectors_of`] at `times`, valid and known, one after the other, only the
    /// one it reads in memory.
    ///
    /// # Errors
    ///
    /// SQLite errors, an undecodable blob or the error of `each`.
    pub fn each_vector_of(
        &self,
        e: &EntityId,
        model: &str,
        times: (UnixTime, UnixTime),
        each: &mut EachVector<'_>,
    ) -> Result<(), StoreError> {
        self.each_vector_where(model, times, &Over::Entity(e), each)
    }

    fn each_vector_where(
        &self,
        model: &str,
        (valid_at, known_at): (UnixTime, UnixTime),
        over: &Over<'_>,
        each: &mut EachVector<'_>,
    ) -> Result<(), StoreError> {
        let (include_private, entity, view) = over.split(6);
        let sql = vectors_sql(entity.is_some(), &view.facts);
        let mut st = self.conn.prepare(&sql)?;
        let mut rows = st.query(params![
            valid_at,
            known_at,
            include_private,
            model,
            entity,
            view.param
        ])?;
        let mut v = Vec::new();
        while let Some(row) = rows.next()? {
            let id = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
            let blob = row.get_ref(1)?.as_blob().map_err(rusqlite::Error::from)?;
            if !decode_vector_into(blob, &mut v) {
                return Err(StoreError::Corrupt(format!("vector of fact {id}")));
            }
            each(id, &v)?;
        }
        Ok(())
    }

    /// The vector of the fact version `id` under `model`, `None` when it has none yet.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable blob.
    pub fn vector_of(&self, id: &FactId, model: &str) -> Result<Option<Vec<f32>>, StoreError> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT v.v FROM facts f JOIN fact_vectors v ON v.fact = f.seq
                 WHERE f.id = ?1 AND v.model = ?2 ORDER BY f.seq DESC LIMIT 1",
                params![id.0, model],
                |r| r.get(0),
            )
            .optional()?;
        blob.map(|b| {
            decode_vector(&b).ok_or_else(|| StoreError::Corrupt(format!("vector of fact {}", id.0)))
        })
        .transpose()
    }

    /// Non-secret facts without a vector of `model` and the text to embed for each, `"<entity
    /// name>: <fact text>"`: current versions first, then closed versions that held at some
    /// transaction time, each by fewest failed embeddings under `model`, then in insertion
    /// order. A passage that failed [`PASSAGE_TRIES`] times is left out.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn missing_vectors(&self, model: &str) -> Result<Vec<(FactId, String)>, StoreError> {
        self.missing(model, None, i64::MAX)
    }

    /// How much of the store lacks a vector of `model`, for `health`: the non-secret versions a
    /// search can reach (current, and closed ones that held at some transaction time) without
    /// one, skipped passages included, and of them the passages skipped after
    /// [`PASSAGE_TRIES`] failures under `model`.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn vector_gaps(&self, model: &str) -> Result<(u64, u64), StoreError> {
        let (missing, skipped): (i64, i64) = self.conn.query_row(
            "SELECT count(*), coalesce(sum(coalesce(p.failures, 0) >= ?2), 0)
             FROM facts f JOIN entities e ON e.id = f.entity
             LEFT JOIN passage_failures p ON p.model = ?1 AND p.fact = f.seq
             WHERE f.sensitivity != 'secret'
               AND (f.superseded_at IS NULL OR f.recorded_at < f.superseded_at)
               AND NOT EXISTS (SELECT 1 FROM fact_vectors v WHERE v.model = ?1 AND v.fact = f.seq)",
            params![model, PASSAGE_TRIES],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let count = |n: i64| u64::try_from(n).unwrap_or(0);
        Ok((count(missing), count(skipped)))
    }

    /// The first current version of [`Store::missing_vectors`], or with `closed` the first
    /// closed one.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn missing_vector(
        &self,
        model: &str,
        closed: bool,
    ) -> Result<Option<(FactId, String)>, StoreError> {
        Ok(self.missing(model, Some(closed), 1)?.pop())
    }

    /// [`Store::missing_vector`] without the facts of `skip`.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn missing_vector_skipping(
        &self,
        model: &str,
        closed: bool,
        skip: &HashSet<String>,
    ) -> Result<Option<(FactId, String)>, StoreError> {
        if skip.is_empty() {
            return self.missing_vector(model, closed);
        }
        let limit = i64::try_from(skip.len()).unwrap_or(i64::MAX - 1) + 1;
        Ok(self
            .missing(model, Some(closed), limit)?
            .into_iter()
            .find(|(fact, _)| !skip.contains(&fact.0)))
    }

    fn missing(
        &self,
        model: &str,
        closed: Option<bool>,
        limit: i64,
    ) -> Result<Vec<(FactId, String)>, StoreError> {
        let mut st = self.conn.prepare(
            "SELECT f.id, e.name || ': ' || f.text FROM facts f JOIN entities e ON e.id = f.entity
             LEFT JOIN passage_failures p ON p.model = ?1 AND p.fact = f.seq
             WHERE f.sensitivity != 'secret'
               AND (f.superseded_at IS NULL OR f.recorded_at < f.superseded_at)
               AND (?3 IS NULL OR (f.superseded_at IS NOT NULL) = ?3)
               AND NOT EXISTS (SELECT 1 FROM fact_vectors v WHERE v.model = ?1 AND v.fact = f.seq)
               AND coalesce(p.failures, 0) < ?4
             ORDER BY f.superseded_at IS NOT NULL, coalesce(p.failures, 0), f.seq LIMIT ?2",
        )?;
        let rows = st.query_map(params![model, limit, closed, PASSAGE_TRIES], |r| {
            Ok((FactId(r.get(0)?), r.get(1)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Counts a failed embedding of the passage of `id` under `model`; true when this failure
    /// is its [`PASSAGE_TRIES`]th and the passage is skipped from now on.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown fact; SQLite errors.
    pub fn passage_failed(&mut self, id: &FactId, model: &str) -> Result<bool, StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let failures: Option<i64> = tx
            .query_row(
                "INSERT INTO passage_failures (model, fact, failures)
                 SELECT ?1, seq, 1 FROM facts WHERE id = ?2
                 ON CONFLICT(model, fact) DO UPDATE SET failures = failures + 1
                 RETURNING failures",
                params![model, id.0],
                |r| r.get(0),
            )
            .optional()?;
        let Some(failures) = failures else {
            return Err(StoreError::NotFound(format!("fact {}", id.0)));
        };
        tx.commit()?;
        Ok(failures == PASSAGE_TRIES)
    }

    /// Deletes the vectors and the failed embeddings of every model but `model`; returns how
    /// many vectors went.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn drop_other_vectors(&mut self, model: &str) -> Result<usize, StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let n = tx.execute("DELETE FROM fact_vectors WHERE model != ?1", [model])?;
        tx.execute("DELETE FROM passage_failures WHERE model != ?1", [model])?;
        tx.commit()?;
        Ok(n)
    }

    /// The `seq` of every version with a vector of `model` that is current or closed after
    /// `now` and does not wait for the night's judge, ascending: the rows of the resident matrix
    /// ([`crate::matrix`]).
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn resident_keys(&self, model: &str, now: UnixTime) -> Result<Vec<i64>, StoreError> {
        let mut st = self.conn.prepare(&format!(
            "SELECT v.fact FROM fact_vectors v JOIN facts f ON f.seq = v.fact
             WHERE v.model = ?1 AND f.sensitivity != 'secret'
               AND (f.superseded_at IS NULL OR f.superseded_at > ?2) AND {JUDGED}
             ORDER BY v.fact"
        ))?;
        let rows = st.query_map(params![model, now], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The vectors of `model` of [`Store::resident_keys`] at `now`, or with `seq` only that
    /// version's, with the times and the visibility a search filters them by.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable blob.
    pub fn resident_vectors(
        &self,
        model: &str,
        now: UnixTime,
        seq: Option<i64>,
    ) -> Result<Vec<ResidentVector>, StoreError> {
        let mut st = self.conn.prepare(&format!(
            "SELECT f.seq, f.id, f.valid_from, f.valid_to, f.recorded_at, f.superseded_at,
                    f.expires_at, f.sensitivity = 'private', v.v
             FROM fact_vectors v JOIN facts f ON f.seq = v.fact
             WHERE v.model = ?1 AND f.sensitivity != 'secret'
               AND (f.superseded_at IS NULL OR f.superseded_at > ?2)
               AND (?3 IS NULL OR v.fact = ?3) AND {JUDGED}
             ORDER BY v.fact"
        ))?;
        let rows = st.query_map(params![model, now, seq], |r| {
            Ok((
                ResidentVector {
                    seq: r.get(0)?,
                    fact: FactId(r.get(1)?),
                    times: Times {
                        valid_from: r.get(2)?,
                        valid_to: r.get(3)?,
                        recorded_at: r.get(4)?,
                        superseded_at: r.get(5)?,
                        expires_at: r.get(6)?,
                    },
                    private: r.get(7)?,
                    vector: Vec::new(),
                },
                r.get::<_, Vec<u8>>(8)?,
            ))
        })?;
        rows.map(|r| {
            let (mut row, blob): (ResidentVector, Vec<u8>) = r?;
            row.vector = decode_vector(&blob)
                .ok_or_else(|| StoreError::Corrupt(format!("vector of fact {}", row.fact.0)))?;
            Ok(row)
        })
        .collect()
    }

    /// A value that differs after every commit to the store since the last call, by this
    /// connection or another one.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn revision(&self) -> Result<(i64, u64), StoreError> {
        let others: i64 = self
            .conn
            .query_row("PRAGMA data_version", [], |r| r.get(0))?;
        Ok((others, self.conn.total_changes()))
    }

    /// The last content checks of the model file on record (ADR-0087 open question 15).
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn model_checks(&self) -> Result<ModelChecks, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT passed_at, digest, failed_at, failure FROM model_checks WHERE id = 1",
                [],
                |r| {
                    Ok(ModelChecks {
                        passed: match (r.get(0)?, r.get(1)?) {
                            (Some(at), Some(digest)) => Some((at, digest)),
                            _ => None,
                        },
                        failed: match (r.get(2)?, r.get(3)?) {
                            (Some(at), Some(failure)) => Some((at, failure)),
                            _ => None,
                        },
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    /// Records a check that began at `at` and found the model file sound with its content
    /// `digest`; it clears a failed check on record.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn model_check_passed(&mut self, digest: &str, at: UnixTime) -> Result<(), StoreError> {
        let tx = Unit::begin(&self.conn)?;
        tx.execute(
            "INSERT INTO model_checks (id, passed_at, digest, failed_at, failure)
             VALUES (1, ?1, ?2, NULL, NULL)
             ON CONFLICT(id) DO UPDATE SET passed_at = ?1, digest = ?2, failed_at = NULL,
                                           failure = NULL",
            params![at, digest],
        )?;
        tx.commit()
    }

    /// In one unit of work: records a check that began at `at` and found the model file
    /// corrupted for `failure`, and deletes every vector computed at or after the start of the
    /// last passed check, or every vector computed since they carry a time (`computed_at` above
    /// 0) when none passed. Their facts are without a vector again and are embedded again once
    /// a sound model is back; the vectors computed before stay. Returns how many went.
    ///
    /// The hints computed from those vectors go with them (`withdraw_reconciled`): the facts
    /// that wait for the judge with dense hints computed since that start wait for their hints
    /// again (ADR-0087 section 8 as ADR-0096 section 6 amends it).
    ///
    /// # Errors
    ///
    /// SQLite errors; nothing is written then.
    pub fn model_check_failed(&mut self, failure: &str, at: UnixTime) -> Result<usize, StoreError> {
        let tx = Unit::begin(&self.conn)?;
        let since: Option<UnixTime> = tx
            .query_row("SELECT passed_at FROM model_checks WHERE id = 1", [], |r| {
                r.get(0)
            })
            .optional()?
            .flatten();
        let since = since.unwrap_or(1).max(1);
        withdraw_reconciled(&tx, since)?;
        let n = tx.execute("DELETE FROM fact_vectors WHERE computed_at >= ?1", [since])?;
        tx.execute(
            "INSERT INTO model_checks (id, failed_at, failure) VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET failed_at = ?1, failure = ?2",
            params![at, failure],
        )?;
        tx.commit()?;
        Ok(n)
    }
}

/// The hints computed from the vectors at or after `since`, which a failed check of the model
/// file is about to drop, undone (review E13r, finding 2; ADR-0096 section 6): every fact
/// waiting for the judge with dense hints computed since goes back to waiting for its hints,
/// which are computed again from sound vectors. Judged facts stay judged: the judge read texts.
fn withdraw_reconciled(c: &Connection, since: UnixTime) -> Result<(), StoreError> {
    c.execute(
        "UPDATE reconcile_queue SET state = 'waiting'
         WHERE state = 'hinted' AND fact IN (SELECT fact FROM reconcile_hint
             WHERE basis = 'dense' AND computed_at >= ?1)",
        [since],
    )?;
    c.execute(
        "DELETE FROM reconcile_hint
         WHERE fact IN (SELECT fact FROM reconcile_queue WHERE state = 'waiting')",
        [],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(store: &Store, sql: &str, entity: Option<&str>) -> Vec<String> {
        store
            .conn()
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap()
            .query_map(params![0, 0, true, "m", entity, None::<&str>], |r| {
                r.get::<_, String>(3)
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn vectors_of_one_entity_reads_by_the_entity_index() {
        let store = Store::open_in_memory().unwrap();
        let entity = EntityId("e".into());
        let over = Over::Entity(&entity);
        let (_, id, every) = over.split(6);
        let one = plan(&store, &vectors_sql(true, &every.facts), id);
        assert!(
            one.iter().any(|d| d.contains("facts_entity")),
            "a scan of every vector of the model: {one:?}"
        );
        let over = Over::All {
            viewer: &Viewer::Owner,
            private: true,
        };
        let (_, id, owner) = over.split(6);
        let all = plan(&store, &vectors_sql(false, &owner.facts), id);
        assert!(!all.iter().any(|d| d.contains("facts_entity")), "{all:?}");
    }
}
