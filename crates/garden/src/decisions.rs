//! The owner's decision journal (ADR-0178 section 10): one append-only row of
//! `decision_journal` per merge, unmerge, place verdict, forget and change of a person's
//! `important` mark the owner made, and per merge of two kinds, split and undo of a split whoever
//! judged it, written in the unit of work of the decision. Its payload names entities, places,
//! seedbed records and the facts of a split by stable keys that survive a rebuild of the garden
//! from the archive, never by row, entity or fact ids. A rebuilt garden takes the journal of the
//! old one through [`Store::apply_decisions`].

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::edge::{EdgeConfig, EdgeError, normalise, seed_ref};
use crate::merge;
use crate::model::{Entity, EntityId, EntityKind, Fact, FactId, UnixTime};
use crate::people;
use crate::places::{self, Bed, BedError, Said, VerdictWrite};
use crate::store::{
    ForgetRef, MergeOrigin, SplitInto, SplitOrder, Store, StoreError, load_entity, merge_keys, norm,
};
use crate::wire::c7;

/// The owner as a merge's `asked_by` or `judge` names them, and the `by` of the decisions that
/// carry no command of the owner's.
pub const OWNER: &str = "owner";

/// What a decision of the journal decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DecisionKind {
    /// Two entities are one.
    Merge,
    /// A merge is reversed.
    Unmerge,
    /// A verdict about a place of the bed.
    PlaceVerdict,
    /// Refs are forgotten, or brought back with `undo`.
    Forget,
    /// An answer to a question of the gardener.
    Answer,
    /// The `important` mark of a person is set or cleared.
    PersonImportant,
    /// Facts of an entity are another entity's.
    Split,
    /// A split is reversed.
    Unsplit,
}

impl DecisionKind {
    /// The stored name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Unmerge => "unmerge",
            Self::PlaceVerdict => "place_verdict",
            Self::Forget => "forget",
            Self::Answer => "answer",
            Self::PersonImportant => "person_important",
            Self::Split => "split",
            Self::Unsplit => "unsplit",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        [
            Self::Merge,
            Self::Unmerge,
            Self::PlaceVerdict,
            Self::Forget,
            Self::Answer,
            Self::PersonImportant,
            Self::Split,
            Self::Unsplit,
        ]
        .into_iter()
        .find(|k| k.as_str() == s)
    }
}

/// A row of the decision journal.
#[derive(Clone, Debug, PartialEq)]
pub struct Decision {
    /// Its key from 1, in the order written.
    pub id: i64,
    /// When it was decided.
    pub at: UnixTime,
    /// Who decided: `owner`, the owner's command, or `night` for a merge or a split judged at
    /// night.
    pub by: String,
    /// What it decided.
    pub kind: DecisionKind,
    /// Its stable keys, a JSON object.
    pub payload: Value,
}

/// A decision of the store that no stable key can name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unkeyed {
    /// Its kind.
    pub kind: DecisionKind,
    /// The row of the store it is, such as `seed mark 3`.
    pub decision: String,
    /// Why no key can be built.
    pub why: String,
}

/// What [`Store::export_decisions`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exported {
    /// Entries written, per kind.
    pub written: BTreeMap<DecisionKind, usize>,
    /// Decisions whose entry the journal already held, per kind.
    pub present: BTreeMap<DecisionKind, usize>,
    /// Decisions without a stable key, written nowhere.
    pub unkeyed: Vec<Unkeyed>,
}

impl Exported {
    /// The report as one JSON object: the counts per kind and each decision without a key.
    pub fn to_json(&self) -> Value {
        let counts = |m: &BTreeMap<DecisionKind, usize>| -> Value {
            m.iter().map(|(k, n)| (k.as_str(), *n)).collect()
        };
        let mut unkeyed: BTreeMap<DecisionKind, usize> = BTreeMap::new();
        for u in &self.unkeyed {
            *unkeyed.entry(u.kind).or_default() += 1;
        }
        let listed: Vec<Value> = self
            .unkeyed
            .iter()
            .map(|u| json!({"kind": u.kind.as_str(), "decision": u.decision, "why": u.why}))
            .collect();
        json!({
            "written": counts(&self.written),
            "present": counts(&self.present),
            "unkeyed": counts(&unkeyed),
            "unkeyed_decisions": listed,
        })
    }
}

/// What [`Store::apply_decisions`] did with one entry of the old journal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Performed again, with its own journal entry.
    Applied,
    /// A split performed again, but for the facts it says stay where they were.
    AppliedInPart(String),
    /// Its effect already held; nothing was written.
    Present,
    /// What it names is not in the store yet; a later run applies it.
    Pending(String),
    /// The store refused it, or a key names more than one entity, place or record.
    Refused(String),
}

/// One entry of the old journal and what became of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replayed {
    /// The entry's id in the old journal.
    pub id: i64,
    /// Its kind.
    pub kind: DecisionKind,
    /// What became of it.
    pub outcome: Outcome,
}

/// What [`Store::apply_decisions`] did, entry by entry in the old journal's order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// Every entry of the old journal.
    pub entries: Vec<Replayed>,
}

impl Applied {
    /// The report as lines without fact text: `applied <n> present <n> pending <n> refused <n>`,
    /// then one line per entry applied in part, pending or refused with its id, kind, outcome and
    /// reason; one applied in part counts as applied.
    pub fn lines(&self) -> Vec<String> {
        let (mut applied, mut present, mut pending, mut refused) = (0, 0, 0, 0);
        let mut left = Vec::new();
        for e in &self.entries {
            let (outcome, why) = match &e.outcome {
                Outcome::Applied => {
                    applied += 1;
                    continue;
                }
                Outcome::AppliedInPart(why) => {
                    applied += 1;
                    ("applied", why)
                }
                Outcome::Present => {
                    present += 1;
                    continue;
                }
                Outcome::Pending(why) => {
                    pending += 1;
                    ("pending", why)
                }
                Outcome::Refused(why) => {
                    refused += 1;
                    ("refused", why)
                }
            };
            left.push(format!("{} {} {outcome}: {why}", e.id, e.kind.as_str()));
        }
        let mut out = vec![format!(
            "applied {applied} present {present} pending {pending} refused {refused}"
        )];
        out.extend(left);
        out
    }
}

/// Appends a decision to the journal over `c`, in the caller's unit of work.
pub(crate) fn record(
    c: &Connection,
    at: UnixTime,
    by: &str,
    kind: DecisionKind,
    payload: &Value,
) -> Result<(), StoreError> {
    c.execute(
        "INSERT INTO decision_journal (at, by, kind, payload) VALUES (?1, ?2, ?3, ?4)",
        params![at, by, kind.as_str(), payload.to_string()],
    )?;
    Ok(())
}

/// Whether the owner asked for the merge of `origin` or judged it; a rebuild derives every other
/// merge of one kind again.
pub(crate) fn owner_asked(origin: &MergeOrigin) -> bool {
    origin.by == OWNER || origin.judge.as_deref() == Some(OWNER)
}

/// The stable key of an entity: its kind, its name as stored and its aliases after `norm`,
/// sorted, each once.
fn entity_key(kind: EntityKind, name: &str, aliases: &[String]) -> Result<Value, StoreError> {
    if norm(name).is_empty() {
        return Err(StoreError::Invalid(format!(
            "a {kind} without a name has no stable key"
        )));
    }
    let mut aliases: Vec<String> = aliases.iter().map(|a| norm(a)).collect();
    crate::sort::sort(&mut aliases);
    aliases.dedup();
    Ok(json!({"kind": kind.as_str(), "name": name, "aliases": aliases}))
}

/// The payload of a merge, or of its unmerge, of the entity `from` into `into`, each its kind,
/// its name and its aliases before the merge.
pub(crate) fn merge_payload(
    from: (EntityKind, &str, &[String]),
    into: (EntityKind, &str, &[String]),
) -> Result<Value, StoreError> {
    Ok(json!({
        "from": entity_key(from.0, from.1, from.2)?,
        "into": entity_key(into.0, into.1, into.2)?,
    }))
}

/// The payload of a forget of `refs` for `reason`, or of its undo: each ref as given, a `seed:`
/// ref with the `source_ref` and text of its record, by which a rebuilt garden finds it again.
pub(crate) fn forget_payload(
    c: &Connection,
    refs: &[ForgetRef],
    reason: Option<&str>,
    undo: bool,
) -> Result<Value, StoreError> {
    let refs = refs
        .iter()
        .map(|r| ref_key(c, r))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"refs": refs, "reason": reason, "undo": undo}))
}

/// The payload of a set (`important`) or clear of the mark of the person `e`.
pub(crate) fn important_payload(e: &Entity, important: bool) -> Result<Value, StoreError> {
    Ok(json!({
        "person": entity_key(e.kind, &e.name, &e.aliases)?,
        "important": important,
    }))
}

/// The payload of a split that moved `moved`, now closed, from `from` to `into`, or of its undo:
/// the keys of both entities, the reason, and per fact its text and the keys of its sources. A
/// source is `all` only when this split moved every fact it gave `from` ([`source_key`]). For an
/// entity the split created, `created` holds its aliases as written and how many live entities of
/// its kind other than `from` had its name before (`namesakes`).
pub(crate) fn split_payload(
    s: &Store,
    from: &Entity,
    into: &Entity,
    namesakes: Option<usize>,
    moved: &[(FactId, Fact)],
    reason: Option<&str>,
) -> Result<Value, StoreError> {
    let shared = shared_sources(s.conn(), &from.id)?;
    let mut keys: BTreeMap<String, Value> = BTreeMap::new();
    let mut facts = Vec::with_capacity(moved.len());
    for (id, f) in moved {
        let mut sources: Vec<Value> = Vec::new();
        for source in s.sources(id)? {
            let r = source.source_ref;
            let key = if let Some(known) = keys.get(&r) {
                known.clone()
            } else {
                let key = source_key(s.conn(), &from.id, &r, &shared)?;
                keys.insert(r, key.clone());
                key
            };
            if !sources.contains(&key) {
                sources.push(key);
            }
        }
        facts.push(json!({"text": f.text, "sources": sources}));
    }
    let created = namesakes.map(|n| json!({"aliases": into.aliases, "namesakes": n}));
    Ok(json!({
        "from": entity_key(from.kind, &from.name, &from.aliases)?,
        "into": entity_key(into.kind, &into.name, &into.aliases)?,
        "created": created,
        "facts": facts,
        "reason": reason,
    }))
}

/// The key of the source `r` of facts a split moved off `from`: `ref`, or for a `seed:` ref the
/// `seed` of [`ref_key`]; and `all`, whether this split moved every fact the source gave `from`:
/// `from` has no current fact of it left and the source is not one of `shared`, those of
/// [`shared_sources`].
fn source_key(
    c: &Connection,
    from: &EntityId,
    r: &str,
    shared: &[Value],
) -> Result<Value, StoreError> {
    let mut key = match r.strip_prefix("seed:").and_then(|seq| seq.parse().ok()) {
        Some(seq) => json!({"seed": ref_key(c, &ForgetRef::Seed(seq))?["seed"]}),
        None => json!({"ref": r}),
    };
    key["all"] = json!(false);
    if shared.contains(&key) {
        return Ok(key);
    }
    let all: bool = c.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM facts f JOIN fact_sources s ON s.fact = f.id
             WHERE f.entity = ?1 AND f.superseded_at IS NULL AND s.source_ref = ?2)",
        [&from.0, r],
        |row| row.get(0),
    )?;
    key["all"] = json!(all);
    Ok(key)
}

/// The keys, each with `all` false, of the sources whose facts the splits not undone divide
/// between `e` and another entity: every source of a split off `e`, and of a split onto `e` those
/// it moved in part. An entity merged into `e` counts as `e`.
fn shared_sources(c: &Connection, e: &EntityId) -> Result<Vec<Value>, StoreError> {
    let rows: Vec<(i64, String, bool)> = c
        .prepare(
            "SELECT j.id, j.payload, coalesce(f.merged_into, f.id) = ?1
             FROM split_journal j
             JOIN entities f ON f.id = j.entity JOIN entities t ON t.id = j.into_entity
             WHERE j.undone_at IS NULL AND (coalesce(f.merged_into, f.id) = ?1)
                 <> (coalesce(t.merged_into, t.id) = ?1)",
        )?
        .query_map([&e.0], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let mut out = Vec::new();
    for (id, payload, off) in rows {
        let bad = || StoreError::Corrupt(format!("split {id}: payload"));
        let mut payload: Value = serde_json::from_slice(payload.as_bytes()).map_err(|_| bad())?;
        for fact in payload["facts"].as_array_mut().ok_or_else(bad)? {
            for key in fact["sources"].as_array_mut().ok_or_else(bad)? {
                if off {
                    key["all"] = json!(false);
                }
                if key["all"] == Value::Bool(false) {
                    out.push(key.take());
                }
            }
        }
    }
    Ok(out)
}

fn ref_key(c: &Connection, r: &ForgetRef) -> Result<Value, StoreError> {
    let ForgetRef::Seed(seq) = r else {
        return Ok(json!({"ref": r.text()}));
    };
    let candidate: String = c
        .query_row(
            "SELECT candidate FROM seedbed WHERE seq = ?1",
            [*seq],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound(r.text()))?;
    let said: c7::ProposeRequest = serde_json::from_slice(candidate.as_bytes())
        .map_err(|_| StoreError::Corrupt(format!("{}: candidate", r.text())))?;
    if said.source_ref.trim().is_empty() || said.fact.trim().is_empty() {
        return Err(StoreError::Invalid(format!(
            "{}: a record without a source_ref or text has no stable key",
            r.text()
        )));
    }
    Ok(json!({
        "ref": r.text(),
        "seed": {"source_ref": said.source_ref, "text": said.fact},
    }))
}

/// The stable key of the bed's place `id`: its entity key with its current `osm_id` and
/// `location`, what the dedup rule of ADR-0080 section 6 finds a place by.
fn place_key(c: &Connection, id: &EntityId) -> Result<Value, StoreError> {
    let e = load_entity(c, id)?.ok_or_else(|| StoreError::NotFound(format!("entity {}", id.0)))?;
    let mut key = entity_key(e.kind, &e.name, &e.aliases)?;
    for attr in ["osm_id", "location"] {
        let value: Option<String> = c
            .query_row(
                "SELECT value FROM bed_attr WHERE entity = ?1 AND key = ?2",
                params![id.0, attr],
                |r| r.get(0),
            )
            .optional()?;
        key[attr] = json!(value);
    }
    Ok(key)
}

/// The payload of the verdict `v` about the bed's `place`, as the bed stores it.
pub(crate) fn verdict_payload(
    c: &Connection,
    place: &EntityId,
    v: &VerdictWrite<'_>,
) -> Result<Value, StoreError> {
    let better_than = v.better_than.map(|b| place_key(c, b)).transpose()?;
    Ok(json!({
        "place": place_key(c, place)?,
        "verdict": v.verdict,
        "note": v.note,
        "said_at": v.said_at,
        "source_ref": v.source_ref,
        "better_than": better_than,
    }))
}

/// A decision the export found in the store, with its payload or why it has none.
struct Found {
    at: UnixTime,
    by: String,
    kind: DecisionKind,
    decision: String,
    payload: Result<Value, StoreError>,
}

impl Store {
    /// Every decision of the journal, in the order written.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn decisions(&self) -> Result<Vec<Decision>, StoreError> {
        let mut st = self
            .conn()
            .prepare("SELECT id, at, by, kind, payload FROM decision_journal ORDER BY id")?;
        let mut rows = st.query([])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let (kind, payload): (String, String) = (r.get(3)?, r.get(4)?);
            let bad = |what: &str| StoreError::Corrupt(format!("decision {id}: {what}"));
            out.push(Decision {
                id,
                at: r.get(1)?,
                by: r.get(2)?,
                kind: DecisionKind::parse(&kind).ok_or_else(|| bad("kind"))?,
                payload: serde_json::from_slice(payload.as_bytes()).map_err(|_| bad("payload"))?,
            });
        }
        Ok(out)
    }

    /// Writes a journal entry, in one unit of work and in the order decided, for each owner
    /// decision the store holds: the owner's merges, the unmerges, the splits and their undos, the
    /// live marks of seedbed records, the other refs of the forget queue and the verdicts of the
    /// places bed. The mark of a person and a merge of two kinds always come with their entry. A
    /// decision an entry of the journal already covers is counted as present, so a second export
    /// writes nothing; a split made again after its undo needs an entry of its own. A decision
    /// without a stable key is listed and written nowhere.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row; nothing is written then.
    pub fn export_decisions(&mut self) -> Result<Exported, StoreError> {
        self.atomically(|s| {
            let c = s.conn();
            let mut found = owner_merges(c)?;
            found.extend(unmerges(c)?);
            found.extend(splits(c)?);
            found.extend(live_marks(c)?);
            found.extend(queued_refs(c)?);
            found.extend(place_verdicts(c)?);
            crate::sort::sort_by(&mut found, |a, b| a.at.cmp(&b.at));
            let mut out = Exported::default();
            let mut earlier: Vec<(DecisionKind, Value)> = Vec::new();
            for f in found {
                match f.payload {
                    Ok(payload) => {
                        let repeats = earlier
                            .iter()
                            .filter(|(kind, p)| *kind == f.kind && *p == payload)
                            .count();
                        let tally = if journaled(c, f.kind, &payload)? > repeats {
                            &mut out.present
                        } else {
                            record(c, f.at, &f.by, f.kind, &payload)?;
                            &mut out.written
                        };
                        *tally.entry(f.kind).or_default() += 1;
                        if matches!(f.kind, DecisionKind::Split | DecisionKind::Unsplit) {
                            earlier.push((f.kind, payload));
                        }
                    }
                    Err(StoreError::Invalid(why)) => out.unkeyed.push(Unkeyed {
                        kind: f.kind,
                        decision: f.decision,
                        why,
                    }),
                    Err(e) => return Err(e),
                }
            }
            Ok(out)
        })
    }

    /// Exports the journal of `old` ([`Store::export_decisions`]), then performs each of its
    /// entries again in this store, in the old journal's order, each in its own unit of work at
    /// transaction time `at` through the owner function that recorded it, so this store gets the
    /// same effects and its own entries (ADR-0178 section 10). An entry whose effect already
    /// holds is present and writes nothing, so a second run applies nothing new.
    ///
    /// # Errors
    ///
    /// SQLite errors, an undecodable row, or an export that failed; the entries applied before
    /// the failure stay applied.
    pub fn apply_decisions(
        &mut self,
        old: &mut Store,
        at: UnixTime,
    ) -> Result<Applied, StoreError> {
        old.export_decisions()?;
        let journal = old.decisions()?;
        let mut out = Applied::default();
        for (i, d) in journal.iter().enumerate() {
            // A decision the old journal holds twice, such as a merge of a pair after its
            // unmerge, is present only when the store holds it twice.
            let nth = journal[..=i]
                .iter()
                .filter(|e| e.kind == d.kind && covers(d.kind, &e.payload, &d.payload))
                .count();
            let outcome = match self.atomically(|s| replay(s, d, nth, at)) {
                Ok(outcome) => outcome,
                Err(StoreError::Invalid(why) | StoreError::NotFound(why)) => Outcome::Refused(why),
                Err(e) => return Err(e),
            };
            out.entries.push(Replayed {
                id: d.id,
                kind: d.kind,
                outcome,
            });
        }
        Ok(out)
    }
}

/// How a stable key resolved in the store.
enum Lookup<T> {
    One(T),
    Missing,
    Many(usize),
}

impl<T> Lookup<T> {
    fn of(mut found: Vec<T>) -> Self {
        match found.len() {
            0 => Self::Missing,
            1 => Self::One(found.swap_remove(0)),
            n => Self::Many(n),
        }
    }

    /// The one match, else the entry's outcome: `pending` without a match, `refused` with more.
    fn one(self, what: &str) -> Result<T, Outcome> {
        match self {
            Self::One(t) => Ok(t),
            Self::Missing => Err(Outcome::Pending(format!("{what}: no match"))),
            Self::Many(n) => Err(Outcome::Refused(format!("{what}: {n} matches"))),
        }
    }
}

/// Performs the old journal's decision `d`, the `nth` of its kind on its keys, again at `at`.
fn replay(s: &mut Store, d: &Decision, nth: usize, at: UnixTime) -> Result<Outcome, StoreError> {
    match d.kind {
        DecisionKind::Merge => replay_merge(s, d, nth, at),
        DecisionKind::Unmerge => replay_unmerge(s, d, nth, at),
        DecisionKind::PlaceVerdict => replay_verdict(s, &d.payload, at),
        DecisionKind::Forget => replay_forget(s, d, nth, at),
        DecisionKind::Answer => Ok(Outcome::Refused("answers are not applied".into())),
        DecisionKind::PersonImportant => replay_important(s, d, nth, at),
        DecisionKind::Split => replay_split(s, d, nth, at),
        DecisionKind::Unsplit => replay_unsplit(s, d, nth, at),
    }
}

/// A merge of the key `from` into `into`: present when the store already holds `nth` merges of
/// their names that a journal keeps (the owner's, and every one of two kinds), or when both name
/// one entity; else [`Store::merge_entities`], or for keys of two kinds [`merge::merge_settled`]
/// with the judge of the payload.
fn replay_merge(
    s: &mut Store,
    d: &Decision,
    nth: usize,
    at: UnixTime,
) -> Result<Outcome, StoreError> {
    let (from_key, into_key) = (&d.payload["from"], &d.payload["into"]);
    let two_kinds = kind_and_name(from_key)?.0 != kind_and_name(into_key)?.0;
    let kept = merges_between(s.conn(), from_key, into_key)?
        .iter()
        .filter(|m| m.owner || two_kinds)
        .count();
    if kept >= nth {
        return Ok(Outcome::Present);
    }
    let from = match entity_of_key(s, from_key)? {
        Lookup::Missing if two_kinds && merged_away(s.conn(), from_key, into_key)? => {
            return Ok(Outcome::Present);
        }
        found => match found.one("from") {
            Ok(id) => id,
            Err(left) => return Ok(left),
        },
    };
    let into = match entity_of_key(s, into_key)?.one("into") {
        Ok(id) => id,
        Err(left) => return Ok(left),
    };
    if from == into {
        return Ok(Outcome::Present);
    }
    if two_kinds {
        let origin = MergeOrigin {
            by: d.by.clone(),
            judge: d.payload["judge"].as_str().map(str::to_owned),
            reason: d.payload["reason"].as_str().map(str::to_owned),
        };
        let (merged, _) = merge::merge_settled(s, EdgeConfig::default(), &from, &into, &origin, at)
            .map_err(edge_error)?;
        merged?;
        return Ok(Outcome::Applied);
    }
    let origin = if d.by == OWNER {
        MergeOrigin::new(OWNER)
    } else {
        MergeOrigin {
            by: d.by.clone(),
            judge: Some(OWNER.to_owned()),
            reason: None,
        }
    };
    s.merge_entities(&from, &into, &origin, at)?;
    Ok(Outcome::Applied)
}

/// Whether an entity of the kind and name of the key `from` was merged away into the live entity
/// the key `into` names. A survivor of another kind bears that name, but the key does not find it.
fn merged_away(c: &Connection, from: &Value, into: &Value) -> Result<bool, StoreError> {
    let ((from_kind, from), (into_kind, into)) = (kind_and_name(from)?, kind_and_name(into)?);
    Ok(c.query_row(
        "SELECT EXISTS (
             SELECT 1 FROM entities f JOIN entities t ON t.id = f.merged_into
             WHERE f.kind = ?1 AND f.name_norm = ?2 AND t.kind = ?3
                 AND (t.name_norm = ?4 OR EXISTS (SELECT 1 FROM entity_aliases a
                     WHERE a.entity = t.id AND a.alias_norm = ?4)))",
        params![
            from_kind.as_str(),
            norm(from),
            into_kind.as_str(),
            norm(into)
        ],
        |r| r.get(0),
    )?)
}

/// An unmerge of the key `from` from `into`: present when the store already holds `nth`
/// undone merges of their names; pending while it holds no merge of them to undo; else
/// [`Store::unmerge`] of that one merge.
fn replay_unmerge(
    s: &mut Store,
    d: &Decision,
    nth: usize,
    at: UnixTime,
) -> Result<Outcome, StoreError> {
    let merges = merges_between(s.conn(), &d.payload["from"], &d.payload["into"])?;
    if merges.iter().filter(|m| m.undone).count() >= nth {
        return Ok(Outcome::Present);
    }
    let live: Vec<i64> = merges.iter().filter(|m| !m.undone).map(|m| m.id).collect();
    match Lookup::of(live).one("merge to undo") {
        Ok(id) => {
            s.unmerge(id, &d.by, at)?;
            Ok(Outcome::Applied)
        }
        Err(left) => Ok(left),
    }
}

/// A verdict about the place of the key `place`: present when the place has a verdict of its
/// `source_ref`; else [`Bed::verdict`].
fn replay_verdict(s: &mut Store, p: &Value, at: UnixTime) -> Result<Outcome, StoreError> {
    let place = match place_of_key(s, &p["place"])?.one("place") {
        Ok(id) => id,
        Err(left) => return Ok(left),
    };
    let source_ref = text(p, "source_ref")?;
    let said: bool = s.conn().query_row(
        "SELECT EXISTS (SELECT 1 FROM bed_verdict WHERE entity = ?1 AND source_ref = ?2)",
        params![place.0, source_ref],
        |r| r.get(0),
    )?;
    if said {
        return Ok(Outcome::Present);
    }
    let better_than = match &p["better_than"] {
        Value::Null => None,
        key => match place_of_key(s, key)?.one("better_than") {
            Ok(id) => Some(id),
            Err(left) => return Ok(left),
        },
    };
    let v = VerdictWrite {
        verdict: number(p, "verdict")?,
        note: p["note"].as_str(),
        said_at: number(p, "said_at")?,
        source_ref,
        better_than: better_than.as_ref(),
    };
    match Bed::new(s).verdict(&place, &v, at) {
        Ok(Said::Written(_)) => Ok(Outcome::Applied),
        Ok(Said::Repeated(_)) => Ok(Outcome::Present),
        Err(e) => Err(bed_error(e)),
    }
}

/// A forget, or its undo, of the refs of the payload: present when the store's journal already
/// holds `nth` entries that cover it ([`covers`]); an undo is pending until the store's journal
/// holds a forget of each of its refs; else [`Store::forget`] or [`Store::unforget`].
fn replay_forget(
    s: &mut Store,
    d: &Decision,
    nth: usize,
    at: UnixTime,
) -> Result<Outcome, StoreError> {
    let p = &d.payload;
    let undo = p["undo"].as_bool().ok_or_else(|| unreadable("undo"))?;
    let keys = p["refs"].as_array().ok_or_else(|| unreadable("refs"))?;
    let mut refs = Vec::with_capacity(keys.len());
    for key in keys {
        refs.push(match key.get("seed") {
            None => ForgetRef::Journal(text(key, "ref")?.to_owned()),
            Some(seed) => match seed_of_key(s.conn(), seed)?.one("seed") {
                Ok(seq) => ForgetRef::Seed(seq),
                Err(left) => return Ok(left),
            },
        });
    }
    if journaled(s.conn(), DecisionKind::Forget, p)? >= nth {
        return Ok(Outcome::Present);
    }
    if undo {
        let forgets = payloads(s.conn(), DecisionKind::Forget)?;
        let forgotten = |r: &Value| {
            forgets
                .iter()
                .any(|f| f["undo"] == Value::Bool(false) && ref_ids(f).any(|e| e == r))
        };
        if !ref_ids(p).all(forgotten) {
            return Ok(Outcome::Pending("no forget of its refs before it".into()));
        }
        s.unforget(&refs, &d.by, at)?;
    } else {
        s.forget(&refs, text(p, "reason")?, &d.by, at)?;
    }
    Ok(Outcome::Applied)
}

/// A set or clear of the mark of the person of the payload: present when the store's journal
/// already holds `nth` entries that cover it ([`covers`]); a clear is pending while the person
/// has no mark; else [`people::mark`], a set on the entity [`bearer`] names. The entry keeps the
/// old journal's key, since the person may bear another name here and a later run counts entries
/// by the name.
fn replay_important(
    s: &Store,
    d: &Decision,
    nth: usize,
    at: UnixTime,
) -> Result<Outcome, StoreError> {
    let p = &d.payload;
    let important = p["important"]
        .as_bool()
        .ok_or_else(|| unreadable("important"))?;
    if journaled(s.conn(), d.kind, p)? >= nth {
        return Ok(Outcome::Present);
    }
    let person = match entity_of_key(s, &p["person"])?.one("person") {
        Ok(id) => id,
        Err(left) => return Ok(left),
    };
    if !important && !people::is_important(s.conn(), &person)? {
        return Ok(Outcome::Pending("no mark to clear".into()));
    }
    let marked = if important {
        bearer(s.conn(), person, text(&p["person"], "name")?)?
    } else {
        person
    };
    people::mark(s.conn(), &marked, important, &d.by, at, p)?;
    Ok(Outcome::Applied)
}

/// The entity a set of the mark of `name` belongs on, so that an undo of a merge takes it along:
/// the one person of that name merged into the live person `live` of another name, else `live`.
fn bearer(c: &Connection, live: EntityId, name: &str) -> Result<EntityId, StoreError> {
    let merged: Vec<EntityId> = c
        .prepare(
            "SELECT m.id FROM entities m JOIN entities l ON l.id = m.merged_into
             WHERE l.id = ?1 AND l.name_norm <> ?2 AND m.name_norm = ?2 AND m.kind = 'person'",
        )?
        .query_map([&live.0, &norm(name)], |r| r.get(0).map(EntityId))?
        .collect::<Result<_, _>>()?;
    Ok(match Lookup::of(merged) {
        Lookup::One(id) => id,
        Lookup::Missing | Lookup::Many(_) => live,
    })
}

/// A source of a split's payload: its `source_ref` here, whether every fact of it moved, and the
/// texts of those that did after [`normalise`].
struct Moved {
    source: String,
    all: bool,
    texts: Vec<String>,
}

/// The sources of the split of the payload `p`; `pending` while the store has no fact of one.
fn moved_sources(c: &Connection, p: &Value) -> Result<Result<Vec<Moved>, Outcome>, StoreError> {
    let mut out: Vec<Moved> = Vec::new();
    for fact in p["facts"].as_array().ok_or_else(|| unreadable("facts"))? {
        let said = normalise(text(fact, "text")?);
        let keys = fact["sources"].as_array();
        for key in keys.ok_or_else(|| unreadable("sources"))? {
            let source = match key.get("seed") {
                None => text(key, "ref")?.to_owned(),
                Some(seed) => match seed_of_key(c, seed)?.one("source") {
                    Ok(seq) => seed_ref(seq),
                    Err(left) => return Ok(Err(left)),
                },
            };
            if let Some(known) = out.iter_mut().find(|m| m.source == source) {
                known.texts.push(said.clone());
                continue;
            }
            let there: bool = c.query_row(
                "SELECT EXISTS (SELECT 1 FROM fact_sources WHERE source_ref = ?1)",
                [&source],
                |r| r.get(0),
            )?;
            if !there {
                let why = format!("source {source}: no match");
                return Ok(Err(Outcome::Pending(why)));
            }
            out.push(Moved {
                source,
                all: key["all"].as_bool().ok_or_else(|| unreadable("all"))?,
                texts: vec![said.clone()],
            });
        }
    }
    Ok(Ok(out))
}

/// What a split takes off an entity of a rebuilt garden.
struct Picked {
    /// The current facts that move.
    facts: Vec<FactId>,
    /// Per source that moved in part, the facts that stay and how many moved texts none has.
    left: Vec<String>,
}

/// The current facts about `e` that the split of `sources` moves: every one of a source whose
/// facts all moved, of another source those of a text that moved.
fn picked(c: &Connection, e: &EntityId, sources: &[Moved]) -> Result<Picked, StoreError> {
    let rows: Vec<(String, String, String)> = c
        .prepare(
            "SELECT f.id, f.text, s.source_ref FROM facts f JOIN fact_sources s ON s.fact = f.id
             WHERE f.entity = ?1 AND f.superseded_at IS NULL ORDER BY f.seq, s.rowid",
        )?
        .query_map([&e.0], |r| {
            let said: String = r.get(1)?;
            Ok((r.get(0)?, normalise(&said), r.get(2)?))
        })?
        .collect::<Result<_, _>>()?;
    let mut facts: Vec<FactId> = Vec::new();
    for (id, said, source) in &rows {
        let moves = sources
            .iter()
            .any(|m| m.source == *source && (m.all || m.texts.contains(said)));
        if moves && facts.last().is_none_or(|last| last.0 != *id) {
            facts.push(FactId(id.clone()));
        }
    }
    let mut left = Vec::new();
    for m in sources.iter().filter(|m| !m.all) {
        let of_it = || rows.iter().filter(|(_, _, source)| *source == m.source);
        let stay: Vec<&str> = of_it()
            .filter(|(id, ..)| facts.iter().all(|f| f.0 != *id))
            .map(|(id, ..)| id.as_str())
            .collect();
        let lost = m
            .texts
            .iter()
            .filter(|t| of_it().all(|(_, said, _)| said != *t))
            .count();
        if !stay.is_empty() || lost > 0 {
            left.push(format!(
                "source {} moved in part: facts [{}] stay on {}, {lost} moved texts not found",
                m.source,
                stay.join(", "),
                e.0
            ));
        }
    }
    Ok(Picked { facts, left })
}

/// A split of the key `from`: present when the store's journal already holds `nth` entries of its
/// payload, or when `from` has nothing to move and `into` holds facts of its sources; pending while
/// an entity, a source or a fact to move is missing; else [`Store::split`] of what [`picked`]
/// finds, its entry keeping the old journal's payload, by which a later run counts it. Of several
/// entities `from` names, the split is of the one with facts to move.
fn replay_split(
    s: &mut Store,
    d: &Decision,
    nth: usize,
    at: UnixTime,
) -> Result<Outcome, StoreError> {
    let p = &d.payload;
    if journaled(s.conn(), d.kind, p)? >= nth {
        return Ok(Outcome::Present);
    }
    let sources = match moved_sources(s.conn(), p)? {
        Ok(sources) => sources,
        Err(left) => return Ok(left),
    };
    let named = entities_of_key(s, &p["from"])?;
    let mut targets = entities_of_key(s, &p["into"])?;
    let (mut found, mut left) = (Vec::new(), Vec::new());
    for id in &named {
        let mut here = picked(s.conn(), id, &sources)?;
        if here.facts.is_empty() {
            left.append(&mut here.left);
        } else {
            found.push((id.clone(), here));
        }
    }
    if found.is_empty() && !named.is_empty() {
        for id in targets.iter().filter(|id| !named.contains(id)) {
            if !picked(s.conn(), id, &sources)?.facts.is_empty() {
                return Ok(Outcome::Present);
            }
        }
        left.insert(0, "from: no fact to move".into());
        return Ok(Outcome::Pending(left.join("; ")));
    }
    let (entity, here) = match Lookup::of(found).one("from") {
        Ok(one) => one,
        Err(left) => return Ok(left),
    };
    targets.retain(|id| *id != entity);
    let into = match split_target(p, targets, &named)? {
        Ok(into) => into,
        Err(left) => return Ok(left),
    };
    let order = SplitOrder {
        entity,
        facts: here.facts,
        into,
        by: d.by.clone(),
        reason: p["reason"].as_str().map(str::to_owned),
    };
    s.split_as(&order, Some(p), at)?;
    Ok(if here.left.is_empty() {
        Outcome::Applied
    } else {
        Outcome::AppliedInPart(here.left.join("; "))
    })
}

/// Where the split of the payload `p` moves its facts, `targets` being the entities other than
/// the one split that `into` names and `named` those that `from` names. A split that created its
/// entity creates it again unless the garden has more entities of the name than there were beside
/// it; then it is refused when `from` names one of them too, since either may be the one split.
fn split_target(
    p: &Value,
    targets: Vec<EntityId>,
    named: &[EntityId],
) -> Result<Result<SplitInto, Outcome>, StoreError> {
    let created = &p["created"];
    if !created.is_null() {
        let namesakes = number(created, "namesakes")?;
        if i64::try_from(targets.len()).is_ok_and(|n| n <= namesakes) {
            let aliases = created["aliases"].as_array();
            return Ok(Ok(SplitInto::New {
                name: text(&p["into"], "name")?.to_owned(),
                aliases: aliases
                    .ok_or_else(|| unreadable("aliases"))?
                    .iter()
                    .map(|a| a.as_str().map(str::to_owned))
                    .collect::<Option<_>>()
                    .ok_or_else(|| unreadable("aliases"))?,
            }));
        }
        if targets.iter().any(|id| named.contains(id)) {
            let why = format!("from: {} matches", named.len());
            return Ok(Err(Outcome::Refused(why)));
        }
    }
    Ok(Lookup::of(targets).one("into").map(SplitInto::Existing))
}

/// The undo of a split: present when the store's journal already holds `nth` entries of its
/// payload; pending while it holds no split of that payload to undo; else [`Store::unsplit`].
fn replay_unsplit(
    s: &mut Store,
    d: &Decision,
    nth: usize,
    at: UnixTime,
) -> Result<Outcome, StoreError> {
    if journaled(s.conn(), d.kind, &d.payload)? >= nth {
        return Ok(Outcome::Present);
    }
    let live: Vec<i64> = s
        .conn()
        .prepare("SELECT id FROM split_journal WHERE payload = ?1 AND undone_at IS NULL")?
        .query_map([d.payload.to_string()], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    match Lookup::of(live).one("split to undo") {
        Ok(id) => {
            s.unsplit(id, &d.by, at)?;
            Ok(Outcome::Applied)
        }
        Err(left) => Ok(left),
    }
}

/// A merge of the merge journal between two entities.
struct Between {
    id: i64,
    undone: bool,
    owner: bool,
}

/// The merges of the merge journal, by id, between an entity of the kind and stored name of the
/// key `a` and one of those of `b`, either way round: whether each was undone and whether the
/// owner asked for it or judged it.
fn merges_between(c: &Connection, a: &Value, b: &Value) -> Result<Vec<Between>, StoreError> {
    let (a_kind, a) = kind_and_name(a)?;
    let (b_kind, b) = kind_and_name(b)?;
    let merges: Vec<Between> = c
        .prepare(
            "SELECT j.id, j.undone_at IS NOT NULL, coalesce(j.asked_by = ?5 OR j.judge = ?5, 0)
             FROM merge_journal j
             JOIN entities f ON f.id = j.from_entity JOIN entities t ON t.id = j.into_entity
             WHERE (j.kind = ?1 AND f.name_norm = ?2 AND t.kind = ?3 AND t.name_norm = ?4)
                 OR (j.kind = ?3 AND f.name_norm = ?4 AND t.kind = ?1 AND t.name_norm = ?2)
             ORDER BY j.id",
        )?
        .query_map(
            params![a_kind.as_str(), norm(a), b_kind.as_str(), norm(b), OWNER],
            |r| {
                Ok(Between {
                    id: r.get(0)?,
                    undone: r.get(1)?,
                    owner: r.get(2)?,
                })
            },
        )?
        .collect::<Result<_, _>>()?;
    Ok(merges)
}

/// The live entities an entity key names: those of its kind whose name or an alias equals the
/// key's name after `norm`.
fn entities_of_key(s: &Store, key: &Value) -> Result<Vec<EntityId>, StoreError> {
    let (kind, name) = kind_and_name(key)?;
    let found = s.find_entities(name)?.into_iter();
    Ok(found.filter(|e| e.kind == kind).map(|e| e.id).collect())
}

/// [`entities_of_key`] as one lookup.
fn entity_of_key(s: &Store, key: &Value) -> Result<Lookup<EntityId>, StoreError> {
    entities_of_key(s, key).map(Lookup::of)
}

/// The places of the bed a place key names ([`places::places_named`]).
fn place_of_key(s: &Store, key: &Value) -> Result<Lookup<EntityId>, StoreError> {
    let found = places::places_named(
        s,
        text(key, "name")?,
        key["osm_id"].as_str(),
        key["location"].as_str(),
    )
    .map_err(bed_error)?;
    Ok(Lookup::of(found))
}

/// The seedbed records a record key names: those whose candidate has its `source_ref` and text.
fn seed_of_key(c: &Connection, key: &Value) -> Result<Lookup<i64>, StoreError> {
    let (source_ref, said) = (text(key, "source_ref")?, text(key, "text")?);
    // SQLite is built without JSON functions: a stored candidate holds the field as serde
    // writes it, so its text narrows the scan.
    let field = format!(
        "\"source_ref\":{}",
        serde_json::to_string(source_ref).map_err(|e| StoreError::Invalid(e.to_string()))?
    );
    let rows: Vec<(i64, String)> = c
        .prepare("SELECT seq, candidate FROM seedbed WHERE instr(candidate, ?1) ORDER BY seq")?
        .query_map([field], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut found = Vec::new();
    for (seq, candidate) in rows {
        let written: c7::ProposeRequest = serde_json::from_slice(candidate.as_bytes())
            .map_err(|_| StoreError::Corrupt(format!("{}: candidate", seed_ref(seq))))?;
        if written.source_ref == source_ref && written.fact == said {
            found.push(seq);
        }
    }
    Ok(Lookup::of(found))
}

fn kind_and_name(key: &Value) -> Result<(EntityKind, &str), StoreError> {
    let kind = EntityKind::parse(text(key, "kind")?).ok_or_else(|| unreadable("kind"))?;
    Ok((kind, text(key, "name")?))
}

fn text<'a>(v: &'a Value, field: &str) -> Result<&'a str, StoreError> {
    v[field].as_str().ok_or_else(|| unreadable(field))
}

fn number(v: &Value, field: &str) -> Result<i64, StoreError> {
    v[field].as_i64().ok_or_else(|| unreadable(field))
}

fn unreadable(field: &str) -> StoreError {
    StoreError::Invalid(format!("the payload has no {field}"))
}

/// A refusal of the bed as the store's [`StoreError::Invalid`], its failures as they are.
fn bed_error(e: BedError) -> StoreError {
    match e {
        BedError::Store(e) => e,
        e => StoreError::Invalid(e.to_string()),
    }
}

/// A failure of the edge as the store's.
fn edge_error(e: EdgeError) -> StoreError {
    match e {
        EdgeError::Store(e) => e,
        EdgeError::Sqlite(e) => StoreError::Sqlite(e),
        e => StoreError::Corrupt(e.to_string()),
    }
}

/// The payloads of the journal's entries of `kind`, in the order written.
fn payloads(c: &Connection, kind: DecisionKind) -> Result<Vec<Value>, StoreError> {
    let rows: Vec<(i64, String)> = c
        .prepare("SELECT id, payload FROM decision_journal WHERE kind = ?1 ORDER BY id")?
        .query_map([kind.as_str()], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    rows.into_iter()
        .map(|(id, p)| {
            serde_json::from_slice::<Value>(p.as_bytes())
                .map_err(|_| StoreError::Corrupt(format!("decision {id}: payload")))
        })
        .collect()
}

/// How many entries of the journal of `kind` cover the decision `wanted` ([`covers`]).
fn journaled(c: &Connection, kind: DecisionKind, wanted: &Value) -> Result<usize, StoreError> {
    Ok(payloads(c, kind)?
        .iter()
        .filter(|p| covers(kind, p, wanted))
        .count())
}

/// Whether the journaled payload `entry` of `kind` holds the decision `wanted`: a merge or an
/// unmerge of the same two keys, either way round, whoever judged it; a verdict of the same
/// `source_ref`, `said_at` and `verdict` about a place of the same kind and name, whatever its
/// `osm_id`, `location` and aliases; a forget, or an undo, of the same reason with every ref of `wanted`
/// among its refs ([`ref_ids`]); an answer, a split or its undo with the same payload; a set or a
/// clear of the mark of a person of the same name, whatever the aliases.
fn covers(kind: DecisionKind, entry: &Value, wanted: &Value) -> bool {
    let same_named = |key: &str| {
        ["kind", "name"]
            .into_iter()
            .all(|f| entry[key][f] == wanted[key][f])
    };
    match kind {
        DecisionKind::Merge | DecisionKind::Unmerge => {
            let same = |a: &str, b: &str| entry[a] == wanted[b];
            (same("from", "from") && same("into", "into"))
                || (same("from", "into") && same("into", "from"))
        }
        DecisionKind::PlaceVerdict => {
            ["source_ref", "said_at", "verdict"]
                .into_iter()
                .all(|f| entry[f] == wanted[f])
                && same_named("place")
        }
        DecisionKind::Forget => {
            entry["undo"] == wanted["undo"]
                && entry["reason"] == wanted["reason"]
                && ref_ids(wanted).all(|r| ref_ids(entry).any(|e| e == r))
        }
        DecisionKind::Answer | DecisionKind::Split | DecisionKind::Unsplit => entry == wanted,
        DecisionKind::PersonImportant => {
            entry["important"] == wanted["important"] && same_named("person")
        }
    }
}

/// What names each ref of a forget's payload across a rebuild: a `seed:` ref's record key,
/// else the ref as given.
fn ref_ids(payload: &Value) -> impl Iterator<Item = &Value> {
    payload["refs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| r.get("seed").unwrap_or(r))
}

/// The owner's merges of the merge journal, undone ones included.
fn owner_merges(c: &Connection) -> Result<Vec<Found>, StoreError> {
    let rows: Vec<(i64, UnixTime, String)> = c
        .prepare(
            "SELECT id, at, asked_by FROM merge_journal
             WHERE asked_by = ?1 OR judge = ?1 ORDER BY id",
        )?
        .query_map([OWNER], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    Ok(rows
        .into_iter()
        .map(|(id, at, by)| Found {
            at,
            by,
            kind: DecisionKind::Merge,
            decision: format!("merge {id}"),
            payload: merge_keys(c, id),
        })
        .collect())
}

/// The unmerges of the merge journal, each by whom the owner's verdict `different` on its pair
/// names.
fn unmerges(c: &Connection) -> Result<Vec<Found>, StoreError> {
    let rows: Vec<(i64, UnixTime, Option<String>)> = c
        .prepare(
            "SELECT j.id, j.undone_at,
                 (SELECT v.asked_by FROM merge_verdicts v
                  WHERE v.merge = j.id AND v.judge = ?1 AND v.verdict = 'different'
                  ORDER BY v.id DESC LIMIT 1)
             FROM merge_journal j WHERE j.undone_at IS NOT NULL ORDER BY j.id",
        )?
        .query_map([OWNER], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    rows.into_iter()
        .map(|(id, at, by)| -> Result<Found, StoreError> {
            let by = by.ok_or_else(|| {
                StoreError::Corrupt(format!("merge {id}: undone without the owner's verdict"))
            })?;
            Ok(Found {
                at,
                by,
                kind: DecisionKind::Unmerge,
                decision: format!("unmerge {id}"),
                payload: merge_keys(c, id),
            })
        })
        .collect()
}

/// The splits of the split journal and their undos, with the payload each was decided with.
fn splits(c: &Connection) -> Result<Vec<Found>, StoreError> {
    let mut st = c.prepare(
        "SELECT id, payload, at, asked_by, undone_at, undone_by FROM split_journal ORDER BY id",
    )?;
    let mut rows = st.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let (id, payload): (i64, String) = (r.get(0)?, r.get(1)?);
        let payload: Value = serde_json::from_slice(payload.as_bytes())
            .map_err(|_| StoreError::Corrupt(format!("split {id}: payload")))?;
        let undone: Option<UnixTime> = r.get(4)?;
        out.push(Found {
            at: r.get(2)?,
            by: r.get(3)?,
            kind: DecisionKind::Split,
            decision: format!("split {id}"),
            payload: Ok(payload.clone()),
        });
        if let Some(at) = undone {
            out.push(Found {
                at,
                by: r.get(5)?,
                kind: DecisionKind::Unsplit,
                decision: format!("unsplit {id}"),
                payload: Ok(payload),
            });
        }
    }
    Ok(out)
}

/// The live marks of seedbed records, each a forget of its record by the mark's command.
fn live_marks(c: &Connection) -> Result<Vec<Found>, StoreError> {
    let mut st = c.prepare(
        "SELECT id, seed, at, reason, provenance FROM seed_marks
         WHERE lifted_at IS NULL ORDER BY id",
    )?;
    let mut rows = st.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let (id, seed, reason): (i64, i64, String) = (r.get(0)?, r.get(1)?, r.get(3)?);
        out.push(Found {
            at: r.get(2)?,
            by: r.get(4)?,
            kind: DecisionKind::Forget,
            decision: format!("seed mark {id}"),
            payload: forget_payload(c, &[ForgetRef::Seed(seed)], Some(&reason), false),
        });
    }
    Ok(out)
}

/// The refs of the forget queue other than `seed:`, one forget per ref, mark time and reason.
fn queued_refs(c: &Connection) -> Result<Vec<Found>, StoreError> {
    let rows: Vec<(String, UnixTime, String)> = c
        .prepare(
            "SELECT ref, marked_at, reason FROM forget_queue WHERE substr(ref, 1, 5) <> 'seed:'
             GROUP BY ref, marked_at, reason ORDER BY MIN(id)",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    Ok(rows
        .into_iter()
        .map(|(r, at, reason)| Found {
            at,
            by: OWNER.to_owned(),
            kind: DecisionKind::Forget,
            decision: format!("forget of {r}"),
            payload: forget_payload(c, &[ForgetRef::Journal(r)], Some(&reason), false),
        })
        .collect())
}

/// The verdicts of the places bed.
fn place_verdicts(c: &Connection) -> Result<Vec<Found>, StoreError> {
    let mut st = c.prepare(
        "SELECT seq, entity, verdict, note, said_at, source_ref, better_than, written_at
         FROM bed_verdict ORDER BY seq",
    )?;
    let mut rows = st.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let (seq, place): (i64, String) = (r.get(0)?, r.get(1)?);
        let note: Option<String> = r.get(3)?;
        let source_ref: String = r.get(5)?;
        let better_than: Option<EntityId> = r.get::<_, Option<String>>(6)?.map(EntityId);
        let v = VerdictWrite {
            verdict: r.get(2)?,
            note: note.as_deref(),
            said_at: r.get(4)?,
            source_ref: &source_ref,
            better_than: better_than.as_ref(),
        };
        out.push(Found {
            at: r.get(7)?,
            by: OWNER.to_owned(),
            kind: DecisionKind::PlaceVerdict,
            decision: format!("place verdict {seq}"),
            payload: verdict_payload(c, &EntityId(place), &v),
        });
    }
    Ok(out)
}
