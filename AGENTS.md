# AGENTS.md — rules for coding agents in this repository

Read this before changing anything. `README.md` is for humans; this file is for you.

## What this is

`paseka` is the monorepo of an agent ecosystem: core (owner inbox, registry, config, MCP
facade, CLI), hive (cards and heads), garden (facts and retrieval), memory (forest), runtime adapters,
channels, glue to separate products and engine (own agent loop, models only through qb).
**The code is Rust**, optimised for size, RSS, CPU, IO and cold start, except the Python task hive
(`hive-py/`, ADR-0068), the dashboard's web client (`crates/api/src/web/`) and the scripts of `ci/`
and `deploy/`. Architecture: `docs/dev/architecture/adr/`, generated map:
`docs/dev/architecture/module-map.md`, plan: `ROADMAP.md`.

## Layout

The crates, their classes and the other trees: [`docs/dev/modules.md`](docs/dev/modules.md). The crate
graph, contracts and pins: the generated [`docs/dev/architecture/module-map.md`](docs/dev/architecture/module-map.md).
The ADRs by number: the generated [`docs/dev/architecture/adr/INDEX.md`](docs/dev/architecture/adr/INDEX.md).
It lists the ADRs in force, the archived ones (`archive/`, history whose rule the status line points to)
and the retired ones, whose file is gone; read a number that a comment cites there first.
Every crate and `hive-py/` has its own `AGENTS.md`; read it before changing that tree.

Documentation is split by reader. `docs/` holds only what a person installing paseka needs:
install and upgrade, CLI, dashboard, secrets, plugins, connectors, feedback, budgets, systemd
units, the example config and the owner's runbooks (backup and restore, moving to a fresh host,
IO classes, places import, the canary). Everything for development goes under `docs/dev/`: ADRs and
architecture, contracts, development, testing, modules, internal runbooks and specs.
Put a new document by the same rule; the README's documentation section links only to `docs/`.

GitHub Pages serves `docs/` of `main`, and `docs/stash/` there is by default the live `/secret` form
of every install since v0.1.0-alpha.5, whatever its release (ADR-0128): a merge changes it for all of
them at once. Never move it, and keep it working with every release since v0.1.0-alpha.9 (ADR-0173).

## Commands (all must pass before you push)

If `cargo` is not on `PATH`, use `$HOME/.cargo/bin/cargo`.

```sh
python3 -m ci.broad_check          # fmt, clippy -D warnings, tests (all features), cargo xtask check
cargo xtask gen-contracts          # after any change in contracts/
cargo xtask module-map             # after any change of crates, deps, contracts or pins
cargo build --release --locked -p paseka-core --target x86_64-unknown-linux-musl
cargo build --release --locked -p paseka-engine --target x86_64-unknown-linux-musl
cargo build --release --locked -p paseka-engine --features web --bin paseka-web --target x86_64-unknown-linux-musl
cargo build --release --locked -p paseka-channels --bin paseka-tg --target x86_64-unknown-linux-musl
cargo build --release --locked -p paseka-garden --bin paseka-garden --target x86_64-unknown-linux-musl
cargo build --release --locked -p paseka-hive-mcp --bin paseka-hive-mcp --target x86_64-unknown-linux-musl
cargo build --release --locked -p paseka-garden-embed --features onnx \
  --target x86_64-unknown-linux-gnu
cargo build --release --locked -p paseka-priv --target x86_64-unknown-linux-musl
cargo build --release --locked -p paseka-backup --target x86_64-unknown-linux-musl
cargo build --release --locked -p paseka-feedback --target x86_64-unknown-linux-musl
cargo build --release --locked -p paseka-intake --target x86_64-unknown-linux-musl
cargo build --release --locked -p paseka-garden-embed --features native \
  --target x86_64-unknown-linux-musl
cargo build --release --locked -p paseka-engine --features web-loopback-http --bin paseka-web \
  --target x86_64-unknown-linux-musl --target-dir target/web-loopback && ci/budgets.sh
```

CI also runs `cargo deny check`, the MSRV check (1.89, without `xtask`), the ADR gate, schema
compatibility against the base revision, the engine's contract test against qb's binary at
the pin with the vendored C4G compared byte for byte with qb's `docs/openapi-gateway.json` there
(job `qb-contract`, `ci/c4g_pin_check.py`, ADR-0038 section 6), the reproducible release with the install
script test (job `release`, ADR-0042 section 10), the garden's retrieval eval on the synthetic
gold set (job `garden-eval`, ADR-0045 section 5), its ONNX path on a tiny model written at
run time (job `garden-onnx`, ADR-0047 section 8) and its encoder engine path on a tiny checkpoint
converted at run time (job `garden-encoder`, ADR-0087 E6), the workspace on aarch64 (job
`aarch64`: clippy, `paseka-infer`'s tests with NEON, its MSRV check), the engine on the real
e5-small model on x86_64, Linux aarch64 and Apple M1 (workflow `encoder.yml`, path-filtered),
and, on demand and on each pull request into a release branch `release/*` only, mutation testing, fuzzing,
ASan, TSan, Miri and the garden's end-to-end scenarios (workflow `assurance.yml`, nightly Rust only
there; ADR-0087 E12a, `docs/dev/architecture/encoder/assurance.md`; ADR-0153, amendment of
2026-12-08). Two eval profiles without a model run in CI, both informational (ADR-0125, amendment
of 2026-12-11): `fast` in `ci.yml` (job `evals-fast`, artifact `evals-fast`) and `long` in
`assurance.yml` (job `evals-long`). The snapshot evals of ADR-0180 (jobs `evals-snapshot` and
`night-replay`: the paseka-evals workflows at `ci/paseka-evals.pin` on the snapshot set of
`ci/paseka-evals-snapshots.pin`, no model call) are informational too: in `ci.yml` when a change
touches `crates/garden`, `crates/memory` or a paseka-evals pin, in `assurance.yml` also weekly,
the only jobs of its schedule. Evals that call a model run only by hand, among them the
night's judge on a real Claude model (workflow `judge-eval.yml`, informational).
A pushed tag `v*` on `main` or a release branch runs workflow `release.yml`, which publishes the
GitHub release (ADR-0112) with its build provenance (ADR-0120), then installs it clean by the
README's command (job `installed`); besides the tag's push, only the workflows that make a tag
start it at that tag. A plain `v0.M.P` is the stable
release, a tag with `-` a pre-release of channel nightly (ADR-0153). Workflow `release-gate.yml`
(each push to `release/*`) installs the previous release clean and upgrades it to the branch's
build, `paseka doctor` passing after both (`ci/upgrade_run.py --from`, `--install-only`), then
tags the branch's head as its next candidate `-rc.N`; workflow
`channels.yml` (daily) checks that main's `deploy/bootstrap.sh` installs the release GitHub marks
latest. Workflows `nightly.yml` (the nightly tag of main's newest green commit), `cut.yml` (the
Thursday pull request of main into `release/0.M`) and `backport.yml` (label `backport`) automate
the rest of the cycle; `ci/release_cycle.py` derives their version numbers (ADR-0153, automation).
Job `systemd-units` also measures the IO classes with io delegated (`ci/io_classes_run.py`, ADR-0103).
Job `upgrade` installs the released v0.1.0-alpha.9 as its owner does and upgrades it in place
with this checkout (`ci/upgrade_run.py`, ADR-0173); a known compatibility bug is an entry of its
`EXPECTED_FAILURES`, never a removed check. Before that it runs the release's engine, hive tools
server, hive daemon, inbox and `paseka-tg` on fakes and fails when a detached owner turn's answer
takes 10 s or more to reach the owner (`ci/answer_latency.py`, ADR-0140).
Gitleaks scans the history of the commit under check, not the other branches.
A change under `.github/` also runs workflow `workflow-lint.yml`, the organization's reusable
zizmor (to code scanning, never failing) and actionlint (failing on an error; per-file ignores of
verified false positives in `.github/actionlint.yaml`); path-filtered, so not a required check.
Workflow `codeql.yml` runs CodeQL in advanced setup (the repository's default setup is off). It
analyses only the languages a change touches, so a change without Rust skips the Rust analysis.
Weekly and on demand it analyses every language. It is not a required check.
A pull request that changes only documentation (the allowlist of `ci/ci_selection.py`) runs
only `changes`, `gitleaks` and `architecture` of `ci.yml`, `identity` (workflow `identity.yml`, the
addresses of the commits) and the jobs by which `dependency-review.yml` and `codeql.yml` find that
they have nothing to check; the skipped jobs, `review` among them, report success.
A matrix job (`systemd-units`) runs on such a pull request with every step skipped, since a skipped
matrix posts none of its per-entry checks; `ci/matrix_if_lint.py` refuses a matrix job's skipping `if`.
A pull request into `release/*` whose merge keeps its head's tree, and whose head passed the same
workflow on a push to `main` or a manual run (the cut's pull request of `main`), skips `ci.yml`,
`workflow-lint.yml`, `identity.yml` and `codeql.yml` (`ci/checked_head.py`); a backport, a new
commit, runs them in full.
Release builds use fat LTO: one cargo build at a time on shared hosts, under `nice`.
The musl build compiles bundled SQLite and needs `x86_64-linux-musl-gcc` (package `musl-tools`).

## Hard rules

1. **A module talks to another module only through `paseka-contracts` and the wire.** Never add a
   dependency between module crates. A module may also link a library crate that lists it in its
   `users` (ADR-0072); a library depends on no workspace crate. `cargo xtask arch` fails on
   anything else.
2. **New crate, new or removed dependency, new pin or contract: write the ADR first**
   (`docs/dev/architecture/adr/NNNN-slug.md` with `Status:`, `Date:`, `Affects:` naming
   `crates/<dir>`, `dep:<name>`, `lock:<product>` or `contract:<id>`), then run
   `cargo xtask adr-index`. A number held for an ADR not yet written is a file with
   `Status: reserved` and no decision. An ADR that changes an older one adds an `Amended by:` line
   there. An ADR whose rule another document or the code holds moves to `archive/`, or leaves the
   tree with a row in `RETIRED.md`; its number is never given out again.
3. **Contracts change only in `contracts/`**: bump the version in `index.json`, add a
   `CHANGELOG.md` entry, add or adjust fixtures, regenerate. Breaking = major bump + ADR.
   Never edit `crates/contracts/src/generated/` or `crates/contracts/tests/fixtures.rs` by hand.
4. **Class-1 products (qb, later the gate) are not edited here**: only bump the pin in
   `ecosystem.lock` together with the vendored contract.
5. **Python is reached only over the wire** (UDS/HTTP + JSON per contract). No PyO3.
6. **Budgets are part of the contract** (ADR-0001). Do not raise a limit to make CI green.
   Banned crates (tokio, hyper, reqwest, openssl, chrono, pyo3, ...) stay banned unless an ADR
   with measurements lifts the ban.
7. **No secrets and nothing personal**: no tokens, chat ids, real account names, home paths or
   host names in code, tests or fixtures. Deployment specifics come from config.
8. Only `crates/runtime-adapters` may know about Hermes. No `#[path]`, no `include!`.
9. **Write English; Russian only in locales and Russian-input fixtures** (ADR-0155). Identifiers,
   enum values, database keys, manifest names, labels in code, comments, docs, ADRs, test names,
   commit messages and pull request titles are English, even when the owner or the card writes
   in Russian. A string the owner sees gets an English key and its Russian in a locale file
   (`crates/api/src/web/i18n.js`, a `_ru`/`"ru"` key of a plugin's manifest or view); Russian
   test input goes in a fixture or a test string; the owner's exact words go on a `> ` quote line
   with an English translation. `cargo xtask lang` fails on Cyrillic outside
   `xtask/lang-allowlist.txt`; never add a `debt` entry or raise its budget, and lower the budget
   of a file you clean.

## Reference implementation: port Hermes, do not invent (owner directive, 2026-11-17)

The behaviour of the secretary agent already exists and works in Hermes Agent
(NousResearch/hermes-agent, MIT, pinned version plus the owner's local patches). `paseka` ports it
to Rust; it does not design its own.

1. **Hermes is the reference.** A card that implements agent behaviour (tool loop, tools,
   sessions, compaction, system prompt, skills, MCP, web, guards, steer/interrupt/model switch,
   the session API behind C6) ports the behaviour and algorithms of the Hermes modules named for
   it in the port map: same defaults, thresholds, ordering, tool names and argument shapes,
   error texts the model sees, edge cases. Read the Hermes code first, then write the Rust.
2. **Only what the owner's assistant really uses.** The port map lists the Hermes modules in
   live use and an explicit "not ported" list (other messengers, unused toolsets and providers,
   RL/batch runners, setup wizards, unused plugins, ...). Port only from the map; do not pull in
   anything else.
3. **Our changes on top of Hermes are listed in the map** (models only through the qb gateway,
   Rust budgets, invasive steer / emergency cancel, fixes of known Hermes failures), each tied to
   the Hermes module it modifies. Everything else behaves as in Hermes.
4. **Deviations are deliberate and recorded.** Any other difference from Hermes needs an ADR
   (`Affects:` the crate) that names the Hermes module and says why. Inventing an own design
   where Hermes has one is not allowed.
5. **Attribution.** Hermes is MIT (Copyright (c) 2025 Nous Research); its notice is in
   `THIRD_PARTY_NOTICES.md` under the neutral id `ref-agent`. A ported Rust file starts with
   `// Port: THIRD_PARTY_NOTICES.md#ref-agent`, and the file is added to the "Ported modules"
   table there with the upstream paths it ports. Never put the product name or an upstream path
   that contains it into `.rs` files outside `crates/runtime-adapters`.
6. **Hard rule 8 still holds.** It is about code: no dependency on, call to, or naming of Hermes
   outside `crates/runtime-adapters` (`cargo xtask arch` enforces it). Porting behaviour into other
   crates under this section does not break it.

The port map lives with the planning notes of the deployment (outside this repository); the
sprint brief gives its location. If a card has no map entry for the behaviour it needs, ask the
PO instead of inventing one.

## Conventions

- Rust edition 2024, MSRV 1.89; `unsafe` denied; errors are values (no `unwrap()` outside tests).
- Synchronous code; daemons sleep until I/O or the nearest deadline (0 wake-ups when idle).
- Compatibility baseline: v0.1.0-alpha.9 (ADR-0173). What it writes (stores, journals, config,
  plugin schemas, the hive's database, the model asset, qb's config, bootstrap's records) keeps
  working, rerunning the install command upgrades it in place, and a later format change
  comes with a migration from the alpha.9 shape. Shims for installs before alpha.9 may be cut.
- Docs, code and commits in English (hard rule 9). Commits in imperative mood; one logical change; green CI before merge.
