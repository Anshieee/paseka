# ADR-0045: Garden embedder, hybrid search and its evaluation

Status: accepted
Date: 2026-11-20
Affects: crates/garden, dep:ort, dep:spm_precompiled
Amended by: ADR-0081 (a hit whose evidence is a history archive item has its fused score times `history_weight`, 0.1 by default until 2026-12-09, now 1); the amendment of 2026-12-03 below (default `rrf_k = 5`, dense weight 2); the amendment of 2026-12-09 below (default `rrf_k = 60`, the dense side's query cut to 800 characters and embedded alongside the lexical side).
Takes over: ADR-0050, ADR-0081 (the last section).

## Context

ADR-0043 puts hybrid lexical + dense retrieval into `ulei-garden`; ADR-0044 gives the store an
FTS5 index (bm25 over fact text, entity name and aliases, their Russian stems and their
transliteration) and stored vectors per model. The
owner's earlier Python prototype of retrieval is the reference of the behaviour: bge-m3 int8
through ONNX on the CPU, CLS pooling, L2 normalisation, at most 512 tokens and no prefixes;
reciprocal rank fusion of the dense and the lexical ranking with the promoted profile
`rrf_k = 0`, both weights 1, 100 candidates per source; a conservative lexical query cleanup.
Retrieval answers on two tiers: passive pointers on every request (no LLM) and the active C7
`garden_search`. The workspace MSRV is 1.89, `deny.toml` bans OpenSSL and vendor SDKs, and CI
builds every feature without network access to model files or runtime libraries.

## Decision

1. `ulei_garden::embed::Embedder` is the seam: `model_id`, `dim`, `embed_query`,
   `embed_passages`, unit-length vectors. `HashEmbedder` (hashed character trigrams, signed,
   L2-normalised) is the deterministic fake for tests and CI.
2. `embed::onnx::OnnxEmbedder` behind the cargo feature `onnx` (off by default) runs bge-m3:
   `onnx/model_quantized.onnx` and `tokenizer.json` read from a model directory given at run
   time, CLS pooling of `last_hidden_state`, L2 normalisation, truncation at 512 tokens, padding
   with id 1, `token_type_ids` fed only if the graph asks for them, batches of 8 sorted by
   length, intra-op threads from the caller and one inter-op thread.
   - `ort =2.0.0-rc.13` (MIT OR Apache-2.0, MSRV 1.88; rc.14 and rc.15 need 1.92) with
     `default-features = false` and `std`, `load-dynamic`: the ONNX Runtime shared library is
     opened from a path given at run time (`ort::init_from`), nothing is downloaded or linked at
     build time, no TLS stack. API level 17 (the crate default); any newer runtime serves it.
   - The tokenizer is our own `embed::tokenizer` (feature `onnx`): it reads `tokenizer.json`
     and runs the `XLM-R` pipeline of bge-m3 — the precompiled `SentencePiece` character map
     (`spm_precompiled =0.1.4`, Apache-2.0, the same normaliser the `tokenizers` crate uses),
     runs of spaces collapsed, Metaspace (`▁` always prepended, split before each `▁`), Unigram
     Viterbi over the vocabulary (unknown characters scored `min - 10`, consecutive unknowns
     fused), `<s> … </s>` around at most `max(max_tokens, 2) - 2` pieces. Its work is bounded
     by the budget, not by the input: it reads only the first `4 × (budget + 1) × longest piece`
     bytes of the text and segments a word in windows of 1024 bytes, stopping when the budget
     is full. Both cuts change ids only for text whose first such bytes yield fewer pieces than
     the budget (long runs of spaces, removed control characters or fused unknowns) and for
     words longer than 1024 bytes, where Viterbi sees each window alone. On a 55 564-text sample of a real
     Russian/English library (8.4 M tokens) its ids equal those of `tokenizers 0.23.2` with
     truncation at 512, without a single mismatch.
   - Not `tokenizers`: every 0.x release depends on `paste`, which is unmaintained
     (RUSTSEC-2024-0436, fails `cargo deny`), and pulls `rayon`, `derive_builder`, `rand` and a
     regex engine; 1.0.0-rc.4 drops `paste` but has no truncation or padding yet and does not
     build with minimal features. `fastembed` is not used either: it pins `ort =2.0.0-rc.15`
     (MSRV 1.92) and pulls `hf-hub` and native TLS.
   - The new transitive crates are MIT, Apache-2.0 or ISC (`libloading`) and build on 1.89
     (checked with `cargo +1.89 check --features onnx`).
3. `ulei_garden::search` ranks facts that hold at (`valid_at`, `known_at`):
   - `SearchParams::validate` rejects a non-finite or negative `rrf_k` or weight and two zero
     weights before any work; the query is bounded first: above 4000 characters only its first
     3000 and last 900 are searched;
   - lexical candidates from `Store::lexical`, dense candidates by brute-force dot product over
     the daemon's resident matrix when it answers for the requested times (ADR-0047 section
     3c), else over `Store::vectors` of the embedder's model; the dense side sees the raw
     query, the lexical side the cleaned one;
   - weighted RRF: each ranking counts an item once at its first rank `r` (from 1) and adds
     `weight / (rrf_k + r)`; ties by id; defaults `rrf_k = 60`, dense weight 2, lexical weight 1,
     100 candidates (the amendments below say how they were measured; the first were 0, 1 and 1);
   - without an embedder (or with dense weight 0) the search is lexical only;
   - a reranker (`rerank::Reranker`) reorders the fused hits before they are cut to `k` or
     gated into pointers; it cannot add or drop a hit, and `NoReranker` keeps the fused order;
   - `pointers` is tier (b): up to `n` one-line pointers "there is a fact about <entity>
     (<fact id>)", one per entity, no fact text. RRF scores depend on ranks only and the dense
     side always returns its nearest facts, so a threshold on the fused score cannot tell an
     unrelated prompt from a related one. A hit therefore becomes a pointer only with evidence
     from one source: its cosine at least `min_cosine` or its lexical score (-bm25) at least
     `min_lexical` (`PointerGate`, defaults 0.3 and 8.0); the reranked order only orders the
     hits that pass. The defaults are the middle of the widest range of each threshold on the
     synthetic set where no unrelated question gets a pointer and the most related ones get a
     pointer to a gold file. The cosine default holds for the fake embedder, not for bge-m3,
     and the scale of bm25 grows with the corpus, so both follow the deployment through
     `garden.api.pointer_min_cosine` and `garden.api.pointer_min_lexical` (ADR-0047 section 4);
   - `is_trivial_prompt` runs in front of `pointers` and is public for the C7 layer: empty
     text, a slash command, or a bare acknowledgement or greeting followed only by spaces and
     punctuation gets no pointers;
   - `index_missing` embeds the facts `Store::missing_vectors` lists: current versions first,
     then closed versions that held at some transaction time, so an `as_of` search before a
     supersede finds the closed version on the dense side too; a vector stays with its version
     and its closed copies. A passage that failed to embed `store::PASSAGE_TRIES` times under
     the model is not listed (ADR-0047 section 6).
4. Query cleanup ports the prototype's cheap part: e-mail addresses and the Russian request and
   grammar words are dropped, duplicates removed, a fixed list of technical loanwords expanded;
   the original query is kept when nothing would remain.
5. `ulei_garden::eval` and the binary `garden-eval` measure retrieval on a Markdown corpus:
   every file becomes an `item` entity (name and aliases from front matter or the first
   heading), every bounded passage a fact with `source_ref` = the relative path. Passages port
   the prototype's chunker: paragraphs packed up to `--passage-chars` (default 1200), long
   blocks split, each passage repeating path, selected front matter, the `INDEX.md` description
   and its heading trail. The default is the largest size up to 1200 whose recall@3 and MRR on
   the synthetic set, lexical-only and with the fake embedder, equal the best of the sizes
   measured: larger passages mean fewer embeddings, and the embedder reads at most 512 tokens
   of a passage. Every passage is embedded, one per call as the daemon's worker sends them;
   `--dense-head N` limits that to the first `N` passages of each document. Metrics follow the
   prototype: recall@k = share of gold files among the first `k` distinct files, MRR of the
   first gold file, over rows with `expected_source == "garden"` and gold files, overall and
   per category; warm latency p50/p95 with model load, ingest and embedding reported apart, and
   the p50, p95 and max of one passage's embedding (`build.passage_ms`), the most a query waits
   behind the passage in flight (ADR-0047 section 2). Files are ranked by RRF of the
   per-source file rankings, as the prototype fuses files. `pointers` behind a `PointerGate`
   (`--pointer-min-cosine`, `--pointer-min-lexical`, default the garden's) is asked for every
   scored row and every row with `expected_source == "none"`; each mode reports the scored rows
   with a pointer to a gold file, those with pointers to other files only, and the `none` rows
   with any pointer.
6. A synthetic corpus and gold set (fictional people and places, 44 questions: 8 scored
   categories and 10 unrelated questions with `expected_source == "none"`) live in
   `crates/garden/tests/fixtures/`; a test runs the harness lexical-only and with the fake
   embedder and holds recall@3, MRR and p50 floors, and no pointer for an unrelated question at
   the default gate. The CI job `garden-eval` runs the
   release binary on them in both modes with `--min-recall` and `--max-p50-ms`, which fail the
   run (exit 1) when any reported mode misses a threshold; the thresholds sit in the job and are
   not below the test's floors.

## Ported from the reference agent

The research list of the owner (garden and retrieval items) names two small pieces of the
reference agent (`ref-agent` in `THIRD_PARTY_NOTICES.md`) to port as they are:

- `is_trivial_prompt` (`agent/memory_provider.py`): ported with its word list and trailing
  punctuation set. Deviations: Russian acknowledgements and greetings (the words for "yes", "ok",
  "thanks", "hi", "got it", ...) are added, because the owner writes Russian and the English list
  alone would let a Russian "thanks" fetch pointers; and a slash command is `/` and a command word
  without another `/`, because a search for an absolute path such as `/srv/example/data` must
  reach the passages of curated documents (ADR-0055, amendment of 2026-12-13).
- `rewrite_memory_query` (`plugins/memory/query_rewrite.py`) asks an auxiliary LLM to turn the
  message into one English question about the user and validates the answer. Tier (b) runs
  without an LLM on every request, so the rewrite itself is not ported; tier (c) receives a
  query the model already wrote. Only its input bound is taken (`_bounded_user_message`: above
  4000 characters the first 3000 and the last 900), without the "middle omitted" marker,
  whose words would become search terms. The cheap cleanup of section 4 comes from the
  prototype instead and stays.

## Relation to the research list

- RRF over four signals (FTS5, bge-m3, entities/aliases, time): two rankings are fused.
  Entity names and aliases are columns of the FTS5 index (ADR-0044), so they count inside the
  lexical ranking, not as a ranking of their own; a separate entity ranking (exact name/alias
  hits via `Store::find_entities`) and a time ranking (a date window parsed from the query) are
  left for the sprint. `rrf` takes any number of rankings, so both are additions, not a
  redesign.
- L0/L1/L2 levels of domains: pointers here are per fact, as the owner's product decision asks
  ("there is a fact about X" with the fact id). The one-phrase L0 abstract per domain, which
  the research list puts into the prompt as the passive tier, needs domain summaries that do
  not exist yet; it is left for the sprint and would sit next to the per-fact pointers (domain
  line first, fact pointers under it), not replace them.
- icm (Rust, Apache-2.0) was read as the reference for FTS5 + vectors + RRF. Its `rrf_fuse`
  uses `k = 60`, normalises by the best possible score and adds a date-window ranking; it keeps
  the raw bm25 and similarity next to each fused hit. We keep the prototype's `rrf_k = 0`
  profile, which the owner's eval promoted; the idea of carrying raw per-source scores is what
  the pointer gate uses. No code was copied, so no attribution is needed.

## Deviations from the prototype

- The lexical index has Snowball stems in place of the prototype's pymorphy3 lemmas (ADR-0044,
  ADR-0047 section 8), and stop words match surface forms only, not stems.
- Lexical and dense see the same passages (1200 characters); the prototype embedded paragraph
  chunks and searched 2000-character context passages lexically.
- The text embedded per fact is `"<entity name>: <fact text>"` (`Store::missing_vectors`).
- Relative-date expansion of queries ("today", "tomorrow") and the reviewed loanword dictionary
  beyond the fixed list are not ported; the profile's `date_weight` is 0 anyway.
- Added (special) tokens written literally in the input text are not split out before
  normalisation as the `tokenizers` crate does; the parity sample showed no mismatch from it.
- Model artifacts are not checked against pinned SHA-256 sums. `Embedder::model_id` names the
  model and its settings; in the daemon the helper adds the SHA-256 of both artifact files to
  the id the vectors are stored under (ADR-0047 section 2), so a changed file re-embeds.

## Consequences

- CI compiles and lints `onnx` with `--all-features`, and the job `garden-onnx` runs the ONNX
  path on a tiny model written at run time with the pinned official ONNX Runtime (ADR-0047
  sections 8 and 10); bge-m3 itself is loaded only outside the repository (ADR-0050).
- Dense ranking is brute force: the daemon scans its resident matrix, and an `as_of` before
  the matrix's last sync or an in-process search decodes the vectors from SQLite; both are fine
  up to some ten thousand facts. An ANN index is the step beyond that (ADR-0047 section 3c).
- The pointer gate is on raw per-source scores whose scale depends on the model and the
  corpus; its thresholds are set on the real corpus by the procedure of ADR-0050.

## Amendment 2026-12-03: default `rrf_k = 5`, dense weight 2

The dense weight stands; `rrf_k = 5` was replaced by 60 in the next amendment.

`SearchParams::at` now defaults to `rrf_k = 5` (`search::RRF_K`) and dense weight 2
(`search::DENSE_WEIGHT`); the lexical weight stays 1, `candidates` 100, `history_weight` 0.1
(ADR-0081). The owner asked for this default after a measurement on their own gold set: 56 questions
over a copy of the live garden after its cleanup (14,692 facts, the e5 embedder, FTS5), scored
by path recall and by answer recall (a hit counts when it is the gold file or a fact a judge
accepted as holding the reference answer).

| Profile | path R@3 | path R@8 | answer R@3 | answer R@8 |
|---|---|---|---|---|
| `rrf_k = 0`, weights 1 and 1 (before) | 0.571 | 0.661 | 0.679 | 0.804 |
| `rrf_k = 5`, dense 2, lexical 1 (now) | 0.589 | 0.661 | 0.732 | 0.786 |

Answer R@3 won three questions and lost none (paired sign test p = 0.25, so not significant on
56 questions); answer R@8 lost one. The change adds no work per query. The knobs stay constants
of the build, not keys of C9. Morphology (lemmas), entity aliases and replacing e5 with bge-m3
changed nothing or less on the same set and are not adopted here.

## Amendment 2026-12-09: default `rrf_k = 60`; the dense side's query cut and embedded alongside

The owner measured the garden's search on their long messages: about 30% of the engine's turns
missed its recall budget of about 800 ms and got no facts at all, every message of 1000
characters or more did, and the history discount of ADR-0081 kept the facts lifted from past
conversations, more than half of the garden, out of the top almost always.

- `SearchParams::at` defaults to `rrf_k = 60` (`search::RRF_K`); the dense weight stays 2, the
  lexical weight 1, `candidates` 100, and `history_weight` is 1 (ADR-0081, amendment of
  2026-12-09). Together they raised hit@3 from 0.26 to 0.50 and crit@5 from 0.13 to 0.25
  (p < 0.001) against `rrf_k = 5` with `history_weight` 0.1, at no added latency.
- The dense side embeds `search::dense_query` of the bounded query: above 800 characters only
  its first 600 and last 200, joined by a blank line, cut at character boundaries. The lexical
  side keeps the bound of section 3 (4000, 3000 and 900), and so does the lexical ranking of a
  fact's hints (`search::nearest`). On the same messages the scores did not move (0.44 and 0.22
  with the cut, 0.43 and 0.22 without) and the p95 of the query's embedding fell from 925 to
  538 ms.
- `Searcher::candidates` embeds the query on a scoped thread of its own while the store's
  lexical ranking runs on the caller's thread; the nearest vectors are ranked after the join,
  as before. Only the embedder crosses to the thread, so `Embedder` is `Sync` (every
  implementation already was, apart from a timing wrapper of `garden-eval`, now behind a
  mutex); the store's connection stays on the caller's thread. A failure of either side is
  the same `SearchError` as before, the store's first; a panic of the embedding is
  `EmbedError::Run`; when the system gives no thread the embedding runs after the lexical side
  on the caller's thread. Running the two sides at once changes no candidate, score or order.

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0050: The garden's real gold: the run outside the repository and its targets

- Decision 1: the owner's corpus and gold set are personal. They never enter the repository, CI, an
  issue or a pull request, and no one who builds the garden opens them. The owner's agent runs
  `docs/dev/runbooks/garden-gold.md` on the owner's host from a checkout of the merged commit; the
  figures go to the owner. The runbook holds the order of the steps (decision 2).
- Decision 3, choices on the real corpus: the passage size is the largest `--passage-chars` up to
  1200 among those measured whose hybrid recall@3 and MRR equal the best; another size than 1200 is
  a change of this ADR. `garden.api.pointer_min_cosine` and `garden.api.pointer_min_lexical` follow
  the rule of section 3 above, each measured with the other source switched off: the middle of the
  widest range of values where no `none` row gets a pointer and the most scored rows get a pointer
  to a gold file.
- Decision 4, targets of the final run in hybrid mode: recall@3 not below the prototype's on the
  same gold set (0.46 on gold v1), and warm p50 at most 100 ms on CPU with the query embedding
  included and the helper's default 2 intra-op threads. MRR, p95, the pointer counts, the helper's
  peak RSS and the wait of a query behind one passage are reported without a limit. A run that
  misses a target is reported to the owner as a miss; no threshold or setting is moved to hide it.
- Decision 5: the report holds figures only, with the commit, the model files' SHA-256, the CPU and
  the thread count. It quotes no question, passage or corpus path.
- The targets were written for bge-m3 under ONNX Runtime; a release now runs e5-small on the
  encoder engine (ADR-0171). The amendments above hold the settings later measurements chose.

### From ADR-0081: Garden provenance weight; the memory unit's limit

- Section 1, as amended on 2026-12-09: `SearchParams::history_weight`, in [0, 1], multiplies the
  fused score of a hit whose evidence is a history archive item (a `source_ref` that starts with
  `archive:`), after fusion and before the cut to `k`. The default is 1, no discount, and the
  provenance lookup is skipped. It was 0.1 while `rrf_k` was 0 and 5: with a small `rrf_k` a chat
  restatement of a document's fact took the first rank ahead of it (recall@3 0.446 with the weight
  against 0.304 without). With `rrf_k = 60` the discount kept more than half of the garden out of
  the top, and removing it raised hit@3 from 0.26 to 0.50.
- It is a class rule on provenance, not a per-query rule, and has no C9 key: a deployment that
  needs another value is a C9 change of its own. `search::similar`, the reconciliation of new
  facts, keeps the unweighted fusion. Rejected: a dedup of near-duplicates, which added nothing on
  top of the weight, and another `source_kind` for history facts.
- Section 2, the archive's unit: `MemoryHigh=128M` and `MemoryMax=256M` in
  `deploy/systemd/paseka-memory.service`. The daemon's own memory keeps its 3,456 kB budget (ADR-0051
  section 7); the rest is page cache, which the cgroup charges. Under the first limit of 32 MB the
  index pages of a 4.8 GB archive were reclaimed all the time, and a cold `health` took 30 s.
  `MemoryHigh` is the working set the kernel keeps, `MemoryMax` at twice that the hard stop. A slow
  `health` with a growing `max` in the unit's `memory.events` means the limit is too small for the
  archive; a drop-in raises both.
- `forest_records` of `health` is all records less the superseded ones, two plain counts over the
  smallest index of each table, in place of a lookup per record.
