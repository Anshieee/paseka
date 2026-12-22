//! The FTS5 index over facts and seedbed records: what a row holds and the query.

use rusqlite::{Connection, params};

use super::rows::{
    HOLDS, SEED_COLS, SEED_HOLDS, SEED_KEPT, SEED_PROCESSED, SEED_STANDS, SEED_VISIBLE, SEED_WAITS,
    VISIBLE, query_seeds,
};
use super::seedbed::{Indexed, day_record, document_record};
use super::visibility::Over;
use super::{Store, StoreError};
use crate::model::{EntityId, FactId, UnixTime, Viewer};
use crate::wire::c7;
use crate::{morph, translit};

/// bm25 weights of the `fact_fts` columns text, names, stems and translit, set on the synthetic
/// eval.
const COLUMN_WEIGHTS: &str = "1.0, 1.0, 0.75, 0.25";

impl Store {
    /// FTS5 search over fact text and the entity's name and aliases, and over seedbed records,
    /// as written, as Russian stems and transliterated: the best `k` facts and records that hold
    /// at (`valid_at`, `known_at`), best first, score = -bm25 (higher is better). A fact waiting
    /// for the night's judge is left out. A record holds from its writing until its processing,
    /// or while a fact its processing wrote or repeated waits for the judge unless its evidence is
    /// a history item, within its valid interval and before its expiry; a record from a curated
    /// document processed by `known_at` holds as a passage at any `valid_at`. A forgotten record is
    /// left out. Private ones only with `include_private`; secrets never.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn lexical(
        &self,
        q: &str,
        k: usize,
        valid_at: UnixTime,
        known_at: UnixTime,
        include_private: bool,
    ) -> Result<Vec<(Indexed, f32)>, StoreError> {
        self.lexical_for(q, k, valid_at, known_at, include_private, &Viewer::Owner)
    }

    /// [`Store::lexical`] made for `viewer`: for a person, only the facts they see
    /// ([`Store::visible`]) and no seedbed record, filtered in the query before the best `k`.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn lexical_for(
        &self,
        q: &str,
        k: usize,
        valid_at: UnixTime,
        known_at: UnixTime,
        include_private: bool,
        viewer: &Viewer,
    ) -> Result<Vec<(Indexed, f32)>, StoreError> {
        let over = Over::All {
            viewer,
            private: include_private,
        };
        self.lexical_where(q, k, valid_at, known_at, &over)
    }

    /// [`Store::lexical`] over the facts about `e` only, private ones and those waiting for the
    /// night's judge included; no records.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn lexical_of(
        &self,
        e: &EntityId,
        q: &str,
        k: usize,
        valid_at: UnixTime,
        known_at: UnixTime,
    ) -> Result<Vec<(FactId, f32)>, StoreError> {
        let hits = self.lexical_where(q, k, valid_at, known_at, &Over::Entity(e))?;
        hits.into_iter()
            .map(|(hit, score)| match hit {
                Indexed::Fact(id) => Ok((id, score)),
                Indexed::Seed(seq) => Err(StoreError::Corrupt(format!(
                    "record {seq} in a search of entity {}",
                    e.0
                ))),
            })
            .collect()
    }

    fn lexical_where(
        &self,
        q: &str,
        k: usize,
        valid_at: UnixTime,
        known_at: UnixTime,
        over: &Over<'_>,
    ) -> Result<Vec<(Indexed, f32)>, StoreError> {
        let Some(expr) = match_expression(q) else {
            return Ok(Vec::new());
        };
        let k = i64::try_from(k).unwrap_or(i64::MAX);
        let (include_private, entity, view) = over.split(7);
        let sql = format!(
            "SELECT f.id, s.seq, bm25(fact_fts, {COLUMN_WEIGHTS}) AS rank FROM fact_fts
             LEFT JOIN facts f ON f.seq = fact_fts.rowid
             LEFT JOIN seedbed s ON s.seq = -fact_fts.rowid
             WHERE fact_fts MATCH ?4
               AND ((f.seq IS NOT NULL AND {HOLDS} AND {VISIBLE} AND (?6 IS NULL OR f.entity = ?6)
                     AND {facts})
                 OR (?6 IS NULL AND {owner} AND s.seq IS NOT NULL AND {SEED_VISIBLE}
                     AND {SEED_KEPT} AND ({SEED_HOLDS} OR ({SEED_PROCESSED} AND {document})
                       OR ({SEED_STANDS} AND {day} AND {SEED_WAITS}))))
             ORDER BY rank, fact_fts.rowid LIMIT ?5",
            facts = view.facts,
            owner = view.owner,
            document = document_record(),
            day = day_record(),
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(
            params![
                valid_at,
                known_at,
                include_private,
                expr,
                k,
                entity,
                view.param
            ],
            |r| {
                #[allow(clippy::cast_possible_truncation)]
                let score = -r.get::<_, f64>(2)? as f32;
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    score,
                ))
            },
        )?;
        rows.map(|r| match r? {
            (Some(id), None, score) => Ok((Indexed::Fact(FactId(id)), score)),
            (None, Some(seq), score) => Ok((Indexed::Seed(seq), score)),
            _ => Err(StoreError::Corrupt(
                "an index row of both a fact and a record".into(),
            )),
        })
        .collect()
    }
}

/// Name and aliases of an entity as one FTS column value.
pub(super) fn entity_names(c: &Connection, e: &EntityId) -> Result<String, StoreError> {
    Ok(c.query_row(
        "SELECT e.name || coalesce(' ' || (SELECT group_concat(alias, ' ')
             FROM (SELECT alias FROM entity_aliases WHERE entity = e.id ORDER BY ord)), '')
         FROM entities e WHERE e.id = ?1",
        [&e.0],
        |r| r.get(0),
    )?)
}

/// Rewrites the index rows of the facts about `e` and of the records resolved to it that
/// `reindex_seeds` rewrites with its current name and aliases.
pub(super) fn reindex_entity(tx: &Connection, e: &EntityId) -> Result<(), StoreError> {
    let names = entity_names(tx, e)?;
    let rows: Vec<(i64, String)> = tx
        .prepare("SELECT seq, text FROM facts WHERE entity = ?1 AND sensitivity != 'secret'")?
        .query_map([&e.0], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (seq, text) in rows {
        tx.execute("DELETE FROM fact_fts WHERE rowid = ?1", [seq])?;
        index_row(tx, seq, &text, &names)?;
    }
    reindex_seeds(tx, e, e)
}

/// Rewrites the index rows of the non-secret records resolved to `of`, unprocessed, with a fact
/// waiting for the night's judge or from a curated document, with the names of `named_by`. Other
/// processed records keep theirs: they answer only requests before their processing.
pub(super) fn reindex_seeds(
    tx: &Connection,
    of: &EntityId,
    named_by: &EntityId,
) -> Result<(), StoreError> {
    let sql = format!(
        "SELECT {SEED_COLS} FROM seedbed s
         WHERE (s.processed_at IS NULL OR {document} OR {SEED_WAITS}) AND s.entity = ?1
           AND s.sensitivity != 'secret'",
        document = document_record(),
    );
    for r in query_seeds(tx, &sql, [&of.0])? {
        tx.execute("DELETE FROM fact_fts WHERE rowid = ?1", [-r.seq])?;
        index_seed(tx, r.seq, &r.candidate, Some(named_by))?;
    }
    Ok(())
}

/// Writes the `fact_fts` row `-seq` of a record: its text, and as names the entity name as
/// written and the resolved entity's name and aliases.
pub(super) fn index_seed(
    tx: &Connection,
    seq: i64,
    c: &c7::ProposeRequest,
    entity: Option<&EntityId>,
) -> Result<(), StoreError> {
    let resolved = entity.map(|e| entity_names(tx, e)).transpose()?;
    let names: Vec<&str> = c
        .entity
        .iter()
        .chain(&resolved)
        .map(String::as_str)
        .collect();
    index_row(tx, -seq, &c.fact, &names.join(" "))
}

/// Writes the `fact_fts` row `rowid` from a text and its names: both as written, the stems of
/// their Russian tokens and the transliteration of all their tokens.
pub(super) fn index_row(
    tx: &Connection,
    rowid: i64,
    text: &str,
    names: &str,
) -> Result<(), StoreError> {
    let stems: Vec<String> = translit::tokens(text)
        .iter()
        .chain(&translit::tokens(names))
        .filter(|t| morph::is_russian(t))
        .map(|t| morph::stem(t))
        .collect();
    let spelled = format!("{} {}", translit::key(text), translit::key(names));
    tx.execute(
        "INSERT INTO fact_fts (rowid, text, names, stems, translit) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            rowid,
            fold(text),
            fold(names),
            stems.join(" "),
            spelled.trim()
        ],
    )?;
    Ok(())
}

/// Text as indexed: `ё` becomes `е`, which `unicode61` does not fold.
fn fold(s: &str) -> String {
    s.replace('ё', "е").replace('Ё', "Е")
}

/// Most distinct terms of a lexical query; the rest is ignored. A question has a few dozen
/// words at most, and every term is one more posting list to merge.
const MAX_QUERY_TERMS: usize = 64;

/// FTS5 expression for a free-text query: the first [`MAX_QUERY_TERMS`] distinct tokens
/// ([`translit::tokens`]) against text and names, the stems of the Russian ones against stems
/// and their transliterations against translit, every term a quoted prefix term, all joined by
/// OR; `None` without tokens.
fn match_expression(q: &str) -> Option<String> {
    let mut raw: Vec<String> = Vec::new();
    for t in translit::tokens(q) {
        let t = fold(&t);
        if !raw.contains(&t) {
            raw.push(t);
            if raw.len() == MAX_QUERY_TERMS {
                break;
            }
        }
    }
    let stems = raw
        .iter()
        .filter(|t| morph::is_russian(t))
        .map(|t| morph::stem(t));
    let spelled = raw.iter().map(|t| translit::translit(t));
    let clauses: Vec<String> = [
        ("{text names}", any_of(raw.iter().cloned())),
        ("stems", any_of(stems)),
        ("translit", any_of(spelled)),
    ]
    .into_iter()
    .filter_map(|(cols, terms)| Some(format!("{cols} : ({})", terms?)))
    .collect();
    (!clauses.is_empty()).then(|| clauses.join(" OR "))
}

/// The distinct non-empty `terms` as quoted prefix terms joined by OR; `None` without one.
fn any_of(terms: impl Iterator<Item = String>) -> Option<String> {
    let mut seen: Vec<String> = Vec::new();
    for t in terms.filter(|t| !t.is_empty()) {
        if !seen.contains(&t) {
            seen.push(t);
        }
    }
    let quoted: Vec<String> = seen.iter().map(|t| format!("\"{t}\"*")).collect();
    (!quoted.is_empty()).then(|| quoted.join(" OR "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_expression_quotes_prefix_terms_per_column() {
        assert_eq!(
            match_expression("Где живёт Anna? anna \"x\"").as_deref(),
            Some(
                "{text names} : (\"где\"* OR \"живет\"* OR \"anna\"* OR \"x\"*) \
                 OR stems : (\"где\"* OR \"живет\"*) \
                 OR translit : (\"gde\"* OR \"zivet\"* OR \"anna\"* OR \"x\"*)"
            )
        );
        assert_eq!(
            match_expression("стоматологи ъ").as_deref(),
            Some(
                "{text names} : (\"стоматологи\"* OR \"ъ\"*) OR stems : (\"стоматолог\"* OR \"ъ\"*) \
                 OR translit : (\"stomatologi\"*)"
            )
        );
        assert_eq!(match_expression(" ?! "), None);
        let long = (0..1000)
            .map(|i| format!("w{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let e = match_expression(&long).unwrap();
        assert_eq!(e.matches("\"*").count(), 2 * MAX_QUERY_TERMS);
    }
}
