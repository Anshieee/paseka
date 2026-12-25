//! Hybrid search and passive pointers over a hand-built store: both time axes on the dense and
//! the lexical side, private and secret facts, the query each side gets, the dense side's
//! thread, parameter checks. All people, places and texts are fictional.

#![allow(missing_docs, clippy::unwrap_used)]

mod support;

use std::sync::Mutex;

use paseka_garden::embed::{EmbedError, Embedder, HashEmbedder, dot};
use paseka_garden::model::{EntityKind, Fact, FactId, Sensitivity, SourceKind};
use paseka_garden::rerank::NoReranker;
use paseka_garden::search::{
    Candidates, DENSE_WEIGHT, HISTORY_WEIGHT, PointerGate, RRF_K, SearchError, SearchParams,
    Searcher, bounded_query, clean_query, dense_query, index_missing, pointers,
};
use paseka_garden::store::{Indexed, Store};

const DAY: i64 = 86_400;
const NOW: i64 = 1_800_000_000;

fn hit(id: &str) -> Indexed {
    Indexed::Fact(FactId(id.into()))
}

/// [`support::fact`] about Mira, valid over `valid`.
fn fact(id: &str, text: &str, valid: (i64, Option<i64>), recorded_at: i64) -> Fact {
    Fact {
        valid_to: valid.1,
        ..support::fact(id, "p-mira", text, valid.0, recorded_at)
    }
}

/// Mira moved from Alder Street to Birch Road ten days ago; the garden learnt the new address
/// then. She also has a private and a secret fact.
fn garden(e: &HashEmbedder) -> Store {
    let mut s = Store::open_in_memory().unwrap();
    s.upsert_entity(&support::entity(
        "p-mira",
        EntityKind::Person,
        "Mira Velde",
        &[],
    ))
    .unwrap();
    let moved = NOW - 10 * DAY;
    let facts = [
        fact(
            "f-alder",
            "Lives at 4 Alder Street",
            (NOW - 400 * DAY, Some(moved)),
            NOW - 400 * DAY,
        ),
        fact("f-birch", "Lives at 9 Birch Road", (moved, None), moved),
        Fact {
            sensitivity: Sensitivity::Private,
            ..fact(
                "f-therapist",
                "Sees the therapist Orrin Hale on Thursdays",
                (NOW - 100 * DAY, None),
                NOW - 100 * DAY,
            )
        },
        Fact {
            sensitivity: Sensitivity::Secret {
                vault_ref: "vault:entry-7".into(),
            },
            ..fact(
                "f-pin",
                "Bank card PIN exists and is kept in the vault",
                (NOW - 100 * DAY, None),
                NOW - 100 * DAY,
            )
        },
    ];
    for f in &facts {
        s.insert_fact(f).unwrap();
    }
    index_missing(&mut s, e, 8).unwrap();
    s
}

fn dense_ids(s: &Searcher<'_>, q: &str, valid_at: i64, known_at: i64) -> Vec<String> {
    let p = SearchParams {
        lexical_weight: 0.0,
        valid_at,
        known_at,
        ..SearchParams::at(NOW)
    };
    s.candidates(q, &p)
        .unwrap()
        .dense
        .into_iter()
        .map(|(id, _)| id.0)
        .collect()
}

/// Every candidate passes, so only visibility and time decide what comes back.
fn open_gate() -> PointerGate {
    PointerGate {
        n: 10,
        min_cosine: -1.0,
        min_lexical: f32::NEG_INFINITY,
    }
}

#[test]
fn dense_side_follows_both_time_axes() {
    let e = HashEmbedder::new(256);
    let store = garden(&e);
    let s = Searcher::new(&store, Some(&e), &NoReranker);
    let q = "where does Mira live";
    assert_eq!(dense_ids(&s, q, NOW, NOW), ["f-birch"], "valid now");
    assert_eq!(
        dense_ids(&s, q, NOW - 50 * DAY, NOW),
        ["f-alder"],
        "valid fifty days ago"
    );
    assert_eq!(
        dense_ids(&s, q, NOW, NOW - 50 * DAY),
        Vec::<String>::new(),
        "known fifty days ago, valid now: the old address had ended, the new was unknown"
    );
    assert_eq!(
        dense_ids(&s, q, NOW - 50 * DAY, NOW - 50 * DAY),
        ["f-alder"]
    );
}

#[test]
fn hybrid_search_follows_the_valid_axis() {
    let e = HashEmbedder::new(256);
    let store = garden(&e);
    let s = Searcher::new(&store, Some(&e), &NoReranker);
    let now = s.search("Alder Street", &SearchParams::at(NOW)).unwrap();
    assert!(
        now.iter().all(|h| h.id != hit("f-alder")),
        "ended in the world"
    );
    let then = SearchParams {
        valid_at: NOW - 50 * DAY,
        ..SearchParams::at(NOW)
    };
    assert_eq!(
        s.search("Alder Street", &then).unwrap()[0].id,
        hit("f-alder")
    );
}

#[test]
fn private_facts_only_on_request() {
    let e = HashEmbedder::new(256);
    let store = garden(&e);
    let s = Searcher::new(&store, Some(&e), &NoReranker);
    let q = "therapist Orrin Hale";
    let public = SearchParams::at(NOW);
    let hits = s.search(q, &public).unwrap();
    assert!(hits.iter().all(|h| h.id != hit("f-therapist")), "{hits:?}");
    let ps = pointers(&s, q, &public, &open_gate()).unwrap();
    assert!(ps.iter().all(|p| p.id != hit("f-therapist")), "{ps:?}");

    let private = SearchParams {
        include_private: true,
        ..public
    };
    assert_eq!(s.search(q, &private).unwrap()[0].id, hit("f-therapist"));
    let ps = pointers(&s, q, &private, &PointerGate::default()).unwrap();
    assert_eq!(ps[0].id, hit("f-therapist"));
    assert!(
        !ps[0].line.contains("Orrin"),
        "a pointer names the entity, not the text"
    );
}

#[test]
fn secret_facts_never_come_back() {
    let e = HashEmbedder::new(256);
    let store = garden(&e);
    let s = Searcher::new(&store, Some(&e), &NoReranker);
    let p = SearchParams {
        include_private: true,
        k: 10,
        ..SearchParams::at(NOW)
    };
    for q in ["bank card PIN", "PIN vault", "Mira Velde"] {
        let hits = s.search(q, &p).unwrap();
        assert!(hits.iter().all(|h| h.id != hit("f-pin")), "{q}: {hits:?}");
        let ps = pointers(&s, q, &p, &open_gate()).unwrap();
        assert!(ps.iter().all(|x| x.id != hit("f-pin")), "{q}: {ps:?}");
    }
}

#[test]
fn trivial_prompts_get_no_pointers() {
    let e = HashEmbedder::new(256);
    let store = garden(&e);
    let s = Searcher::new(&store, Some(&e), &NoReranker);
    for q in ["ok", "Thanks!", "спасибо", "/new", "  "] {
        assert!(
            pointers(&s, q, &SearchParams::at(NOW), &open_gate())
                .unwrap()
                .is_empty(),
            "{q:?}"
        );
    }
}

#[test]
fn invalid_weights_are_rejected_not_ignored() {
    let e = HashEmbedder::new(256);
    let store = garden(&e);
    let s = Searcher::new(&store, Some(&e), &NoReranker);
    for dense_weight in [f32::NAN, -1.0] {
        let p = SearchParams {
            dense_weight,
            ..SearchParams::at(NOW)
        };
        assert!(matches!(
            s.search("Birch Road", &p),
            Err(SearchError::Invalid(_))
        ));
        assert!(matches!(
            pointers(&s, "Birch Road", &p, &PointerGate::default()),
            Err(SearchError::Invalid(_))
        ));
    }
}

/// A candidate of the day without an entity.
fn lifted(fact: &str) -> paseka_garden::wire::c7::ProposeRequest {
    serde_json::from_value(serde_json::json!({
        "fact": fact,
        "source_ref": "archive:7",
        "source_kind": "raw",
    }))
    .unwrap()
}

#[test]
fn records_and_facts_share_the_candidate_cut_in_one_lexical_order() {
    let e = HashEmbedder::new(256);
    let mut store = garden(&e);
    let strong = store
        .write_seed(&lifted("Birch Road, Birch Road"), None, None, NOW - DAY)
        .unwrap();
    let weak = lifted(
        "A long note from the market that mentions Birch Road once among many other words \
         about the weather, the bakery, the tram and the harbour",
    );
    store.write_seed(&weak, None, None, NOW - DAY).unwrap();
    let s = Searcher::new(&store, None, &NoReranker);
    // The lexical order alone, without the weight of history evidence.
    let p = SearchParams {
        candidates: 2,
        k: 3,
        history_weight: 1.0,
        ..SearchParams::at(NOW)
    };
    let lexical: Vec<Indexed> = s
        .candidates("Birch Road", &p)
        .unwrap()
        .lexical
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let cut = [Indexed::Seed(strong), hit("f-birch")];
    assert_eq!(
        lexical, cut,
        "a record above the fact takes one slot, the fact the other"
    );
    let hits: Vec<Indexed> = s
        .search("Birch Road", &p)
        .unwrap()
        .into_iter()
        .map(|h| h.id)
        .collect();
    assert_eq!(hits, cut);
}

/// A garden of two facts that answer the same question: one from a curated document, one the
/// night lifted from a past conversation, which says it more often and so ranks first
/// lexically. Plus a fact only the history knows.
fn provenance_garden() -> Store {
    let mut s = Store::open_in_memory().unwrap();
    s.upsert_entity(&support::entity(
        "p-mira",
        EntityKind::Person,
        "Mira Velde",
        &[],
    ))
    .unwrap();
    let raw = |id: &str, text: &str, source_ref: &str| {
        let mut f = fact(id, text, (NOW - 50 * DAY, None), NOW - 50 * DAY);
        f.provenance.kind = SourceKind::Raw;
        f.provenance.source_ref = source_ref.into();
        f
    };
    for f in [
        raw(
            "f-doc",
            "Shoe size is 45 EU, wide fit, for every pair of boots",
            "notes/clothes.md#sizes",
        ),
        raw("f-chat", "Shoe size 45. Shoe size 45 EU.", "archive:item-3"),
        raw(
            "f-kayak",
            "Rented a kayak on the lake last summer",
            "archive:item-9",
        ),
    ] {
        s.insert_fact(&f).unwrap();
    }
    s
}

fn order(s: &Searcher<'_>, q: &str, p: &SearchParams) -> Vec<Indexed> {
    s.search(q, p).unwrap().into_iter().map(|h| h.id).collect()
}

#[test]
fn the_default_profile_is_rrf_k_60_with_dense_weight_2_and_no_history_discount() {
    // The profile the owner's long messages promoted on 2026-12-09 (ADR-0045 and ADR-0081
    // amendments).
    let p = SearchParams::at(NOW);
    assert!((p.rrf_k - 60.0).abs() < f32::EPSILON, "{}", p.rrf_k);
    assert!(
        (p.dense_weight - 2.0).abs() < f32::EPSILON,
        "{}",
        p.dense_weight
    );
    assert!((p.lexical_weight - 1.0).abs() < f32::EPSILON);
    assert!(
        (p.history_weight - 1.0).abs() < f32::EPSILON,
        "{}",
        p.history_weight
    );
    assert!((p.rrf_k - RRF_K).abs() < f32::EPSILON);
    assert!((p.dense_weight - DENSE_WEIGHT).abs() < f32::EPSILON);
    assert!((p.history_weight - HISTORY_WEIGHT).abs() < f32::EPSILON);
    assert!(p.validate().is_ok());
}

/// The default profile with history evidence discounted by the knob.
fn discounted() -> SearchParams {
    SearchParams {
        history_weight: 0.1,
        ..SearchParams::at(NOW)
    }
}

#[test]
fn history_evidence_keeps_its_rank_by_default_and_the_knob_discounts_it() {
    let store = provenance_garden();
    let s = Searcher::new(&store, None, &NoReranker);
    let hits = s.search("shoe size 45", &SearchParams::at(NOW)).unwrap();
    let ids: Vec<Indexed> = hits.iter().map(|h| h.id.clone()).collect();
    assert_eq!(
        ids,
        [hit("f-chat"), hit("f-doc")],
        "no discount: the chat restatement keeps its lexical first rank"
    );
    // Ranks 1 and 2 of the lexical side: 1/(60+1) and 1/(60+2).
    assert!((hits[0].score - 1.0 / 61.0).abs() < 1e-7);
    assert!((hits[1].score - 1.0 / 62.0).abs() < 1e-7);

    let hits = s.search("shoe size 45", &discounted()).unwrap();
    let ids: Vec<Indexed> = hits.iter().map(|h| h.id.clone()).collect();
    assert_eq!(ids, [hit("f-doc"), hit("f-chat")], "still in the top k");
    // Ranks 2 and 1 of the lexical side: 1/(60+2) and 1/(60+1) times the weight.
    assert!((hits[0].score - 1.0 / 62.0).abs() < 1e-7);
    assert!(
        (hits[1].score - 0.1 / 61.0).abs() < 1e-7,
        "the score is the weighted one: {}",
        hits[1].score
    );
}

#[test]
fn history_evidence_without_a_competitor_is_still_first() {
    let store = provenance_garden();
    let s = Searcher::new(&store, None, &NoReranker);
    for p in [SearchParams::at(NOW), discounted()] {
        assert_eq!(order(&s, "kayak lake", &p), [hit("f-kayak")]);
    }
}

#[test]
fn a_record_with_an_archive_ref_is_weighted_too() {
    let mut store = provenance_garden();
    let mut c = lifted("Shoe size 45 EU, shoe size 45, shoe size");
    c.source_ref = "archive:item-12".into();
    let archived = store.write_seed(&c, None, None, NOW - DAY).unwrap();
    let mut c = lifted("Shoe size 45 EU, shoe size 45, shoe size, shoe size");
    c.source_ref = "msg:41".into();
    let typed = store.write_seed(&c, None, None, NOW - DAY).unwrap();
    let s = Searcher::new(&store, None, &NoReranker);
    let p = SearchParams {
        k: 5,
        ..discounted()
    };
    let unweighted = SearchParams {
        history_weight: 1.0,
        ..p.clone()
    };
    let before = order(&s, "shoe size 45", &unweighted);
    let after = order(&s, "shoe size 45", &p);
    let pos = |v: &[Indexed], id: &Indexed| v.iter().position(|x| x == id).unwrap();
    assert!(
        pos(&before, &Indexed::Seed(archived)) < pos(&before, &hit("f-doc")),
        "{before:?}"
    );
    assert!(
        pos(&after, &Indexed::Seed(archived)) > pos(&after, &hit("f-doc")),
        "{after:?}"
    );
    assert_eq!(
        pos(&before, &Indexed::Seed(typed)),
        pos(&after, &Indexed::Seed(typed)),
        "a record of other evidence keeps its place: {before:?} {after:?}"
    );
}

#[test]
fn pointers_use_the_weighted_order() {
    let store = provenance_garden();
    let s = Searcher::new(&store, None, &NoReranker);
    let gate = PointerGate {
        n: 1,
        ..open_gate()
    };
    for (p, first) in [(SearchParams::at(NOW), "f-chat"), (discounted(), "f-doc")] {
        let got = pointers(&s, "shoe size 45", &p, &gate).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, hit(first), "history weight {}", p.history_weight);
    }
}

#[test]
fn history_weight_out_of_range_is_refused() {
    let store = provenance_garden();
    let s = Searcher::new(&store, None, &NoReranker);
    for w in [f32::NAN, -0.5, 1.5] {
        let p = SearchParams {
            history_weight: w,
            ..SearchParams::at(NOW)
        };
        assert!(matches!(
            s.search("shoe size", &p),
            Err(SearchError::Invalid(_))
        ));
    }
}

/// The fake embedder that keeps every query it is asked to embed.
struct Recording {
    inner: HashEmbedder,
    queries: Mutex<Vec<String>>,
}

impl Recording {
    fn new() -> Self {
        Self {
            inner: HashEmbedder::new(256),
            queries: Mutex::default(),
        }
    }

    fn queries(&self) -> Vec<String> {
        self.queries.lock().unwrap().clone()
    }
}

impl Embedder for Recording {
    fn model_id(&self) -> &str {
        self.inner.model_id()
    }

    fn dim(&self) -> usize {
        self.inner.dim()
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>, EmbedError> {
        self.queries.lock().unwrap().push(text.to_owned());
        self.inner.embed_query(text)
    }

    fn embed_passages(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, EmbedError> {
        self.inner.embed_passages(texts)
    }
}

/// A message of about 2,200 characters, two- and four-byte ones among them, whose one word the
/// garden knows, "Birch", sits past the first 800 characters and before the last 800.
fn long_message() -> String {
    let head = "Пчёлы гудят над ульем 🐝, ".repeat(30);
    let middle = "мёд и воск, ".repeat(40);
    let tail = "соты 🍯 в рамке, ".repeat(30);
    format!("{head}{middle} Birch {middle}{tail}конец")
}

#[test]
fn a_long_query_reaches_the_embedder_cut_and_the_index_whole() {
    let e = Recording::new();
    let store = garden(&e.inner);
    let s = Searcher::new(&store, Some(&e), &NoReranker);
    let q = long_message();
    let c = s.candidates(&q, &SearchParams::at(NOW)).unwrap();

    let chars: Vec<char> = q.trim().chars().collect();
    assert!(chars.len() > 2_000, "{}", chars.len());
    let head: String = chars[..600].iter().collect();
    let tail: String = chars[chars.len() - 200..].iter().collect();
    let seen = e.queries();
    assert_eq!(
        seen,
        [format!("{}\n\n{}", head.trim_end(), tail.trim_start())],
        "the first 600 and the last 200 characters, whole"
    );
    let embedded = &seen[0];
    assert!(embedded.chars().count() <= 600 + 2 + 200);
    assert!(embedded.starts_with("Пчёлы гудят над ульем 🐝") && embedded.ends_with("конец"));
    assert!(embedded.contains('🍯') && !embedded.contains("Birch"));
    assert!(!c.dense.is_empty(), "the dense side ranked the cut query");
    assert!(
        c.lexical.iter().any(|(id, _)| *id == hit("f-birch")),
        "the index searched the middle of the message: {:?}",
        c.lexical
    );

    // Without the dense side the embedder is not asked.
    let lexical_only = SearchParams {
        dense_weight: 0.0,
        ..SearchParams::at(NOW)
    };
    s.candidates(&q, &lexical_only).unwrap();
    assert_eq!(e.queries().len(), 1);
}

/// The candidates of `q` one step after the other on this thread: the lexical side, then the
/// query's embedding, then the stored vectors.
fn sequential(store: &Store, e: &dyn Embedder, q: &str, p: &SearchParams) -> Candidates {
    let q = bounded_query(q);
    let lexical = store
        .lexical(
            &clean_query(&q),
            p.candidates,
            p.valid_at,
            p.known_at,
            p.include_private,
        )
        .unwrap();
    let v = e.embed_query(&dense_query(&q)).unwrap();
    let mut dense: Vec<(FactId, f32)> = store
        .vectors(e.model_id(), p.valid_at, p.known_at, p.include_private)
        .unwrap()
        .into_iter()
        .map(|(id, w)| (id, dot(&v, &w)))
        .collect();
    dense.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    dense.truncate(p.candidates);
    Candidates { lexical, dense }
}

/// Every candidate with the bits of its score.
type Bits = (Vec<(Indexed, u32)>, Vec<(FactId, u32)>);

fn bits(c: &Candidates) -> Bits {
    (
        c.lexical
            .iter()
            .map(|(id, s)| (id.clone(), s.to_bits()))
            .collect(),
        c.dense
            .iter()
            .map(|(id, s)| (id.clone(), s.to_bits()))
            .collect(),
    )
}

#[test]
fn the_dense_side_on_its_thread_gives_the_candidates_of_one_step_after_the_other() {
    let e = HashEmbedder::new(256);
    let store = garden(&e);
    let s = Searcher::new(&store, Some(&e), &NoReranker);
    let now = SearchParams::at(NOW);
    let then = SearchParams {
        valid_at: NOW - 50 * DAY,
        ..now.clone()
    };
    let private = SearchParams {
        include_private: true,
        ..now.clone()
    };
    let long = long_message();
    let (mut lexical, mut dense) = (0, 0);
    for (q, p) in [
        ("where does Mira live", &now),
        ("Birch Road", &now),
        ("Alder Street", &then),
        ("therapist Orrin Hale", &now),
        ("therapist Orrin Hale", &private),
        ("погода завтра", &now),
        (long.as_str(), &now),
        (long.as_str(), &then),
    ] {
        let got = s.candidates(q, p).unwrap();
        assert_eq!(bits(&got), bits(&sequential(&store, &e, q, p)), "{q}");
        lexical += got.lexical.len();
        dense += got.dense.len();
    }
    assert!(lexical > 0 && dense > 0, "both sides ranked something");
}

#[test]
fn a_past_search_over_thousands_of_vectors_keeps_the_best_with_equal_scores_by_id() {
    let e = HashEmbedder::new(16);
    let mut store = garden(&e);
    // Nine texts, so hundreds of facts share each score; the ids run against the insertion order.
    let facts: Vec<Fact> = (0..5_000)
        .map(|n| {
            let text = format!("Tends the bees in yard {}", n % 9);
            fact(
                &format!("f-{:04}", 4_999 - n),
                &text,
                (NOW - DAY, None),
                NOW - DAY,
            )
        })
        .collect();
    store.insert_facts(&facts).unwrap();
    index_missing(&mut store, &e, 64).unwrap();
    let s = Searcher::new(&store, Some(&e), &NoReranker);
    for candidates in [1, 100, 700, 9_000] {
        let p = SearchParams {
            candidates,
            ..SearchParams::at(NOW)
        };
        let q = "who tends the bees in yard 4";
        let got = s.candidates(q, &p).unwrap();
        assert_eq!(
            bits(&got),
            bits(&sequential(&store, &e, q, &p)),
            "{candidates}"
        );
        assert_eq!(got.dense.len(), candidates.min(5_001));
    }
}

/// An embedder whose query embedding fails, or panics with `panics`.
struct Broken {
    panics: bool,
}

impl Embedder for Broken {
    fn model_id(&self) -> &'static str {
        "broken"
    }

    fn dim(&self) -> usize {
        4
    }

    fn embed_query(&self, _: &str) -> Result<Vec<f32>, EmbedError> {
        assert!(!self.panics, "the model fell over");
        Err(EmbedError::Run("the model fell over".into()))
    }

    fn embed_passages(&self, _: &[&str]) -> Result<Vec<Vec<f32>>, EmbedError> {
        Err(EmbedError::Run("the model fell over".into()))
    }
}

#[test]
fn a_failed_or_panicking_query_embedding_is_a_search_error() {
    let store = garden(&HashEmbedder::new(256));
    let p = SearchParams::at(NOW);
    for panics in [false, true] {
        let e = Broken { panics };
        let s = Searcher::new(&store, Some(&e), &NoReranker);
        assert!(
            matches!(
                s.candidates("Birch Road", &p),
                Err(SearchError::Embed(EmbedError::Run(_)))
            ),
            "panics: {panics}"
        );
        assert!(matches!(
            s.search("Birch Road", &p),
            Err(SearchError::Embed(_))
        ));
        assert!(matches!(
            pointers(&s, "Birch Road", &p, &open_gate()),
            Err(SearchError::Embed(_))
        ));
        let lexical_only = SearchParams {
            dense_weight: 0.0,
            ..p.clone()
        };
        assert_eq!(order(&s, "Birch Road", &lexical_only), [hit("f-birch")]);
    }
}
