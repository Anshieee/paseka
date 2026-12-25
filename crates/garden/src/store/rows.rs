//! Rows of facts and of the seedbed: their columns, the SQL of when one holds and of which are
//! private, and the decoding.

use rusqlite::{Connection, OptionalExtension, Row};

use super::StoreError;
use super::seedbed::{ForgetQueued, SeedRecord};
use crate::model::{
    EntityId, Fact, FactId, Provenance, Sensitivity, SourceKind, TtlKind, UnixTime,
};
use crate::wire::c7;

pub(super) const FACT_COLS: &str = "f.id, f.entity, f.text, f.domain, f.attribute, f.ttl_kind, \
    f.valid_from, f.valid_to, f.recorded_at, f.superseded_at, f.source_kind, f.source_ref, \
    f.observed_at, f.expires_at, f.sensitivity, f.vault_ref, f.superseded_by, f.quote, \
    f.proof_count, f.confidence";

/// The part of `holds!` without the end of the transaction axis: valid at `?1`, written by `?2`
/// and not expired then.
#[rustfmt::skip]
macro_rules! stands {
    ($a:literal, $recorded:literal) => {
        concat!(
            $a, ".valid_from <= ?1 AND (", $a, ".valid_to IS NULL OR ?1 < ", $a, ".valid_to)",
            " AND ", $a, ".", $recorded, " <= ?2",
            " AND (", $a, ".expires_at IS NULL OR ?2 < ", $a, ".expires_at)"
        )
    };
}

/// SQL form of [`Times::holds`] over alias `$a`, whose transaction axis runs from `$recorded` to
/// `$superseded`, with `?1` = `valid_at` and `?2` = `known_at`.
#[rustfmt::skip]
macro_rules! holds {
    ($a:literal, $recorded:literal, $superseded:literal) => {
        concat!(
            stands!($a, $recorded),
            " AND (", $a, ".", $superseded, " IS NULL OR ?2 < ", $a, ".", $superseded, ")"
        )
    };
}

/// SQL over the seedbed record alias `s`: a fact its processing wrote, or answered as a
/// duplicate, waits for the night's judge, itself or as the copy an entity merge or its undo
/// moved (`moved` follows them back, as `edge::PROOFS` does). The edge names a fact `f<id>` after
/// its proposal row, so the short queue leads to that row by its key and to the duplicates by
/// their index; `edge_proposal` has none on `seed`. `CROSS JOIN` keeps that order.
macro_rules! seed_waits {
    () => {
        "(s.processed_at IS NOT NULL AND s.seq IN (
            WITH RECURSIVE moved(id, entity) AS (
                SELECT f.id, f.entity FROM reconcile_queue q
                CROSS JOIN facts f ON f.id = q.fact
                WHERE f.superseded_at IS NULL
                UNION
                SELECT f.id, f.entity FROM moved m
                CROSS JOIN facts f ON f.superseded_by = m.id AND f.entity <> m.entity
            )
            SELECT p.seed FROM moved m
            CROSS JOIN edge_proposal p ON p.id = CAST(substr(m.id, 2) AS INTEGER)
            WHERE p.status = 'accepted' AND p.fact_id = m.id AND p.seed IS NOT NULL
            UNION ALL
            SELECT p.seed FROM moved m
            CROSS JOIN edge_proposal p ON p.fact_id = m.id
            WHERE p.status = 'duplicate' AND p.seed IS NOT NULL))"
    };
}

/// Visibility filter over alias `$a` with `?3` = `include_private`; secrets never pass.
#[rustfmt::skip]
macro_rules! visible {
    ($a:literal) => {
        concat!("(", $a, ".sensitivity = 'public' OR (?3 AND ", $a, ".sensitivity = 'private'))")
    };
}

/// [`Fact::holds`] over alias `f`.
pub(crate) const HOLDS: &str = holds!("f", "recorded_at", "superseded_at");

/// A fact over alias `f` that does not wait for the night's judge (ADR-0096 section 1). Every
/// reader of facts adds it to its query; the edge, the hints, the judge, `forget`, merges and
/// expiry do not, since they work on the waiting facts too.
pub(crate) const JUDGED: &str = "NOT EXISTS (SELECT 1 FROM reconcile_queue q WHERE q.fact = f.id)";

/// A seedbed record over alias `s` holds from its writing to its processing.
pub(super) const SEED_HOLDS: &str = holds!("s", "written_at", "processed_at");

/// [`SEED_HOLDS`] whether or not the record was processed.
pub(super) const SEED_STANDS: &str = stands!("s", "written_at");

/// A processed seedbed record over alias `s` whose fact, written or repeated by it, waits for the
/// night's judge.
pub(super) const SEED_WAITS: &str = seed_waits!();

pub(super) const VISIBLE: &str = visible!("f");

pub(super) const SEED_VISIBLE: &str = visible!("s");

/// A seedbed record over alias `s` that no live mark forgets.
pub(super) const SEED_KEPT: &str =
    "NOT EXISTS (SELECT 1 FROM seed_marks m WHERE m.seed = s.seq AND m.lifted_at IS NULL)";

/// A seedbed record over alias `s` the night processed at or before `?2` = `known_at`.
pub(super) const SEED_PROCESSED: &str = "s.processed_at <= ?2";

pub(super) const SEED_COLS: &str = concat!(
    "s.seq, s.candidate, s.entity, s.conflicts_with, s.sensitivity, s.written_at, s.valid_from, \
     s.valid_to, s.expires_at, s.processed_at, s.outcome, ",
    seed_waits!()
);

pub(super) fn exists(c: &Connection, sql: &str, key: &str) -> Result<bool, StoreError> {
    Ok(c.query_row(sql, [key], |_| Ok(())).optional()?.is_some())
}

pub(super) fn encode_vector(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub(super) fn decode_vector(b: &[u8]) -> Option<Vec<f32>> {
    let mut v = Vec::with_capacity(b.len() / 4);
    decode_vector_into(b, &mut v).then_some(v)
}

/// Makes `v` the vector stored as `b`; false when `b` is none.
pub(super) fn decode_vector_into(b: &[u8], v: &mut Vec<f32>) -> bool {
    v.clear();
    let (values, rest) = b.as_chunks::<4>();
    v.extend(values.iter().map(|c| f32::from_le_bytes(*c)));
    rest.is_empty()
}

pub(super) fn source_kind_str(k: SourceKind) -> &'static str {
    match k {
        SourceKind::Owner => "owner",
        SourceKind::Raw => "raw",
        SourceKind::Internet => "internet",
        SourceKind::Agent => "agent",
    }
}

fn parse_source_kind(s: &str) -> Option<SourceKind> {
    [
        SourceKind::Owner,
        SourceKind::Raw,
        SourceKind::Internet,
        SourceKind::Agent,
    ]
    .into_iter()
    .find(|k| source_kind_str(*k) == s)
}

pub(super) fn query_facts(
    c: &Connection,
    sql: &str,
    p: impl rusqlite::Params,
) -> Result<Vec<Fact>, StoreError> {
    let mut st = c.prepare(sql)?;
    let rows = st.query_map(p, raw_fact)?;
    rows.map(|r| decode_fact(r?)).collect()
}

pub(super) fn load_fact(c: &Connection, id: &FactId) -> Result<Option<Fact>, StoreError> {
    let sql = format!("SELECT {FACT_COLS} FROM facts f WHERE f.id = ?1");
    Ok(query_facts(c, &sql, [&id.0])?.into_iter().next())
}

/// Columns of one seedbed row before decoding of its JSON and its sensitivity.
struct RawSeed {
    seq: i64,
    candidate: String,
    entity: Option<String>,
    conflicts_with: Option<String>,
    sens: String,
    written_at: UnixTime,
    valid_from: UnixTime,
    valid_to: Option<UnixTime>,
    expires_at: Option<UnixTime>,
    processed_at: Option<UnixTime>,
    outcome: Option<String>,
    waits: bool,
}

/// The rows of `forget_queue` that `tail`, the query's clauses after `FROM`, selects.
pub(super) fn query_queue(
    c: &Connection,
    tail: &str,
    args: impl rusqlite::Params,
) -> Result<Vec<ForgetQueued>, StoreError> {
    let mut st = c.prepare(&format!(
        "SELECT id, fact_id, ref, marked_at, reason, queued_at, taken_at
         FROM forget_queue {tail}"
    ))?;
    let rows = st.query_map(args, |r| {
        Ok(ForgetQueued {
            id: r.get(0)?,
            fact: FactId(r.get(1)?),
            r#ref: r.get(2)?,
            marked_at: r.get(3)?,
            reason: r.get(4)?,
            queued_at: r.get(5)?,
            taken_at: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Records of `sql`, which selects [`SEED_COLS`].
pub(super) fn query_seeds(
    c: &Connection,
    sql: &str,
    p: impl rusqlite::Params,
) -> Result<Vec<SeedRecord>, StoreError> {
    let mut st = c.prepare(sql)?;
    let rows = st.query_map(p, |r| {
        Ok(RawSeed {
            seq: r.get(0)?,
            candidate: r.get(1)?,
            entity: r.get(2)?,
            conflicts_with: r.get(3)?,
            sens: r.get(4)?,
            written_at: r.get(5)?,
            valid_from: r.get(6)?,
            valid_to: r.get(7)?,
            expires_at: r.get(8)?,
            processed_at: r.get(9)?,
            outcome: r.get(10)?,
            waits: r.get(11)?,
        })
    })?;
    rows.map(|r| decode_seed(r?)).collect()
}

fn decode_seed(raw: RawSeed) -> Result<SeedRecord, StoreError> {
    let bad = |what: &str| StoreError::Corrupt(format!("record {}: {what}", raw.seq));
    let candidate: c7::ProposeRequest =
        serde_json::from_slice(raw.candidate.as_bytes()).map_err(|_| bad("candidate"))?;
    let sensitivity = match (raw.sens.as_str(), &candidate.secret_ref) {
        ("public", None) => Sensitivity::Public,
        ("private", None) => Sensitivity::Private,
        ("secret", Some(r)) => Sensitivity::Secret {
            vault_ref: r.clone(),
        },
        _ => return Err(bad("sensitivity")),
    };
    let processed = match (raw.processed_at, raw.outcome) {
        (None, None) => None,
        (Some(at), Some(o)) => Some((
            at,
            serde_json::from_slice(o.as_bytes()).map_err(|_| bad("outcome"))?,
        )),
        _ => return Err(bad("processing")),
    };
    Ok(SeedRecord {
        seq: raw.seq,
        candidate,
        entity: raw.entity.map(EntityId),
        conflicts_with: raw.conflicts_with.map(FactId),
        sensitivity,
        written_at: raw.written_at,
        valid_from: raw.valid_from,
        valid_to: raw.valid_to,
        expires_at: raw.expires_at,
        processed,
        waits: raw.waits,
    })
}

/// Columns of one fact row before decoding of the text-coded enums.
struct RawFact {
    f: Fact,
    ttl: String,
    source: String,
    sens: String,
    vault: Option<String>,
}

fn raw_fact(r: &Row<'_>) -> rusqlite::Result<RawFact> {
    Ok(RawFact {
        f: Fact {
            id: FactId(r.get(0)?),
            entity: EntityId(r.get(1)?),
            text: r.get(2)?,
            domain: r.get(3)?,
            attribute: r.get(4)?,
            ttl: TtlKind::General,
            valid_from: r.get(6)?,
            valid_to: r.get(7)?,
            recorded_at: r.get(8)?,
            superseded_at: r.get(9)?,
            superseded_by: r.get::<_, Option<String>>(16)?.map(FactId),
            provenance: Provenance {
                kind: SourceKind::Owner,
                source_ref: r.get(11)?,
                observed_at: r.get(12)?,
                quote: r.get(17)?,
                proof_count: r.get(18)?,
            },
            expires_at: r.get(13)?,
            sensitivity: Sensitivity::Public,
            #[allow(clippy::cast_possible_truncation)]
            confidence: r.get::<_, f64>(19)? as f32,
        },
        ttl: r.get(5)?,
        source: r.get(10)?,
        sens: r.get(14)?,
        vault: r.get(15)?,
    })
}

fn decode_fact(raw: RawFact) -> Result<Fact, StoreError> {
    let RawFact {
        mut f,
        ttl,
        source,
        sens,
        vault,
    } = raw;
    let bad = |what: &str| StoreError::Corrupt(format!("fact {}: {what}", f.id.0));
    f.ttl = TtlKind::parse(&ttl).ok_or_else(|| bad("ttl kind"))?;
    f.provenance.kind = parse_source_kind(&source).ok_or_else(|| bad("source kind"))?;
    f.sensitivity = match (sens.as_str(), vault) {
        ("public", None) => Sensitivity::Public,
        ("private", None) => Sensitivity::Private,
        ("secret", Some(vault_ref)) => Sensitivity::Secret { vault_ref },
        _ => return Err(bad("sensitivity")),
    };
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_blob_round_trip() {
        let v = [1.0_f32, -0.5, 3.25];
        assert_eq!(decode_vector(&encode_vector(&v)).as_deref(), Some(&v[..]));
        assert_eq!(decode_vector(&[0, 1, 2]), None);
    }
}
