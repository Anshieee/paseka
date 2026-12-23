# Encoder engine: assurance

Archived: a log of measurements of November and December 2026, not updated; the rule of section
10.1 is in ADR-0087 section 10, and the checks are `.github/workflows/assurance.yml`, `encoder.yml`
and the job `aarch64`.

ADR-0087 section 10, E12a, with section 10.1. Section numbers in the text are those of [ADR-0087](../adr/0087-encoder-engine.md).

### 10. E12a — assurance (no human review before the release; evidence instead)

The owner releases this engine without a human code review, so its correctness rests on checks
that would fail if the code were wrong. E12a puts them into CI (the repository is public:
GitHub-hosted runners are free, including `ubuntu-24.04-arm` and `macos-15`):

- `ci.yml` job `aarch64` (every PR): clippy of the workspace on aarch64 (the NEON kernel was never
  compiled by any job before), `ulei-infer`'s tests with NEON picked by `Kernel::best()`, the MSRV
  check of `ulei-infer` on aarch64.
- `encoder.yml` (PRs touching the engine or the garden): the real e5-small, from public sources
  only: the checkpoint from Hugging Face at a pinned revision, converted in the job to the content
  digest every measurement above used (`ci/encoder_model.py`); the PyTorch fp32 golden dumps and
  the tokenizer parity cases generated in the job with the E0 versions of torch and transformers
  (`ci/encoder_golden.py`, `ci/requirements-encoder-ref.txt`); the small reference files (token
  orders, probe inputs and their vectors, synthetic texts and their vectors, the golden cases'
  texts) committed in `ci/encoder-ref/`. On x86_64, Linux aarch64 and Apple M1: the golden int8
  test, tokenizer parity, every kernel's probe vectors byte for byte, and on Linux the static
  helper's vectors of the 664 synthetic texts.
- `assurance.yml` (never on a push to main or a pull request into it, never required; current as
  of 2026-12-24, as in AGENTS.md): on demand, each part an input, and on each pull request into a
  release branch `release/*` (ADR-0153, amendment of 2026-12-08), cargo-mutants over
  `paseka-infer` and the garden lines changed since `GARDEN_BASE` (jobs `mutants-infer`,
  `mutants-garden`, `mutants-neon` on aarch64), survivors re-tested with the golden and parity
  tests (`mutants-survivors`); cargo-fuzz targets in `fuzz/` (its own workspace, not a member: the
  weight file, the tokenizer, the content digest, `verify`, both sides of the helper pipe, and the
  parsers of other untrusted input that `fuzz/Cargo.toml` names, ADR-0197; job `fuzz`, a finding
  opens an issue); ASan, TSan and Miri (`sanitizer`, `miri`; one pinned nightly,
  used only by these jobs; everything in the workspace builds on stable and the MSRV); the
  garden's end-to-end scenarios on the static musl binaries (`e2e-build`, `e2e`,
  `ci/garden_e2e.py`); the eval profile `long` (`evals-long-prep`, `evals-long`,
  `evals-long-report`; ADR-0125); the snapshot evals of ADR-0180 (`evals-snapshot-bin`,
  `evals-snapshot`, `night-replay`); bge-m3 (`bge`) only on request. The weekly schedule (Sunday
  03:17 UTC, on main) runs only the three snapshot-eval jobs.
- Outside CI: a 24 h soak and the timing and memory run on a rented 1 GB / 1 vCPU machine.

**What ran (2026-11-26).** Details, run ids and raw numbers: the work directory's
`reports/e12a-assurance.md`.

- **NEON on Linux aarch64, first run**: clippy of the workspace and `ulei-infer`'s tests with NEON
  as the default on `ubuntu-24.04-arm` (asimddp, i8mm, sve2); the golden int8 test there and on
  Apple M1 gives worst cosine 0.999562, median 0.999772, as on x86_64; every kernel's 116 probe
  vectors and the helper's 664 synthetic vectors are byte-identical to the kit's references on
  both ARM hosts. The conversion from the pinned Hugging Face revision reproduces the content
  digest `a06d503f…` byte for byte.
- **Findings fixed** (each a red test first, then the fix): F1 `weights::map::cast` relied on
  `align_to` putting everything in the middle, which its documentation does not promise (now
  `align_offset` and `from_raw_parts`); F2 the daemon read the helper's lines without a bound
  (+261 MB for a 256 MiB line; now 64 KiB); F3 a helper SIGKILLed from outside counted toward
  `PASSAGE_TRIES` and could skip a fact for good (now `Down`, not counted); F4 a wall clock stepped
  back after a passed check kept vectors of a possibly corrupted file (`computed_at` is now never
  before the last passed check's start); F5 a model file replaced by an older format or removed
  under a running helper left `health` ready (a verdict of its own, `Unusable`, takes dense down
  with the reason and keeps the vectors). Mutation survivors that were real gaps got tests.
- **Independent review E13r, fixed** (each a red test first, then the fix): a call that missed
  its deadline handed the pipe on before the helper was marked broken, so with one call at a
  time the next caller took the late answer as its own and the worker could store a query's
  vector under a fact (now the helper is marked broken before the pipe or lane is handed on, in
  both exchanges); with lanes, a fault that ends the pipe while a query and a passage are both in
  flight was charged to the passage (now `Down` for it, not counted toward `PASSAGE_TRIES`; only
  a fault with the passage alone in flight counts); the ready line's `dim` was unbounded (now 1
  to `pipe::MAX_DIM`, 4096, else a malformed ready line, and the answer's size is computed
  checked); the drop after a failed check left the reconciliation made from the dropped vectors
  (section 8).
- **Review E13r, the remaining findings fixed** (each a red test first, then the fix; no
  migration; C7 0.12.0, additive):
  - Finding 3: a check that does not pass (corrupted, unusable, or no result) is followed by the
    next one after `worker::CHECK_RETRY` (60 s), doubling to `worker::CHECK_RETRY_MAX` (1 h),
    never past `verify_interval`; a passed check goes back to the interval. A dense side held
    for a file broken for a moment comes back within minutes, not a day later. The gold runbook
    says to replace a model file only by rename.
  - Finding 5: a passage that the helper is SIGKILLed on from outside three times in a row
    (`worker::DEFER_KILLS`) goes behind the other passages for 300 s, twice its last wait after
    each later kill, at most 6 h; it is never skipped for it (owner ruling). In memory only.
  - Finding 6: the daemon compares files by device, inode and length. A passed check restarts a
    ready helper that maps another file than the one verified (a same-content rename over it);
    a helper restarted onto a file other than the last one verified is held down until a check
    passes on it; a file replaced while the check runs gives no result.
  - Finding 7: `health` adds `vectors_missing`, `passages_skipped`, `passages_deferred` and
    `model_check` (the last check: time, `passed`, `corrupted`, `unusable` or `no_result`, and
    why). `dense` and `lexical_only` keep their meaning.
  - Finding 9: whether a check applies is decided at every check from the model directory as it
    is then (`check::Verdict::NotApplicable` for an ONNX directory, which also ends a hold of an
    earlier verdict), not once at the daemon's start.
  - The helper reads a request line of at most `pipe::MAX_REQUEST` (8 MiB; engine review E13r,
    F6). Without lanes an over-long line gets the protocol's error answer; with lanes, where the
    answer needs the line's id, the helper exits 1 with the reason. The daemon sends one text per
    request from a body of at most 1 MiB (a passage: an entity's name and a fact's text, each
    from its own body), and JSON escaping never lengthens a text past its body's encoding, so its
    longest line is about 2 MiB.
- **Owner decisions**: F7 indexing never progresses under one query a second (`worker::QUIET`;
  decided in 10.1); F8 with e5 the default `reconcile_min_cosine` 0.85 turned
  2 036 of 2 991 new facts into `contradiction` digest items.
- **1 GB machine** (static musl, 1 vCPU, no swap): 2 991 facts indexed in 393 s with a query every
  4 s, short search p95 49.9 ms (target 75 ms), pointers p95 64 ms, every stored vector byte-equal
  to an independent helper, 0 wake-ups of daemon and helper in 600 s once reconciliation ended;
  bge-m3 under a cgroup `MemoryMax` of 512, 192 and 96 MB with no swap: no OOM kill, exact vectors.
- Fuzzing (eight targets, 45 min each), ASan, TSan and Miri found no fault in the product; their
  reports were tooling (rustix's raw syscalls hidden from TSan, the deliberate leak of the mapped
  weight file, Miri's float nondeterminism) and are configured accordingly.

#### 10.1 F7: indexing under a steady query load (decided 2026-11-26)

`worker::QUIET` held every passage back until 2 s had passed without a `search` or `pointers`, so
with one search a second no fact was ever embedded. Decision (lead, for the owner):

- With a helper that announces lanes (section 9), the worker does not hold passages or
  reconciliations back for queries at all. Keeping queries fast while a passage runs is the
  helper's job (query lane, indexing thread at nice +10).
- With a helper without lanes (`onnx`, the old exchange), the quiet wait stays but is capped:
  work that is ready waits at most `worker::QUIET_CAP` (10 s) from the tick that first held it
  back. Then one piece runs and the cap starts again.
- Tests: `indexing_progresses_under_a_query_every_second` (lanes, no longer ignored) and
  `without_lanes_a_query_every_second_defers_a_passage_at_most_the_cap`. The e2e scenario
  `index_query_1s` indexes 12 000 passages (11 955 accepted) on e5-small while one short search
  a second goes out. The daemon and helper are pinned to one CPU.

Measured, static musl binaries of this change, e5-small, one short `search` a second during the
whole indexing:

| Machine | Facts/s | Short search n / p50 / p95 / p99 / max (ms) |
|---|---|---|
| GitHub `ubuntu-24.04`, Intel Xeon 6975P-C, 4 vCPU; daemon and helper `taskset` to one vCPU, driver on the other three; steal 0 % | 20.5 (11 955 in 584 s) | 570 / 21.9 / 57.0 / 72.4 / 104 |
| BitLaunch `nibble-1024`: Intel Xeon Gold 6150 (Skylake-SP, AVX-512 without VNNI), 1 vCPU, KVM, 961 MiB, no swap, kernel 6.8.0-117; the driver on the same vCPU; steal 0 % (vmstat, 451 samples) | 9.5 (11 955 in 1 259 s) | 1 189 / 50.7 / **131.7** / 171 / 269 |

Before this change neither machine indexed anything under this load. For comparison, the 1 GB
truth run of E12a with one query every 4 s and the quiet wait: 7.6 facts/s, short p95 49.9 ms.

- On the 1 GB machine the short-search p95 misses the 75 ms target (and the max misses 150 ms):
  with no quiet wait, a search now always meets work. The GitHub figure (57 ms) does not stand
  in for the 1 GB machine.
- [inferred, not measured] The median doubles against a query alone (about 20 ms, section 9).
  The likely cause is the daemon's own work per fact rather than the helper's indexing thread:
  the worker writes each vector, syncs the matrix and runs `Edge::reconcile_similar` over the
  resident matrix at nice 0, while the passage runs at nice +10.
- The variant "lanes + quiet wait capped at 2 s" was not measured, and the lead dropped it (no
  quiet wait with lanes). [inferred] Under one search a second it would index about one fact
  every 2 to 3 s.

**The worker at the indexing priority (2026-11-26).** The worker thread now raises its own nice
value by `pipe::INDEX_NICE` as it starts, with the helper's `lower_this_thread` (a refusal is one
stderr line). A process and a thread inherit the nice value of the thread that creates them, and
the worker restarts the helper. So the supervisor runs every start on its own thread,
`garden-start`, made at the daemon's priority. That way a restarted helper's query lane and the
daemon's pipe threads keep the daemon's priority. Before this change, a restart from a lowered
worker would have started the whole helper at nice +10, and its indexing lane at +20, capped
at 19.

Before the change, the worker was checked for anything a search needs while it works:
- `matrix::Matrix`: `sync` reads the store before it takes the write lock and holds that lock
  only to drop and append rows. `rebuild` holds it only to swap the rows in.
- The supervisor's slot: held only to hand out the helper or change its state; a start runs
  outside it.
- The helper's lanes: the query lane has its own lock and does not wait for the passage lane;
  the daemon's writer and reader threads are shared.
- The profile lock: the request path takes it only after `resolve` and `seedbed_done`.
- SQLite: WAL mode, so a reading `search` or `pointers` never waits for the worker's write
  transactions.
- One hold remains. `Edge::reconcile_similar` runs its whole reconciliation, including the
  lexical and per-entity vector reads, inside one `BEGIN IMMEDIATE` unit of work. A request that
  writes (`propose`, a `search` that queues a miss) waits for it up to `busy_timeout`. With the
  worker lowered, that wait can stretch (priority inversion). It was left as it is: the unit
  keeps the reconciliation's reads and writes consistent, and splitting it is not a small change.

Measured on fresh BitLaunch `nibble-1024` machines (Intel Xeon Gold 6150, 1 vCPU, KVM,
961 MiB, no swap, kernel 6.8.0-117, steal 0 %). The scenario is `index_query_1s` with 9 000
passages (8 967 accepted), one short search a second, and no byte check on the paid machine (the
e2e job runs it). Runs in the order A, B, A', B'. B' had 4 500 passages, so it is not an exact
repeat of B.

| Run | Worker nice | Facts/s | Short search n | p50 | p95 | p99 | max (ms) |
|---|---|---|---|---|---|---|---|
| A: as in the first part of 10.1 | 0 | 10.3 | 825 | 43.2 | 106.7 | 129.4 | 211 |
| A': repeat | 0 | 10.5 | 815 | 43.5 | 102.5 | 134.1 | 170 |
| B: worker at +10 | 10 | 9.4 | 917 | 35.2 | 94.7 | 114.2 | 187 |
| B': worker at +10, 4 500 passages | 10 | 11.7 | 371 | 32.1 | 61.6 | 74.0 | 83 |

CPU share of the one vCPU during the load, A / B: helper indexing lane 0.56 / 0.51, worker
0.38 / 0.44, helper query lane 0.017 / 0.017, daemon request thread 0.019 / 0.019, measuring
client 0.013 / 0.013.

Per search (A' and B', `/proc/<tid>/schedstat` over 480 s and 300 s windows):

| Thread | A' CPU / run-queue wait (ms) | B' CPU / run-queue wait (ms) |
|---|---|---|
| helper query lane | 18.2 / 5.4 | 17.9 / 4.6 |
| daemon request thread | 18.6 / 6.8 | 13.5 / 2.5 |
| measuring client (Python) | 12.3 / 4.3 | 7.0 / 1.9 |
| daemon pipe reader and writer | 1.0 / 7.6 | 1.2 / 5.2 |

- A against A' differs by 4 ms in p95. With the worker lowered (B), p95 falls by 8 to 12 ms
  and p50 by 8 ms, and indexing loses about 10 % (9.4 against 10.3 to 10.5 facts/s). On
  9 000 passages the p95 is still above the 75 ms target. B' (shorter run, smaller store) is
  under it at 61.6 ms.
- What a search is made of: about 31 ms of its own CPU, the query's forward pass (18 ms) plus
  the daemon's lexical and dense search and RRF (13 to 19 ms). The rest is run-queue wait
  behind the two lowered threads, which still get their CFS share on the one vCPU. The
  measuring client costs another 7 to 12 ms of CPU per search on the same vCPU, which a real
  caller on the same machine would cost too.
- Open: the p95 on a 1 vCPU machine during a long indexing stays around 95 ms. To get under
  75 ms needs less CPU per search (the daemon's own 13 to 19 ms) or a stronger yield from
  indexing (nice 19 or `SCHED_IDLE` for the worker and the indexing lane, which section 9
  rejected for the lane because of starvation next to other load). That is the owner's choice.
