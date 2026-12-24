# Testing

How to run the tests of `paseka` on your own machine, what CI runs, where the fixtures and
fakes live and how to update them. Everything here runs on a plain Linux checkout: no test
needs the owner's hosts, accounts, tokens or data. A test that needs something outside the
repository (a pinned qb binary, a real model) is `#[ignore]`d or skips itself, and is listed
under [Optional tests](#optional-tests-outside-the-repository).

## Quick start

Toolchain: stable Rust (CI uses `dtolnay/rust-toolchain` with `stable`); the MSRV is the
`rust-version` of the workspace `Cargo.toml` (1.89, checked in CI without `xtask`). There is no
`rust-toolchain` file. Linux only: the daemons use Unix sockets, `SO_PEERCRED` and Landlock.

```sh
# The one check to run before a push; it compiles nothing: fmt and, for each changed lockfile,
# `cargo metadata --locked`
python3 -m ci.light_check

# Everything at once, optional since CI runs it: fmt, clippy -D warnings, all tests, xtask check
python3 -m ci.broad_check
PASEKA_CHECK_JOBS=4 python3 -m ci.broad_check some_test_name   # extra args go to cargo nextest run

# All tests as CI job `test` runs them: cargo-nextest with profile `ci` of .config/nextest.toml,
# then the doctests, which nextest does not run
cargo nextest run --workspace --all-features --locked --profile ci
cargo test --doc --workspace --all-features --locked

# One crate, one test file of it, or the tests whose name contains a filter
cargo nextest run --locked --all-features -p paseka-memory
cargo nextest run --locked --all-features -p paseka-channels --test render_golden
cargo nextest run --locked --all-features -p paseka-garden --test worker restarts_the_helper

# Contracts: metaschema, fixtures, CHANGELOG, generated code
cargo xtask contracts
```

CI runs the tests with [cargo-nextest](https://nexte.st) (`cargo install --locked
cargo-nextest`; CI pins 0.9.152), and so does `ci.broad_check`. `cargo test` with the same
arguments runs the same tests, but nextest differs in ways a test can notice:

- Every test runs in a process of its own, so a process-wide lock (a `static Mutex`) in a test
  file serializes nothing. Tests that must not overlap get a test group in
  `.config/nextest.toml`, as the qb cases of `crates/engine/tests/qb_contract.rs` do.
- A test that leaves a child process holding its stdout or stderr after it ends is reported
  `LEAK`: kill and wait for every child it starts, grandchildren of a helper script included.
- Profile `ci` retries nothing and stops at no failure; it names a test still running after
  30 s as `SLOW` and ends one after 5 minutes. A plain `cargo nextest run` uses the default
  profile. Pass `--no-capture` to see a test's output as it runs.

`crates/hive-mcp/tests/real_hive.rs` runs the real hive CLI with the `python3` on `PATH`
(3.11 or later); its cron part needs `cronsim` from `hive-py/requirements.lock` and is skipped
with a note when it is missing (it fails instead when `CI` is set).

The Python task hive has its own suite (CPython 3.12, as in CI):

```sh
python3.12 -m venv /tmp/hive-venv
/tmp/hive-venv/bin/pip install --require-hashes --no-deps -r hive-py/requirements.lock
/tmp/hive-venv/bin/pip install --require-hashes --no-deps -r hive-py/requirements-test.lock
/tmp/hive-venv/bin/python -m pytest hive-py/tests -q -p no:cacheprovider
```

CI runs it in a network namespace with only loopback up, so it needs no network either.

The release builds, budgets and systemd start tests need
`musl-tools`, `strace`, a user manager and minutes of fat-LTO linking; you rarely need them
locally, CI runs them on every pull request.

## What CI runs

| Workflow | When | Jobs |
|---|---|---|
| `ci.yml` | every push to `main`, every pull request and on demand | `fmt`, `clippy`, `test` (`cargo nextest run --workspace --all-features --profile ci`, then the doctests with `cargo test --doc`; including `crates/contracts/tests/fixtures.rs` and the xtask unit tests), `aarch64`, `msrv`, `deny`, `gitleaks`, `architecture` (`cargo xtask arch`, `module-map --check`, `adr`, `personal`, `names`, `routes`, `lang`, shellcheck, `ci/matrix_if_lint.py`, `ci/paseka_evals_pin_check.py`, `ci/rollback_run.py`, `ci/release_assets_run.py`, the reconcile evals without a model), `hive-py`, `contracts`, `budgets` (passes when its two parallel parts `budgets-1` and `budgets-2` pass, each building and measuring some of the sections of `ci/budgets.sh`), `garden-eval`, `evals-fast` (informational: the eval profile `fast` of the paseka-evals runner at `ci/paseka-evals.pin`, `garden-eval --embedder none` at k 3 and k 10 on its 188 synthetic questions in ru and en plus `turn-tokens` on `crates/engine/tests/fixtures/turn-context/`, as the artifact `evals-fast` and a notice; the binaries come from `evals-fast-bin`; it also runs `ci.test_release_metrics` with that runner), `evals-snapshot` and `night-replay` (informational, only when a pull request or a push touches `crates/garden`, `crates/memory` or a paseka-evals pin, `evals` of `ci/ci_selection.py`: the reusable workflows of paseka-evals at `ci/paseka-evals.pin` on the snapshot set of `ci/paseka-evals-snapshots.pin` with the binaries of `evals-snapshot-bin`; the S3 rerun as the artifact `metrics-evals-snapshot` and a notice, the night replay as the artifact `metrics-night-replay` or a `model-stage needed` notice), `garden-onnx`, `garden-encoder`, `release` (`ci/release.sh`, `ci/install_run.py`, `ci/bootstrap_run.py account`, `ci/night_run.py`), `qb-contract`, `systemd-units` (connector runs, units, backup, IO classes), `kill-reduced` (`ci/deliver_kill.py`: no event of the inbox lost or doubled over 300 events and 30 process kills, ADR-0037 section 6), `kill-full` (the same over 10,000 events and 300 kills, on demand and when `kill-scope` finds that a pull request changes `ci/deliver_kill.py`), `upgrade` (`ci/answer_latency.py`: the time from a detached owner turn's end to the Bot API's receipt of the secretary's answer through the release's engine, hive tools server, hive daemon, inbox and `paseka-tg`, failing at 10 s, ADR-0140; `ci/upgrade_run.py`: an install of the released v0.1.0-alpha.9 upgraded in place, ADR-0173) |
| `encoder.yml` | path-filtered pushes and pull requests | the encoder on the real e5-small model, downloaded at a pinned revision |
| `assurance.yml` | on demand, on each pull request into `release/*` and weekly (the schedule runs only the snapshot evals); never required | mutation testing (`mutants-infer` and `mutants-garden`, whose missed mutants run again with stronger tests, `mutants-neon`, and `mutants-small`: all of `paseka-stash`, `paseka-priv`, `paseka-intake`, `paseka-feedback` and `paseka-backup`, each mutant with its crate's whole suite, where only a test that fails twice catches it; one artifact `mutants-summary-<part>` per part of `mutants-survivors`, where a missed mutant is explained only by an entry of its crate's `mutants-equivalent.toml`, format in `ci/mutants_summary.py`; the input `mutants_crates` = `small` limits a run by hand to `mutants-small` and its parts), fuzzing (a finding opens an issue labelled `fuzz` with its minimised input, `ci/fuzz_finding.py`), sanitizers, Miri, the garden's end-to-end scenarios, `evals-snapshot` and `night-replay` (as in `ci.yml`), `evals-long` (informational: the eval profile `long`, `garden-eval` with the real e5-small helper at k 3 and k 10 on MIRACL ru at 10^4 and 10^5 records and the synthetic corpus at 10^5 records, as the artifact `evals-long` and a notice) |
| `judge-eval.yml` | on demand only; never required | the night's judge on a real Claude model; skipped without a Claude credential secret |
| `release.yml` | a pushed tag `v*` on `main` or a branch `release/*`; `nightly.yml` starts it at the tag it makes | the GitHub release (its description opens with the git-cliff changelog since the previous tag, `.github/cliff.toml`), then its keyless sigstore build provenance (ADR-0120), then `metrics` (`ci/release_metrics.py`: the eval metrics table against the previous release appended to the notes, from the `evals-fast` artifact of the newest successful `ci.yml` run of the tagged commit or an ancestor, and the asset `paseka-evals-release-metrics.json`, plus the asset `paseka-metrics.jsonl` of the records of the newest `metrics-evals-snapshot` and `metrics-night-replay` artifacts of the commit or an ancestor, ADR-0180), and `installed` (a clean install of the published release by the README's command) |
| `nightly.yml` | every night | tags main's newest commit with a green `ci.yml` as `v0.M.P-nightly.YYYYMMDD` |
| `cut.yml` | Thursdays | the pull request of `main` into `release/0.M` |
| `release-gate.yml` | every push to `release/*`, on demand, pull requests that change it | the previous release installed clean and upgraded to the branch's build; on a push, the next candidate tag `-rc.N` |
| `backport.yml` | a pull request merged into `main` with the label `backport` | its pull request into the release branch |
| `channels.yml` | daily, changes of `deploy/bootstrap.sh` | `bootstrap.sh` names the right release for each channel |
| `canary.yml` | on demand, pull requests that change the canary | two red nights of `deploy/canary/` (a doctor that fails, an install that fails) and a green one on a disposable install |
| `hardening.yml` | weekly, changes of `deploy/ansible/` | the hardening playbook on each supported distribution, x86_64 and aarch64 |
| `hive-mutants.yml` | weekly, on demand, pull requests that change the run or the hive's test lock; never required | mutation testing of `hive-py/hive/` with mutmut in shards (`ci/hive_mutants.py`, ADR-0197), then one summary of the missed mutants, where only an entry of `hive-py/mutants-equivalent.toml` explains one; a run by hand can name modules and single functions (`modules`), a pull request runs one small module |
| `engine-mutants.yml` | weekly on Saturday, on demand, pull requests into `main` that change it; never required | mutation testing of `paseka-engine`, too large for `assurance.yml`, each mutant with the crate's whole suite, where only a test that fails twice catches it: the week's share of its shards, so that every shard has its turn in a fixed number of weeks (the counts are in the file's `env`); the artifact `engine-mutants-summary` has the summary with the shards it covers; a run by hand can name its shards (`shards`), a pull request runs one from the middle of the crate |
| `identity.yml` | every pull request and push to `main` | no commit address at localhost or a machine's host name |
| `codeql.yml` | pull requests, pushes to `main`, weekly | CodeQL on the languages a change touches, weekly on all |
| `workflow-lint.yml` | changes under `.github/` | zizmor and actionlint |
| `dependency-review.yml` | pull requests into `main` | dependency review of a pull request that changes a manifest, a lockfile or a workflow |
| `scorecard.yml` | pushes to `main`, weekly | OpenSSF scorecard |
| `gen.yml` | pushes to `pipeline/**` that change `contracts/` or the ADRs, on demand | commits the generated code and indexes to the branch (see [contract fixtures](#contract-fixtures-contractsfixtures)) |
| `cache-prune.yml` | after `ci.yml` on `main`, daily | deletes old Actions caches |

Every CI fake is synthetic and on loopback or a Unix socket in a temporary directory. The only
steps with network are package and toolchain installs, the pinned downloads (qb at the pin,
gitleaks, ONNX Runtime, OpenSSH for `hardening.yml`, the Hugging Face models of `encoder.yml`,
`assurance.yml` and `release.yml`, the snapshot set and the e5-small release asset of the snapshot
evals, the earlier releases that `upgrade`, `release-gate.yml`, `canary.yml` and `assurance.yml`
use), the calls of GitHub's own API and `judge-eval.yml`.

## Fixtures and fakes

### Contract fixtures: `contracts/fixtures/`

| Path | Read by | Notes |
|---|---|---|
| `c*/valid/`, `c*/invalid/` | `cargo xtask contracts` (every file of the directory, by glob: valid accepted, invalid refused by the full schema); `crates/contracts/tests/fixtures.rs` (generated by `cargo xtask gen-contracts`, every valid file round-trips through its generated type) | Name: `<Def>.<case>.json` (or `.toml` for C9), where `<Def>` is the `$defs` name. Each directory must hold at least one file. Some crates also drive their clients with them by name: `crates/core/tests/c6_client.rs` (C6), `crates/engine/tests/gateway.rs` (C4G), `crates/garden/tests/api.rs` (C7). |
| `c1/golden/` | `crates/core/tests/common/mod.rs` (`golden()`), used by `inbox.rs`, `serve.rs`, `shadow.rs` | Canonical JSON, digests, HMACs and `events.sqlite3` rows pinned to the Python inbox. Regenerated with the snippet in `c1/golden/README.md`. |
| `README.md` | humans | The public test HMAC key of the C1 fixtures. |

To add or change a contract fixture:

1. Change the schema only in `contracts/` (hard rule 3 of `AGENTS.md`): bump the version in
   `contracts/index.json`, add a `contracts/CHANGELOG.md` entry; a breaking change is a major
   bump and an ADR.
2. Add `contracts/fixtures/<cN>/valid/<Def>.<case>.json` or `.../invalid/...`. Synthetic values
   only.
3. Commit only `contracts/` and push it to a `pipeline/**` branch. Workflow `gen.yml` runs
   `cargo xtask gen-contracts` (`crates/contracts/src/generated/`,
   `crates/contracts/tests/fixtures.rs`; never edit those by hand), `cargo xtask module-map` and
   `cargo xtask adr-index` there, and pushes any change to the same branch as the commit "gen:
   regenerate from contracts" (manual runs take the branch as input `ref`) with the token of the
   org's GitHub App paseka-bot, so that push starts CI, where `cargo xtask contracts` (generated-code drift
   included) and `cargo xtask module-map --check` prove the result. Before your next push, run
   `git fetch origin && git merge --ff-only origin/<branch>`.

### Fixtures of the crates

| Path | Read by | How it is made |
|---|---|---|
| `crates/channels/tests/fixtures/ingress/` | `ingress.rs`, each file by name | Hand-written synthetic Bot API updates. |
| `crates/channels/tests/fixtures/render/` | `render_golden.rs`, the whole directory (`NAME.md` with `NAME.out`, `cases.txt`, `splits.txt`; at least 15 pairs) | Outputs of the reference agent's renderer, see the README there. |
| `crates/core/tests/fixtures/model_text.json` | `model_text.rs` | Printed under CPython for synthetic rows; the reaction sentence then edited to name `react_to_message` (ADR-0036 section 4). |
| `crates/engine/tests/fixtures/prompt/` | `prompt.rs` (copies `brain/` and `repo/` into a scratch root, compares `golden.txt` and `skills-index.txt`) | Hand-maintained golden; `<ROOT>` stands for the scratch root. |
| `crates/engine/tests/fixtures/skills/` | `skills.rs`, the whole tree copied into a scratch root | Synthetic skills. |
| `crates/engine/tests/fixtures/judge-prompt.txt` | `night.rs` | Hand-maintained golden of the judge's prompt. |
| `crates/engine/tests/fixtures/fts5-query.json` | `journal.rs` and the unit tests of `crates/memory/src/archive/query.rs`, the two ports of the reference's FTS5 query sanitizer | Hand-maintained (query, sanitized) pairs and one over-long query. |
| `crates/engine/tests/fixtures/turn-context/` | `turn_tokens.rs`, the whole directory; `turn-tokens --inputs` | Hand-written synthetic settings, host, brain files and inputs in Russian and English. |
| `crates/garden/tests/fixtures/garden-corpus/`, `gold-synthetic.jsonl` | `eval_synthetic.rs`, `garden_eval.rs`, job `garden-eval` | Fictional corpus and gold set. |
| `crates/garden/tests/fixtures/places-*.md` | `places_search.rs`, `places_recheck.rs` (`include_str!`), `places_cli.rs` | Synthetic place notes. |
| `crates/garden/tests/fixtures/reconcile-eval/` | `reconcile_eval.rs`; `ci/judge_eval.py` | Written by `python3 -I ci/reconcile_eval/gen.py`; job `architecture` runs it with `--check`. |
| `hive-py/tests/hive/golden_c1_packets.json`, `alpha9_store.json`, `alpha9_config.toml` | the hive's tests | The packets recorded with the real owner-inbox library; the schema and a few cards of a store v0.1.0-alpha.9 wrote, and the keys of that release's config template, which every later release opens and loads (ADR-0068 section 5, ADR-0173). |

Models are never committed: the ONNX model, the tiny BERT checkpoint and their tokenizers are
written at run time (`ci/garden_onnx.py`, `ci/garden_encoder.py`,
`crates/garden/tests/tiny_bert/mod.rs`); the real ones are downloaded at pinned revisions in CI.

### Fakes and test support

| Path | What | Used by |
|---|---|---|
| `crates/channels/tests/support/` | Fake Bot API on `127.0.0.1:0`, fake C6 engine and fake C4G gateway on Unix sockets, fake clock, scratch directories, the real engine and `paseka-tg` on the fakes (`stack.rs`) | the `paseka-channels` tests, each naming the modules it uses in a `mod support { ... }` block |
| `crates/core/tests/common/` | Owner-only scratch roots, packet signing, the C1 golden paths, `paseka-inbox serve` as a child, HTTP framing of fake daemons | the `paseka-core` tests |
| `crates/engine/tests/fake_gateway/` | Scripted C4G gateway (the model) on a Unix socket | most engine tests |
| `crates/engine/tests/fake_exa/`, `fake_mcp/` | Scripted web search API and MCP server on loopback | `web.rs`, `mcp.rs`, `serve.rs`, `budget.rs`, `e2e.rs`, `cli.rs`, `detach.rs`, `plugins.rs`, `core_prompts.rs` |
| `crates/engine/tests/c6_wire/` | `paseka-engine serve` from the built binary, raw C6 calls | the engine's wire tests |
| `crates/engine/tests/turn_inputs/` | The builders of the turn-context counter's inputs: copies of `fixtures/turn-context/` and input files written into one | `turn_tokens.rs` |
| `crates/engine/tests/qb_contract.rs` | A fake model vendor on `127.0.0.1:443` behind the real qb | job `qb-contract` only (ignored by default) |
| `crates/garden/tests/{support,bed,helper_bin,scripted,tiny_bert}/` | Fake clock, scratch directory and fact builders (`support`), in-process garden for the places importer, the built embedder helper, a scripted sh helper, a tiny BERT checkpoint | the garden's tests |
| `crates/memory/tests/fake_engine/` | Fake engine serving C6 `raw_sessions` | `serve.rs` |
| `crates/memory/tests/support/` | Byte helpers (`codec.rs`), the archive scratch directory (`scratch.rs`), and the daemon's scratch directory and guard (`daemon.rs`) | `import.rs`, `serve.rs`, `archive.rs`; `archive.rs`, `forest.rs`; `import.rs`, `serve.rs` |
| `crates/hive-mcp/tests/common/` | `paseka-hive-mcp serve` on a synthetic config, raw HTTP client | the hive-mcp tests |
| `crates/hive-mcp/src/bin/fake_hive.rs` | `paseka-hive-mcp-fake-hive`, a stand-in for the hive CLI that logs its argv | the hive-mcp tests (`tests/common/`), `ci/units_run.py` (`ci/hive_mcp_budget.py` writes a stdlib fake of its own) |
| `crates/runtime-adapters/tests/common/` | Scratch socket directory, JSON answer framing | the tests of the C6 client |
| `crates/connector-test` | `paseka-connector-test`, a C11 stdio connector over a synthetic source | its `tests/stdio.rs`; `ci/connectors_run.py`, `ci/connectors_budget.py`, `ci/connectors_e2e.py`, `ci/units_run.py`, the release and install tests |
| `crates/connector-custom/src/bin/synthetic.rs` | `paseka-connector-mcp-synthetic`, a synthetic MCP server that logs its calls and can annotate its tools from a file, and with `--cli` a JSON-printing program | `tests/custom.rs`, `crates/core/tests/connectors.rs`, `ci/connectors_run.py` |
| `hive-py/tests/hive/fake_*.py`, `fake_inbox_library/` | Fake owner-inbox library and C1 daemon, delivery adapter, `paseka-tg notify`, watchdog source, qb gateway, heads | the hive's tests (see `hive-py/AGENTS.md`) |
| `ci/*.py` | Stdlib drivers with their own fakes: C1/C6/C4G sockets (`ci/status_run.py`), a loopback Bot API and `systemctl` (`ci/doctor_run.py`), a gateway stream (`ci/engine_idle.py`), C1 for the garden (`ci/garden_run.py`), an engine for the archive (`ci/memory_run.py`), a GitHub API (`ci/bootstrap_run.py`), a model vendor and a Bot API that answers turns (`ci/upgrade_run.py`) | the CI jobs named in `AGENTS.md` |

## Turn-context tokens

`turn-tokens`, a dev binary of `paseka-engine` behind its feature `turn-tokens` and never in a
release, measures without a model how many tokens the first request of an owner turn sends: for
each fixed synthetic input it builds the request through the engine's own assembly
(`paseka_engine::turn_tokens`, `Agent::request`) and counts it with `request_tokens_rough`
(ADR-0168). Two runs on one commit print the same bytes.

```sh
cargo run -p paseka-engine --features turn-tokens --bin turn-tokens -- \
  --inputs crates/engine/tests/fixtures/turn-context --out turn-tokens.json
```

The inputs directory holds `paseka.toml` (the settings), `host.txt` (the host the prompt names:
the lines `system: <kernel>`, `home: <directory>` and `cwd: <directory>`), `SOUL.md`, `MEMORY.md`
and `USER.md` (the brain) and one `<id>.json` per input with exactly `message`, `history` (C4G
messages) and `memory` (the C7 facts the garden recalls for the message). The brain and the tools
come from `paseka_engine::owner_turn`, the composition `paseka-engine run` uses, under that
`paseka.toml` with no setting variable but the paths of the brain files; the committed one names a
garden and no archive, MCP server or web helper. The system prompt is built on that host in UTC
at a fixed time, and the turn records no reactions. Not counted: the goals block of a turn with a
plugins socket and the background block of a turn with detached work. The report is one JSON
line:

```json
{"kind": "turn-context-tokens", "version": 1, "estimator": "request_tokens_rough", "inputs": [{"id": "short-en", "tokens": 0, "parts": {"system": 0, "tools": 0, "memory": 0, "history": 0, "message": 0}}]}
```

The parts add up to `tokens`. `system` includes MEMORY.md and USER.md; `memory` is the recalled
facts block of the turn context that follows the owner's message, 0 for an input without facts;
`history` is 0 for an input without history; `message` is the owner's message as the journal
keeps it. A missing directory, a directory without inputs or a malformed file exits 1 with one
stderr line and writes no report. Tests: `crates/engine/tests/turn_tokens.rs`.

## Optional tests outside the repository

These are `#[ignore]`d or skip themselves when their variables are unset. Run an ignored one
with `cargo test ... -- --ignored` or `cargo nextest run ... --run-ignored only`; a plain
`cargo nextest run` or `cargo test` never needs them.

| Test | Needs | Variables | CI |
|---|---|---|---|
| `crates/engine/tests/qb_contract.rs` | the qb binary at the pin of `ecosystem.lock`; loopback port 443 (`sysctl net.ipv4.ip_unprivileged_port_start=443`) | `PASEKA_QB_BIN` | `qb-contract`, `--ignored --test-threads=1` |
| `crates/garden/tests/onnx_tiny.rs` | the tiny ONNX model of `ci/garden_onnx.py model DIR`, ONNX Runtime | `PASEKA_GARDEN_TINY_MODEL_DIR`, `PASEKA_GARDEN_ORT_LIB` | `garden-onnx` |
| `crates/garden/tests/reconcile_eval.rs` (e5 part) | the e5-small weight file | `PASEKA_GARDEN_EVAL_MODEL` | `encoder.yml` |
| `crates/garden/tests/tokenizer_golden.rs` | bge-m3's `tokenizer.json` | `PASEKA_GARDEN_MODEL_DIR` | manual |
| `crates/garden-embed/tests/embed_backends.rs` | one e5 model in both forms, ONNX Runtime | `PASEKA_GARDEN_ENGINE_DIR`, `PASEKA_GARDEN_ONNX_DIR`, `PASEKA_GARDEN_ORT_LIB` | manual |
| `crates/infer/tests/golden.rs`, `golden_int8.rs` | PyTorch golden dumps and a checkpoint (`ci/encoder_golden.py`), for `golden_int8.rs` the converted weight file | `PASEKA_INFER_GOLDEN_DIR`, `PASEKA_INFER_MODEL_DIR` (`golden.rs`), `PASEKA_INFER_INT8_FILE` (`golden_int8.rs`), optional `PASEKA_INFER_GOLDEN_CASES`, `PASEKA_INFER_SIM_DIR`, `PASEKA_INFER_SIM_LINEAR_DIR` | `encoder.yml` |
| `crates/infer/tests/tokenizer_parity.rs` | a real `tokenizer.json` and its parity cases | `PASEKA_INFER_TOKENIZER_FILE`, `PASEKA_INFER_TOKENIZER_CASES`, optional `PASEKA_INFER_FUZZ_ROUNDS` | `encoder.yml` |
| long `paseka-infer` kernel tests (`src/ops.rs`, `src/kernels/fuzz.rs`) | time; run at opt-level 3 | none | `assurance.yml` |
| `ci/judge_eval.py` (without `--self-test`) | a model: the qb gateway, an OpenAI-compatible endpoint or the Claude Code CLI | see the script's help | `judge-eval.yml` |

The many other `PASEKA_*` variables in the tests (`PASEKA_CONFIG`, `PASEKA_ENGINE_*`,
`PASEKA_QB_SOCKET`, ...) are set by the tests themselves for the child processes they start,
pointing into their scratch directories; you do not set them.

## What you never need

- The owner's hosts, accounts or services: no test reaches a production machine, a real
  Telegram bot, a real qb gateway or a model vendor. Telegram, qb, the engine, the inbox, the
  archive, MCP servers and web search are all faked on loopback or Unix sockets.
- Real tokens, chat ids or keys. Hard rule 7 of `AGENTS.md` forbids them in code, tests and
  fixtures; the C1 HMAC key in `contracts/fixtures/README.md` is a public test key, and the
  bot tokens in the tests are made up.
- The owner's `paseka.toml`, `SOUL.md`, memory or data: the tests write a synthetic config into
  a temporary directory and point `PASEKA_CONFIG` at it.

## TODO

Larger cleanups left for later, too big for a small change:

- `crates/engine/tests`: `archive.rs` and `night.rs` each build their own fake garden (C7) and
  archive (C10) daemons on top of `fake_gateway`, with different state and answers; a shared
  fake beside `fake_gateway`, `fake_exa`, `fake_mcp` and `c6_wire` would need a common shape
  first.
