//! SQLite storage of the garden: domains, entities with aliases, fact versions on two time
//! axes, an FTS5 index and embedding vectors (ADR-0044), and the tables of the places bed that
//! [`crate::places`] writes (ADR-0080).
//!
//! Rows of `facts` are append-only; the only in-place change is closing a version
//! (`superseded_at`, `superseded_by`). A new version of a single-valued attribute supersedes the
//! overlapping current versions and writes closed copies of the parts of their validity it does
//! not cover; a backfilled one ends where a later current version starts. A copy already
//! history when written (`valid_to` at or before `recorded_at`) has no `expires_at`; a slice
//! still valid then keeps the original's. Secret facts never enter the FTS index or the vector
//! table; they are reached only through their entity ([`Store::find_entities`] then
//! [`Store::facts_of`]).
//!
//! The seedbed holds the day's unprocessed candidates as records (ADR-0055 section 1): rows of
//! `seedbed`, never deleted, whose only change is setting `processed_at` and `outcome` once. A
//! non-secret record is the row `-seq` of `fact_fts`, so one lexical query ranks records among
//! facts; a record never gets a vector. After its processing a record from a curated document
//! stays in that query as a passage (`document_record`). A record is forgotten while one of its
//! rows of `seed_marks` is not lifted, and the marks are never deleted; the facts a forgotten
//! ref reaches wait in `forget_queue` until the night closes them with no new version and marks
//! the row taken (ADR-0051 section 5).
//!
//! Each entity merge is a row of `merge_journal` that [`Store::unmerge`] reverses, and every
//! verdict on a pair of entities a row of `merge_verdicts`. Each decision of the owner is also a
//! row of the append-only `decision_journal` ([`crate::decisions`]).

use std::collections::HashSet;
use std::fmt;
use std::ops::Deref;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, Row, TransactionBehavior, params,
};
use serde_json::{Value, json};

use crate::decisions::{DecisionKind, forget_payload, merge_payload, owner_asked, record};
use crate::edge::{secs, seed_ref, ttl_kind};
use crate::model::{
    Attrs, Domain, Entity, EntityId, EntityKind, Fact, FactId, GrantTarget, Hardness, ModelError,
    PlaceAttrs, Polarity, Posted, PreferenceAttrs, Provenance, Sensitivity, Source, SourceKind,
    Space, Times, Ttl, TtlKind, TtlTable, UnixTime, Viewer, VisitAttrs, WikidataQid,
};
use crate::wire::c7;
use crate::{morph, translit};

/// Page cache of 128 KiB, no memory map and temporary tables on disk for every file
/// connection: the daemon keeps three of them, its writer and two readers, inside the 4 MiB peak
/// RSS of ADR-0047 section 7.
const MEMORY_BOUND: &str =
    "PRAGMA cache_size = -128; PRAGMA mmap_size = 0; PRAGMA temp_store = FILE;";

/// `PRAGMA user_version` of the schema this code creates and reads: `SCHEMA`, `SCHEMA_18`,
/// `SCHEMA_19`, `SCHEMA_20`, then `SCHEMA_21`. A store of [`ALPHA9_VERSION`],
/// `MERGE_JOURNAL_VERSION`, `SOURCES_VERSION` or `JOURNAL_VERSION` is upgraded to it at open; an
/// older one is refused.
pub const SCHEMA_VERSION: i64 = 21;

/// `PRAGMA user_version` of the stores v0.1.0-alpha.9 writes, whose schema is `SCHEMA`.
pub const ALPHA9_VERSION: i64 = 17;

/// `PRAGMA user_version` of the stores whose schema is `SCHEMA` and `SCHEMA_18`, which added the
/// merge journal.
const MERGE_JOURNAL_VERSION: i64 = 18;

/// `PRAGMA user_version` of the stores whose schema ends with `SCHEMA_19`, which added the
/// sources, memberships and grants.
const SOURCES_VERSION: i64 = 19;

/// `PRAGMA user_version` of the stores whose schema ends with `SCHEMA_20`, which added the
/// decision journal.
const JOURNAL_VERSION: i64 = 20;

/// The schema of a store v0.1.0-alpha.9 made, byte for byte its `sqlite_master`, the columns
/// its migrations added to a table included (after its column list, before its table
/// constraints); `tests/fixtures/store-v0.1.0-alpha.9.schema` holds that release's schema.
const SCHEMA: &str = r"
CREATE TABLE domains (
    slug TEXT PRIMARY KEY,
    label TEXT NOT NULL,
    qid TEXT,
    parent TEXT REFERENCES domains(slug)
) STRICT;
CREATE TABLE entities (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    name_norm TEXT NOT NULL,
    domain TEXT REFERENCES domains(slug),
    attrs TEXT
, merged_into TEXT REFERENCES entities(id)) STRICT;
CREATE INDEX entities_name ON entities(name_norm);
CREATE TABLE entity_aliases (
    entity TEXT NOT NULL REFERENCES entities(id),
    ord INTEGER NOT NULL,
    alias TEXT NOT NULL,
    alias_norm TEXT NOT NULL,
    PRIMARY KEY (entity, ord)
) STRICT;
CREATE INDEX entity_aliases_norm ON entity_aliases(alias_norm);
CREATE TABLE facts (
    seq INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    entity TEXT NOT NULL REFERENCES entities(id),
    text TEXT NOT NULL,
    domain TEXT REFERENCES domains(slug),
    attribute TEXT,
    ttl_kind TEXT NOT NULL,
    valid_from INTEGER NOT NULL,
    valid_to INTEGER,
    recorded_at INTEGER NOT NULL,
    superseded_at INTEGER,
    source_kind TEXT NOT NULL,
    source_ref TEXT NOT NULL,
    observed_at INTEGER NOT NULL,
    expires_at INTEGER,
    sensitivity TEXT NOT NULL CHECK (sensitivity IN ('public', 'private', 'secret')),
    vault_ref TEXT,
    superseded_by TEXT,
    quote TEXT,
    proof_count INTEGER NOT NULL DEFAULT 1 CHECK (proof_count >= 1),
    confidence REAL NOT NULL DEFAULT 1.0 CHECK (confidence BETWEEN 0.0 AND 1.0),
    trust_score REAL NOT NULL DEFAULT 0.5,
    retrieval_count INTEGER NOT NULL DEFAULT 0,
    helpful_count INTEGER NOT NULL DEFAULT 0,
    CHECK (valid_to IS NULL OR valid_to > valid_from),
    CHECK ((sensitivity = 'secret') = (vault_ref IS NOT NULL))
) STRICT;
CREATE INDEX facts_entity ON facts(entity, recorded_at);
CREATE INDEX facts_current_attribute ON facts(entity, attribute) WHERE superseded_at IS NULL;
CREATE INDEX facts_expiry ON facts(expires_at)
    WHERE superseded_at IS NULL AND expires_at IS NOT NULL;
-- When each vector was computed: a failed content check of the encoder engine's weight file
-- drops the vectors computed since the last passed one (ADR-0087 open question 15).
CREATE TABLE fact_vectors (
    model TEXT NOT NULL,
    fact INTEGER NOT NULL REFERENCES facts(seq),
    dim INTEGER NOT NULL,
    v BLOB NOT NULL, computed_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (model, fact)
) STRICT;
CREATE TABLE rechecks (
    fact TEXT PRIMARY KEY REFERENCES facts(id),
    marked_at INTEGER NOT NULL
) STRICT;
-- The lexical index: text and names, the Snowball stems and the transliteration of both, which
-- the store writes in Rust.
CREATE VIRTUAL TABLE fact_fts USING fts5(
    text, names, stems, translit,
    content = '', contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 2', prefix = '2 3 4'
);
-- The edge's queue; `entity_candidates` holds the ids of the entities an `ambiguous_entity`
-- item's name could name, as a JSON array, and `seed` the record a proposal of the night's
-- processing came from.
CREATE TABLE edge_proposal (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    status TEXT NOT NULL,
    reason TEXT,
    candidate TEXT,
    conflicts_with TEXT,
    fact_id TEXT,
    source_ref TEXT,
    created_at INTEGER NOT NULL,
    resolved_at INTEGER
, entity_candidates TEXT, seed INTEGER);
CREATE INDEX edge_proposal_open ON edge_proposal(status, id);
CREATE INDEX edge_proposal_duplicates ON edge_proposal(fact_id) WHERE status = 'duplicate';
-- The miss outbox of `crate::miss`; `next_attempt` is NULL once the row is published, `query`
-- holds the query until the worker asks the second level.
CREATE TABLE miss_outbox (
    seq INTEGER PRIMARY KEY,
    query_hash TEXT NOT NULL,
    payload TEXT NOT NULL,
    missed_at INTEGER NOT NULL,
    event_id TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt INTEGER,
    published_at INTEGER, query TEXT,
    CHECK ((published_at IS NULL) = (next_attempt IS NOT NULL))
) STRICT;
CREATE INDEX miss_outbox_query ON miss_outbox(query_hash, missed_at);
CREATE INDEX miss_outbox_due ON miss_outbox(next_attempt) WHERE published_at IS NULL;
CREATE TABLE maintenance (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    last_pass INTEGER NOT NULL
) STRICT;
-- Facts the edge accepted without an attribute, with their candidate as C7 JSON, until the
-- night's judge weighs them against their hints (ADR-0096).
CREATE TABLE reconcile_queue (
    fact TEXT PRIMARY KEY REFERENCES facts(id),
    candidate TEXT NOT NULL
, state TEXT NOT NULL DEFAULT 'waiting'
    CHECK (state IN ('waiting', 'hinted'))) STRICT;
-- Failed embeddings of a passage under a model; at `PASSAGE_TRIES` the passage is skipped.
CREATE TABLE passage_failures (
    model TEXT NOT NULL,
    fact INTEGER NOT NULL REFERENCES facts(seq),
    failures INTEGER NOT NULL CHECK (failures >= 1),
    PRIMARY KEY (model, fact)
) STRICT;
-- The versions in the pinned core profile and when their chain was first pinned.
CREATE TABLE pins (
    fact TEXT PRIMARY KEY REFERENCES facts(id),
    pinned_at INTEGER NOT NULL
) STRICT;
-- The seedbed (ADR-0055 section 1).
CREATE TABLE seedbed (
    seq INTEGER PRIMARY KEY,
    candidate TEXT NOT NULL,
    entity TEXT REFERENCES entities(id),
    conflicts_with TEXT REFERENCES facts(id),
    sensitivity TEXT NOT NULL CHECK (sensitivity IN ('public', 'private', 'secret')),
    written_at INTEGER NOT NULL,
    valid_from INTEGER NOT NULL,
    valid_to INTEGER,
    expires_at INTEGER,
    processed_at INTEGER,
    outcome TEXT,
    CHECK (valid_to IS NULL OR valid_to > valid_from),
    CHECK ((processed_at IS NULL) = (outcome IS NULL))
) STRICT;
CREATE INDEX seedbed_unprocessed ON seedbed(written_at, seq) WHERE processed_at IS NULL;
-- Forget marks of seedbed records, and the facts forgotten refs reach until the night
-- reconciles them; apart from `reconcile_queue`.
CREATE TABLE seed_marks (
    id INTEGER PRIMARY KEY,
    seed INTEGER NOT NULL REFERENCES seedbed(seq),
    at INTEGER NOT NULL,
    reason TEXT NOT NULL,
    provenance TEXT NOT NULL,
    lifted_at INTEGER,
    lifted_provenance TEXT,
    CHECK ((lifted_at IS NULL) = (lifted_provenance IS NULL))
) STRICT;
CREATE UNIQUE INDEX seed_marks_live ON seed_marks(seed) WHERE lifted_at IS NULL;
CREATE TABLE forget_queue (
    id INTEGER PRIMARY KEY,
    fact_id TEXT NOT NULL REFERENCES facts(id),
    ref TEXT NOT NULL,
    marked_at INTEGER NOT NULL,
    reason TEXT NOT NULL,
    queued_at INTEGER NOT NULL,
    taken_at INTEGER
) STRICT;
CREATE UNIQUE INDEX forget_queue_waiting ON forget_queue(ref, fact_id) WHERE taken_at IS NULL;
-- The places bed and the TTL policy of type `place` (ADR-0080 sections 2 and 3).
CREATE TABLE attr_policy (
    type TEXT NOT NULL,
    key TEXT NOT NULL,
    form TEXT NOT NULL CHECK (form IN ('number', 'count', 'range', 'list', 'hours', 'status',
        'point', 'osm_id', 'url', 'text', 'verdict')),
    ttl_days INTEGER CHECK (ttl_days IS NULL OR ttl_days > 0),
    on_stale TEXT NOT NULL CHECK (on_stale IN ('demote', 'distrust', 'show')),
    PRIMARY KEY (type, key)
) STRICT;
CREATE TABLE bed_entity (
    entity TEXT PRIMARY KEY REFERENCES entities(id),
    type TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('candidate', 'active', 'gone')),
    lat REAL,
    lon REAL,
    source TEXT NOT NULL CHECK (source <> ''),
    created_at INTEGER NOT NULL,
    status_at INTEGER NOT NULL,
    CHECK ((lat IS NULL) = (lon IS NULL))
) STRICT;
CREATE INDEX bed_entity_geo ON bed_entity(type, lat, lon) WHERE lat IS NOT NULL;
CREATE TABLE bed_attr (
    entity TEXT NOT NULL REFERENCES bed_entity(entity),
    type TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL CHECK (value <> ''),
    num REAL,
    checked_at INTEGER NOT NULL,
    source TEXT NOT NULL CHECK (source <> ''),
    confidence REAL NOT NULL DEFAULT 1.0 CHECK (confidence BETWEEN 0.0 AND 1.0),
    due_at INTEGER,
    PRIMARY KEY (entity, key),
    FOREIGN KEY (type, key) REFERENCES attr_policy(type, key)
) STRICT;
CREATE INDEX bed_attr_due ON bed_attr(due_at) WHERE due_at IS NOT NULL;
CREATE TABLE bed_attr_history (
    seq INTEGER PRIMARY KEY,
    entity TEXT NOT NULL REFERENCES bed_entity(entity),
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    checked_at INTEGER NOT NULL,
    source TEXT NOT NULL,
    confidence REAL NOT NULL,
    replaced_at INTEGER NOT NULL
) STRICT;
CREATE INDEX bed_attr_history_key ON bed_attr_history(entity, key, checked_at);
CREATE TABLE bed_verdict (
    seq INTEGER PRIMARY KEY,
    entity TEXT NOT NULL REFERENCES bed_entity(entity),
    verdict INTEGER NOT NULL CHECK (verdict IN (-1, 0, 1)),
    note TEXT,
    said_at INTEGER NOT NULL,
    source_ref TEXT NOT NULL CHECK (source_ref <> ''),
    better_than TEXT REFERENCES bed_entity(entity),
    written_at INTEGER NOT NULL,
    UNIQUE (entity, source_ref)
) STRICT;
CREATE INDEX bed_verdict_latest ON bed_verdict(entity, said_at, seq);
CREATE TABLE bed_profile (
    type TEXT NOT NULL,
    key TEXT NOT NULL CHECK (key IN ('home', 'min_rating', 'budget_for_two', 'currency', 'ban')),
    value TEXT NOT NULL CHECK (value <> ''),
    source_ref TEXT NOT NULL CHECK (source_ref <> ''),
    set_at INTEGER NOT NULL,
    PRIMARY KEY (type, key, value)
) STRICT;
CREATE UNIQUE INDEX bed_profile_one ON bed_profile(type, key) WHERE key <> 'ban';
CREATE TABLE bed_recheck (
    entity TEXT NOT NULL REFERENCES bed_entity(entity),
    key TEXT NOT NULL,
    queued_at INTEGER NOT NULL,
    tries INTEGER NOT NULL DEFAULT 0,
    next_attempt INTEGER NOT NULL,
    PRIMARY KEY (entity, key)
) STRICT;
CREATE INDEX bed_recheck_next ON bed_recheck(next_attempt);
CREATE TABLE bed_dup_pair (
    a TEXT NOT NULL REFERENCES bed_entity(entity),
    b TEXT NOT NULL REFERENCES bed_entity(entity),
    distance_m INTEGER,
    found_at INTEGER NOT NULL,
    settled_at INTEGER,
    PRIMARY KEY (a, b),
    CHECK (a < b)
) STRICT;
INSERT INTO attr_policy (type, key, form, ttl_days, on_stale) VALUES
    ('place', 'rating', 'number', 30, 'demote'),
    ('place', 'review_count', 'count', 30, 'demote'),
    ('place', 'price_for_two', 'range', 30, 'demote'),
    ('place', 'hours', 'hours', 7, 'distrust'),
    ('place', 'operating_status', 'status', 14, 'demote'),
    ('place', 'cuisine', 'list', 365, 'demote'),
    ('place', 'location', 'point', 365, 'show'),
    ('place', 'address', 'text', 365, 'show'),
    ('place', 'osm_id', 'osm_id', NULL, 'show'),
    ('place', 'maps_url', 'url', NULL, 'show'),
    ('place', 'vibe', 'list', NULL, 'show'),
    ('place', 'warnings', 'list', NULL, 'show'),
    ('place', 'notes', 'text', NULL, 'show'),
    ('place', 'verdict', 'verdict', NULL, 'show');
-- The last content checks of the encoder engine's weight file (ADR-0087 open question 15).
CREATE TABLE model_checks (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    passed_at INTEGER,
    digest TEXT,
    failed_at INTEGER,
    failure TEXT,
    CHECK ((passed_at IS NULL) = (digest IS NULL)),
    CHECK ((failed_at IS NULL) = (failure IS NULL))
) STRICT;
-- The night's judge (ADR-0096): a queued fact gets its hints, the earlier facts of its entity
-- nearest to it, before the judge sees it; every verdict is a row of `reconcile_judgement`
-- (the audit an undo reverses), a judged fact a row of `reconcile_judged`, a pair an undo
-- keeps a row of `reconcile_kept`, and the anonymous counters of `health` rows of
-- `reconcile_stats`.
CREATE TABLE reconcile_hint (
    fact TEXT NOT NULL REFERENCES facts(id),
    rank INTEGER NOT NULL CHECK (rank >= 1),
    hint TEXT NOT NULL REFERENCES facts(id),
    basis TEXT NOT NULL CHECK (basis IN ('dense', 'lexical')),
    model TEXT,
    computed_at INTEGER NOT NULL,
    PRIMARY KEY (fact, rank),
    CHECK ((basis = 'dense') = (model IS NOT NULL))
) STRICT;
CREATE TABLE reconcile_judged (
    fact TEXT PRIMARY KEY REFERENCES facts(id),
    judged_at INTEGER NOT NULL,
    judge TEXT NOT NULL
) STRICT;
CREATE TABLE reconcile_judgement (
    id INTEGER PRIMARY KEY,
    fact TEXT NOT NULL REFERENCES facts(id),
    hint TEXT NOT NULL REFERENCES facts(id),
    entity TEXT NOT NULL REFERENCES entities(id),
    relation TEXT NOT NULL CHECK (relation IN ('duplicate', 'supersedes', 'contradiction')),
    applied TEXT NOT NULL
        CHECK (applied IN ('merged', 'superseded', 'contradiction', 'not_applied', 'stale')),
    note TEXT,
    judge TEXT NOT NULL,
    basis TEXT NOT NULL CHECK (basis IN ('dense', 'lexical')),
    embedder TEXT,
    at INTEGER NOT NULL,
    proposal INTEGER REFERENCES edge_proposal(id),
    restored TEXT REFERENCES facts(id),
    undone_at INTEGER,
    CHECK ((undone_at IS NULL) OR applied IN ('merged', 'superseded', 'contradiction'))
) STRICT;
CREATE INDEX reconcile_judgement_fact ON reconcile_judgement(fact);
CREATE INDEX reconcile_judgement_changes ON reconcile_judgement(entity, id)
    WHERE applied IN ('merged', 'superseded', 'contradiction');
CREATE TABLE reconcile_kept (
    a TEXT NOT NULL,
    b TEXT NOT NULL,
    kept_at INTEGER NOT NULL,
    PRIMARY KEY (a, b),
    CHECK (a < b)
) STRICT;
CREATE TABLE reconcile_stats (
    name TEXT PRIMARY KEY,
    n INTEGER NOT NULL CHECK (n >= 0)
) STRICT;
";

/// What schema 18 adds to `SCHEMA`: a fresh store and the upgrade of a store of
/// [`ALPHA9_VERSION`] run the same text, so both end with one schema. `IF NOT EXISTS` lets a store
/// of version 17 that already holds some of it take the rest; `sqlite_master` keeps the
/// statements without that clause.
const SCHEMA_18: &str = r"
-- The index `edge::PROOFS` joins by in its recursive step; without it SQLite builds an automatic
-- index over `facts` on every call.
CREATE INDEX IF NOT EXISTS facts_superseded_by ON facts(superseded_by);
-- One row per entity merge with what its unmerge restores: the names of `from_entity` and the
-- aliases of `into_entity` before it, the entities it re-pointed by `merged_into`, the
-- entities whose attrs it rewrote with their attrs before and after, and the facts it moved as
-- pairs of the original and its copy, all as JSON arrays.
CREATE TABLE IF NOT EXISTS merge_journal (
    id INTEGER PRIMARY KEY,
    from_entity TEXT NOT NULL REFERENCES entities(id),
    into_entity TEXT NOT NULL REFERENCES entities(id),
    kind TEXT NOT NULL,
    at INTEGER NOT NULL,
    asked_by TEXT NOT NULL,
    judge TEXT,
    reason TEXT,
    from_name TEXT NOT NULL,
    from_aliases TEXT NOT NULL,
    into_aliases TEXT NOT NULL,
    repointed TEXT NOT NULL,
    rewritten TEXT NOT NULL,
    copies TEXT NOT NULL,
    undone_at INTEGER,
    CHECK (undone_at IS NULL OR undone_at >= at)
) STRICT;
-- Every verdict on a pair of entities, the smaller id first, and the merge that followed it.
CREATE TABLE IF NOT EXISTS merge_verdicts (
    id INTEGER PRIMARY KEY,
    a TEXT NOT NULL REFERENCES entities(id),
    b TEXT NOT NULL REFERENCES entities(id),
    verdict TEXT NOT NULL CHECK (verdict IN ('same', 'different', 'unsure')),
    reason TEXT,
    judge TEXT NOT NULL,
    prompt_version TEXT,
    asked_by TEXT NOT NULL,
    at INTEGER NOT NULL,
    merge INTEGER REFERENCES merge_journal(id),
    CHECK (a < b)
) STRICT;
CREATE INDEX IF NOT EXISTS merge_verdicts_pair ON merge_verdicts(a, b);
";

/// What schema 19 adds: the sources of each fact, the membership intervals of people in spaces
/// and the owner's grants (ADR-0181 sections 3, 5 and 8). Every fact without a source takes its
/// own `source_ref` with no space, so it stays visible to the owner only.
const SCHEMA_19: &str = r"
-- A source's space is the channel and chat of the message it resolves to, posted at
-- `posted_at`; all three or none.
CREATE TABLE IF NOT EXISTS fact_sources (
    fact TEXT NOT NULL REFERENCES facts(id),
    source_ref TEXT NOT NULL,
    observed_at INTEGER NOT NULL,
    channel TEXT,
    chat TEXT,
    posted_at INTEGER,
    CHECK ((channel IS NULL) = (chat IS NULL) AND (chat IS NULL) = (posted_at IS NULL))
) STRICT;
CREATE INDEX IF NOT EXISTS fact_sources_fact ON fact_sources(fact);
-- One row per interval; a rejoin opens a new one, so a person has at most one open interval
-- per space.
CREATE TABLE IF NOT EXISTS memberships (
    id INTEGER PRIMARY KEY,
    person TEXT NOT NULL REFERENCES entities(id),
    channel TEXT NOT NULL,
    chat TEXT NOT NULL,
    joined_at INTEGER NOT NULL,
    left_at INTEGER,
    CHECK (left_at IS NULL OR left_at >= joined_at)
) STRICT;
CREATE INDEX IF NOT EXISTS memberships_person ON memberships(person, channel, chat, joined_at);
CREATE UNIQUE INDEX IF NOT EXISTS memberships_open ON memberships(person, channel, chat)
    WHERE left_at IS NULL;
CREATE TABLE IF NOT EXISTS grants (
    id INTEGER PRIMARY KEY,
    person TEXT NOT NULL REFERENCES entities(id),
    fact TEXT REFERENCES facts(id),
    entity TEXT REFERENCES entities(id),
    granted_at INTEGER NOT NULL,
    CHECK ((fact IS NULL) <> (entity IS NULL))
) STRICT;
CREATE INDEX IF NOT EXISTS grants_person ON grants(person);
INSERT INTO fact_sources (fact, source_ref, observed_at)
    SELECT f.id, f.source_ref, f.observed_at FROM facts f
    WHERE NOT EXISTS (SELECT 1 FROM fact_sources s WHERE s.fact = f.id);
";

/// What schema 20 adds: the owner's decision journal ([`crate::decisions`]), empty after an
/// upgrade. The triggers keep it append-only.
const SCHEMA_20: &str = r"
-- One row per decision of the owner; `payload` is a JSON object of stable keys, never row or
-- entity ids, so a garden rebuilt from the archive can apply it again.
CREATE TABLE IF NOT EXISTS decision_journal (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    by TEXT NOT NULL,
    kind TEXT NOT NULL
        CHECK (kind IN ('merge', 'unmerge', 'place_verdict', 'forget', 'answer')),
    payload TEXT NOT NULL
) STRICT;
CREATE TRIGGER IF NOT EXISTS decision_journal_no_update BEFORE UPDATE ON decision_journal
BEGIN SELECT RAISE(ABORT, 'the decision journal is append-only'); END;
CREATE TRIGGER IF NOT EXISTS decision_journal_no_delete BEFORE DELETE ON decision_journal
BEGIN SELECT RAISE(ABORT, 'the decision journal is append-only'); END;
";

/// What schema 21 adds: the links between fact versions of different visibility (ADR-0181
/// section 6), empty after an upgrade.
const SCHEMA_21: &str = r"
-- One row per unordered pair, the smaller id first; `reason` is the relation that would have
-- joined the two into one.
CREATE TABLE IF NOT EXISTS fact_links (
    a TEXT NOT NULL REFERENCES facts(id),
    b TEXT NOT NULL REFERENCES facts(id),
    reason TEXT NOT NULL CHECK (reason IN ('duplicate', 'supersedes', 'clash')),
    at INTEGER NOT NULL,
    PRIMARY KEY (a, b),
    CHECK (a < b)
) STRICT;
CREATE INDEX IF NOT EXISTS fact_links_b ON fact_links(b);
";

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
struct View<'a> {
    /// The facts over alias `f` the viewer sees: every fact for the owner, [`SEEN_BY`] for a
    /// person.
    facts: String,
    /// True only for the owner: seedbed records and passages have no sources, so no person sees
    /// them.
    owner: String,
    /// The person's entity id, `NULL` for the owner.
    param: Option<&'a str>,
}

/// The [`View`] of `viewer` with its parameter at `?slot`.
fn view(viewer: &Viewer, slot: u8) -> View<'_> {
    let at = format!("?{slot}");
    let owner = format!("{at} IS NULL");
    match viewer {
        Viewer::Owner => View {
            facts: owner.clone(),
            owner,
            param: None,
        },
        Viewer::Person(person) => View {
            facts: SEEN_BY.replace(":viewer", &at),
            owner,
            param: Some(person.0.as_str()),
        },
    }
}

/// The query of [`Store::vectors_where`] with `?1` = `valid_at`, `?2` = `known_at`, `?3` =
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

/// Which rows a candidate query reads.
enum Over<'a> {
    /// The facts `viewer` sees, private ones only with `private`, and for the owner the records.
    All { viewer: &'a Viewer, private: bool },
    /// The facts about one entity, private ones included, for the owner; no record.
    Entity(&'a EntityId),
}

impl Over<'_> {
    /// The query's `include_private`, its entity and its [`View`] at `?slot`.
    fn split(&self, slot: u8) -> (bool, Option<&str>, View<'_>) {
        match self {
            Self::All { viewer, private } => (*private, None, view(viewer, slot)),
            Self::Entity(e) => (true, Some(e.0.as_str()), view(&Viewer::Owner, slot)),
        }
    }
}

/// Failed embeddings after which a passage is skipped: a helper that crashed on or refused the
/// same text this often will do it again, and each crash costs a restart.
pub const PASSAGE_TRIES: i64 = 3;

/// bm25 weights of the `fact_fts` columns text, names, stems and translit, set on the synthetic
/// eval.
const COLUMN_WEIGHTS: &str = "1.0, 1.0, 0.75, 0.25";

const FACT_COLS: &str = "f.id, f.entity, f.text, f.domain, f.attribute, f.ttl_kind, \
    f.valid_from, f.valid_to, f.recorded_at, f.superseded_at, f.source_kind, f.source_ref, \
    f.observed_at, f.expires_at, f.sensitivity, f.vault_ref, f.superseded_by, f.quote, \
    f.proof_count, f.confidence";

/// SQL form of [`Times::holds`] over alias `$a`, whose transaction axis runs from `$recorded` to
/// `$superseded`, with `?1` = `valid_at` and `?2` = `known_at`.
#[rustfmt::skip]
macro_rules! holds {
    ($a:literal, $recorded:literal, $superseded:literal) => {
        concat!(
            $a, ".valid_from <= ?1 AND (", $a, ".valid_to IS NULL OR ?1 < ", $a, ".valid_to)",
            " AND ", $a, ".", $recorded, " <= ?2",
            " AND (", $a, ".", $superseded, " IS NULL OR ?2 < ", $a, ".", $superseded, ")",
            " AND (", $a, ".expires_at IS NULL OR ?2 < ", $a, ".expires_at)"
        )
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
const HOLDS: &str = holds!("f", "recorded_at", "superseded_at");

/// A seedbed record over alias `s` holds from its writing to its processing.
const SEED_HOLDS: &str = holds!("s", "written_at", "processed_at");

const VISIBLE: &str = visible!("f");

const SEED_VISIBLE: &str = visible!("s");

/// A seedbed record over alias `s` that no live mark forgets.
const SEED_KEPT: &str =
    "NOT EXISTS (SELECT 1 FROM seed_marks m WHERE m.seed = s.seq AND m.lifted_at IS NULL)";

/// A seedbed record over alias `s` the night processed at or before `?2` = `known_at`.
const SEED_PROCESSED: &str = "s.processed_at <= ?2";

const SEED_COLS: &str = "s.seq, s.candidate, s.entity, s.conflicts_with, s.sensitivity, \
    s.written_at, s.valid_from, s.valid_to, s.expires_at, s.processed_at, s.outcome";

/// An error of the store.
#[derive(Debug)]
pub enum StoreError {
    /// SQLite failed.
    Sqlite(rusqlite::Error),
    /// The input breaks a rule of the garden; the text says which.
    Invalid(String),
    /// No such fact, entity or domain.
    NotFound(String),
    /// A stored row cannot be decoded.
    Corrupt(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "sqlite: {e}"),
            Self::Invalid(s) => write!(f, "invalid: {s}"),
            Self::NotFound(s) => write!(f, "not found: {s}"),
            Self::Corrupt(s) => write!(f, "corrupt row: {s}"),
        }
    }
}

impl StoreError {
    /// A short name of the kind of failure, free of any stored or proposed text.
    pub fn class(&self) -> &'static str {
        match self {
            Self::Sqlite(e) => sqlite_class(e),
            Self::Invalid(_) => "invalid",
            Self::NotFound(_) => "not_found",
            Self::Corrupt(_) => "corrupt_row",
        }
    }
}

/// [`StoreError::class`] of a SQLite failure.
pub fn sqlite_class(e: &rusqlite::Error) -> &'static str {
    match e.sqlite_error_code() {
        Some(ErrorCode::ConstraintViolation) => "sqlite_constraint",
        Some(ErrorCode::ReadOnly) => "sqlite_readonly",
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => "sqlite_busy",
        Some(ErrorCode::DiskFull) => "sqlite_full",
        Some(ErrorCode::SystemIoFailure) => "sqlite_io",
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => "sqlite_corrupt",
        _ => "sqlite",
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(e) => Some(e),
            _ => None,
        }
    }
}

impl From<ModelError> for StoreError {
    fn from(e: ModelError) -> Self {
        Self::Invalid(e.to_string())
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

fn invalid<T>(msg: impl Into<String>) -> Result<T, StoreError> {
    Err(StoreError::Invalid(msg.into()))
}

/// The garden's storage on one SQLite database.
pub struct Store {
    conn: Connection,
    ttl: TtlTable,
    owner: bool,
}

/// The fixed id of the owner's entity, which [`Store::keep_owner`] writes.
pub const OWNER: &str = "owner";

/// The one read-write connection of a process to a store file (ADR-0108): the daemon's server
/// and worker write through it, each holding it for one operation, and read through their own
/// [`Writer::reader`] connections.
#[derive(Clone, Debug)]
pub struct Writer(Arc<Mutex<Store>>);

impl Writer {
    /// The writer over `store`, opened by [`Store::open`].
    pub fn new(store: Store) -> Self {
        Self(Arc::new(Mutex::new(store)))
    }

    /// The store, held until the guard drops. A holder that panicked left its unit of work
    /// rolled back, so the store is handed on as it is.
    pub fn lock(&self) -> MutexGuard<'_, Store> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new read-only connection to the writer's file ([`Store::open_read_only`]), with the
    /// writer's TTL table and owner.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] for a store in memory, which has no file to read beside it, and
    /// those of [`Store::open_read_only`].
    pub fn reader(&self) -> Result<Store, StoreError> {
        let store = self.lock();
        let Some(file) = store.conn.path().filter(|p| !p.is_empty()) else {
            return invalid("a store in memory has no file to read beside its writer");
        };
        let mut reader = Store::open_read_only(Path::new(file))?;
        reader.ttl = store.ttl.clone();
        reader.owner = store.owner;
        Ok(reader)
    }
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store").finish_non_exhaustive()
    }
}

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
fn document_record() -> String {
    // SQLite is built without JSON functions; serde writes the candidate's field as
    // `"source_ref":"<ref>`, which a quote escaped inside another string never forms.
    NOT_DOCUMENT_PREFIXES
        .map(|p| format!("instr(s.candidate, '\"source_ref\":\"{p}') = 0"))
        .join(" AND ")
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
}

impl SeedRecord {
    /// Whether the night processed it at or before `known_at`: a record [`Store::lexical`]
    /// returns then is a passage of a curated document.
    pub fn processed_by(&self, known_at: UnixTime) -> bool {
        self.processed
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
    /// The kind of `from`, which `into` shares unless [`Store::merge_owner_namesake`] wrote it.
    pub kind: EntityKind,
    /// The transaction time of the merge.
    pub at: UnixTime,
    /// Who asked for it and why.
    pub origin: MergeOrigin,
    /// When it was unmerged.
    pub undone_at: Option<UnixTime>,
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
    /// Opens or creates the database at `path` in WAL mode with a bounded page cache.
    ///
    /// # Errors
    ///
    /// SQLite errors, or [`StoreError::Invalid`] for a journal mode SQLite did not set to WAL or
    /// a store of another schema version than [`SCHEMA_VERSION`].
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return invalid(format!("journal mode {mode}, not wal"));
        }
        conn.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000;")?;
        conn.execute_batch(MEMORY_BOUND)?;
        Self::init(conn)
    }

    /// Opens the existing store at `path` read-only, for reads beside its writer: no migration
    /// and no write lock, so in WAL it neither blocks a write nor waits for one. Every write
    /// through it fails.
    ///
    /// # Errors
    ///
    /// SQLite errors, as for a missing file, or [`StoreError::Invalid`] for a store of another
    /// schema version than [`SCHEMA_VERSION`].
    pub fn open_read_only(path: &Path) -> Result<Self, StoreError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let conn = Connection::open_with_flags(path, flags)?;
        conn.execute_batch("PRAGMA busy_timeout = 5000;")?;
        conn.execute_batch(MEMORY_BOUND)?;
        let have = user_version(&conn)?;
        if have != SCHEMA_VERSION {
            return invalid(format!(
                "schema version {have}, not {SCHEMA_VERSION}: the writer opens the store first"
            ));
        }
        Ok(Self {
            conn,
            ttl: TtlTable::default(),
            owner: false,
        })
    }

    /// Opens a fresh in-memory database.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self, StoreError> {
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        create(&mut conn)?;
        Ok(Self {
            conn,
            ttl: TtlTable::default(),
            owner: false,
        })
    }

    /// The connection; other modules of the crate may keep their own tables in it.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Schema version (`PRAGMA user_version`) of the open database.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn schema_version(&self) -> Result<i64, StoreError> {
        user_version(&self.conn)
    }

    /// Runs `f` as one unit of work: what it writes through the store commits when it returns
    /// `Ok` and is rolled back when it returns `Err`. Units nest; an inner unit that fails rolls
    /// back only its own writes. The outermost unit holds the write lock from its start.
    ///
    /// # Errors
    ///
    /// The error of `f`, or the SQLite failure that kept the unit from starting, committing or
    /// rolling back.
    pub fn atomically<T, E: From<StoreError>>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> Result<T, E> {
        let depth = Depth::begin(&self.conn)?;
        let out = match f(self) {
            Ok(v) => match depth.end(&self.conn) {
                Ok(()) => return Ok(v),
                Err(e) => Err(e.into()),
            },
            Err(e) => Err(e),
        };
        depth.undo(&self.conn)?;
        out
    }

    /// The TTL table used to fill missing expiries and reject never-cached facts.
    pub fn ttl_table(&self) -> &TtlTable {
        &self.ttl
    }

    /// Replaces the TTL table (a config override).
    pub fn set_ttl_table(&mut self, t: TtlTable) {
        self.ttl = t;
    }

    /// Writes the owner's entity: id [`OWNER`], kind person, `name`, its stored domain and every
    /// alias it had with `aliases` added, by the write that resolves no names. Afterwards
    /// [`Store::owner`] answers it.
    ///
    /// # Errors
    ///
    /// As [`Store::upsert_entity_unresolved`]: an empty name, or an [`OWNER`] merged away.
    pub fn keep_owner(&mut self, name: &str, aliases: &[String]) -> Result<(), StoreError> {
        let id = EntityId(OWNER.to_owned());
        let stored = self.entity(&id)?;
        let domain = stored.as_ref().and_then(|e| e.domain.clone());
        let mut kept = stored.map_or_else(Vec::new, |e| e.aliases);
        for alias in aliases {
            if !kept.iter().any(|k| norm(k) == norm(alias)) {
                kept.push(alias.clone());
            }
        }
        self.upsert_entity_unresolved(&Entity {
            id,
            kind: EntityKind::Person,
            name: name.to_owned(),
            aliases: kept,
            domain,
            attrs: Attrs::None,
        })?;
        self.owner = true;
        Ok(())
    }

    /// The owner's entity once [`Store::keep_owner`] wrote it, as its survivor; else `None`.
    ///
    /// # Errors
    ///
    /// SQLite errors, or [`StoreError::NotFound`] when the kept owner's entity is gone.
    pub fn owner(&self) -> Result<Option<Entity>, StoreError> {
        if !self.owner {
            return Ok(None);
        }
        self.survivor(&EntityId(OWNER.to_owned()))?
            .map(Some)
            .ok_or_else(|| StoreError::NotFound(format!("entity {OWNER}")))
    }

    /// Inserts or replaces a domain; its parent must already exist and must not descend from it.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] for a bad slug, an empty label, an unknown parent or a parent
    /// that would close a cycle in the hierarchy.
    pub fn upsert_domain(&mut self, d: &Domain) -> Result<(), StoreError> {
        d.validate()?;
        let tx = Unit::begin(&self.conn)?;
        if let Some(p) = &d.parent {
            if !exists(&tx, "SELECT 1 FROM domains WHERE slug = ?1", p)? {
                return invalid(format!("domain {}: unknown parent {p}", d.slug));
            }
            let mut chain = vec![d.slug.clone(), p.clone()];
            while let Some(last) = chain.last().filter(|s| **s != d.slug) {
                if chain.len() > MAX_DOMAIN_DEPTH {
                    return Err(StoreError::Corrupt(format!(
                        "domain {}: ancestors do not end",
                        d.slug
                    )));
                }
                let up: Option<String> = tx
                    .query_row("SELECT parent FROM domains WHERE slug = ?1", [last], |r| {
                        r.get(0)
                    })
                    .optional()?
                    .flatten();
                let Some(up) = up else { break };
                chain.push(up);
            }
            if chain.last() == Some(&d.slug) {
                return invalid(format!(
                    "domain {}: parent {p} closes the cycle {}",
                    d.slug,
                    chain.join(" -> ")
                ));
            }
        }
        tx.execute(
            "INSERT INTO domains (slug, label, qid, parent) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(slug) DO UPDATE SET label = ?2, qid = ?3, parent = ?4",
            params![
                d.slug,
                d.label,
                d.wikidata.as_ref().map(WikidataQid::as_str),
                d.parent
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The domain with `slug`, if any.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn domain(&self, slug: &str) -> Result<Option<Domain>, StoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT slug, label, qid, parent FROM domains WHERE slug = ?1",
                [slug],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get(3)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(slug, label, qid, parent)| {
            let wikidata = qid
                .map(|q| WikidataQid::parse(&q).map_err(|e| StoreError::Corrupt(e.to_string())))
                .transpose()?;
            Ok(Domain {
                slug,
                label,
                wikidata,
                parent,
            })
        })
        .transpose()
    }

    /// Inserts the domains of `ds` that are not stored yet, in order, in one transaction;
    /// stored ones are left as they are, whatever `ds` says about them. Returns how many were
    /// inserted.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] for a cycle among the parents `ds` names, and as
    /// [`Store::upsert_domain`]; nothing is inserted then.
    pub fn seed_domains(&mut self, ds: &[Domain]) -> Result<usize, StoreError> {
        check_hierarchy(ds)?;
        let tx = Unit::begin(&self.conn)?;
        let mut n = 0;
        for d in ds {
            d.validate()?;
            if let Some(p) = &d.parent
                && !exists(&tx, "SELECT 1 FROM domains WHERE slug = ?1", p)?
            {
                return invalid(format!("domain {}: unknown parent {p}", d.slug));
            }
            n += tx.execute(
                "INSERT OR IGNORE INTO domains (slug, label, qid, parent) VALUES (?1, ?2, ?3, ?4)",
                params![
                    d.slug,
                    d.label,
                    d.wikidata.as_ref().map(WikidataQid::as_str),
                    d.parent
                ],
            )?;
        }
        tx.commit()?;
        Ok(n)
    }

    /// Every domain, by slug.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn domains(&self) -> Result<Vec<Domain>, StoreError> {
        let slugs: Vec<String> = self
            .conn
            .prepare("SELECT slug FROM domains ORDER BY slug")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        slugs
            .iter()
            .filter_map(|s| self.domain(s).transpose())
            .collect()
    }

    /// Inserts or replaces an entity with its aliases and re-indexes its facts under the new
    /// names; returns the id it stored or resolved to. For a kind a name identifies
    /// ([`EntityKind::is_identity`]), a new id whose name or an alias equals (`norm`) the name
    /// or an alias of exactly one other entity of its kind writes nothing and resolves to it.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] if [`Entity::validate`] fails, the domain is unknown, an entity
    /// the attributes name is missing, merged or of the wrong kind (a preference's holder and
    /// a visit's `with` are people, a visit's place is a place), the entity was merged, or, for
    /// a kind a name identifies, its names match two or more other entities of its kind (a new
    /// id) or any (a stored id).
    pub fn upsert_entity(&mut self, e: &Entity) -> Result<EntityId, StoreError> {
        self.write_entity(e, e.kind.is_identity())
    }

    /// [`Store::upsert_entity`] that never resolves names: the entity is written under its own
    /// id even when another one bears its name, as documents of a corpus do.
    ///
    /// # Errors
    ///
    /// As [`Store::upsert_entity`], name matches aside.
    pub fn upsert_entity_unresolved(&mut self, e: &Entity) -> Result<(), StoreError> {
        self.write_entity(e, false).map(drop)
    }

    fn write_entity(&mut self, e: &Entity, resolve: bool) -> Result<EntityId, StoreError> {
        e.validate()?;
        let tx = Unit::begin(&self.conn)?;
        let id = &e.id.0;
        let standing = standing(&tx, &e.id)?;
        if let Standing::Merged(into) = &standing {
            return invalid(format!("entity {id}: merged into {into}"));
        }
        if let Some(d) = &e.domain
            && !exists(&tx, "SELECT 1 FROM domains WHERE slug = ?1", d)?
        {
            return invalid(format!("entity {id}: unknown domain {d}"));
        }
        check_refs(&tx, e)?;
        let namesakes = if resolve {
            namesakes(&tx, e)?
        } else {
            Vec::new()
        };
        match (standing == Standing::Live, namesakes.as_slice()) {
            (_, []) => {}
            (false, [one]) => return Ok(EntityId(one.clone())),
            (false, _) => {
                return invalid(format!(
                    "entity {id}: its names match {} entities of kind {}: {}",
                    namesakes.len(),
                    e.kind,
                    namesakes.join(", ")
                ));
            }
            (true, _) => {
                return invalid(format!(
                    "entity {id}: its names already name {} of kind {}; merge instead",
                    namesakes.join(", "),
                    e.kind
                ));
            }
        }
        let attrs = encode_attrs(&e.attrs);
        tx.execute(
            "INSERT INTO entities (id, kind, name, name_norm, domain, attrs)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET kind = ?2, name = ?3, name_norm = ?4, domain = ?5,
                 attrs = ?6",
            params![id, e.kind.as_str(), e.name, norm(&e.name), e.domain, attrs],
        )?;
        write_aliases(&tx, &e.id, &e.aliases)?;
        reindex_entity(&tx, &e.id)?;
        tx.commit()?;
        Ok(e.id.clone())
    }

    /// The entity with `id` as stored, a merged one included.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn entity(&self, id: &EntityId) -> Result<Option<Entity>, StoreError> {
        load_entity(&self.conn, id)
    }

    /// The entity `id` stands for now: itself, or the entity it was merged into.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn survivor(&self, id: &EntityId) -> Result<Option<Entity>, StoreError> {
        match standing(&self.conn, id)? {
            Standing::Unknown => Ok(None),
            Standing::Live => load_entity(&self.conn, id),
            Standing::Merged(into) => load_entity(&self.conn, &EntityId(into)),
        }
    }

    /// Entities not merged away whose name or an alias equals `name_or_alias` after `norm`,
    /// by id.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn find_entities(&self, name_or_alias: &str) -> Result<Vec<Entity>, StoreError> {
        let ids: Vec<String> = self
            .conn
            .prepare(
                "SELECT id FROM entities WHERE merged_into IS NULL
                   AND (name_norm = ?1
                     OR id IN (SELECT entity FROM entity_aliases WHERE alias_norm = ?1))
                 ORDER BY id",
            )?
            .query_map([norm(name_or_alias)], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        ids.into_iter()
            .filter_map(|id| load_entity(&self.conn, &EntityId(id)).transpose())
            .collect()
    }

    /// Every name and alias of the entities not merged away, with the entity's id and kind, by
    /// id.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable kind.
    pub fn entity_names(&self) -> Result<Vec<(EntityId, EntityKind, String)>, StoreError> {
        let rows: Vec<(String, String, String)> = self
            .conn
            .prepare(
                "SELECT id, kind, name FROM entities WHERE merged_into IS NULL
                 UNION ALL
                 SELECT e.id, e.kind, a.alias FROM entity_aliases a
                 JOIN entities e ON e.id = a.entity WHERE e.merged_into IS NULL
                 ORDER BY 1",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .map(|(id, kind, name)| {
                let kind = EntityKind::parse(&kind)
                    .ok_or_else(|| StoreError::Corrupt(format!("entity {id}: kind {kind}")))?;
                Ok((EntityId(id), kind, name))
            })
            .collect()
    }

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

    /// Merges the owner's namesake `from` into [`OWNER`] as [`Store::merge_entities`] does,
    /// also when `from` is of a kind a name does not identify ([`EntityKind::is_identity`]) and
    /// [`OWNER`] a person. Only the owner's namesakes command and the replay of its decisions
    /// ask for this merge. `from` keeps its kind, so [`Store::unmerge`] restores it as it was.
    ///
    /// # Errors
    ///
    /// As [`Store::merge_entities`], two kinds included unless the pair is as above.
    pub fn merge_owner_namesake(
        &mut self,
        from: &EntityId,
        origin: &MergeOrigin,
        at: UnixTime,
    ) -> Result<Merged, StoreError> {
        self.merge_pair(from, &EntityId(OWNER.to_owned()), origin, at, true)
    }

    fn merge_pair(
        &mut self,
        from: &EntityId,
        into: &EntityId,
        origin: &MergeOrigin,
        at: UnixTime,
        namesake: bool,
    ) -> Result<Merged, StoreError> {
        if from == into {
            return invalid(format!("entity {}: cannot merge into itself", from.0));
        }
        let tx = Unit::begin(&self.conn)?;
        let (asked_from, asked_into) = (live_entity(&tx, from)?, live_entity(&tx, into)?);
        let across = namesake
            && into.0 == OWNER
            && asked_into.kind == EntityKind::Person
            && !asked_from.kind.is_identity();
        if asked_from.kind != asked_into.kind && !across {
            return invalid(format!(
                "entity {} is a {}, entity {} a {}: only one kind merges",
                from.0, asked_from.kind, into.0, asked_into.kind
            ));
        }
        let decision = owner_asked(origin)
            .then(|| {
                merge_payload(
                    (
                        asked_from.kind,
                        asked_from.name.as_str(),
                        asked_from.aliases.as_slice(),
                    ),
                    (
                        asked_into.kind,
                        asked_into.name.as_str(),
                        asked_into.aliases.as_slice(),
                    ),
                )
            })
            .transpose()?;
        let (from, into, gone, kept) = if from.0 == OWNER {
            (into, from, asked_into, asked_from)
        } else {
            (from, into, asked_from, asked_into)
        };
        let moving = current_versions(&tx, from)?;
        let staying = current_versions(&tx, into)?;
        let (clashing, linked) = clashes(&tx, &moving, &staying)?;
        if let Some((f, k)) = clashing.first() {
            return invalid(format!(
                "entities {} and {}: current facts {} and {} set {} over overlapping \
                 validity; supersede one first",
                from.0,
                into.0,
                f.id.0,
                k.id.0,
                k.attribute.as_deref().unwrap_or_default()
            ));
        }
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
        let copies = move_facts(&tx, &moving, into, &linked, at)?;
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
                    .map(|f| f.id)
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
        let moving = current_versions(&self.conn, from)?;
        let staying = current_versions(&self.conn, into)?;
        Ok(clashes(&self.conn, &moving, &staying)?.0)
    }

    /// Reverses the merge `id` of the journal at transaction time `at`: `from` is live again
    /// with its aliases before the merge, and the entities the merge re-pointed point to it.
    /// `into` keeps its aliases before the merge and those added since that are not names of
    /// `from`. Each copy the merge wrote that is still current is closed at `at` and written
    /// back on `from` (vectors included); a copy closed since stays in the history of `into`,
    /// and facts added to `into` since stay there. The attrs the merge rewrote name `from`
    /// again: as before the merge when unchanged since. The pair gets the verdict `different`
    /// of the judge `owner`, asked `by`, so it is not offered again.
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
        for (original, copy) in &j.copies {
            let c = load_fact(&tx, copy)?
                .ok_or_else(|| StoreError::Corrupt(format!("merge {id}: copy {}", copy.0)))?;
            if c.superseded_at.is_some() {
                continue;
            }
            let mut back = c.clone();
            back.id = copy_id(&tx, original, at)?;
            back.entity = from.clone();
            back.recorded_at = at;
            close(&tx, &c, at, Some(&back.id))?;
            write_copy(&tx, &c.id, back)?;
        }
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

    /// Every pair of entities with a verdict, the smaller id first, as
    /// [`crate::merge::CandidateOptions::exclude`] takes them.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn judged_pairs(&self) -> Result<HashSet<(EntityId, EntityId)>, StoreError> {
        let rows: Vec<(String, String)> = self
            .conn
            .prepare("SELECT DISTINCT a, b FROM merge_verdicts")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(rows
            .into_iter()
            .map(|(a, b)| (EntityId(a), EntityId(b)))
            .collect())
    }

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

    /// Whether `viewer` may see the fact version `id`: the owner sees every fact; a person sees
    /// a public fact whose every source was posted in a space while they were a member of it,
    /// or one a grant names, by itself or by its entity, for them. The one visibility check.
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
    /// same people among those with a membership or a grant see both ([`Store::visible`]). The
    /// owner sees every fact and does not count. The one check of ADR-0181 section 6.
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

    /// FTS5 search over fact text and the entity's name and aliases, and over seedbed records,
    /// as written, as Russian stems and transliterated: the best `k` facts and records that hold
    /// at (`valid_at`, `known_at`), best first, score = -bm25 (higher is better). A record holds
    /// from its writing until its processing, within its valid interval and before its expiry;
    /// a record from a curated document processed by `known_at` holds as a passage at any
    /// `valid_at`. A forgotten record is left out. Private ones only with `include_private`;
    /// secrets never.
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

    /// [`Store::lexical`] over the facts about `e` only, private ones included; no records.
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
                     AND {SEED_KEPT} AND ({SEED_HOLDS} OR ({SEED_PROCESSED} AND {document}))))
             ORDER BY rank, fact_fts.rowid LIMIT ?5",
            facts = view.facts,
            owner = view.owner,
            document = document_record(),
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

    /// Vectors of `model` of the facts that hold at (`valid_at`, `known_at`), by insertion
    /// order. Private facts only with `include_private`; secrets never.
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
        let over = Over::All {
            viewer,
            private: include_private,
        };
        self.vectors_where(model, valid_at, known_at, &over)
    }

    /// [`Store::vectors`] of the facts about `e` only, private ones included.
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
        self.vectors_where(model, valid_at, known_at, &Over::Entity(e))
    }

    /// The vector of the fact version `id` under `model`, `None` when it has none yet.
    ///
    /// # Errors
    ///
    /// [`StoreError`] when the read fails or the stored vector is corrupt.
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

    fn vectors_where(
        &self,
        model: &str,
        valid_at: UnixTime,
        known_at: UnixTime,
        over: &Over<'_>,
    ) -> Result<Vec<(FactId, Vec<f32>)>, StoreError> {
        let (include_private, entity, view) = over.split(6);
        let sql = vectors_sql(entity.is_some(), &view.facts);
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(
            params![
                valid_at,
                known_at,
                include_private,
                model,
                entity,
                view.param
            ],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
        )?;
        rows.map(|r| {
            let (id, blob) = r?;
            let v = decode_vector(&blob)
                .ok_or_else(|| StoreError::Corrupt(format!("vector of fact {id}")))?;
            Ok((FactId(id), v))
        })
        .collect()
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
    /// `now`, ascending: the rows of the resident matrix ([`crate::matrix`]).
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn resident_keys(&self, model: &str, now: UnixTime) -> Result<Vec<i64>, StoreError> {
        let mut st = self.conn.prepare(
            "SELECT v.fact FROM fact_vectors v JOIN facts f ON f.seq = v.fact
             WHERE v.model = ?1 AND f.sensitivity != 'secret'
               AND (f.superseded_at IS NULL OR f.superseded_at > ?2)
             ORDER BY v.fact",
        )?;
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
        let mut st = self.conn.prepare(
            "SELECT f.seq, f.id, f.valid_from, f.valid_to, f.recorded_at, f.superseded_at,
                    f.expires_at, f.sensitivity = 'private', v.v
             FROM fact_vectors v JOIN facts f ON f.seq = v.fact
             WHERE v.model = ?1 AND f.sensitivity != 'secret'
               AND (f.superseded_at IS NULL OR f.superseded_at > ?2)
               AND (?3 IS NULL OR v.fact = ?3)
             ORDER BY v.fact",
        )?;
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

    /// The pinned versions that hold at `now` and are no secret pointers, as their entity's
    /// name and their text, ordered by entity name, case folded, then by first-pin time.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn pinned(&self, now: UnixTime) -> Result<Vec<(String, String)>, StoreError> {
        let sql = format!(
            "SELECT e.name, f.text FROM pins p
             JOIN facts f ON f.id = p.fact JOIN entities e ON e.id = f.entity
             WHERE f.sensitivity <> 'secret' AND {HOLDS}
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

/// Where a unit of work sits: the outermost one is a transaction that takes the write lock at
/// `BEGIN IMMEDIATE`, an inner one a savepoint. A deferred transaction that reads first can fail
/// with `SQLITE_BUSY_SNAPSHOT` on its first write, without waiting, once another connection to
/// the store has committed.
#[derive(Clone, Copy)]
enum Depth {
    Outer,
    Inner,
}

impl Depth {
    fn begin(conn: &Connection) -> Result<Self, StoreError> {
        let depth = if conn.is_autocommit() {
            Self::Outer
        } else {
            Self::Inner
        };
        conn.execute_batch(match depth {
            Self::Outer => "BEGIN IMMEDIATE",
            Self::Inner => "SAVEPOINT unit",
        })?;
        Ok(depth)
    }

    fn end(self, conn: &Connection) -> Result<(), StoreError> {
        Ok(conn.execute_batch(match self {
            Self::Outer => "COMMIT",
            Self::Inner => "RELEASE unit",
        })?)
    }

    fn undo(self, conn: &Connection) -> Result<(), StoreError> {
        // SQLite ends the whole transaction itself on some failures; nothing is left to undo.
        if conn.is_autocommit() {
            return Ok(());
        }
        Ok(conn.execute_batch(match self {
            Self::Outer => "ROLLBACK",
            Self::Inner => "ROLLBACK TO unit; RELEASE unit",
        })?)
    }
}

/// A unit of work of one store method, rolled back when dropped before [`Unit::commit`].
struct Unit<'c> {
    conn: &'c Connection,
    depth: Depth,
    open: bool,
}

impl<'c> Unit<'c> {
    fn begin(conn: &'c Connection) -> Result<Self, StoreError> {
        Ok(Self {
            conn,
            depth: Depth::begin(conn)?,
            open: true,
        })
    }

    fn commit(mut self) -> Result<(), StoreError> {
        self.depth.end(self.conn)?;
        self.open = false;
        Ok(())
    }
}

impl Deref for Unit<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.conn
    }
}

impl Drop for Unit<'_> {
    fn drop(&mut self) {
        if self.open {
            let _ = self.depth.undo(self.conn);
        }
    }
}

/// The starting domains of the garden, each bound to a Wikidata class, parents first.
///
/// # Errors
///
/// [`StoreError::Corrupt`] if the built-in data does not parse.
pub fn starting_domains() -> Result<Vec<Domain>, StoreError> {
    parse_domains(include_str!("starting_domains.json"))
}

/// Parses domains from a JSON array of `{"slug", "label", "qid"?, "parent"?}` objects.
///
/// # Errors
///
/// [`StoreError::Corrupt`] for malformed JSON, a missing slug or label, or a bad QID.
pub fn parse_domains(json: &str) -> Result<Vec<Domain>, StoreError> {
    let bad = |what: String| StoreError::Corrupt(format!("domains: {what}"));
    let v: Value = serde_json::from_str(json).map_err(|e| bad(e.to_string()))?;
    let rows = v.as_array().ok_or_else(|| bad("not an array".into()))?;
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            let field = |k: &str| r.get(k).and_then(Value::as_str).map(str::to_owned);
            let slug = field("slug").ok_or_else(|| bad(format!("row {i}: no slug")))?;
            let label = field("label").ok_or_else(|| bad(format!("row {i}: no label")))?;
            let wikidata = field("qid")
                .map(|q| WikidataQid::parse(&q).map_err(|e| bad(e.to_string())))
                .transpose()?;
            Ok(Domain {
                slug,
                label,
                wikidata,
                parent: field("parent"),
            })
        })
        .collect()
}

/// Most levels of the stored domain hierarchy walked before the chain is taken as corrupt.
const MAX_DOMAIN_DEPTH: usize = 1000;

/// Refuses a cycle among the parents of `ds`, a domain that is its own parent included.
fn check_hierarchy(ds: &[Domain]) -> Result<(), StoreError> {
    let parent = |slug: &str| {
        ds.iter()
            .find(|d| d.slug == slug)
            .and_then(|d| d.parent.as_deref())
    };
    for d in ds {
        let mut chain = vec![d.slug.as_str()];
        while let Some(p) = chain.last().and_then(|s| parent(s)) {
            let looped = chain.contains(&p);
            chain.push(p);
            if looped {
                return invalid(format!("domains: cycle {}", chain.join(" -> ")));
            }
        }
    }
    Ok(())
}

/// Creates [`SCHEMA`], [`SCHEMA_18`], [`SCHEMA_19`], [`SCHEMA_20`] and [`SCHEMA_21`] in an empty
/// database (`user_version` 0) and adds the later ones to a store of [`ALPHA9_VERSION`],
/// [`MERGE_JOURNAL_VERSION`], [`SOURCES_VERSION`] or [`JOURNAL_VERSION`], each in one immediate
/// transaction, so a failed change leaves the store as it was; opens a store of
/// [`SCHEMA_VERSION`] as it is and refuses any other.
fn create(conn: &mut Connection) -> Result<(), StoreError> {
    if user_version(conn)? == SCHEMA_VERSION {
        return Ok(());
    }
    // Read again under the write lock: another process may have created or upgraded it.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let have = user_version(&tx)?;
    if have == SCHEMA_VERSION {
        return Ok(());
    }
    if have > SCHEMA_VERSION {
        return invalid(format!(
            "schema version {have} is newer than {SCHEMA_VERSION}: run the build that wrote it"
        ));
    }
    if ![
        0,
        ALPHA9_VERSION,
        MERGE_JOURNAL_VERSION,
        SOURCES_VERSION,
        JOURNAL_VERSION,
    ]
    .contains(&have)
    {
        return invalid(format!(
            "schema version {have} is older than {ALPHA9_VERSION}, the one v0.1.0-alpha.9 \
             writes, and no build upgrades a store that old: remove the store or reinstall"
        ));
    }
    if have == 0 {
        tx.execute_batch(SCHEMA)?;
    }
    tx.execute_batch(SCHEMA_18)?;
    tx.execute_batch(SCHEMA_19)?;
    tx.execute_batch(SCHEMA_20)?;
    tx.execute_batch(SCHEMA_21)?;
    tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
    tx.commit()?;
    Ok(())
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

fn user_version(c: &Connection) -> Result<i64, StoreError> {
    Ok(c.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// A name as matched: lowercase, with runs of whitespace as one space and none at the ends.
pub(crate) fn norm(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Fails with [`StoreError::NotFound`] naming `seed:<seq>` unless the record exists.
fn known_seed(c: &Connection, seq: i64) -> Result<(), StoreError> {
    let found = c
        .query_row("SELECT 1 FROM seedbed WHERE seq = ?1", [seq], |_| Ok(()))
        .optional()?;
    found.ok_or_else(|| StoreError::NotFound(seed_ref(seq)))
}

fn exists(c: &Connection, sql: &str, key: &str) -> Result<bool, StoreError> {
    Ok(c.query_row(sql, [key], |_| Ok(())).optional()?.is_some())
}

/// Replaces the aliases of `e` with `aliases`, in order.
fn write_aliases(tx: &Connection, e: &EntityId, aliases: &[String]) -> Result<(), StoreError> {
    tx.execute("DELETE FROM entity_aliases WHERE entity = ?1", [&e.0])?;
    for (i, a) in aliases.iter().enumerate() {
        tx.execute(
            "INSERT INTO entity_aliases (entity, ord, alias, alias_norm) VALUES (?1, ?2, ?3, ?4)",
            params![e.0, i64::try_from(i).unwrap_or(i64::MAX), a, norm(a)],
        )?;
    }
    Ok(())
}

/// Whether an entity id is stored, and whether it was merged away.
#[derive(Debug, PartialEq, Eq)]
enum Standing {
    Unknown,
    Live,
    Merged(String),
}

fn standing(c: &Connection, id: &EntityId) -> Result<Standing, StoreError> {
    let row: Option<Option<String>> = c
        .query_row(
            "SELECT merged_into FROM entities WHERE id = ?1",
            [&id.0],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match row {
        None => Standing::Unknown,
        Some(None) => Standing::Live,
        Some(Some(into)) => Standing::Merged(into),
    })
}

/// The stored entity `id` that was not merged away.
fn live_entity(c: &Connection, id: &EntityId) -> Result<Entity, StoreError> {
    match standing(c, id)? {
        Standing::Unknown => return Err(StoreError::NotFound(format!("entity {}", id.0))),
        Standing::Merged(into) => return invalid(format!("entity {}: merged into {into}", id.0)),
        Standing::Live => {}
    }
    load_entity(c, id)?.ok_or_else(|| StoreError::NotFound(format!("entity {}", id.0)))
}

/// Ids of the other entities of the kind of `e`, not merged away, that one of its names names.
fn namesakes(c: &Connection, e: &Entity) -> Result<Vec<String>, StoreError> {
    let mut st = c.prepare(
        "SELECT id FROM entities WHERE kind = ?1 AND id != ?2 AND merged_into IS NULL
           AND (name_norm = ?3 OR id IN (SELECT entity FROM entity_aliases WHERE alias_norm = ?3))",
    )?;
    let mut ids: Vec<String> = Vec::new();
    for n in std::iter::once(&e.name).chain(&e.aliases) {
        let found = st
            .query_map(params![e.kind.as_str(), e.id.0, norm(n)], |r| r.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        ids.extend(found);
    }
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// Refuses attributes of `e` that name a missing or merged entity or one of the wrong kind.
fn check_refs(c: &Connection, e: &Entity) -> Result<(), StoreError> {
    let refs: Vec<(&str, &EntityId, Option<EntityKind>)> = match &e.attrs {
        Attrs::None | Attrs::Place(_) => Vec::new(),
        Attrs::Preference(p) => vec![
            ("holder", &p.holder, Some(EntityKind::Person)),
            ("object", &p.object, None),
        ],
        Attrs::Visit(v) => std::iter::once(("place", &v.place, Some(EntityKind::Place)))
            .chain(v.with.iter().map(|w| ("with", w, Some(EntityKind::Person))))
            .collect(),
    };
    for (field, target, want) in refs {
        let row: Option<(String, Option<String>)> = c
            .query_row(
                "SELECT kind, merged_into FROM entities WHERE id = ?1",
                [&target.0],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let at = format!("entity {}: {field} {}", e.id.0, target.0);
        let Some((kind, merged)) = row else {
            return invalid(format!("{at} does not exist"));
        };
        if let Some(into) = merged {
            return invalid(format!("{at} was merged into {into}"));
        }
        let kind = EntityKind::parse(&kind)
            .ok_or_else(|| StoreError::Corrupt(format!("entity {}: kind", target.0)))?;
        if let Some(want) = want.filter(|w| *w != kind) {
            return invalid(format!("{at} is a {kind}, not a {want}"));
        }
    }
    Ok(())
}

/// Rewrites every attribute that names `from` to name `into`; returns what it rewrote.
fn redirect_refs(
    tx: &Connection,
    from: &EntityId,
    into: &EntityId,
) -> Result<Vec<Rewrite>, StoreError> {
    let rows: Vec<(String, String)> = tx
        .prepare("SELECT id, attrs FROM entities WHERE attrs IS NOT NULL ORDER BY id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut rewritten = Vec::new();
    for (id, raw) in rows {
        let mut attrs =
            decode_attrs(&raw).ok_or_else(|| StoreError::Corrupt(format!("entity {id}: attrs")))?;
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
    let copies: Vec<(String, String)> = serde_json::from_str(&copies).map_err(|_| bad("copies"))?;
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
        from_aliases: serde_json::from_str(&from_aliases).map_err(|_| bad("from_aliases"))?,
        into_aliases: serde_json::from_str(&into_aliases).map_err(|_| bad("into_aliases"))?,
        repointed: serde_json::from_str(&repointed).map_err(|_| bad("repointed"))?,
        rewritten: serde_json::from_str(&rewritten).map_err(|_| bad("rewritten"))?,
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
            if !swap_refs(&mut attrs, into, from) {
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

/// Pairs of a fact of `from` and a fact of `into` in an entity merge.
type Pairs = Vec<(Fact, Fact)>;

/// The pairs of `moving` and `staying` with one attribute over overlapping validity, by
/// `moving`, then `staying`: those of the same visibility ([`same_visibility`]), which keep the
/// entities apart, and the others, which the merge links.
fn clashes(
    c: &Connection,
    moving: &[Fact],
    staying: &[Fact],
) -> Result<(Pairs, Pairs), StoreError> {
    let (mut clashing, mut linked) = (Vec::new(), Vec::new());
    for f in moving.iter().filter(|f| f.attribute.is_some()) {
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

/// Closes each of `moving` at `at` and writes its copy on `into` with its sources, linking the
/// copy to the facts of `into` that `linked` pairs it with; the copies, in order.
fn move_facts(
    tx: &Connection,
    moving: &[Fact],
    into: &EntityId,
    linked: &[(Fact, Fact)],
    at: UnixTime,
) -> Result<Vec<FactId>, StoreError> {
    let mut copies = Vec::with_capacity(moving.len());
    for f in moving {
        let mut c = f.clone();
        c.id = copy_id(tx, &f.id, at)?;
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

/// Whether the valid times of `a` and `b` overlap.
fn overlap(a: &Fact, b: &Fact) -> bool {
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
fn close(tx: &Connection, f: &Fact, at: UnixTime, by: Option<&FactId>) -> Result<(), StoreError> {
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
fn copy_id(tx: &Connection, id: &FactId, at: UnixTime) -> Result<FactId, StoreError> {
    let base = format!("{}~{at}", id.0);
    let mut cand = base.clone();
    let mut n = 1;
    while exists(tx, "SELECT 1 FROM facts WHERE id = ?1", &cand)? {
        n += 1;
        cand = format!("{base}.{n}");
    }
    Ok(FactId(cand))
}

/// Writes `c`, a closed copy of version `from`, with the vectors and the pin of `from`; returns
/// its id. A copy that is history when recorded (`valid_to` at or before `recorded_at`) has no
/// expiry.
fn write_copy(tx: &Connection, from: &FactId, mut c: Fact) -> Result<FactId, StoreError> {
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

/// Name and aliases of an entity as one FTS column value.
fn entity_names(c: &Connection, e: &EntityId) -> Result<String, StoreError> {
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
fn reindex_entity(tx: &Connection, e: &EntityId) -> Result<(), StoreError> {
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

/// Rewrites the index rows of the non-secret records resolved to `of`, unprocessed or from a
/// curated document, with the names of `named_by`. Other processed records keep theirs: they
/// answer only requests before their processing.
fn reindex_seeds(tx: &Connection, of: &EntityId, named_by: &EntityId) -> Result<(), StoreError> {
    let sql = format!(
        "SELECT {SEED_COLS} FROM seedbed s
         WHERE (s.processed_at IS NULL OR {document}) AND s.entity = ?1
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
fn index_seed(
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
fn index_row(tx: &Connection, rowid: i64, text: &str, names: &str) -> Result<(), StoreError> {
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

fn encode_vector(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn decode_vector(b: &[u8]) -> Option<Vec<f32>> {
    if !b.len().is_multiple_of(4) {
        return None;
    }
    Some(
        b.as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect(),
    )
}

fn source_kind_str(k: SourceKind) -> &'static str {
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

fn query_facts(
    c: &Connection,
    sql: &str,
    p: impl rusqlite::Params,
) -> Result<Vec<Fact>, StoreError> {
    let mut st = c.prepare(sql)?;
    let rows = st.query_map(p, raw_fact)?;
    rows.map(|r| decode_fact(r?)).collect()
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

fn load_fact(c: &Connection, id: &FactId) -> Result<Option<Fact>, StoreError> {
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
}

/// The rows of `forget_queue` that `tail`, the query's clauses after `FROM`, selects.
fn query_queue(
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
fn query_seeds(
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
        })
    })?;
    rows.map(|r| decode_seed(r?)).collect()
}

fn decode_seed(raw: RawSeed) -> Result<SeedRecord, StoreError> {
    let bad = |what: &str| StoreError::Corrupt(format!("record {}: {what}", raw.seq));
    let candidate: c7::ProposeRequest =
        serde_json::from_str(&raw.candidate).map_err(|_| bad("candidate"))?;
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
        (Some(at), Some(o)) => Some((at, serde_json::from_str(&o).map_err(|_| bad("outcome"))?)),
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

pub(crate) fn load_entity(c: &Connection, id: &EntityId) -> Result<Option<Entity>, StoreError> {
    let row: Option<(String, String, Option<String>, Option<String>)> = c
        .query_row(
            "SELECT kind, name, domain, attrs FROM entities WHERE id = ?1",
            [&id.0],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((kind, name, domain, attrs)) = row else {
        return Ok(None);
    };
    let bad = |what: &str| StoreError::Corrupt(format!("entity {}: {what}", id.0));
    let kind = EntityKind::parse(&kind).ok_or_else(|| bad("kind"))?;
    let attrs = match attrs {
        None => Attrs::None,
        Some(s) => decode_attrs(&s).ok_or_else(|| bad("attrs"))?,
    };
    let aliases = c
        .prepare("SELECT alias FROM entity_aliases WHERE entity = ?1 ORDER BY ord")?
        .query_map([&id.0], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(Some(Entity {
        id: id.clone(),
        kind,
        name,
        aliases,
        domain,
        attrs,
    }))
}

fn encode_attrs(a: &Attrs) -> Option<String> {
    let v = match a {
        Attrs::None => return None,
        Attrs::Place(p) => json!({
            "type": "place",
            "osm_id": p.osm_id,
            "lat_lon": p.lat_lon.map(|(a, b)| [a, b]),
        }),
        Attrs::Preference(p) => json!({
            "type": "preference",
            "holder": p.holder.0,
            "object": p.object.0,
            "polarity": match p.polarity { Polarity::Like => "like", Polarity::Dislike => "dislike" },
            "weight": p.weight,
            "hardness": match p.hardness { Hardness::Hard => "hard", Hardness::Soft => "soft" },
        }),
        Attrs::Visit(v) => json!({
            "type": "visit",
            "place": v.place.0,
            "at": v.at,
            "rating": v.rating,
            "with": v.with.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(),
        }),
    };
    Some(v.to_string())
}

fn decode_attrs(s: &str) -> Option<Attrs> {
    let v: Value = serde_json::from_str(s).ok()?;
    let str_of = |k: &str| v.get(k)?.as_str().map(str::to_owned);
    match v.get("type")?.as_str()? {
        "place" => {
            let lat_lon = match v.get("lat_lon")? {
                Value::Null => None,
                Value::Array(a) if a.len() == 2 => Some((a[0].as_f64()?, a[1].as_f64()?)),
                _ => return None,
            };
            Some(Attrs::Place(PlaceAttrs {
                osm_id: str_of("osm_id"),
                lat_lon,
            }))
        }
        "preference" => {
            #[allow(clippy::cast_possible_truncation)]
            let weight = v.get("weight")?.as_f64()? as f32;
            Some(Attrs::Preference(PreferenceAttrs {
                holder: EntityId(str_of("holder")?),
                object: EntityId(str_of("object")?),
                polarity: match v.get("polarity")?.as_str()? {
                    "like" => Polarity::Like,
                    "dislike" => Polarity::Dislike,
                    _ => return None,
                },
                weight,
                hardness: match v.get("hardness")?.as_str()? {
                    "hard" => Hardness::Hard,
                    "soft" => Hardness::Soft,
                    _ => return None,
                },
            }))
        }
        "visit" => {
            let rating = match v.get("rating")? {
                Value::Null => None,
                r => Some(u8::try_from(r.as_u64()?).ok()?),
            };
            let with = v
                .get("with")?
                .as_array()?
                .iter()
                .map(|e| e.as_str().map(|s| EntityId(s.to_owned())))
                .collect::<Option<_>>()?;
            Some(Attrs::Visit(VisitAttrs {
                place: EntityId(str_of("place")?),
                at: v.get("at")?.as_i64()?,
                rating,
                with,
            }))
        }
        _ => None,
    }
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
        let owner = view(&Viewer::Owner, 6);
        let one = plan(&store, &vectors_sql(true, &owner.facts), Some("e"));
        assert!(
            one.iter().any(|d| d.contains("facts_entity")),
            "a scan of every vector of the model: {one:?}"
        );
        let all = plan(&store, &vectors_sql(false, &owner.facts), None);
        assert!(!all.iter().any(|d| d.contains("facts_entity")), "{all:?}");
    }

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

    #[test]
    fn vector_blob_round_trip() {
        let v = [1.0_f32, -0.5, 3.25];
        assert_eq!(decode_vector(&encode_vector(&v)).as_deref(), Some(&v[..]));
        assert_eq!(decode_vector(&[0, 1, 2]), None);
    }
}
