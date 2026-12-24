//! The schema of the store's file: every table of the garden, the ones other modules write
//! included, under one `user_version`, and its steps from the version v0.1.0-alpha.9 writes.

use rusqlite::{Connection, TransactionBehavior};

use super::{StoreError, invalid};

/// Page cache of 128 KiB, no memory map and temporary tables on disk for every file
/// connection: the daemon keeps three of them, its writer and two readers, inside the 4 MiB peak
/// RSS of ADR-0047 section 7.
pub(super) const MEMORY_BOUND: &str =
    "PRAGMA cache_size = -128; PRAGMA mmap_size = 0; PRAGMA temp_store = FILE;";

/// `PRAGMA user_version` of the schema this code creates and reads: `SCHEMA`, `SCHEMA_18`,
/// `SCHEMA_19`, `SCHEMA_20`, `SCHEMA_21`, `SCHEMA_22`, `SCHEMA_23`, `SCHEMA_24`, then `SCHEMA_25`.
/// A store of [`ALPHA9_VERSION`], `MERGE_JOURNAL_VERSION`, `SOURCES_VERSION`, `JOURNAL_VERSION`,
/// `LINKS_VERSION`, `MARKS_VERSION`, `SAID_AT_VERSION` or `SPLITS_VERSION` is upgraded to it at
/// open; an older one is refused.
pub const SCHEMA_VERSION: i64 = 25;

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

/// `PRAGMA user_version` of the stores whose schema ends with `SCHEMA_21`, which added the
/// links of facts.
const LINKS_VERSION: i64 = 21;

/// `PRAGMA user_version` of the stores whose schema ends with `SCHEMA_22`, which added the
/// marks of important people.
const MARKS_VERSION: i64 = 22;

/// `PRAGMA user_version` of the stores whose schema ends with `SCHEMA_23`, which added the times
/// of the statements.
const SAID_AT_VERSION: i64 = 23;

/// `PRAGMA user_version` of the stores whose schema ends with `SCHEMA_24`, which added the
/// journal of the splits.
const SPLITS_VERSION: i64 = 24;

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

/// What schema 22 adds: the owner's marks of important people ([`crate::people`]), empty after
/// an upgrade, and more kinds of the decision journal, which keeps its rows. SQLite cannot alter
/// a `CHECK`, so the journal is written again under its name.
const SCHEMA_22: &str = r"
-- One row per entity the owner marked; a merge leaves it on that entity.
CREATE TABLE IF NOT EXISTS important_people (
    entity TEXT PRIMARY KEY REFERENCES entities(id)
) STRICT;
ALTER TABLE decision_journal RENAME TO decision_journal_21;
-- `answer` is reserved.
CREATE TABLE decision_journal (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    by TEXT NOT NULL,
    kind TEXT NOT NULL
        CHECK (kind IN ('merge', 'unmerge', 'place_verdict', 'forget', 'answer',
            'person_important', 'split', 'unsplit')),
    payload TEXT NOT NULL
) STRICT;
INSERT INTO decision_journal (id, at, by, kind, payload)
    SELECT id, at, by, kind, payload FROM decision_journal_21;
DROP TABLE decision_journal_21;
CREATE TRIGGER decision_journal_no_update BEFORE UPDATE ON decision_journal
BEGIN SELECT RAISE(ABORT, 'the decision journal is append-only'); END;
CREATE TRIGGER decision_journal_no_delete BEFORE DELETE ON decision_journal
BEGIN SELECT RAISE(ABORT, 'the decision journal is append-only'); END;
";

/// What schema 23 adds: when the statement of a proposal was made, which
/// [`crate::edge::stated_at`] reads of the duplicates. A row written before has none.
const SCHEMA_23: &str = "ALTER TABLE edge_proposal ADD COLUMN said_at INTEGER;";

/// Finds the column of [`SCHEMA_23`], which SQLite cannot add only where it is missing.
const HAS_SAID_AT: &str = "SELECT 1 FROM pragma_table_info('edge_proposal') WHERE name = 'said_at'";

/// What schema 24 adds: the journal of the splits of entities, empty after an upgrade.
const SCHEMA_24: &str = r"
-- One row per split with what its undo needs: whether it created `into_entity`, the facts it
-- moved as a JSON array of pairs of the original and its copy, and the payload its entries of
-- `decision_journal` carry.
CREATE TABLE IF NOT EXISTS split_journal (
    id INTEGER PRIMARY KEY,
    entity TEXT NOT NULL REFERENCES entities(id),
    into_entity TEXT NOT NULL REFERENCES entities(id),
    created INTEGER NOT NULL CHECK (created IN (0, 1)),
    at INTEGER NOT NULL,
    asked_by TEXT NOT NULL,
    reason TEXT,
    copies TEXT NOT NULL,
    payload TEXT NOT NULL,
    undone_at INTEGER,
    undone_by TEXT,
    CHECK (undone_at IS NULL OR undone_at >= at),
    CHECK ((undone_at IS NULL) = (undone_by IS NULL))
) STRICT;
";

/// What schema 25 adds: the summaries of people the night wrote, empty after an upgrade.
const SCHEMA_25: &str = r"
-- One row per person; `basis` marks the set of facts the summary was written from and
-- `statements` is the JSON array of its C7 `SummaryStatement`s. Derived data: a move of facts off
-- or onto the entity deletes the row.
CREATE TABLE IF NOT EXISTS person_summaries (
    entity TEXT PRIMARY KEY REFERENCES entities(id),
    basis TEXT NOT NULL,
    statements TEXT NOT NULL,
    model TEXT NOT NULL,
    prompt_version TEXT NOT NULL,
    written_at INTEGER NOT NULL
) STRICT;
";

/// Creates [`SCHEMA`], [`SCHEMA_18`], [`SCHEMA_19`], [`SCHEMA_20`], [`SCHEMA_21`], [`SCHEMA_22`],
/// [`SCHEMA_23`], [`SCHEMA_24`] and [`SCHEMA_25`] in an empty database (`user_version` 0) and adds
/// the later ones to a store of [`ALPHA9_VERSION`], [`MERGE_JOURNAL_VERSION`], [`SOURCES_VERSION`],
/// [`JOURNAL_VERSION`], [`LINKS_VERSION`], [`MARKS_VERSION`], [`SAID_AT_VERSION`] or
/// [`SPLITS_VERSION`], each in one immediate transaction, so a failed change leaves the store as it
/// was; opens a store of [`SCHEMA_VERSION`] as it is and refuses any other.
pub(super) fn create(conn: &mut Connection) -> Result<(), StoreError> {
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
        LINKS_VERSION,
        MARKS_VERSION,
        SAID_AT_VERSION,
        SPLITS_VERSION,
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
    tx.execute_batch(SCHEMA_22)?;
    if !tx.prepare(HAS_SAID_AT)?.exists([])? {
        tx.execute_batch(SCHEMA_23)?;
    }
    tx.execute_batch(SCHEMA_24)?;
    tx.execute_batch(SCHEMA_25)?;
    tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
    tx.commit()?;
    Ok(())
}

pub(super) fn user_version(c: &Connection) -> Result<i64, StoreError> {
    Ok(c.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}
