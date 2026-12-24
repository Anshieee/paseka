// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! Hybrid retrieval over the garden: lexical candidates from the store's FTS5 index and dense
//! candidates from cosine over the resident matrix or the stored vectors, fused by weighted
//! reciprocal rank (RRF). Without
//! an embedder the search is lexical only. Seedbed records, passages of curated documents among
//! them, have no vectors and enter the fusion through the lexical ranking alone. Passive
//! pointers (one line per entity, no text) are the hits of the same ranking that carry enough
//! evidence from at least one source, passages left out; trivial prompts get none. A search
//! made for a person's view reads only the facts they see, inside the store's queries before
//! ranking (ADR-0181 section 7).

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::hash::Hash;
use std::thread;

use crate::edge::{entity_kind, normalise, seed_ref};
use crate::embed::{EmbedError, Embedder, dot};
use crate::matrix::Matrix;
use crate::model::{Entity, EntityId, EntityKind, Fact, FactId, UnixTime, Viewer};
use crate::rerank::Reranker;
use crate::store::{Indexed, SeedRecord, Store, StoreError};

/// Knobs of one hybrid search. Defaults are the profile promoted by the owner's gold set
/// ([`RRF_K`], [`DENSE_WEIGHT`], [`HISTORY_WEIGHT`]).
#[derive(Clone, Debug, PartialEq)]
pub struct SearchParams {
    /// Results to return.
    pub k: usize,
    /// Candidates taken from each source before fusion.
    pub candidates: usize,
    /// RRF constant: a hit at rank `r` adds `weight / (rrf_k + r)`.
    pub rrf_k: f32,
    /// Weight of the dense ranking.
    pub dense_weight: f32,
    /// Weight of the lexical ranking.
    pub lexical_weight: f32,
    /// Clean the lexical query (drop request words and e-mail addresses, add loanword forms).
    pub rewrite: bool,
    /// World time the facts must hold at.
    pub valid_at: UnixTime,
    /// Transaction time: what the garden knew then (`as_of`).
    pub known_at: UnixTime,
    /// Whether private facts may be returned.
    pub include_private: bool,
    /// Factor in [0, 1] on the fused score of a fact or a record whose evidence is a history
    /// archive item (`source_ref` starting with `archive:`); other evidence keeps 1. See
    /// [`HISTORY_WEIGHT`].
    pub history_weight: f32,
    /// Whose view the candidates are read for (ADR-0181 section 7): a person's reads only the
    /// facts they see and no seedbed record, inside the store's queries.
    pub viewer: Viewer,
}

/// Default of [`SearchParams::rrf_k`] (ADR-0045, amended 2026-12-03 and 2026-12-09). Measured on
/// the owner's long messages, `rrf_k` 60 with [`DENSE_WEIGHT`] 2 and [`HISTORY_WEIGHT`] 1 raised
/// hit@3 from 0.26 to 0.50 and crit@5 from 0.13 to 0.25 (p < 0.001) against `rrf_k` 5 with
/// history weight 0.1, at no added latency. A larger `rrf_k` flattens the reciprocal ranks, so a
/// hit both sources rank well beats a hit only one source ranks first.
pub const RRF_K: f32 = 60.0;

/// Default of [`SearchParams::dense_weight`]; see [`RRF_K`]. The lexical weight stays 1.
pub const DENSE_WEIGHT: f32 = 2.0;

/// Default of [`SearchParams::history_weight`] (ADR-0081, amended 2026-12-09): 1, no discount.
/// The earlier 0.1 kept the facts the night lifts from the conversation history, more than half
/// of the owner's garden, out of the top almost always. The weight stays a knob: below 1 it
/// multiplies the fused score of a hit whose evidence is a history archive item.
pub const HISTORY_WEIGHT: f32 = 1.0;

impl SearchParams {
    /// Checks the fusion knobs: `rrf_k` and the weights finite and non-negative, one weight
    /// positive, the history weight in [0, 1].
    ///
    /// # Errors
    ///
    /// [`SearchError::Invalid`] naming the bad knob.
    pub fn validate(&self) -> Result<(), SearchError> {
        if !self.rrf_k.is_finite() || self.rrf_k < 0.0 {
            return Err(SearchError::Invalid(
                "RRF k must be finite and non-negative".into(),
            ));
        }
        let ok = |w: f32| w.is_finite() && w >= 0.0;
        if !ok(self.dense_weight) || !ok(self.lexical_weight) {
            return Err(SearchError::Invalid(
                "weights must be finite and non-negative".into(),
            ));
        }
        if self.dense_weight == 0.0 && self.lexical_weight == 0.0 {
            return Err(SearchError::Invalid("both weights are zero".into()));
        }
        if !(0.0..=1.0).contains(&self.history_weight) {
            return Err(SearchError::Invalid(
                "history weight must be between 0 and 1".into(),
            ));
        }
        Ok(())
    }

    /// The default profile at time `now` on both axes, for the owner.
    pub fn at(now: UnixTime) -> Self {
        Self {
            k: 3,
            candidates: 100,
            rrf_k: RRF_K,
            dense_weight: DENSE_WEIGHT,
            lexical_weight: 1.0,
            rewrite: true,
            valid_at: now,
            known_at: now,
            include_private: false,
            history_weight: HISTORY_WEIGHT,
            viewer: Viewer::Owner,
        }
    }
}

/// Failure of a search.
#[derive(Debug)]
pub enum SearchError {
    /// The store failed.
    Store(StoreError),
    /// The embedder failed.
    Embed(EmbedError),
    /// A parameter is out of range.
    Invalid(String),
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(e) => write!(f, "search: {e}"),
            Self::Embed(e) => write!(f, "search: {e}"),
            Self::Invalid(m) => write!(f, "search: {m}"),
        }
    }
}

impl std::error::Error for SearchError {}

impl From<StoreError> for SearchError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<EmbedError> for SearchError {
    fn from(e: EmbedError) -> Self {
        Self::Embed(e)
    }
}

/// Weighted reciprocal rank fusion. Each ranking counts an item once, at its first position
/// (rank from 1); the fused score is the sum of `weight / (k + rank)` over rankings with a
/// non-zero weight. Best first, ties by the item's order.
///
/// # Errors
///
/// [`SearchError::Invalid`] when `k` is negative or not finite, or the weights are negative,
/// not finite or all zero.
pub fn rrf<T: Clone + Eq + Hash + Ord>(
    rankings: &[(f32, &[T])],
    k: f32,
) -> Result<Vec<(T, f32)>, SearchError> {
    if !k.is_finite() || k < 0.0 {
        return Err(SearchError::Invalid(
            "RRF k must be finite and non-negative".into(),
        ));
    }
    let weights_ok = rankings.iter().all(|(w, _)| w.is_finite() && *w >= 0.0)
        && rankings.iter().any(|(w, _)| *w > 0.0);
    if !weights_ok {
        return Err(SearchError::Invalid(
            "RRF weights must be finite, non-negative and not all zero".into(),
        ));
    }
    let mut scores: HashMap<&T, f32> = HashMap::new();
    for (weight, items) in rankings {
        if *weight == 0.0 {
            continue;
        }
        let mut seen = std::collections::HashSet::new();
        let mut rank = 0_u32;
        for item in *items {
            if seen.insert(item) {
                rank += 1;
                #[allow(clippy::cast_precision_loss)] // ranks stay far below 2^24
                let r = rank as f32;
                *scores.entry(item).or_insert(0.0) += weight / (k + r);
            }
        }
    }
    let mut out: Vec<(T, f32)> = scores.into_iter().map(|(t, s)| (t.clone(), s)).collect();
    crate::sort::sort_by(&mut out, |a, b| {
        b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0))
    });
    Ok(out)
}

/// Request and grammar words that only broaden an OR query (Russian), kept from the reference
/// prototype. Content words, names, numbers and negation stay.
const STOP: &[&str] = &[
    "а",
    "и",
    "или",
    "но",
    "в",
    "во",
    "на",
    "по",
    "у",
    "с",
    "со",
    "к",
    "ко",
    "до",
    "от",
    "для",
    "из",
    "за",
    "про",
    "об",
    "о",
    "через",
    "мой",
    "моя",
    "моё",
    "твой",
    "твоя",
    "мы",
    "вы",
    "я",
    "ты",
    "он",
    "она",
    "оно",
    "они",
    "мне",
    "меня",
    "тебя",
    "его",
    "её",
    "их",
    "нам",
    "нас",
    "ваш",
    "этот",
    "это",
    "тот",
    "то",
    "такой",
    "как",
    "какой",
    "какая",
    "какие",
    "когда",
    "где",
    "сколько",
    "который",
    "что",
    "чтобы",
    "если",
    "есть",
    "быть",
    "был",
    "была",
    "были",
    "будет",
    "тут",
    "там",
    "вот",
    "уже",
    "ещё",
    "еще",
    "просто",
    "пожалуйста",
    "дай",
    "дать",
    "найти",
    "найди",
    "скинь",
    "скинуть",
    "пришли",
    "отправь",
    "добавь",
];

/// Generic technical slang and its standard forms; no person aliases or saved answers.
const LOANWORDS: &[(&str, &str)] = &[
    ("сервак", "сервер server"),
    ("юзер", "пользователь user"),
    ("фаервол", "firewall"),
    ("фаерволл", "firewall"),
    ("файрвол", "firewall"),
    ("пдф", "pdf"),
    ("ворк", "work"),
    ("пермит", "permit"),
    ("телега", "telegram"),
    ("линк", "ссылка link"),
    ("репо", "репозиторий repository"),
];

/// Characters past which a query is cut: longer text keeps its head and its tail.
const QUERY_MAX_CHARS: usize = 4_000;
const QUERY_HEAD_CHARS: usize = 3_000;
const QUERY_TAIL_CHARS: usize = 900;

/// Characters past which the query the dense side embeds is cut, shorter than
/// [`QUERY_MAX_CHARS`]: the embedder's time grows with the text (ADR-0045, amended 2026-12-09).
const DENSE_QUERY_MAX_CHARS: usize = 800;
const DENSE_QUERY_HEAD_CHARS: usize = 600;
const DENSE_QUERY_TAIL_CHARS: usize = 200;

/// `query` trimmed; above 4000 characters only its first 3000 and last 900 characters,
/// joined by a blank line, so the work of a search does not grow with the prompt.
pub fn bounded_query(query: &str) -> Cow<'_, str> {
    head_and_tail(query, QUERY_MAX_CHARS, QUERY_HEAD_CHARS, QUERY_TAIL_CHARS)
}

/// `query` trimmed; above 800 characters only its first 600 and last 200 characters, joined
/// by a blank line: the text the dense side embeds. The lexical side searches the longer
/// [`bounded_query`].
pub fn dense_query(query: &str) -> Cow<'_, str> {
    head_and_tail(
        query,
        DENSE_QUERY_MAX_CHARS,
        DENSE_QUERY_HEAD_CHARS,
        DENSE_QUERY_TAIL_CHARS,
    )
}

/// `text` trimmed; above `max` characters only its first `head` and last `tail` (at least 1)
/// characters, joined by a blank line. Cut at character boundaries, never inside one.
fn head_and_tail(text: &str, max: usize, head: usize, tail: usize) -> Cow<'_, str> {
    let text = text.trim();
    if text.chars().nth(max).is_none() {
        return text.into();
    }
    let head_end = text.char_indices().nth(head).map_or(text.len(), |(i, _)| i);
    let tail_start = text
        .char_indices()
        .rev()
        .nth(tail.saturating_sub(1))
        .map_or(0, |(i, _)| i);
    format!(
        "{}\n\n{}",
        text[..head_end].trim_end(),
        text[tail_start..].trim_start()
    )
    .into()
}

/// Acknowledgements and greetings that carry nothing to recall: the English set of the
/// reference agent plus their Russian counterparts.
const TRIVIAL: &[&str] = &[
    "yes",
    "no",
    "ok",
    "okay",
    "sure",
    "thanks",
    "thank you",
    "y",
    "n",
    "yep",
    "nope",
    "yeah",
    "nah",
    "hi",
    "hey",
    "hello",
    "yo",
    "sup",
    "continue",
    "go ahead",
    "do it",
    "proceed",
    "got it",
    "cool",
    "nice",
    "great",
    "done",
    "next",
    "lgtm",
    "k",
    "да",
    "нет",
    "ок",
    "окей",
    "ага",
    "угу",
    "спасибо",
    "спс",
    "привет",
    "понял",
    "поняла",
    "понятно",
    "хорошо",
    "ладно",
    "давай",
    "дальше",
    "продолжай",
    "готово",
    "отлично",
    "супер",
    "норм",
];

/// Characters allowed after a trivial word.
const TRIVIAL_TAIL: &str =
    "!?.:;,\"'~\u{2018}\u{2019}\u{201c}\u{201d}\u{2014}\u{2013}\u{2026}()[]{}<>*&^%$#@+=`";

/// Whether `text` is too trivial to recall anything for: empty, a slash command (`/` and a
/// command word without another `/`, so an absolute path is none), or a bare greeting or
/// acknowledgement followed only by spaces and punctuation.
pub fn is_trivial_prompt(text: &str) -> bool {
    let t = text.trim();
    let command = t.strip_prefix('/').is_some_and(|rest| {
        !rest
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .contains('/')
    });
    if t.is_empty() || command {
        return true;
    }
    let word = t
        .trim_end_matches(|c: char| c.is_whitespace() || TRIVIAL_TAIL.contains(c))
        .to_lowercase();
    TRIVIAL.contains(&word.as_str())
}

/// Casefolded runs of letters and digits.
pub fn tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Lexical form of a query: e-mail addresses and request words dropped, duplicates removed,
/// loanword forms appended. Falls back to the original query when nothing would remain.
pub fn clean_query(query: &str) -> String {
    let without_email: Vec<&str> = query.split_whitespace().filter(|w| !is_email(w)).collect();
    let mut kept: Vec<String> = Vec::new();
    for t in tokens(&without_email.join(" ")) {
        if !STOP.contains(&t.as_str()) && !kept.contains(&t) {
            kept.push(t);
        }
    }
    if kept.is_empty() {
        return query.to_owned();
    }
    let mut extra: Vec<&str> = Vec::new();
    for t in &kept {
        if let Some((_, forms)) = LOANWORDS.iter().find(|(w, _)| w == t)
            && !extra.contains(forms)
        {
            extra.push(forms);
        }
    }
    let mut out = kept.join(" ");
    for e in extra {
        out.push(' ');
        out.push_str(e);
    }
    out
}

fn is_email(word: &str) -> bool {
    let w = word.trim_matches(|c: char| !c.is_alphanumeric());
    match w.split_once('@') {
        Some((user, host)) => {
            !user.is_empty() && host.contains('.') && !host.starts_with('.') && !host.ends_with('.')
        }
        None => false,
    }
}

/// One fused result.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// The fact or the seedbed record.
    pub id: Indexed,
    /// Fused RRF score times the history weight when its evidence is an archive item, higher =
    /// better.
    pub score: f32,
}

/// Ranked candidates of each source before fusion, best first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Candidates {
    /// From the FTS5 index, facts and records, with bm25-derived scores.
    pub lexical: Vec<(Indexed, f32)>,
    /// From cosine over the matrix or the stored vectors; empty without an embedder.
    pub dense: Vec<(FactId, f32)>,
}

/// Hybrid search over one store. Dense ranking is brute force over every vector that holds at
/// the requested times, read from the resident matrix when it answers for them, else decoded
/// from the store; fine up to some ten thousand facts.
pub struct Searcher<'a> {
    store: &'a Store,
    embedder: Option<&'a dyn Embedder>,
    reranker: &'a dyn Reranker,
    matrix: Option<&'a Matrix>,
}

impl<'a> Searcher<'a> {
    /// Searcher over `store` whose fused hits `reranker` reorders; lexical only when `embedder`
    /// is `None`.
    pub fn new(
        store: &'a Store,
        embedder: Option<&'a dyn Embedder>,
        reranker: &'a dyn Reranker,
    ) -> Self {
        Self {
            store,
            embedder,
            reranker,
            matrix: None,
        }
    }

    /// The searcher whose dense side reads `matrix` wherever [`Matrix::nearest`] answers.
    #[must_use]
    pub fn with_matrix(mut self, matrix: &'a Matrix) -> Self {
        self.matrix = Some(matrix);
        self
    }

    /// Candidates of each source for [`bounded_query`] of `query`, `p.candidates` per source.
    /// The lexical side searches it (cleaned with `p.rewrite`); the dense side embeds its
    /// [`dense_query`] on a thread of its own meanwhile, then ranks the vectors.
    ///
    /// # Errors
    ///
    /// [`SearchError`] when `p` is invalid or the store or the embedder fails, the store's
    /// failure first.
    pub fn candidates(&self, query: &str, p: &SearchParams) -> Result<Candidates, SearchError> {
        p.validate()?;
        let query = bounded_query(query);
        let query = query.as_ref();
        let lexical_query = if p.rewrite {
            clean_query(query)
        } else {
            query.to_owned()
        };
        let lexical = || {
            self.store.lexical_for(
                &lexical_query,
                p.candidates,
                p.valid_at,
                p.known_at,
                p.include_private,
                &p.viewer,
            )
        };
        let Some(e) = self.embedder.filter(|_| p.dense_weight > 0.0) else {
            return Ok(Candidates {
                lexical: lexical()?,
                dense: Vec::new(),
            });
        };
        // The dense side sees the original text, as in the prototype, cut shorter.
        let (lexical, q) = embed_alongside(e, &dense_query(query), lexical);
        let lexical = lexical?;
        let q = q?;
        let dense = match self.resident(e.model_id(), &q, p)? {
            Some(scored) => scored,
            None => stored_nearest(self.store, e.model_id(), &q, p)?,
        };
        Ok(Candidates { lexical, dense })
    }

    /// The `p.candidates` rows of the resident matrix most like `q`, or `None` when it does not
    /// answer for `model` at `p.known_at`. For a person it scores only the facts they see
    /// ([`Store::visible_facts`]).
    fn resident(
        &self,
        model: &str,
        q: &[f32],
        p: &SearchParams,
    ) -> Result<Option<Vec<(FactId, f32)>>, StoreError> {
        let Some(m) = self.matrix.filter(|m| m.is_of(model)) else {
            return Ok(None);
        };
        Ok(match &p.viewer {
            Viewer::Owner => m.nearest(
                model,
                q,
                p.valid_at,
                p.known_at,
                p.include_private,
                p.candidates,
            ),
            Viewer::Person(_) => {
                let seen = self
                    .store
                    .visible_facts(&p.viewer, p.valid_at, p.known_at)?;
                m.nearest_among(model, q, p.valid_at, p.known_at, &seen, p.candidates)
            }
        })
    }

    /// Best `p.k` facts and records for `query` by RRF of the dense and the lexical ranking, in
    /// the reranker's order.
    ///
    /// # Errors
    ///
    /// [`SearchError`] when `p` is invalid or the store, the embedder or the reranker fails.
    pub fn search(&self, query: &str, p: &SearchParams) -> Result<Vec<Hit>, SearchError> {
        let c = self.candidates(query, p)?;
        let mut hits = self.ranked(query, &c, p)?;
        hits.truncate(p.k);
        Ok(hits)
    }

    /// [`fuse`] of `c`, weighted by provenance ([`weigh_history`]), reordered by the reranker.
    fn ranked(
        &self,
        query: &str,
        c: &Candidates,
        p: &SearchParams,
    ) -> Result<Vec<Hit>, SearchError> {
        let dense: Vec<(Indexed, f32)> = c
            .dense
            .iter()
            .map(|(id, s)| (Indexed::Fact(id.clone()), *s))
            .collect();
        let mut hits: Vec<Hit> = fuse(&dense, &c.lexical, p)?
            .into_iter()
            .map(|(id, score)| Hit { id, score })
            .collect();
        weigh_history(self.store, &mut hits, p.history_weight)?;
        self.reranker.rerank(self.store, query, &mut hits)?;
        Ok(hits)
    }
}

/// Multiplies the score of every hit whose evidence is a history archive item
/// ([`Store::history_evidence`], one query over the hits) by `weight` and sorts the hits again,
/// best first and ties by id as [`rrf`] does. Nothing to do at weight 1.
///
/// # Errors
///
/// [`SearchError::Store`] when the store fails.
fn weigh_history(store: &Store, hits: &mut [Hit], weight: f32) -> Result<(), SearchError> {
    if weight >= 1.0 || hits.is_empty() {
        return Ok(());
    }
    let ids: Vec<Indexed> = hits.iter().map(|h| h.id.clone()).collect();
    let history = store.history_evidence(&ids)?;
    if history.is_empty() {
        return Ok(());
    }
    for h in hits.iter_mut() {
        if history.contains(&h.id) {
            h.score *= weight;
        }
    }
    crate::sort::sort_by(hits, |a, b| {
        b.score.total_cmp(&a.score).then_with(|| a.id.cmp(&b.id))
    });
    Ok(())
}

/// `e`'s vector of the query `text`, embedded on a scoped thread while `meanwhile` runs on this
/// one, with what `meanwhile` returned. Only the embedder crosses to the thread; the store's
/// connection stays here. A panic of the embedding is [`EmbedError::Run`], not a panic here.
/// When the system gives no thread, the embedding runs here after `meanwhile`.
fn embed_alongside<T>(
    e: &dyn Embedder,
    text: &str,
    meanwhile: impl FnOnce() -> T,
) -> (T, Result<Vec<f32>, EmbedError>) {
    thread::scope(|scope| {
        let embedding = thread::Builder::new()
            .name("garden-query".into())
            .spawn_scoped(scope, || e.embed_query(text));
        let done = meanwhile();
        let vector = match embedding {
            Ok(embedding) => embedding
                .join()
                .unwrap_or_else(|_| Err(EmbedError::Run("the query's embedding panicked".into()))),
            Err(_) => e.embed_query(text),
        };
        (done, vector)
    })
}

/// How many scores [`stored_nearest`] keeps before it cuts them to the best, at least.
const KEPT_SCORES: usize = 1_024;

/// The `p.candidates` stored vectors of `model` most like `q` among the facts that hold at the
/// times of `p` and that its viewer sees, best first and ties by fact id.
fn stored_nearest(
    store: &Store,
    model: &str,
    q: &[f32],
    p: &SearchParams,
) -> Result<Vec<(FactId, f32)>, StoreError> {
    let mut best: Vec<(FactId, f32)> = Vec::new();
    // The last of the best at the last cut: a lower score is never among them.
    let mut floor: Option<f32> = None;
    let cut = |best: &mut Vec<(FactId, f32)>| {
        best.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        best.truncate(p.candidates);
    };
    let times = (p.valid_at, p.known_at);
    let full = p.candidates.saturating_mul(2).max(KEPT_SCORES);
    store.each_vector_for(model, times, p.include_private, &p.viewer, &mut |id, v| {
        let likeness = dot(q, v);
        if floor.is_some_and(|floor| likeness.total_cmp(&floor).is_lt()) {
            return Ok(());
        }
        best.push((FactId(id.to_owned()), likeness));
        if best.len() == full {
            cut(&mut best);
            floor = best.last().map(|(_, likeness)| *likeness);
        }
        Ok(())
    })?;
    cut(&mut best);
    Ok(best)
}

/// RRF of the `dense` and the `lexical` candidates with the weights of `p`, dense first: each
/// item with its fused score, best first.
///
/// # Errors
///
/// [`SearchError::Invalid`] for invalid weights or `rrf_k`.
pub fn fuse<T: Clone + Eq + Hash + Ord>(
    dense: &[(T, f32)],
    lexical: &[(T, f32)],
    p: &SearchParams,
) -> Result<Vec<(T, f32)>, SearchError> {
    let dense: Vec<T> = dense.iter().map(|(id, _)| id.clone()).collect();
    let lexical: Vec<T> = lexical.iter().map(|(id, _)| id.clone()).collect();
    let dense_weight = if dense.is_empty() {
        0.0
    } else {
        p.dense_weight
    };
    if dense_weight == 0.0 && (lexical.is_empty() || p.lexical_weight == 0.0) {
        return Ok(Vec::new());
    }
    rrf(
        &[(dense_weight, &dense), (p.lexical_weight, &lexical)],
        p.rrf_k,
    )
}

/// How the hints of a fact were ranked (ADR-0096 section 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Basis {
    /// By cosine of the stored vectors of the embedder's model.
    Dense,
    /// By the lexical ranking of the fact's text over the facts of its entity and of the
    /// entities that share a name or an alias with it.
    Lexical,
}

impl Basis {
    /// The stored and wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dense => "dense",
            Self::Lexical => "lexical",
        }
    }
}

/// The `k` facts nearest to `fact` among those about its entity and the entities that share a
/// name or an alias with it that hold at (`valid_at`, `known_at`), other than it and other than
/// those `skip` names, private ones included, best first (ADR-0096 section 1). With a vector of
/// `model` for `fact` they are ranked by cosine of the stored vectors of `model`, ties by id,
/// with no threshold and no lexical ranking (a fact without such a vector is not ranked);
/// otherwise, and always without `model`, by the lexical ranking of its text.
///
/// # Errors
///
/// [`SearchError`] when the store fails or the entity of `fact` is missing.
pub fn nearest(
    store: &Store,
    fact: &Fact,
    model: Option<&str>,
    k: usize,
    valid_at: UnixTime,
    known_at: UnixTime,
    skip: &dyn Fn(&FactId) -> bool,
) -> Result<(Vec<FactId>, Basis), SearchError> {
    let entities = siblings(store, &fact.entity)?;
    if let Some(model) = model {
        if let Some(own) = store.vector_of(&fact.id, model)? {
            // Whether `fact` itself is among the facts that hold.
            let mut holds = false;
            let mut dense: Vec<(FactId, f32)> = Vec::new();
            for e in &entities {
                store.each_vector_of(e, model, (valid_at, known_at), &mut |id, v| {
                    let id = FactId(id.to_owned());
                    if id == fact.id {
                        holds = true;
                    } else if !skip(&id) {
                        dense.push((id, dot(&own, v)));
                    }
                    Ok(())
                })?;
            }
            if holds {
                crate::sort::sort_by(&mut dense, |a, b| {
                    b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0))
                });
                let ids = dense.into_iter().take(k).map(|(id, _)| id).collect();
                return Ok((ids, Basis::Dense));
            }
        }
    }
    let query = clean_query(&bounded_query(&fact.text));
    let mut lexical = Vec::new();
    for e in &entities {
        let held = store.count_of(e, valid_at, known_at)?;
        lexical.extend(store.lexical_of(e, &query, held + 1, valid_at, known_at)?);
    }
    // BM25 statistics are the whole index's, so scores of separate entities compare; the
    // stable sort keeps each entity's own order on a tie.
    crate::sort::sort_by(&mut lexical, |a, b| b.1.total_cmp(&a.1));
    let ids = lexical
        .into_iter()
        .map(|(id, _)| id)
        .filter(|id| *id != fact.id && !skip(id))
        .take(k)
        .collect();
    Ok((ids, Basis::Lexical))
}

/// The entity `id` first, then by id the entities not merged away that have a name or an alias
/// equal after normalisation to its name or one of its aliases.
fn siblings(store: &Store, id: &EntityId) -> Result<Vec<EntityId>, SearchError> {
    let entity = store
        .entity(id)?
        .ok_or_else(|| StoreError::Corrupt(format!("missing entity {}", id.0)))?;
    let mut ids = vec![entity.id];
    for name in std::iter::once(&entity.name).chain(&entity.aliases) {
        for found in store.find_entities(name)? {
            if !ids.contains(&found.id) {
                ids.push(found.id);
            }
        }
    }
    crate::sort::sort(&mut ids[1..]);
    Ok(ids)
}

/// Embeds every fact of [`Store::missing_vectors`] for `embedder`'s model, `batch` texts at a
/// time; returns how many were embedded.
///
/// # Errors
///
/// [`SearchError`] when the store or the embedder fails.
pub fn index_missing(
    store: &mut Store,
    embedder: &dyn Embedder,
    batch: usize,
) -> Result<usize, SearchError> {
    index_missing_where(store, embedder, batch, &|_| true)
}

/// [`index_missing`] restricted to the facts `keep` accepts.
///
/// # Errors
///
/// [`SearchError`] when the store or the embedder fails.
pub fn index_missing_where(
    store: &mut Store,
    embedder: &dyn Embedder,
    batch: usize,
    keep: &dyn Fn(&FactId) -> bool,
) -> Result<usize, SearchError> {
    let mut missing = store.missing_vectors(embedder.model_id())?;
    missing.retain(|(id, _)| keep(id));
    let computed_at = crate::worker::Clock::now(&crate::worker::SystemClock);
    for chunk in missing.chunks(batch.max(1)) {
        let texts: Vec<&str> = chunk.iter().map(|(_, t)| t.as_str()).collect();
        let vectors = embedder.embed_passages(&texts)?;
        if vectors.len() != chunk.len() {
            return Err(SearchError::Embed(EmbedError::Run(format!(
                "{} vectors for {} texts",
                vectors.len(),
                chunk.len()
            ))));
        }
        for ((id, _), v) in chunk.iter().zip(&vectors) {
            store.put_vector(id, embedder.model_id(), v, computed_at)?;
        }
    }
    Ok(missing.len())
}

/// A passive pointer: "there is a fact about X" or "there is an unprocessed record about X",
/// without the text.
#[derive(Clone, Debug, PartialEq)]
pub struct Pointer {
    /// The fact or the record to fetch with the active search.
    pub id: Indexed,
    /// One line naming the entity the fact or the record is about.
    pub line: String,
    /// The name of that entity: the fact's entity, a record's resolved entity as it stands
    /// after any merge, else the name the record was written with, trimmed.
    pub entity: String,
    /// The kind of that entity; for a record the candidate's kind, else its entity's, else
    /// [`EntityKind::Item`].
    pub kind: EntityKind,
    /// Fused score.
    pub score: f32,
    /// Cosine of the query and the fact, when the fact was a dense candidate.
    pub cosine: Option<f32>,
    /// Lexical score (-bm25), when the hit was a lexical candidate.
    pub lexical: Option<f32>,
}

/// What a pointer is about, one pointer each: a stored entity, or the name a record was written
/// with when the write resolved none, after [`normalise`].
#[derive(PartialEq)]
enum About {
    Entity(EntityId),
    Name(String),
}

/// How many passive pointers at most and the evidence a hit needs to become one: a cosine of
/// at least `min_cosine` or a lexical score (-bm25) of at least `min_lexical`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerGate {
    /// Pointers to return at most.
    pub n: usize,
    /// Least dense cosine that qualifies a hit.
    pub min_cosine: f32,
    /// Least lexical score (-bm25) that qualifies a hit.
    pub min_lexical: f32,
}

impl Default for PointerGate {
    /// Three pointers; cosine 0.3 or -bm25 8.0, set on the synthetic gold set with the fake
    /// embedder (ADR-0045 section 3).
    fn default() -> Self {
        Self {
            n: 3,
            min_cosine: 0.3,
            min_lexical: 8.0,
        }
    }
}

/// Tier (b) of retrieval: up to `gate.n` pointers for `query`, one per entity, in the order of
/// [`Searcher::search`], each to a fact that holds at the times of `p` or to an unprocessed
/// seedbed record with an entity, never a passage, with enough evidence from one source (see
/// [`PointerGate`]). A trivial prompt ([`is_trivial_prompt`]) gets none. No LLM; texts are not
/// returned.
///
/// # Errors
///
/// [`SearchError`] when `p` is invalid or the store, the embedder or the reranker fails.
pub fn pointers(
    searcher: &Searcher<'_>,
    query: &str,
    p: &SearchParams,
    gate: &PointerGate,
) -> Result<Vec<Pointer>, SearchError> {
    if is_trivial_prompt(query) || gate.n == 0 {
        return Ok(Vec::new());
    }
    let c = searcher.candidates(query, p)?;
    let cosine: HashMap<&FactId, f32> = c.dense.iter().map(|(id, s)| (id, *s)).collect();
    let lexical: HashMap<&Indexed, f32> = c.lexical.iter().map(|(id, s)| (id, *s)).collect();
    let store = searcher.store;
    let mut out: Vec<Pointer> = Vec::new();
    let mut seen: Vec<About> = Vec::new();
    for hit in searcher.ranked(query, &c, p)? {
        if out.len() == gate.n {
            break;
        }
        let cos = match &hit.id {
            Indexed::Fact(id) => cosine.get(id).copied(),
            Indexed::Seed(_) => None,
        };
        let lex = lexical.get(&hit.id).copied();
        let qualifies =
            cos.is_some_and(|s| s >= gate.min_cosine) || lex.is_some_and(|s| s >= gate.min_lexical);
        if !qualifies {
            continue;
        }
        let (about, entity, kind, line) = match &hit.id {
            Indexed::Fact(id) => {
                let Some(fact) = store.fact(id)?.filter(|f| f.holds(p.valid_at, p.known_at)) else {
                    continue;
                };
                let entity = store.entity(&fact.entity)?.ok_or_else(|| {
                    StoreError::Corrupt(format!("fact {} of a missing entity", id.0))
                })?;
                let line = format!("there is a fact about {} ({})", entity.name, id.0);
                (About::Entity(entity.id), entity.name, entity.kind, line)
            }
            Indexed::Seed(seq) => {
                let r = store.seed(*seq)?.ok_or_else(|| {
                    StoreError::Corrupt(format!("index row of a missing record {seq}"))
                })?;
                if r.settled_by(p.known_at) {
                    continue;
                }
                let (about, name, resolved) = match (record_entity(store, &r)?, &r.candidate.entity)
                {
                    (Some(e), _) => (About::Entity(e.id), e.name, Some(e.kind)),
                    (None, Some(written)) if !normalise(written).is_empty() => (
                        About::Name(normalise(written)),
                        written.trim().to_owned(),
                        None,
                    ),
                    (None, _) => continue,
                };
                let kind = r
                    .candidate
                    .kind
                    .map(entity_kind)
                    .or(resolved)
                    .unwrap_or(EntityKind::Item);
                let line = format!(
                    "there is an unprocessed record about {name} ({})",
                    seed_ref(*seq)
                );
                (about, name, kind, line)
            }
        };
        if seen.contains(&about) {
            continue;
        }
        out.push(Pointer {
            line,
            entity,
            kind,
            id: hit.id,
            score: hit.score,
            cosine: cos,
            lexical: lex,
        });
        seen.push(about);
    }
    Ok(out)
}

/// The entity the seedbed record `r` is about now: the survivor of the entity its write
/// resolved, none when the write resolved none.
///
/// # Errors
///
/// [`StoreError`] when the store fails or the resolved entity is missing.
pub(crate) fn record_entity(store: &Store, r: &SeedRecord) -> Result<Option<Entity>, StoreError> {
    r.entity
        .as_ref()
        .map(|e| {
            store.survivor(e)?.ok_or_else(|| {
                StoreError::Corrupt(format!("record {} of a missing entity {}", r.seq, e.0))
            })
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rrf_sums_weighted_reciprocal_ranks() {
        let dense = ["a", "b", "c"];
        let lexical = ["b", "d"];
        let out = rrf(&[(1.0, &dense[..]), (1.0, &lexical[..])], 0.0).unwrap();
        // b: 1/2 + 1/1, a: 1/1, d: 1/2, c: 1/3
        let names: Vec<&str> = out.iter().map(|(t, _)| *t).collect();
        assert_eq!(names, ["b", "a", "d", "c"]);
        assert!((out[0].1 - 1.5).abs() < 1e-6);
    }

    #[test]
    fn rrf_counts_first_occurrence_and_breaks_ties_by_item() {
        let one = ["x", "x", "y"];
        let out = rrf(&[(1.0, &one[..])], 60.0).unwrap();
        assert!((out[1].1 - 1.0 / 62.0).abs() < 1e-7, "y is rank 2, not 3");
        let a = ["p"];
        let b = ["o"];
        let tie = rrf(&[(1.0, &a[..]), (1.0, &b[..])], 0.0).unwrap();
        assert_eq!(tie[0].0, "o");
    }

    #[test]
    fn rrf_validates_parameters() {
        let a = ["p"];
        assert!(rrf(&[(1.0, &a[..])], -1.0).is_err());
        assert!(rrf(&[(1.0, &a[..])], f32::NAN).is_err());
        assert!(rrf(&[(0.0, &a[..])], 0.0).is_err());
        assert!(rrf(&[(-1.0, &a[..]), (1.0, &a[..])], 0.0).is_err());
        let zero_weight_source = rrf(&[(0.0, &a[..]), (2.0, &["q"][..])], 0.0).unwrap();
        assert_eq!(zero_weight_source, vec![("q", 2.0)]);
    }

    #[test]
    fn cleanup_drops_request_words_and_emails() {
        assert_eq!(
            clean_query("Найди, пожалуйста, мой договор аренды"),
            "договор аренды"
        );
        assert_eq!(
            clean_query("письмо от a.b@example.org про счёт"),
            "письмо счёт"
        );
        assert_eq!(clean_query("где мой"), "где мой", "falls back when empty");
        assert_eq!(clean_query("dentist Dentist"), "dentist");
    }

    #[test]
    fn trivial_prompts_match_whole_words_only() {
        for t in [
            "",
            "   ",
            "/help",
            "/model fast",
            "ok",
            "OK!",
            "thanks :)",
            "thank you.",
            "done???",
            "Спасибо!",
            "ага",
        ] {
            assert!(is_trivial_prompt(t), "{t:?}");
        }
        for t in [
            "k8s",
            "note",
            "/srv/example/data",
            "okay then where is it",
            "thank  you",
            "нет ли у меня паспорта",
        ] {
            assert!(!is_trivial_prompt(t), "{t:?}");
        }
    }

    #[test]
    fn long_queries_keep_head_and_tail() {
        assert_eq!(bounded_query("  short  "), "short");
        let long = format!(
            "{}{}{}",
            "h".repeat(3_000),
            "m".repeat(5_000),
            "t".repeat(900)
        );
        let b = bounded_query(&long);
        assert_eq!(b.chars().count(), 3_902);
        assert!(b.starts_with('h') && b.ends_with('t') && !b.contains('m'));
        let exact = "ж".repeat(4_000);
        assert_eq!(bounded_query(&exact), exact.as_str());
    }

    #[test]
    fn dense_queries_keep_head_and_tail_by_characters() {
        assert_eq!(dense_query("  short  "), "short");
        let exact = "ж🐝".repeat(400);
        assert_eq!(dense_query(&exact), exact.as_str(), "800 characters stay");
        // Two- and four-byte characters on both sides of each cut: a cut by bytes would tear
        // one or keep the wrong count.
        let head = "aж🐝b".repeat(150);
        let tail = "🐝ж".repeat(100);
        let long = format!("  {head}{}{tail}  ", "m".repeat(3_000));
        let d = dense_query(&long);
        assert_eq!(d, format!("{head}\n\n{tail}"));
        assert_eq!(
            d.chars().count(),
            DENSE_QUERY_HEAD_CHARS + 2 + DENSE_QUERY_TAIL_CHARS
        );
        let over = format!("{exact}x");
        let d = dense_query(&over);
        assert_eq!(d.chars().count(), 802, "801 characters are cut");
        assert!(d.starts_with("ж🐝") && d.ends_with("🐝x"));
        let longer = format!("{head}{}{tail}", "m".repeat(9_000));
        assert_eq!(
            dense_query(&bounded_query(&longer)),
            format!("{head}\n\n{tail}"),
            "the dense cut of the bounded query keeps the query's own head and tail"
        );
    }

    /// The fake embedder that signals `started` from inside `embed_query`.
    struct Signalling {
        inner: crate::embed::HashEmbedder,
        started: std::sync::mpsc::SyncSender<()>,
    }

    impl Embedder for Signalling {
        fn model_id(&self) -> &str {
            self.inner.model_id()
        }

        fn dim(&self) -> usize {
            self.inner.dim()
        }

        fn embed_query(&self, text: &str) -> Result<Vec<f32>, EmbedError> {
            let _ = self.started.send(());
            self.inner.embed_query(text)
        }

        fn embed_passages(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, EmbedError> {
            self.inner.embed_passages(texts)
        }
    }

    #[test]
    fn the_query_is_embedded_while_the_other_side_runs() {
        let fake = crate::embed::HashEmbedder::new(16);
        let (started, seen) = std::sync::mpsc::sync_channel(1);
        let e = Signalling {
            inner: fake.clone(),
            started,
        };
        // Run one after the other, the other side would wait out its timeout.
        let (waited, vector) = embed_alongside(&e, "dentist", || {
            seen.recv_timeout(std::time::Duration::from_secs(60))
        });
        assert!(
            waited.is_ok(),
            "the embedding started before the other side ended"
        );
        assert_eq!(vector.unwrap(), fake.embed_query("dentist").unwrap());
    }

    #[test]
    fn params_are_validated() {
        let ok = SearchParams::at(0);
        assert!(ok.validate().is_ok());
        for edge in [0.0, 1.0] {
            let p = SearchParams {
                history_weight: edge,
                ..ok.clone()
            };
            assert!(p.validate().is_ok());
        }
        for bad in [
            SearchParams {
                dense_weight: f32::NAN,
                ..ok.clone()
            },
            SearchParams {
                dense_weight: -1.0,
                ..ok.clone()
            },
            SearchParams {
                lexical_weight: f32::INFINITY,
                ..ok.clone()
            },
            SearchParams {
                rrf_k: -0.5,
                ..ok.clone()
            },
            SearchParams {
                dense_weight: 0.0,
                lexical_weight: 0.0,
                ..ok.clone()
            },
            SearchParams {
                history_weight: f32::NAN,
                ..ok.clone()
            },
            SearchParams {
                history_weight: -0.1,
                ..ok.clone()
            },
            SearchParams {
                history_weight: 1.01,
                ..ok.clone()
            },
        ] {
            assert!(
                matches!(bad.validate(), Err(SearchError::Invalid(_))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn cleanup_appends_loanword_forms() {
        assert_eq!(
            clean_query("какой сервак у юзер"),
            "сервак юзер сервер server пользователь user"
        );
    }
}
