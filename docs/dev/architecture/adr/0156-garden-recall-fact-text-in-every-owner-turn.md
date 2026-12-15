# ADR-0156: Garden recall: the text of every fact above a calibrated threshold in each owner turn, no secret filter for now, and why `pointers` misses its deadline (C7 0.15.0, C9 next minor)

Status: accepted, partly built
Date: 2026-12-01
Affects: crates/garden, crates/engine, contract:C7, contract:C9
Built: sections 0 and 0.1 (the text of `search` facts in every owner turn, and no secret screen),
and of section 5 the bounded dense query (ADR-0045, amendment of 2026-12-09) and the deadline of
750 ms (ADR-0107). Not built: the C7 method `recall` with its keys (sections 1 and 7), the
calibrated thresholds (section 2), the migration (section 4), the context digest (section 6). Until
`recall` is live, `pointers` stays in C7 without a caller in owner turns.
Amends: ADR-0047 section 3b (passive pointers on every request), ADR-0046 section 2 (the edge's
reject step on `secret::looks_secret`, the phone rule among it), ADR-0044 section 5 (the leak
checks of a secret pointer's text), ADR-0044 section 6 (secret facts never indexed), ADR-0047
section 5 (the redaction of a secret-looking miss query), ADR-0080 section 1 (the places bed's
credential check), ADR-0077 (what the engine puts in an owner turn), ADR-0107 (the deadline key)
Supersedes: the C7 `Pointer` contract of C7 0.3.0 to 0.14.1 ("one line, never the text") once
step 6 below lands
Relates to: ADR-0045 (hybrid search), ADR-0050 (the real-gold procedure), ADR-0081 (provenance
weight), ADR-0087 (encoder engine), ADR-0092 (engine debug trace), ADR-0128 (stash level 1),
issue:fb136751a8462e80397a, issue:39a66e8b66e148a48134, issue:df46b388a2593c3874cd

## Context

### What the owner saw

On 2026-12-01 the owner asked for his own Cyprus phone number (msg 15378). The answer took 40 s
and came from a grep of a curated file, not from the garden. Diagnosis card h_6769f885
(issue:fb136751a8462e80397a) found five stacked causes, measured on the owner host (engine
`fe6f938d`, garden `b33173f`, e5-small native embedder, 21,676 current facts):

1. **Pointers carry no text by design.** ADR-0047 section 3b and C7 `Pointer.hint` say "one
   line, never the text"; the engine renders `- there is a fact about <entity> (<kind>)`. Every
   direct question needs a `garden_search` round trip, and the hint names no attribute, so the
   agent cannot tell a useful pointer from noise.
2. **The pointer gate is inert with e5-small.** `PointerGate::default()` is `min_cosine 0.3`,
   `min_lexical 8.0`, set on the fake embedder (ADR-0047 section 4 says so itself). For the
   owner's query the lowest cosine over all 21,676 fact vectors was 0.696 and the median 0.778:
   every fact passes, so the "pointers" are the fused top 3, often unrelated.
3. **One pointer per entity hides the owner's facts.** All owner facts belong to one entity;
   the best of them (a social insurance fact) shadows every other one.
4. **The edge refuses the owner's own phone numbers as secrets.** `edge::refusal` calls
   `secret::looks_secret`, whose `has_phone` rule (ADR-0046 section 2) refuses any 10 to 15 digit
   number after `+`. The owner's three numbers from the 2026-11-25 candidate import never became
   facts. `edge_proposal` holds 820 `secret_value` refusals (2026-11-25 to 2026-12-01); 798 of
   them were refused at `propose` and keep no text, 22 were refused by the night and still have
   their record in `seedbed`.
5. **The one surviving copy is pushed down.** An archive-sourced fact with the digits is dense
   rank 5 (cosine 0.893) but `history_weight 0.1` (ADR-0081) drops it out of the fused top 15.

Separately, `pointers` misses its deadline on about a quarter of owner turns (section
"Why `pointers` misses its deadline" below; issue:39a66e8b66e148a48134).

### The owner's decision (msg 15402, 2026-12-01)

> Короче эту хрень надо переписать. И фильтр секретов убрать. Конкретно про секреты мы подумаем как сядем сводить секретницу и гейт в финальное решение но пока фильтровать их на выходе юзеру смысла не вижу. Делаем обычный ретривл - все что прошло порог прямым текстом (маленький факт) присылаем в контекст на каждое сообщение. С таймаутами разобраться отдельно и не повышением а понять почему не укладываемся - отправляй карточку пусть для начала сдалет обзор и новую АДР. Код пока не пишем

Translation: "This thing has to be rewritten. And remove the secret filter. We will think about
secrets specifically when we sit down to merge the stash and the gate into the final design,
but for now I see no point in filtering them on the way out to the user. We do ordinary
retrieval: everything that passes the threshold goes as plain text (a small fact) into the
context on every message. Deal with the timeouts separately, and not by raising them: find out
why we do not fit. Send a card: first a survey and a new ADR. No code yet."

### How other memory systems inject retrieved memory (survey, 2026-12-01)

| System | Form in the context | k / size | Score threshold | Latency |
|---|---|---|---|---|
| Hermes Agent (the reference, `agent/memory_provider.py`, `memory_context.py`, `turn_context.py`) | Provider `prefetch()` text in a `<memory-context>` fence with a "recalled memory, NOT new user input" note, appended to the current user message; MEMORY.md / USER.md as a frozen text snapshot in the system prompt | MEMORY 2,200 chars, USER 1,375 chars; prefetch per provider | None in the core; left to the provider | External prefetch timeout 8 s (`_EXTERNAL_PREFETCH_TIMEOUT_S`) |
| Mem0 | Plain-text list `- <memory>` in the system prompt ("User Memories:") | OSS `top_k=20`, Platform `top_k=10`, README example 3 | Yes, `threshold=0.1` (0 to 1), rerank off | Paper (arXiv 2504.19413): search p50 0.148 s, p95 0.200 s |
| Zep / Graphiti | Text context block: `- <fact> (Date range: from - to)` plus entity summaries; Zep advises putting it after the history, not in system messages | Paper: 20 edges + 20 nodes; Graphiti `num_results=10`; Zep `page_size` up to 50 | Graphiti `sim_min_score=0.6`, `reranker_min_score=0`; Zep none (optional low-quality cut) | Zep blog: retrieval 200 ms p95; Graphiti "typically sub-second" |
| Letta / MemGPT | Core memory blocks always in the system prompt as text; archival memory only through the `archival_memory_search` tool | Block 100,000 chars by default; archival `top_k` 10, page 5 | Not documented | Not documented |
| LangMem | Either the `search_memory` tool, or a prompt hook that puts `store.search` results in `<memories>` in the system message | Tool `limit=10`; store `limit=10`; manager `query_limit=5` | Not documented | Docs: hot-path memory "adds perceptible latency" |
| ChatGPT memory | Saved memories as text in a system-prompt section; chat-history summaries injected per new chat (reverse engineered, not specified by OpenAI) | Not published ("memory full" exists) | Not documented | Not documented |

Every system that injects retrieved memory into the turn injects **text**, never a "there is a
fact" pointer; the systems that do not inject text (Letta archival, LangMem tool mode) expose a
tool instead, which the garden already has (`garden_search`). Thresholds, where they exist, are
per-system constants on a known score scale (Mem0 0.1, Graphiti 0.6); none ships a cosine
threshold calibrated on another model's scale, which is what the garden does today. Top-k caps
cluster at 5 to 20. Sources: see "Survey sources" at the end.

## Why `pointers` misses its deadline (measured 2026-12-01)

The owner asked for the cause, not a higher deadline. Data: the engine trace
(`trace.ndjson`, ADR-0092 `garden` record of every owner turn), the garden's journal (empty on
2026-12-01: no helper restart, no `embedder: down`), `sar` history, and a read-only replay on
the live host (scripts in the card workspace h_9e423dc7, `measure/latency.py` and
`measure/embed_scale.py`): real owner prompts replayed on `POST /v1/pointers` of the live
socket, the same prompts embedded by a private copy of the helper (same binary, model and
`--threads 2`), and the lexical expression approximated on the store opened read-only.

### Size of the problem

| Day | Owner turns with a garden call | Timed out | Deadline | Answered p50 / p90 / max |
|---|---|---|---|---|
| 11-27 | 69 | 46 | 150 ms | 68 / 120 / 144 ms |
| 11-28 | 120 | 59 | 150 then 400 ms | 115 / 288 / 397 ms |
| 11-29 | 176 | 77 | 400 then 500 ms | 115 / 265 / 478 ms |
| 11-30 | 142 | 37 | 500 ms | 130 / 348 / 501 ms |
| 12-01 | 139 | 35 | 500 ms | 124 / 325 / 501 ms |

Raising the deadline from 150 to 500 ms (ADR-0107 and the host value) moved the timeout share
from 67 % to 25 %; the answered calls' p90 rose with it. The tail moves with the deadline,
which is the signature of a cost that is not bounded, not of a rare stall.

### Root cause: the whole owner message is embedded on the turn's critical path

Since 11-30 (deadline 500 ms, 281 owner turns), by the length of the owner's input:

| Input chars | Turns | Timed out | Answered median |
|---|---|---|---|
| < 50 | 72 | 4 | 60 ms |
| 50 to 99 | 67 | 4 | 115 ms |
| 100 to 199 | 60 | 7 | 157 ms |
| 200 to 399 | 40 | 18 | 325 ms |
| 400 to 799 | 35 | 32 | 459 ms |
| 800 to 1,999 | 7 | 7 | none |

A least-squares fit over the 209 answered calls: `ms = 56 + 1.04 x chars` (R² 0.58), which
crosses 500 ms at 428 characters. 57 of the 72 timeouts are prompts of 200 characters or more.

The query embedding alone, private helper, same prompt repeated 5 times (median):

| Chars | 25 | 50 | 100 | 200 | 400 | 800 | 1,600 |
|---|---|---|---|---|---|---|---|
| Embedding, ms | 14 | 19 | 79 | 103 | 208 | 496 | 1,092 |

On the replay of 24 real owner prompts (13 to 1,160 characters) the end-to-end `pointers` time
tracked the embedding time of the same prompt (for example 297 chars: 229 to 247 ms end to
end; 703 chars: 610 to 626 ms; 1,009 chars: 720 to 774 ms), while the socket connect took 0.0
to 0.4 ms every time.

Why: `search::Searcher::candidates` embeds `bounded_query(q)`, which cuts a query only above
4,000 characters, and the helper embeds up to 512 tokens. The encoder's cost grows with the
token count (ADR-0087 measures 104 ms at 128 tokens and 637 ms at 512 tokens on an aarch64 core
with NEON; attention grows to a third or more of a layer at 512 tokens). The 150 ms budget of ADR-0047 section 3b and
the CI budgets were sized on short queries: ADR-0050's "short search" and ADR-0087's "a query of
up to 16 tokens", and issue:df46b388a2593c3874cd measured "query embedding 18-20 ms" on gold
queries. The owner's real messages are longer: since 11-30, 29 % of owner turns have 200 or
more characters. So any owner message over about 430 characters misses 500 ms on this host by
construction, at any load.

### Contributing cause: cold pages under heavy IO wait (inferred, not measured per call)

15 of the 72 timeouts since 11-30 are prompts under 200 characters, whose embedding takes
under 100 ms when warm. For each of them:

- the engine trace shows no other garden call in flight (0 overlapping `garden_search` or
  `garden_propose` tool calls, no other turn within 3 s), so the garden's one-connection-at-a-time
  server (`serve.rs`) did not queue it;
- the helper announces `"lanes": 2` in its ready line, so the query did not wait behind an
  indexing passage (ADR-0087 section 9);
- they cluster in 07:00 to 10:00 on 11-30 (11) and 12-01 (4), when `sar` shows the CPU 40 to
  58 % idle but iowait at 30 to 49 % (12-01 07:00 to 08:00: 1,487 pages in per second, page
  scanning 460 pages per second). At the time of the replay the IO pressure stall
  (`/proc/pressure/io`) was `full avg300 = 32 %` and 1.8 GB of swap was in use;
- the helper maps its 124 MB weight file; about 40 MB of it was resident (`smaps` Rss), and the
  helper had taken 651 major faults in 29 hours. A query whose tokens hit evicted rows of the
  token table, or an FTS5 page evicted from the page cache, waits behind the disk queue;
- the lexical side matches nearly the whole index: the FTS5 expression ORs up to 64 distinct
  query tokens as prefix terms (`"x"*`) over three column groups, so short tokens (one or two
  letters) match almost every row. The read-only approximation matched 39,416 to 43,315 of the
  44,721 index rows for every replayed prompt of 68 characters or more; the first, cold run of
  one 83-character prompt took 2.8 s and the warm one 0.3 s (out of process; inside the daemon
  the warm lexical cost is small, since end-to-end time stayed within the embedding time).

The disk contention itself comes from outside the garden (host-level IO; to be found by a
separate card); the garden's share is that a short prompt reads far more than it needs.

### Ruled out

| Suspect | Evidence |
|---|---|
| Socket connect | 0.0 to 0.4 ms on every replayed call |
| Queue behind the worker's indexing | Helper has two lanes; no indexing in flight was needed to explain any timeout |
| Queue behind another garden request (one connection at a time) | 0 overlapping garden calls for the 15 short timeouts; no long prompt needs it |
| Cold model after a restart | Helper up 29 h; no `embedder: down`/`back` line in the journal on 12-01 |
| CPU contention | CPU 40 to 58 % idle during the clustered timeouts; the embedding scales with length at any load |
| bm25 corpus size as such | Warm lexical inside the daemon is small; the issue is the breadth of the expression under cold pages |

The latent risk stays: `serve.rs` serves one connection at a time, so a slow `seedbed_done`,
`propose` or `search` would delay a turn's retrieval; it was not the cause of any observed
timeout.

## Decision

### 0. First step (accepted and shipped 2026-12-02): the engine shows the text of `search` facts

The owner asked for a minimal working version for the release of 2026-12-02, without
rebuilding his garden (msg 15505):

> Сегодня релиз и самое главное что нужно поправить это ретривл. Сейчас он выдаёт дурацкие подсказки вместо фактов.

Translation: "Today is the release, and the most important thing to fix is retrieval. Right now
it gives silly hints instead of facts."

So before the C7 `recall` of section 1, the engine alone changes, with no contract and no
garden change:

- On every owner turn the engine calls C7 `search` in place of `pointers`, with `k` 8,
  `private: true` and `no_miss: true` (a turn queues no miss, as `pointers` did), within the same
  deadline `garden.pointers_deadline_ms` (then 400 ms by default, 750 ms since 2026-12-07,
  ADR-0107).
- It renders the facts' text in the `<memory-context>` fence, best first, one line per fact:
  `- <text> [<fact_id>, from <valid_from date>]`, with `(unprocessed)` for a seedbed record and
  `(disputed)` for a disputed one. The caps of section 1 apply on the engine's side: at most 8
  facts and 1,500 characters of fact text; a fact over 300 characters is left out (the agent
  finds it with `garden_search`); a repeated text is shown once. The header says the facts may
  be used directly and that `garden_search` finds more. `POINTERS_HEADER` and `render_pointers`
  are gone.
- No gate beyond `search`'s ranking: with e5-small today's `PointerGate` passes every fact
  anyway (cause 2), so the turn gets the fused top 8 instead of the top 3 hints. A trivial
  prompt gets nothing, as before. The calibrated gate of section 2 comes with `recall`.
- No secret filter on the output: the engine shows the text as `search` returns it.
- The trace's `garden` probe keeps its fields; `pointers` now counts the recalled facts. A
  failed or late call is one stderr line, `garden recall: ...; the turn runs without it`.
- Not in this step: the C7 `recall` method and its timings (sections 1 and 5), the
  calibration (section 2), the edge's secret screen (section 3, removed by step 0.1 below), the
  migration (section 4) and the context digest (section 6). Nothing in the owner's garden is
  re-extracted or migrated.

### 0.1. Second step (accepted and shipped 2026-12-02): no secret screen in the garden at all

After step 0 the edge still refused the owner's phone numbers. The owner decided (msg 15529,
2026-12-02):

> Убирай фильтр совсем полностью и выкатывай все вместе

Translation: "Remove the filter completely, entirely, and roll everything out together."

So the garden has no secret filter on input or on output. This replaces the "Not changed now"
list of section 3:

- **Edge.** `edge::refusal` no longer calls `looks_secret`: no candidate is refused for a value
  that looks like a phone number, card, IBAN, national id, passport, PIN, password, code or key,
  in any field. The `secret_value` rejection is gone from the edge. The structural rejections
  stay: blank text, entity, attribute or `source_ref`, an inverted interval, an unknown domain,
  `never_cache` kinds, and a `secret_ref` that is not a `vault:` reference (a typed field, now
  `invalid`).
- **Store.** A secret pointer's text, quote and provenance ref are no longer checked for a
  value that may leak (`may_carry_secret`, `has_token`); it still needs a vault reference.
- **Places bed.** Names, sources, `source_ref`, free-form values, verdict notes and profile
  values are no longer checked by `may_carry_credential`; the `secret_value` place refusal is
  gone from the bed.
- **Miss outbox.** Every miss keeps its query for the second level and shows it in the
  `garden_miss` payload; no query is hidden as "not shown".
- **The detectors.** `crates/garden/src/secret.rs` and its tests are deleted.
- **Engine guidance.** The night's extraction prompts and the `garden_propose` description no
  longer say the garden refuses secret values. They say phone numbers, e-mail and street
  addresses are ordinary facts to write as text. They still ask the model to keep passwords,
  tokens, keys and card numbers out of facts and in the stash. That is guidance to the model,
  not a garden screen, and the garden accepts such a fact if one comes.
- **Kept on purpose.** The C7 enum values `ProposalReason::secret_value` and
  `PlaceRefusal::secret_value` stay in the contract, because removing them would be a breaking
  change. This garden never sends them, and the engine still words them for an older garden. A
  vault pointer (`secret_ref`, `Sensitivity::Secret`) still stays out of the index and of
  search. It is the stash's pointer form (ADR-0128), chosen by the proposer, not a screen of
  text. No producer sets it, and the owner's garden holds none (0 on 2026-12-02). Section 3's
  plan to index such pointers waits for the stash-and-gate ADR. Other systems keep their own
  guards: the engine's tool redaction, the stash, the feedback guards and gitleaks.
- **The live garden.** It is not rebuilt or re-extracted. Facts refused before this step stay
  refused (820 `secret_value` proposals, 2026-11-25 to 2026-12-02). Section 4 re-proposes them
  if wanted, and a new proposal of the same fact is now accepted.

### 1. `recall` replaces `pointers` on every owner turn: fact text, not hints

- The garden serves a new C7 method `recall` (C7 0.15.0, additive). Request: `q` (the owner's
  message), `private` (true for the owner's runtime), `as_of`. Response: `facts`, each a
  `RecallFact` with `fact_id`, `entity`, `text`, `valid_from`, `valid_to`, `source_kind`,
  `unprocessed`, `score`, and the raw evidence `cosine` and `lexical`; `calibration` (the model
  id and the thresholds used, `calibrated: false` when the running model has none);
  `lexical_only`; and `timings` (section 5).
- Selection: every current fact (and every unprocessed seedbed record, marked `unprocessed`)
  whose raw evidence passes the calibrated gate of section 2 (`cosine >= min_cosine` or
  `lexical >= min_lexical`), in the fused order of `Searcher::ranked`, until one of the caps:
  `garden.recall.k` facts (default 8) or `garden.recall.char_budget` characters of fact text
  (default 1,500). A fact longer than `garden.recall.max_fact_chars` (default 300) is not
  recalled; the context digest counts it, and `garden_search` still returns it. Nothing is
  truncated inside a fact.
- No one-per-entity rule. Duplicates are already closed by the supersede chain and the night's
  judge; recall drops only facts with equal normalised text.
- The gate uses the raw dense and lexical evidence, not the fused score, so a provenance
  weight (ADR-0081 `history_weight`) changes the order inside the cap but never keeps a fact
  above the threshold out of a turn that has room. That answers cause 5 without changing the
  weight of `search`.
- The engine calls `recall` at the start of every owner turn, in place of `pointers`, and
  renders the facts as text in the `<memory-context>` fence it already ports from the reference
  agent (`agent/memory_context.py`, appended to the current user message as in
  `agent/turn_context.py`), one line per fact:
  `- <entity>: <text> [<fact_id>, from <valid_from date>]`, with `(unprocessed)` for a seedbed
  record. The header says these are recalled facts the agent may use directly, and that
  `garden_search` finds more. The engine's `POINTERS_HEADER` and `render_pointers` go.
- `recall` publishes no miss, as `pointers` did (ADR-0047 section 3b).
- `garden_search` (tier c) and the pinned core profile (tier a) are unchanged.

### 2. Thresholds calibrated per embedder on gold v3, with an R@k report

- The gate's values are a property of the model, not of the garden: `min_cosine` and
  `min_lexical` come from a table keyed by the helper's model id (its ready line's `name` and
  `model_sha256`), shipped with the release beside the encoder's weight file. The C9 keys
  `garden.recall.min_cosine` and `garden.recall.min_lexical` override it. A running model
  without a table entry and without an override gives `calibrated: false` and recalls the fused
  top 3 with the evidence shown; the daemon writes one stderr line at start naming the model.
  The fake embedder's 0.3 / 8.0 stay for tests only.
- Calibration is a `garden-eval` run on gold v3 (the real gold, 56 queries, and the synthetic
  gold, 113 queries, with the holdout split of issue:df46b388a2593c3874cd) over a store
  snapshot, per model:
  - candidates: an absolute cosine cut, and a per-query relative cut (the cosine minus the
    median cosine of the query's 100 dense candidates, since e5-small puts every fact of the
    owner's corpus above 0.69); the lexical cut on the store's own bm25 scale; each swept over
    its range;
  - chosen on the training split: the cut that maximises R@k at k = `garden.recall.k`, subject
    to a mean of at most 5 recalled facts per query and at most 20 % of queries with no fact;
  - reported on train and holdout with paired-bootstrap 95 % CIs: R@1, R@3, R@5, R@8, MRR,
    precision of the recalled set, mean and p95 facts and characters per turn, the share of
    empty recalls, and the same for today's `pointers` as the baseline;
  - a second set of the owner's real long prompts (200 to 1,600 characters, from the journal,
    kept outside the repository) for the bounded-query change of section 5, R@k with the whole
    prompt against the bounded query.
- The report is committed under `docs/evals/` (synthetic numbers) and to the owner's host
  (real gold), and the chosen values go into the model table. Acceptance: R@3 of recall on gold
  v3 holdout not below today's `search` R@3 (0.518 real / 0.770 synthetic with e5-small), and the
  owner's test question about his Cyprus phone number gets the number as text with no tool call.

### 3. No secret filter for now (the owner's decision)

- The edge's reject step no longer calls `secret::looks_secret`: no candidate is refused for a
  value that looks like a card, IBAN, national id, passport, phone number, PIN or key. The
  structural rejections stay (empty text or entity, unknown domain, inverted interval,
  `never_cache` kinds). The candidate keeps the `sensitivity` its proposer gave; material from
  the owner's curated files and chats is `private`.
- Output is not filtered either: `recall` and `search` return `private` facts to the owner's
  runtime (`private: true`, as today), and facts with `sensitivity: secret` are indexed and
  returned like private ones (amending ADR-0044 section 6). A secret fact's text is a mention by
  the store's rule (ADR-0044 section 5); that rule stays, since it defines the vault-pointer
  form of the stash (ADR-0128), not a filter.
- Not changed in the first plan: the redaction of a secret-looking query in a `garden_miss`
  event, the places bed's credential check and the core profile, which leaves secret pointers
  out. Step 0.1 (2026-12-02, msg 15529) removed the first two and `secret.rs` itself. The core
  profile and the vault pointers stay as section 0.1 says.
- Consequence, accepted by the owner: a password or card number the owner states in a chat or a
  curated file can become a fact and appear as text in a turn's context, which is sent to the
  model provider through qb. It was already in the same chat or file. Secrets are revisited
  when the stash (the "secretnica") and the gate are merged into the final design; that ADR
  decides what, if anything, is filtered and where.

### 4. Migration: re-ingest what the filter refused

After the edge change ships, before the owner's acceptance check:

1. The 22 `secret_value` refusals the night made still hold their record in `seedbed`: the
   garden re-opens them (`processed_at` and `outcome` cleared in one transaction, one stderr
   line with the count) and the next night processes them.
2. The 798 refusals made at `propose` keep no text. Their sources are re-proposed: every
   candidate import file under the owner's imports (the 2026-11-25 import among them) is sent
   again through `propose`; candidates that are already facts come back `duplicate`, so the run
   is idempotent. The runbook step names the files and prints accepted / duplicate / refused
   counts.
3. Candidates the night extracted from archive sessions were refused before the seedbed and
   cannot be found again without re-extracting those sessions, which spends model calls. Whether
   to rewind the night's archive cursor to 2026-11-25 is the owner's decision, with the
   estimated spend in the runbook.
4. From then on the edge logs, for each refusal, the rule that refused it (the reason and the
   detector name, never the text), so a later audit can count by rule.

### 5. The timeouts: bound the work, not the deadline

The deadline stays at its current value (`garden.pointers_deadline_ms`, renamed
`garden.recall_deadline_ms` with the old key accepted as an alias for one release; default 400
ms, the host's 500 ms kept). The fix removes the length dependence:

1. **Bounded dense query.** The dense side embeds at most `garden.recall.query_max_tokens`
   tokens (default 128, about 100 ms on this host): the message's first sentences and its last
   sentence up to that budget. The lexical side keeps the whole message. Section 2's long-prompt
   set decides whether 128 holds R@k; a sentence-chunked query (two short embeddings) is the
   alternative if it does not.
2. **Narrow lexical expression.** No prefix term for a token shorter than 4 characters, a
   short stop-word list dropped, at most 24 distinct terms; measured as rows matched and cold /
   warm time on the replay set.
3. **Lexical and dense in parallel.** `candidates` runs the FTS query on the request thread
   while the helper embeds, instead of one after the other.
4. **Stage timings in every answer.** `RecallResponse.timings`: `embed_ms`, `lexical_ms`,
   `rank_ms`, `total_ms`, the query's token count, and the daemon's and helper's major faults
   during the call; the engine writes them into the trace's `garden` record, so the next
   diagnosis is a reading, not an inference.
5. **Cold pages.** With the timings in place, measure whether the helper's token table and the
   FTS pages are the short-prompt stalls; the candidates are prefaulting the weight file at the
   helper's start, and an IO-class priority for the garden over background writers (ADR-0103).
   Neither is decided here; the host's iowait source is a separate card.
6. **Acceptance.** A replay of the owner's real prompts of 10 to 1,600 characters gives recall
   p95 under the deadline on the owner host; over three days of live turns, timeouts are under
   2 % of owner turns and none is explained by prompt length.

### 6. The context digest: the agent knows what it got

- The turn context stays ephemeral (not journaled as text), but every owner turn's user message
  is journaled with a one-line digest the agent sees in its history:
  `[memory-context: 5 facts (f727, f282, f21498, ...), 812 chars, garden 131 ms]`, or
  `[memory-context: none, garden timed out after 500 ms]`, or
  `[memory-context: none above the threshold]`. The ids let the agent fetch a fact again with
  `garden_search`; the text is not duplicated into the history.
- The trace's `context` record keeps the full rendered block, and its `garden` record the ids,
  scores, calibration and stage timings.
- This answers the misreport of msg 15393, where the agent read its history, saw no context and
  said it had received nothing.

### 7. Contracts and order of work

1. C7 0.15.0 (additive): `recall`, `RecallRequest`, `RecallResponse`, `RecallFact`,
   `RecallTimings`, `RecallCalibration`; `pointers` marked deprecated in its description.
2. C9, next minor: `garden.recall.k`, `garden.recall.char_budget`,
   `garden.recall.max_fact_chars`, `garden.recall.min_cosine`, `garden.recall.min_lexical`,
   `garden.recall.query_max_tokens`, `garden.recall_deadline_ms` (alias
   `garden.pointers_deadline_ms`); `garden.api.pointer_min_cosine` and
   `garden.api.pointer_min_lexical` deprecated.
3. Garden: the edge change and migration step 4.1 (one card); `recall` with the gate table and
   timings (one card); the bounded query, narrow lexical and parallel candidates (one card, with
   the replay as its test).
4. Calibration run and report on gold v3 (one card, no code in the garden).
5. Engine: call `recall`, render text, journal the digest, trace the timings (one card); the
   text rendering ships first over `search` (section 0).
6. After one release with `recall` live: C7 1.0.0 removes `pointers` and `Pointer` (major, its
   own short ADR naming this one), the engine's pointer code and the deprecated C9 keys go.

## Consequences

- An owner turn carries up to 8 small facts (at most 1,500 characters, about 500 tokens) of
  text. A direct question about something the garden holds is answered without a tool call; the
  agent still calls `garden_search` for more.
- The context costs tokens on every owner turn; the block is in the turn context's tail message
  after the cache boundary (ADR-0022), so the cached prompt prefix stays stable.
- The calibrated gate makes the number of recalled facts depend on the query; an empty recall is
  a normal outcome and is visible in the digest.
- Without the secret filter the garden holds and shows the owner's phone numbers, ids and
  possibly credentials as private facts. This is the owner's explicit choice until the
  stash-and-gate ADR.
- The timeout fix makes the retrieval cost independent of the message's length; until it lands,
  messages over about 430 characters keep starting without memory on this host.

## Alternatives considered

- **Keep pointers and add the attribute to the hint.** Still a tool call per direct question;
  no surveyed system does it.
- **Raise the deadline.** Refused by the owner, and the data show why it does not converge: the
  tail followed the deadline from 150 to 500 ms.
- **Call `recall` asynchronously and inject on the next turn (the reference agent's
  `queue_prefetch`).** The owner's question is about this message; a next-turn prefetch answers
  the previous one. Kept as an option for a second, slower tier.
- **Keep `has_phone` but skip it for the owner's own facts** (the proposal in
  issue:fb136751a8462e80397a). Superseded by the owner's decision to drop the filter for now.

## Survey sources

- Hermes Agent: https://github.com/NousResearch/hermes-agent/blob/main/agent/memory_provider.py,
  https://github.com/NousResearch/hermes-agent/blob/main/agent/memory_manager.py,
  https://github.com/NousResearch/hermes-agent/blob/main/agent/memory_context.py,
  https://github.com/NousResearch/hermes-agent/blob/main/agent/turn_context.py,
  https://hermes-agent.nousresearch.com/docs/user-guide/features/memory
- Mem0: https://github.com/mem0ai/mem0/blob/main/mem0/memory/main.py,
  https://docs.mem0.ai/api-reference/memory/search-memories, https://arxiv.org/abs/2504.19413,
  https://github.com/mem0ai/mem0/blob/main/README.md
- Zep / Graphiti: https://arxiv.org/abs/2501.13956,
  https://help.getzep.com/retrieving-context,
  https://help.getzep.com/advanced-context-block-construction,
  https://github.com/getzep/graphiti/blob/main/graphiti_core/search/search_utils.py,
  https://www.getzep.com/blog/scaling-agent-memory-zep-30x/
- Letta / MemGPT: https://docs.letta.com/guides/agents/memory,
  https://docs.letta.com/guides/agents/archival-memory,
  https://github.com/letta-ai/letta/blob/0.16.8/letta/constants.py
- LangMem: https://langchain-ai.github.io/langmem/hot_path_quickstart/,
  https://langchain-ai.github.io/langmem/guides/memory_tools/,
  https://github.com/langchain-ai/langmem/blob/main/src/langmem/knowledge/tools.py
- ChatGPT memory: https://help.openai.com/en/articles/8590148-memory-faq,
  https://embracethered.com/blog/posts/2025/chatgpt-how-does-chat-history-memory-preferences-work,
  https://simonwillison.net/2025/May/21/chatgpt-new-memory/
