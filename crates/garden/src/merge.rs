//! Merge candidates: pairs of entities of one kind that may be one entity, for a judge to
//! decide, the judge's verdicts applied, and the owner's review and undo of the merges
//! (ADR-0178). Selection and review only read the store.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::OnceLock;

use crate::decisions::OWNER;
use crate::edge::{
    Edge, EdgeConfig, EdgeError, MIN_FUZZY_CHARS, entity_kind, one_edit_alike, wire_kind,
};
use crate::embed::{dot, l2_normalize};
use crate::judge::{self, Refused};
use crate::model::{Entity, EntityId, EntityKind, Fact, FactId, Sensitivity, UnixTime};
use crate::morph;
use crate::store::{
    self, MergeOrigin, MergeRecord, MergeVerdict, Merged, Sameness, Store, StoreError,
};
use crate::translit;
use crate::wire::c7;

/// Full given names with their diminutives and Latin spellings, one name per line:
/// `full: form, form, ...`.
const GIVEN_NAMES: &str = include_str!("given_names.txt");

/// What [`candidates`] scans and how many pairs it returns.
#[derive(Clone, Debug, PartialEq)]
pub struct CandidateOptions {
    /// Pairs returned at most.
    pub limit: usize,
    /// Kinds scanned, in this order.
    pub kinds: Vec<EntityKind>,
    /// The embedder model whose stored vectors give the dense signal; `None` gives none.
    pub model: Option<String>,
    /// Nearest entities of its kind each entity pairs with by the dense signal.
    pub dense_k: usize,
    /// A kind with more entities than this gets no dense signal.
    pub dense_max_entities: usize,
    /// Pairs never returned, in either order.
    pub exclude: HashSet<(EntityId, EntityId)>,
    /// The time at which facts and vectors are read.
    pub now: UnixTime,
}

impl CandidateOptions {
    /// People, places and items, no dense signal, three neighbours, 5000 entities a kind.
    pub fn new(limit: usize, now: UnixTime) -> Self {
        Self {
            limit,
            kinds: vec![EntityKind::Person, EntityKind::Place, EntityKind::Item],
            model: None,
            dense_k: 3,
            dense_max_entities: 5_000,
            exclude: HashSet::new(),
            now,
        }
    }
}

/// Two entities of one kind that may be one entity.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    /// The smaller id.
    pub a: EntityId,
    /// The larger id.
    pub b: EntityId,
    /// Their kind.
    pub kind: EntityKind,
    /// Why they are a pair, name signals first.
    pub signals: Vec<Signal>,
}

/// Why two entities are a candidate pair.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Signal {
    /// A name token of one equals one of the other.
    SameName,
    /// Name tokens are spelt alike after transliteration.
    Translit,
    /// Name tokens are forms of one name in the word list of given names.
    Diminutive,
    /// Russian name tokens share their stem.
    Inflection,
    /// Name tokens are one edit apart after transliteration.
    NearName,
    /// One is among the nearest entities of the other by the mean vector of its current facts.
    Dense {
        /// Cosine of the two mean vectors.
        cosine: f32,
    },
}

impl Signal {
    fn rank(self) -> u8 {
        match self {
            Self::SameName => 0,
            Self::Translit => 1,
            Self::Inflection => 2,
            Self::Diminutive => 3,
            Self::NearName => 4,
            Self::Dense { .. } => 5,
        }
    }

    fn is_name(self) -> bool {
        !matches!(self, Self::Dense { .. })
    }
}

/// Pairs of entities not merged away, both of one kind of `opts.kinds`, that may be one entity,
/// at most `opts.limit`: kinds in their order; within a kind, pairs with a name signal first,
/// then by the current facts of both, more first, then by ids.
///
/// Every token of the shorter of two of their names or aliases matches a distinct token of the
/// other by one [`Signal`] rule, or one is among the `opts.dense_k` nearest of the other by
/// the dense signal.
///
/// # Errors
///
/// A failure to read the store, or stored vectors of one model with two dimensions.
pub fn candidates(store: &Store, opts: &CandidateOptions) -> Result<Vec<Candidate>, StoreError> {
    let mut by_kind: HashMap<EntityKind, BTreeMap<EntityId, Vec<Name>>> = HashMap::new();
    for (id, kind, name) in store.entity_names()? {
        let tokens: Vec<Token> = translit::tokens(&name)
            .into_iter()
            .map(Token::new)
            .collect();
        let known = by_kind.entry(kind).or_default().entry(id).or_default();
        if !tokens.is_empty() {
            known.push(tokens);
        }
    }
    let mut out: Vec<Candidate> = Vec::new();
    let mut seen: Vec<EntityKind> = Vec::new();
    for kind in &opts.kinds {
        if out.len() >= opts.limit {
            break;
        }
        if seen.contains(kind) {
            continue;
        }
        seen.push(*kind);
        if let Some(entities) = by_kind.get(kind) {
            out.extend(of_kind(store, *kind, entities, opts)?);
        }
    }
    out.truncate(opts.limit);
    Ok(out)
}

/// The candidates among `entities` of `kind`, ordered and cut at `opts.limit`.
fn of_kind(
    store: &Store,
    kind: EntityKind,
    entities: &BTreeMap<EntityId, Vec<Name>>,
    opts: &CandidateOptions,
) -> Result<Vec<Candidate>, StoreError> {
    let ids: Vec<&EntityId> = entities.keys().collect();
    let names: Vec<&[Name]> = entities.values().map(Vec::as_slice).collect();
    let mut pairs = name_pairs(&names);
    if let Some(model) = &opts.model
        && ids.len() <= opts.dense_max_entities
    {
        for ((i, j), cosine) in dense(store, &ids, model, opts)? {
            pairs
                .entry((i, j))
                .or_default()
                .push(Signal::Dense { cosine });
        }
    }
    let mut facts: HashMap<usize, usize> = HashMap::new();
    let mut ranked: Vec<Ranked> = Vec::new();
    for ((i, j), signals) in pairs {
        let (first, second) = (ids[i].clone(), ids[j].clone());
        if opts.exclude.contains(&(first.clone(), second.clone()))
            || opts.exclude.contains(&(second.clone(), first.clone()))
        {
            continue;
        }
        let mut both = 0;
        for side in [i, j] {
            both += if let Some(count) = facts.get(&side) {
                *count
            } else {
                let count = store.count_of(ids[side], opts.now, opts.now)?;
                facts.insert(side, count);
                count
            };
        }
        ranked.push(Ranked {
            named: signals.iter().any(|s| s.is_name()),
            facts: both,
            candidate: Candidate {
                a: first,
                b: second,
                kind,
                signals,
            },
        });
    }
    crate::sort::sort_by(&mut ranked, |left, right| {
        right
            .named
            .cmp(&left.named)
            .then(right.facts.cmp(&left.facts))
            .then_with(|| left.candidate.a.cmp(&right.candidate.a))
            .then_with(|| left.candidate.b.cmp(&right.candidate.b))
    });
    ranked.truncate(opts.limit);
    Ok(ranked.into_iter().map(|r| r.candidate).collect())
}

/// A candidate with its sort keys.
struct Ranked {
    named: bool,
    facts: usize,
    candidate: Candidate,
}

/// One name or alias as its tokens.
type Name = Vec<Token>;

/// A name token with the spellings the name rules compare.
struct Token {
    word: String,
    ascii: Vec<char>,
    stem: Option<String>,
    given: Vec<usize>,
}

impl Token {
    fn new(word: String) -> Self {
        let ascii = translit::translit(&word).chars().collect();
        let stem = morph::is_russian(&word).then(|| morph::stem(&word));
        let names = given_names();
        let mut given: Vec<usize> = given_keys(&word)
            .iter()
            .filter_map(|k| names.get(k))
            .flatten()
            .copied()
            .collect();
        crate::sort::sort(&mut given);
        given.dedup();
        Self {
            word,
            ascii,
            stem,
            given,
        }
    }

    /// The first rule by which `self` and `other` match.
    fn rule(&self, other: &Self) -> Option<Signal> {
        if self.word == other.word {
            Some(Signal::SameName)
        } else if self.ascii == other.ascii {
            Some(Signal::Translit)
        } else if self.stem.is_some() && self.stem == other.stem {
            Some(Signal::Inflection)
        } else if self
            .given
            .iter()
            .any(|g| other.given.binary_search(g).is_ok())
        {
            Some(Signal::Diminutive)
        } else if one_edit_alike(&self.ascii, &other.ascii) {
            Some(Signal::NearName)
        } else {
            None
        }
    }

    /// The hashes of keys two tokens share whenever [`Token::rule`] matches them; for a token of
    /// [`MIN_FUZZY_CHARS`] or more, its spelling with each character left out in turn. Two other
    /// tokens may share a hash as well, so a shared one is no match yet.
    fn keys(&self) -> impl Iterator<Item = u64> + '_ {
        // One spelling without each character, and the whole one, which leaves out none.
        let spellings = if self.ascii.len() >= MIN_FUZZY_CHARS {
            self.ascii.len() + 1
        } else {
            0
        };
        std::iter::once(key('t', &self.ascii))
            .chain(self.stem.iter().map(|stem| key('s', stem)))
            .chain(self.given.iter().map(|given| key('g', given)))
            .chain((0..spellings).map(|skip| {
                let kept = self.ascii.iter().enumerate().filter(|(i, _)| *i != skip);
                let mut hasher = DefaultHasher::new();
                'n'.hash(&mut hasher);
                kept.for_each(|(_, c)| c.hash(&mut hasher));
                hasher.finish()
            }))
    }
}

/// The hash of `value` as a key of the sort `sort`.
fn key(sort: char, value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    (sort, value).hash(&mut hasher);
    hasher.finish()
}

/// The pairs `(i, j)`, `i < j`, of entities whose names match by a rule, with their signals.
/// Only entities with a key of a name token in common are compared, which every pair a rule
/// matches has. The index holds a hash and a number for each key, and the pairs to compare are
/// never collected: of thousands of people, those alone took over 10 MB.
fn name_pairs(names: &[&[Name]]) -> BTreeMap<(usize, usize), Vec<Signal>> {
    let keys = |i: usize| names[i].iter().flatten().flat_map(Token::keys);
    let mut index: Vec<(u64, usize)> = (0..names.len())
        .flat_map(|i| keys(i).map(move |k| (k, i)))
        .collect();
    crate::sort::sort(&mut index);
    let mut pairs = BTreeMap::new();
    let mut others: Vec<usize> = Vec::new();
    for i in 0..names.len() {
        others.clear();
        for k in keys(i) {
            let after = index.partition_point(|entry| *entry <= (k, i));
            let group = index[after..].iter().take_while(|(other, _)| *other == k);
            others.extend(group.map(|(_, j)| *j));
        }
        crate::sort::sort(&mut others);
        others.dedup();
        for j in &others {
            let signals = name_signals(names[i], names[*j]);
            if !signals.is_empty() {
                pairs.insert((i, *j), signals);
            }
        }
    }
    pairs
}

/// The name signals of two entities over every pair of their names, in rule order; empty when
/// no pair matches.
fn name_signals(a: &[Name], b: &[Name]) -> Vec<Signal> {
    let mut out = Vec::new();
    for x in a {
        for y in b {
            let (short, long) = if x.len() <= y.len() { (x, y) } else { (y, x) };
            if let Some(signals) = matched(short, long) {
                out.extend(signals);
            }
        }
    }
    crate::sort::sort_by(&mut out, |a, b| a.rank().cmp(&b.rank()));
    out.dedup();
    out
}

/// The rules of a matching of every token of `short` to a distinct token of `long`, if one
/// exists.
fn matched(short: &[Token], long: &[Token]) -> Option<Vec<Signal>> {
    let edges: Vec<Vec<(usize, Signal)>> = short
        .iter()
        .map(|token| {
            long.iter()
                .enumerate()
                .filter_map(|(j, other)| token.rule(other).map(|rule| (j, rule)))
                .collect()
        })
        .collect();
    let mut owner: Vec<Option<usize>> = vec![None; long.len()];
    let all = (0..short.len()).all(|i| {
        let mut seen = vec![false; long.len()];
        augment(i, &edges, &mut owner, &mut seen)
    });
    if !all {
        return None;
    }
    Some(
        owner
            .iter()
            .enumerate()
            .filter_map(|(j, held)| {
                let i = (*held)?;
                edges[i]
                    .iter()
                    .find(|(to, _)| *to == j)
                    .map(|(_, rule)| *rule)
            })
            .collect(),
    )
}

/// Kuhn's augmenting path from token `i` of the short name.
fn augment(
    i: usize,
    edges: &[Vec<(usize, Signal)>],
    owner: &mut [Option<usize>],
    seen: &mut [bool],
) -> bool {
    for (j, _) in &edges[i] {
        if seen[*j] {
            continue;
        }
        seen[*j] = true;
        let held = owner[*j];
        if held.is_none_or(|k| augment(k, edges, owner, seen)) {
            owner[*j] = Some(i);
            return true;
        }
    }
    false
}

/// The keys under which the given-name list is looked up: the transliteration of `word`, and
/// of its stem for a Russian word.
fn given_keys(word: &str) -> Vec<String> {
    let mut keys = vec![translit::translit(word)];
    if morph::is_russian(word) {
        keys.push(translit::translit(&morph::stem(word)));
    }
    keys
}

/// Each key of [`given_keys`] of a form in [`GIVEN_NAMES`] with the lines that hold it.
fn given_names() -> &'static HashMap<String, Vec<usize>> {
    static NAMES: OnceLock<HashMap<String, Vec<usize>>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut map: HashMap<String, Vec<usize>> = HashMap::new();
        for (line, text) in GIVEN_NAMES.lines().enumerate() {
            let (full, forms) = text.split_once(':').unwrap_or((text, ""));
            for word in translit::tokens(full)
                .into_iter()
                .chain(forms.split(',').flat_map(translit::tokens))
            {
                for key in given_keys(&word) {
                    let lines = map.entry(key).or_default();
                    if !lines.contains(&line) {
                        lines.push(line);
                    }
                }
            }
        }
        map
    })
}

/// The pairs `(i, j)`, `i < j`, where one is among the `opts.dense_k` nearest of the other by
/// the cosine of the mean vectors of their current facts under `model`, with that cosine.
fn dense(
    store: &Store,
    ids: &[&EntityId],
    model: &str,
    opts: &CandidateOptions,
) -> Result<BTreeMap<(usize, usize), f32>, StoreError> {
    let mut means: Vec<(usize, Vec<f32>)> = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        let mut sum: Vec<f32> = Vec::new();
        store.each_vector_of(id, model, (opts.now, opts.now), &mut |fact, v| {
            if sum.is_empty() {
                sum.resize(v.len(), 0.0);
            }
            if v.len() != sum.len() {
                return Err(StoreError::Corrupt(format!(
                    "vector of fact {fact} under {model}: dimension {}, expected {}",
                    v.len(),
                    sum.len()
                )));
            }
            for (total, x) in sum.iter_mut().zip(v) {
                *total += x;
            }
            Ok(())
        })?;
        if sum.is_empty() {
            continue;
        }
        l2_normalize(&mut sum);
        if dot(&sum, &sum) > 0.5 {
            means.push((i, sum));
        }
    }
    if let Some((entity, mean)) = means
        .iter()
        .find(|(_, mean)| mean.len() != means[0].1.len())
    {
        return Err(StoreError::Corrupt(format!(
            "vectors of entity {} under {model}: dimension {}, expected {}",
            ids[*entity].0,
            mean.len(),
            means[0].1.len()
        )));
    }
    let mut out = BTreeMap::new();
    for (row, (entity, mean)) in means.iter().enumerate() {
        let mut near: Vec<(f32, usize)> = means
            .iter()
            .enumerate()
            .filter(|(other_row, _)| *other_row != row)
            .map(|(_, (other, other_mean))| (dot(mean, other_mean), *other))
            .collect();
        near.sort_by(|left, right| {
            left.0
                .total_cmp(&right.0)
                .reverse()
                .then(left.1.cmp(&right.1))
        });
        for (cosine, other) in near.into_iter().take(opts.dense_k) {
            out.insert(((*entity).min(other), (*entity).max(other)), cosine);
        }
    }
    Ok(out)
}

/// Facts of one side of a pair the judge sees at most.
pub const MAX_SIDE_FACTS: usize = 20;

/// Who asks for the merges and verdicts of [`apply`].
const BY: &str = "night";

/// The current non-secret facts about `e` at `now`, the newest `valid_from` first, at most
/// [`MAX_SIDE_FACTS`].
///
/// # Errors
///
/// SQLite errors or an undecodable row.
pub fn side_facts(store: &Store, e: &EntityId, now: UnixTime) -> Result<Vec<Fact>, StoreError> {
    let mut facts: Vec<Fact> = store
        .facts_of(e, now, now)?
        .into_iter()
        .filter(|f| !matches!(f.sensitivity, Sensitivity::Secret { .. }))
        .collect();
    facts.reverse();
    facts.truncate(MAX_SIDE_FACTS);
    Ok(facts)
}

/// Checks a `merge_done` request before any pair is applied: both entities of every pair are
/// stored, they are two, of one kind unless `into_kind` names the one that stays, that kind is
/// one of theirs and keeps the owner's entity, and the reason is not empty.
///
/// # Errors
///
/// [`Refused::NotFound`] for an unknown entity, [`Refused::Invalid`] for a broken rule, and
/// failures of the store.
pub fn check(store: &Store, items: &[c7::MergeJudged]) -> Result<(), Refused> {
    let kind = |id: &str| -> Result<EntityKind, Refused> {
        Ok(store
            .entity(&EntityId(id.to_owned()))?
            .ok_or_else(|| Refused::NotFound(format!("no entity {id:?}")))?
            .kind)
    };
    for item in items {
        let (first, second) = (kind(&item.a)?, kind(&item.b)?);
        if item.a == item.b {
            return Err(Refused::Invalid(format!(
                "the pair names entity {:?} twice",
                item.a
            )));
        }
        match item.into_kind.map(entity_kind) {
            None if first != second => {
                return Err(Refused::Invalid(format!(
                    "entities {:?} and {:?} are of two kinds, and no `into_kind` says which stays",
                    item.a, item.b
                )));
            }
            Some(stays) if stays != first && stays != second => {
                return Err(Refused::Invalid(format!(
                    "neither {:?} nor {:?} is a {stays}",
                    item.a, item.b
                )));
            }
            Some(stays)
                if [(&item.a, first), (&item.b, second)]
                    .iter()
                    .any(|(id, kind)| *id == store::OWNER && *kind != stays) =>
            {
                return Err(Refused::Invalid(format!(
                    "`into_kind` {stays} would merge the owner's entity away"
                )));
            }
            _ => {}
        }
        if item.reason.trim().is_empty() {
            return Err(Refused::Invalid(format!(
                "the pair {:?} and {:?} has an empty reason",
                item.a, item.b
            )));
        }
    }
    Ok(())
}

/// Applies the judge `judge`'s verdict on one pair at `now` in one unit of work, after
/// [`check`] (ADR-0178 section 3). A pair with an entity merged away is `stale` and records
/// nothing; every other verdict is a row of `merge_verdicts`. `same` merges a pair of two kinds
/// into the entity of `into_kind`; one of one kind into the owner's entity when one side is it,
/// else into the entity with more current facts, on a tie the smaller id. The merge settles
/// clashes ([`Store::merge_clashes`]) by the supersede rule of stage d, the survivor's fact
/// winning a full tie; one the store refuses even so is `refused` with the retractions kept.
/// Nothing is settled for a pair whose kinds keep it apart. A clashing pair of different
/// visibility is no clash: both facts stay, linked by the merge.
///
/// # Errors
///
/// Failures of the store or the edge tables; the pair then changes nothing.
pub fn apply(
    store: &mut Store,
    config: EdgeConfig,
    item: &c7::MergeJudged,
    judge: &str,
    now: UnixTime,
) -> Result<c7::MergeDoneItem, EdgeError> {
    let (first, second) = (EntityId(item.a.clone()), EntityId(item.b.clone()));
    store.atomically(|store| {
        let mut done = c7::MergeDoneItem {
            a: item.a.clone(),
            b: item.b.clone(),
            outcome: c7::MergeOutcome::Stale,
            merge_id: None,
            into: None,
            superseded: Vec::new(),
            why: None,
        };
        let (Some(first_kind), Some(second_kind)) =
            (live_kind(store, &first)?, live_kind(store, &second)?)
        else {
            return Ok(done);
        };
        let verdict = |answer: Sameness, merge: Option<i64>| MergeVerdict {
            a: first.clone(),
            b: second.clone(),
            verdict: answer,
            reason: Some(item.reason.clone()),
            judge: judge.to_owned(),
            prompt_version: judge
                .trim()
                .rsplit_once(char::is_whitespace)
                .map(|(_, v)| v.to_owned()),
            by: BY.to_owned(),
            at: now,
            merge,
        };
        let sameness = match item.decision {
            c7::MergeDecision::Same => Sameness::Same,
            c7::MergeDecision::Different => Sameness::Different,
            c7::MergeDecision::Unsure => Sameness::Unsure,
        };
        if sameness != Sameness::Same {
            store.record_merge_verdict(&verdict(sameness, None))?;
            done.outcome = c7::MergeOutcome::Recorded;
            return Ok(done);
        }
        let (from, into) = match item.into_kind.map(entity_kind) {
            Some(stays) if first_kind != second_kind => {
                if stays == first_kind {
                    (second.clone(), first.clone())
                } else {
                    (first.clone(), second.clone())
                }
            }
            _ => survivor_last(store, first.clone(), second.clone(), now)?,
        };
        let origin = MergeOrigin {
            by: BY.to_owned(),
            judge: Some(judge.to_owned()),
            reason: Some(item.reason.clone()),
        };
        let (merged, superseded) = merge_settled(store, config, &from, &into, &origin, now)?;
        done.superseded = superseded;
        match merged {
            Ok(journal) => {
                store.record_merge_verdict(&verdict(sameness, Some(journal.id)))?;
                done.outcome = c7::MergeOutcome::Merged;
                done.merge_id = Some(journal.id.unsigned_abs());
                done.into = Some(into.0);
            }
            Err(e @ StoreError::Invalid(_)) => {
                store.record_merge_verdict(&verdict(sameness, None))?;
                done.outcome = c7::MergeOutcome::Refused;
                done.why = Some(e.to_string());
            }
            Err(e) => return Err(e.into()),
        }
        Ok(done)
    })
}

/// Merges `from` into `into` at `now` ([`Store::merge_across_kinds`]). For an `origin` with a
/// judge a refused merge is tried once more after [`settle`], unless the kinds of the two keep
/// them apart. Returns the store's last answer and the ids of the facts retracted, which stay
/// retracted when that answer is a refusal.
///
/// # Errors
///
/// Failures of the store or the edge tables while settling.
pub(crate) fn merge_settled(
    store: &mut Store,
    config: EdgeConfig,
    from: &EntityId,
    into: &EntityId,
    origin: &MergeOrigin,
    now: UnixTime,
) -> Result<(Result<Merged, StoreError>, Vec<String>), EdgeError> {
    let merged = store.merge_across_kinds(from, into, origin, now);
    if !matches!(merged, Err(StoreError::Invalid(_))) {
        return Ok((merged, Vec::new()));
    }
    let Some(judge) = origin.judge.as_deref() else {
        return Ok((merged, Vec::new()));
    };
    if let Err(refused) = store.check_kinds(from, into) {
        return Ok((Err(refused), Vec::new()));
    }
    let superseded = settle(store, config, from, into, judge, now)?;
    Ok((
        store.merge_across_kinds(from, into, origin, now),
        superseded,
    ))
}

/// Default merges of one `merge_review` page.
pub const REVIEW_PAGE: usize = 20;
/// Most merges of one `merge_review` page.
pub const MAX_REVIEW_PAGE: usize = 50;

/// The merges of the journal, newest first, paged by `req`. Reads only.
///
/// # Errors
///
/// Failures of the store.
pub fn review(
    store: &Store,
    req: &c7::MergeReviewRequest,
) -> Result<c7::MergeReviewResponse, StoreError> {
    let limit = req
        .limit
        .map_or(REVIEW_PAGE, |l| {
            usize::try_from(l).unwrap_or(MAX_REVIEW_PAGE)
        })
        .clamp(1, MAX_REVIEW_PAGE);
    let before = req.before.map(|b| i64::try_from(b).unwrap_or(i64::MAX));
    let mut records = store.merges(before, limit + 1)?;
    let more = records.len() > limit;
    records.truncate(limit);
    let merges = records
        .into_iter()
        .map(|r| change(store, r))
        .collect::<Result<Vec<_>, _>>()?;
    let next = if more {
        merges.last().map(|m| m.merge_id)
    } else {
        None
    };
    Ok(c7::MergeReviewResponse { merges, next })
}

/// Reverses the merge `merge_id` at `now` for the owner ([`Store::unmerge`]); returns the merge
/// as it now stands.
///
/// # Errors
///
/// [`Refused::NotFound`] for an unknown merge; [`Refused::Invalid`] with the store's message for
/// one already undone or whose `into` was merged away since; failures of the store. Nothing
/// changes then.
pub fn undo(store: &mut Store, merge_id: u64, now: UnixTime) -> Result<c7::MergeChange, Refused> {
    let id = i64::try_from(merge_id).unwrap_or(i64::MAX);
    store.unmerge(id, OWNER, now).map_err(|e| match e {
        StoreError::NotFound(_) => Refused::NotFound(format!("no merge {merge_id}")),
        StoreError::Invalid(m) => Refused::Invalid(m),
        e => e.into(),
    })?;
    let record = store.merge(id)?;
    Ok(change(store, record)?)
}

/// The journal row `r` on the wire, both entities with their stored names and the survivor's
/// kind when it is another than that of the entity merged away.
fn change(store: &Store, r: MergeRecord) -> Result<c7::MergeChange, StoreError> {
    #[allow(clippy::cast_precision_loss)]
    let time = |t: UnixTime| t as f64;
    let stored = |id: &EntityId| -> Result<Entity, StoreError> {
        store
            .entity(id)?
            .ok_or_else(|| StoreError::Corrupt(format!("merge {}: entity {}", r.id, id.0)))
    };
    let party = |e: Entity| c7::MergeParty {
        entity: e.id.0,
        name: e.name,
    };
    let (from, into) = (stored(&r.from)?, stored(&r.into)?);
    Ok(c7::MergeChange {
        merge_id: r.id.unsigned_abs(),
        at: time(r.at),
        kind: wire_kind(r.kind),
        into_kind: (into.kind != r.kind).then_some(wire_kind(into.kind)),
        from: party(from),
        into: party(into),
        by: r.origin.by,
        judge: r.origin.judge,
        reason: r.origin.reason,
        state: if r.undone_at.is_some() {
            c7::MergeState::Undone
        } else {
            c7::MergeState::Applied
        },
        undone_at: r.undone_at.map(time),
    })
}

/// The kind of the stored entity `id`, none for one merged away.
fn live_kind(store: &Store, id: &EntityId) -> Result<Option<EntityKind>, StoreError> {
    Ok(store.survivor(id)?.filter(|e| e.id == *id).map(|e| e.kind))
}

/// The pair of one kind as `(from, into)`: `into` is the owner's entity ([`store::OWNER`]) when
/// either is, else the one with more current facts at `now`, on a tie the smaller id.
fn survivor_last(
    store: &Store,
    a: EntityId,
    b: EntityId,
    now: UnixTime,
) -> Result<(EntityId, EntityId), StoreError> {
    if a.0 == store::OWNER {
        return Ok((b, a));
    }
    if b.0 == store::OWNER {
        return Ok((a, b));
    }
    let left = store.count_of(&a, now, now)?;
    let right = store.count_of(&b, now, now)?;
    Ok(if left > right || (left == right && a < b) {
        (b, a)
    } else {
        (a, b)
    })
}

/// Settles every clash of current facts of `from` and `into` ([`Store::merge_clashes`]) at
/// `now`: the loser by [`judge::outranks`], the fact of `into` winning a full tie, is
/// retracted as a supersede of `judge` ([`judge::supersede_for_merge`]); a pair with a fact an
/// earlier one retracted is skipped. Returns the retracted ids.
fn settle(
    store: &mut Store,
    config: EdgeConfig,
    from: &EntityId,
    into: &EntityId,
    judge: &str,
    now: UnixTime,
) -> Result<Vec<String>, EdgeError> {
    let clashes = store.merge_clashes(from, into)?;
    let note = format!("merge of entity {} into {}", from.0, into.0);
    let mut edge = Edge::new(store, config);
    let mut retracted = Vec::new();
    for (moving, staying) in clashes {
        let (winner, loser) = if judge::outranks(&staying, &moving) {
            (staying, moving)
        } else {
            (moving, staying)
        };
        if !current(&edge, &winner.id)? || !current(&edge, &loser.id)? {
            continue;
        }
        judge::supersede_for_merge(&mut edge, &winner, &loser, judge, &note, now)?;
        retracted.push(loser.id.0);
    }
    Ok(retracted)
}

/// Whether the fact version `id` is current.
fn current(edge: &Edge<'_>, id: &FactId) -> Result<bool, StoreError> {
    Ok(edge
        .store()
        .fact(id)?
        .is_some_and(|f| f.superseded_at.is_none()))
}
