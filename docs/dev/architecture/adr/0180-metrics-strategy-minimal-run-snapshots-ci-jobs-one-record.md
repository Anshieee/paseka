# ADR-0180: Metrics strategy: one minimal model run, a snapshot after every stage, partial reruns as CI jobs, one metric record

Status: accepted, partly built
Date: 2026-12-12
Affects: none
Not built: section 5 point 4, the release asset `paseka-metrics.jsonl`.
Amends: ADR-0125 (section 5: new snapshot kinds of the memory chain; section 9: the metric record beside `report.json`; section 10.3: no run that spends tokens without the owner's word)
Relates to: ADR-0050 (the owner's garden stays on the owner's host and is not a metric input; section 1), ADR-0045 (`garden-eval`), ADR-0096 (the night's judge and `judge-eval.yml`), ADR-0142 and ADR-0133 (the finances and nutrition plugins and their evals)

## Context

The owner's directive of 2026-12-12:

> Главное — экономия токенов. Прогоняем минимально полезный евал, достаточный, чтобы найти баги и точки для улучшения, и сохраняем оттуда все промежуточные результаты для снапшотов, чтобы на них быстро и дёшево гонять частичные прогоны. Всё, что можно через CI, — гоняем через CI, выносим в джобы. Придерживаемся структуры, чтобы это всё собиралось в реальные метрики, которые удобно мониторить.

(The main thing is saving tokens. We run the minimal useful eval, enough to find bugs and points
to improve, and keep all its intermediate results as snapshots, so that partial runs on them are
fast and cheap. Everything that can go through CI goes through CI, as jobs. We keep a structure
so that all of it adds up to real metrics that are easy to monitor.)

What exists:

- ADR-0125 defines the suites, the scenario format, snapshot kinds (`release-dir` to
  `filled-garden`, `hive-board`), cassettes at the C4G and Claude CLI boundaries, and the cost
  accounting. Its amendment of 2026-12-11 puts two profiles without a model into CI (`fast` in
  `ci.yml`, `long` in `assurance.yml`). Their result is `paseka-evals-profile-report` version 1
  with 8 fixed metric groups. `ci/release_metrics.py` turns those reports into the release
  notes table, compared with the previous release.
- ADR-0050 keeps the owner's real corpus and gold on the owner's host. This ADR does not use
  them: see the data rule of section 1.
- The first end-to-end memory run (Hive card h_a7285232, 2026-12-12; adapter in paseka-evals
  pull request 24) put public dialogues (LoCoMo conv-26 and conv-41, LongMemEval oracle 30)
  through ingest, the production night, C7 `search`, an answer and a judge, all on Sonnet 5.5
  through qb. It cost about 1 point of the weekly quota. It found three faults: a fact from
  history gets the night's date instead of the time it was said (`crates/garden/src/edge.rs`),
  false-premise questions get an answer about the other person, and the night stalls on an
  unknown `kind`. All three show in conv-26 alone; conv-41 changed the accuracy by 0.6 pp.
- That run kept its intermediate results: the archive and the garden of each of 32 benchmark
  stacks after the night (25 MB in all), the search results per question, the exact answer and
  judge prompts, the answers, the verdicts and the tokens per stage. On these, search, hit@N,
  latency and context tokens were recomputed with no model. It did not keep the gardener's raw
  model answers: its night reports hold counts and tokens only, so the night cannot be replayed.
- Plugin evals live in `plugins/<name>/evals/` in the scenario format of ADR-0125. Their
  mechanical assertions run in CI as Rust tests; capture and query need a model and wait for
  the runner. The Paseka plugins are finances, nutrition, activity and garmin.
- The product site's metrics page (`content/metrics.yaml` of the site repository)
  states the value chain and one check per link, with every figure typed by hand from a card's
  report.

What is missing:

- Each producer writes its own shape: the `garden-eval` report, the profile report,
  `metrics.json` of the MemoryBench adapter, the judge eval's output, a card's REPORT.md. None of
  them says which dataset version, model, snapshot and cost a single figure came from. A new
  figure reaches the site only by hand, and two runs cannot be compared figure by figure.
- ADR-0125's snapshot kinds stop at `filled-garden`. The stages after it (search results,
  answers, verdicts) have no kind, so a change of the answer prompt reruns the night.
- Nothing says which change reruns which stage, or what a run that spends tokens needs before
  it starts.

## Decision

### 1. The data rule

The owner's decision of 2026-12-12: Paseka has no private figures. The owner is one user of
Paseka among others, and no metric process depends on their garden. Therefore:

- Every metric is computed on a public or a synthetic dataset, which anyone can fetch and rerun.
  A figure that cannot be rerun from published data is not a Paseka metric.
- The owner's garden, archive, records and gold (ADR-0050) are not a metric input: nothing is
  scored on them, no figure is taken from them, and no job, record or site page reads them.
- The owner's garden may serve only as a source from which a public synthetic dataset is made.
  Once the synthetic dataset is published, it is the dataset; the garden is not named in any
  metric record and no metric depends on it. Making such a dataset is a separate, reviewed
  change; nothing in this ADR does it.
- The Hive's host is not a metric source either: its database and the live event journal are
  not read, and the registry has no `hive` group.

### 2. Cost classes and the cheapest-layer rule

Every figure is produced in the cheapest class that can produce it honestly:

| Class | Where | Model | Who starts it |
|---|---|---|---|
| `ci` | a GitHub Actions job of paseka or paseka-evals, on public or synthetic data and published snapshots | none | the job's trigger |
| `replay` | `ci`, with a model stage served from its recording (ADR-0125 section 7) | none | as `ci` |
| `model-stage` | one model stage of the chain from a snapshot, on a named slice | yes | the owner's word |
| `model-chain` | the minimal useful run of section 4 | yes | the owner's word |
| `full` | the full run of ADR-0125 section 10 | yes | the owner's word |

A run that spends tokens of the subscription starts only on the owner's explicit word for that
run: the slice, the models and the budget are named before it starts. Nothing scheduled spends
tokens. This replaces the triggers of ADR-0125 section 10.3, which become proposals the
secretary puts to the owner. A `replay` figure of a model's quality is marked `harness-only`
(ADR-0125 section 7.4). Code after the model (the parser, the store, the dates) is measured
honestly in `replay`.

### 3. The chain and its snapshots

The memory chain has six stages. Each stage writes a snapshot of its output, named as in
ADR-0125 section 5.1: kind, paseka build identity, sha256 prefix of the inputs, schema version.
The inputs of a stage are the parent snapshot, the binaries, the config, the model and the
sha256 of its prompts. A stage reruns only when one of its own inputs changed.

| Stage | Snapshot kind | Holds | Model |
|---|---|---|---|
| S0 sources | `bench-sources` | the dataset files by sha256 and the fixed selection of question ids | none |
| S1 archive | `bench-archive` | `memory.archive` per stack and the map of archive item to source turn | none |
| S2 night | `bench-garden` | `garden.sqlite3` per stack with the WAL checkpointed, the night's per-session reports with tokens, and the night's cassette | the gardener |
| S3 search | `bench-search` | per question: the top k facts with `source_ref`, scores and latency, at a named `k` and search setting | none |
| S4 answer | `bench-answers` | per question: the exact prompt, the answer and its tokens | the answering model |
| S5 judge | `bench-verdicts` | per question: the verdict, the explanation and the tokens | the judge |

These kinds sit beside ADR-0125's `filled-*` kinds. The synthetic world of paseka-evals goes
through the same stages when its `filled-garden-live` night is first run. Snapshot blobs live
where ADR-0125 section 5.4 says. A snapshot of a public dataset is also published for CI as an
asset of a paseka-evals pre-release, with the dataset's licence and attribution next to it.
LongMemEval and MemoryBench are MIT; LoCoMo is CC BY-NC 4.0, which allows non-commercial sharing
with attribution. A dataset whose licence forbids sharing is not used.

Every run that calls a model records that model's traffic: the night at the C4G boundary (the
recording proxy of ADR-0125 section 7.1), the answer and the judge as prompt and output in S4
and S5. The next change of the night's code after the model is then measured in `replay` for no
tokens. Until a night cassette exists, such a change is a `model-stage` on the smallest slice
that shows it.

What reruns after a change:

| Change | Stages rerun | Class |
|---|---|---|
| search code or setting (`rrf_k`, weights, `k`, the embedder) | S3 from S2 | `ci` |
| night code after the model (parser, store, dates, merges) | S2 from S1 and the night cassette, then S3 | `replay`; `model-stage` until a cassette exists |
| night prompt or night model | S2 live on the affected stacks only, then S3 | `model-stage` |
| answer prompt or model, engine tools the answer sees | S4 and S5 from S3, on the affected slice (for example the 88 false-premise questions) | `model-stage` |
| judge prompt or model | S5 from S4 | `model-stage` |
| a release | every `ci` check; model stages only on the owner's word | `ci` |

### 4. The minimal useful run

The minimal useful run is the smallest model run that passes every stage of the chain once and
leaves every snapshot of section 3. Its slice is fixed by selection files in paseka-evals, so
two runs of it are comparable:

1. LoCoMo conv-26: 199 questions in all five categories, false premise included.
2. LongMemEval oracle: the first 15 knowledge-update and the first 15 temporal-reasoning
   questions in file order.
3. When the synthetic world has its fill path (ADR-0125 phase 1): `query.e2e-sample`, 30 of its
   188 questions, the synthetic stand-in for a user's own sources.

Measured cost of parts 1 and 2 on 2026-12-12 (the adapter's `metrics.json`):

| Part | Night, tokens in / out | Answer prompts, tokens in |
|---|---|---|
| LoCoMo conv-26 | 87,853 / 19,121 (32 calls) | about 0.85 million (199 × 4,285 at `k` = 30) |
| LongMemEval oracle 30 | 455,892 / 49,068 (30 stacks) | about 0.05 million (30 × 1,685) |

Together, about 1.4 million tokens in before the judge: three fifths of the run that cost 1
point of the weekly quota. The LongMemEval night is the largest share, because each question
has its own stack and night. The minimal useful run is rerun as a whole only when the night's
prompt or model changes. Every other change takes the partial rerun of section 3.

### 5. CI jobs

What needs no model goes into CI jobs. The jobs of ADR-0125's amendment stay. Added:

1. `evals-snapshot` in paseka's `assurance.yml` (weekly, on pull requests into `release/*`, on
   demand) and path-filtered in `ci.yml` for changes under `crates/garden` and
   `crates/memory`. It downloads the pinned snapshot set of section 3 (pin file next to
   `ci/paseka-evals.pin`), runs S3 with the commit's binaries and writes the free figures of
   section 6: hit@N, recall@N, MRR, search latency, context tokens per question at `k` 5 and
   30, evidence coverage, the share of facts with a wrong date and the attribution of the
   recorded wrong answers.
2. `night-replay`, the same trigger as item 1 once a night cassette exists: S2 from S1 with the
   commit's night and the recorded gardener answers. A cassette miss (a prompt changed) ends the
   job with a notice that a `model-stage` is needed. It never falls through to a live call.
3. The plugins' mechanical scenarios (zeros, toggle, rights, privacy, contract, the replayed
   gold arguments of capture) stay Rust tests. Their job also writes one record per scenario.
4. Every eval job uploads its records (section 6) as an artifact `metrics-<job>`. The release
   workflow's `metrics` job attaches all of them to the release as `paseka-metrics.jsonl`,
   beside the release metrics file.

Jobs are informational: no threshold blocks a pull request or a release until its metric has a
baseline (ADR-0125 section 8.2 and its amendment, item 5).

### 6. One metric record

Every producer writes its figures as JSON Lines, one record per figure, of kind
`paseka-metric` version 1:

```json
{"kind": "paseka-metric", "version": 1,
 "metric": "retrieval.hit@5", "value": 0.63, "unit": "share", "n": 302,
 "dataset": {"id": "locomo", "sha256": "79fa87e9...", "subset": "conv-26+conv-41",
             "origin": "public"},
 "slice": {"category": "single-hop"},
 "setting": {"k": 30, "embedder": "e5-small"},
 "stage": "search",
 "subject": {"release": "v0.1.0", "commit": "179ca2bf..."},
 "models": {"night": "claude-sonnet-5-5"},
 "snapshot": "bench-garden-...",
 "run": {"id": "...", "at": "2026-12-12T15:04:00Z", "class": "model-chain",
         "source": "Hive card h_a7285232", "url": null},
 "producer": {"name": "paseka-evals memorybench/analyze.py", "commit": "3232b86"},
 "status": "measured"}
```

- `metric` is `<group>.<figure>` from the registry `metrics.toml` in paseka-evals. The eight
  groups of the profile report and their figure names are kept, so `thresholds.toml` keeps
  working. The registry adds the groups `answer`, `cost`, `plugin` and `release`. For
  each metric it names a title, the unit (`share`, `count`, `ms`, `tokens`, `usd`, `pp`), the
  direction (`higher`, `lower`, `zero`), the chain stage and the site check it feeds. A record
  of a metric outside the registry is an error.
- `value` is a number. A figure not measured has no record; its absence is what "not measured"
  means. `n` is the sample size, `null` when the figure is not a share of a sample.
- `dataset.origin` is `public` or `synthetic`. There is no other value: a record of a private
  dataset is an error (section 1).
- `status` is `measured`, `harness-only` (a replayed model stage) or `uncalibrated` (a judge
  below its agreement threshold, ADR-0125 section 8.3).
- Cost is recorded as records of group `cost` (`tokens_in`, `tokens_out`, `usd_api_equiv`,
  `quota_pp`) with `slice.stage` naming the stage, so a run's price is a figure like any other.
- The comparison key is `metric`, `dataset` (id, sha256, subset), `slice` and `setting`. Two
  records with the same key are comparable; `subject`, `models` and `run` say what changed
  between them. Comparison itself (tables, trends) is a later change; this ADR fixes only the
  fields it will need.

Producers: `paseka-evals profile` also writes the records of its report, and the profile report
stays the input of the release table. The MemoryBench adapter's `analyze.py`, `judge-eval.yml`,
the jobs of section 5 write records directly.

Where records live: in paseka-evals under `results/metrics/<run id>.jsonl`, and as CI
artifacts and release assets (section 5). All of them are public. The site's build reads them and fills
each check's figures from the newest record per comparison key. Hand-written prose (what, why,
plan) stays in `content/metrics.yaml`. A scheduled daily build makes new figures appear without
a hand.

### 7. The value chain on the site

The site's headline metric is the chain "the gardener on real sources, then the fact in the top
N of the secretary's turn, then the right answer or action". Each link has the snapshot that
feeds it and the cheap check that measures it:

| Link | Snapshot | Cheap check (class) | Metrics |
|---|---|---|---|
| 1. The gardener extracted the fact from its source | S1 `bench-archive` and the night cassette | night replay (`replay`); on S2, the share of gold evidence turns cited by at least one fact (`ci`) | `gardener.evidence_coverage`, `gardener.accepted_facts`, `gardener.stalled_sessions` |
| 2. The fact carries the date it was said | S2 `bench-garden` | count of current facts whose `valid_from` is after every source they cite (`ci`), plus the garden's Rust test | `gardener.fact_date_wrong_share` |
| 3. The night's judge did not spoil the fact | the judge eval bank (`ci/reconcile_eval`) and its recorded verdicts | `judge-eval.yml` replay of verdicts for the mechanics (`replay`); its live figure on Haiku (about $0.05) only on the owner's word | `gardener.judge_accuracy`, `gardener.silent_corruptions` |
| 4. Search lifted the fact into the top N | S2 of public and synthetic datasets | S3 rerun (`ci`) | `retrieval.hit@<k>`, `retrieval.recall@<k>`, `retrieval.mrr` |
| 5. Search was in time and the fact reached the turn | S2 and S3 | isolated warm latency on S2 (`ci`, a trend only: runners are noisy) | `speed.search_p50_ms`, `speed.search_p95_ms`, `tokens.context_per_question` |
| 6. The right answer or action | S3 `bench-search`, S4 and S5 | attribution of the recorded wrong answers from S2, S3 and S5 (`ci`); new answers only as a `model-stage` on the affected slice | `answer.accuracy`, `false_premise.honest_share`, `e2e_errors.*` |

The attribution in link 6 is free and finds where to improve. For each wrong verdict in S5: no
fact cites the evidence is `gardener_lost`; a fact cites it but is outside the top `k` is
`not_found`; it is in the top `k` and the answer is still wrong is `model_ignored`. These are the
`e2e_errors` keys of the profile report.

The plugins are a separate group on the site, fed by their CI records (section 5, item 3) and,
on the owner's word, by their model scenarios. The owner's personal side-gig plugin is not part
of Paseka: the registry has no metric of it and the site does not show it. The site shows no
figure from the owner's garden or from the Hive's host (section 1); the chain's links are
illustrated on synthetic datasets.

### 8. Implementation

The implementation is a tracked issue in the sprint tracker, not part of this ADR. Its order:
the record format and the registry, with the adapters of the existing producers; the snapshot
index of the 2026-12-12 run, built from its kept artifacts without a model call; the
`evals-snapshot` job; the site reading records; the night cassette at the next model run the
owner approves; then `night-replay`. No step of it spends tokens.

## Consequences

- Every figure can be rerun by anyone from public or synthetic data. No metric, job or site page
  depends on the owner's garden or on the Hive's host.
- A figure is computed once, in the cheapest class, and reaches the site and the release notes
  with its dataset, models, snapshot and cost. Nothing is typed by hand.
- Most changes cost no tokens. Search, night code after the model, dates and error attribution
  rerun from snapshots in CI. Only a changed prompt or model needs a model stage, on a slice.
- The owner decides every token spend, with the slice and the estimate in front of them. The
  automatic weekly full run of ADR-0125 section 10.3 becomes a proposal.
- The profile report and the release table stay as they are; records are added next to them.
  Comparing runs later needs no new producer work, only a reader of the comparison key.
- Snapshots go stale with the binaries' identity and the prompts' hashes. A stale snapshot is
  rebuilt only from its parent. Rebuilding S2 needs the night cassette or the owner's word.
- Public snapshots of LoCoMo carry its non-commercial licence and its attribution.
- Until the first night cassette is recorded, a fix of the night's code after the model (the
  fact date fix first) is checked by its Rust test and a `model-stage` on the 15
  knowledge-update questions.

## Alternatives considered

- A time-series database with dashboards (Prometheus, Grafana). Rejected: the figures arrive a
  few times a week, not as a stream. JSON Lines in git and release assets are enough, diffable
  and free, and a dashboard would be another live service on a small host.
- An experiment tracker (MLflow and the like). Rejected: a server and a Python stack for what a
  record and a registry give. The runner stays stdlib Python (ADR-0125 section 1.4).
- The profile report as the one format. Rejected: it is one aggregate per profile with eight
  fixed groups. It has no sample size, dataset version, model or cost per figure, and no place
  for the plugins. It stays, as one producer of records.
- Scoring the owner's own garden and gold as a private metric, with only the figures published.
  Rejected by the owner's decision (section 1): the owner is one user of Paseka, a figure nobody
  else can rerun is not a metric, and the metric processes would depend on one person's data.
  The owner's garden may be the source of a public synthetic dataset, nothing more.
- Rerunning the whole chain for every change, as the 2026-12-12 run did. Rejected by the
  directive: a search change would cost a night and 200 answers for figures a snapshot gives
  for free.
- A cheaper model as the stand-in for the night or the answer. Rejected for the reasons of
  ADR-0125 section 7.4.
