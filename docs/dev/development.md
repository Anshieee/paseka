# Development

## Requirements

- Rust stable with `rustfmt` and `clippy` (MSRV 1.89), target `x86_64-unknown-linux-musl` for
  release binaries.
- `cargo-nextest` (`cargo install --locked cargo-nextest`), with which `ci/broad_check.py` runs the
  tests.
- Python 3.9+ only to run `ci/broad_check.py` (standard library); CPython 3.12 for `hive-py/`.

## Quick start

```sh
cargo build --workspace
cargo test --workspace
python3 -m ci.light_check     # before a push: fmt and changed lockfiles, compiles nothing
python3 -m ci.broad_check     # optional, CI runs it: fmt, clippy, tests, architecture and contract checks
cargo run -p paseka-core --bin paseka -- contracts
```

Release build and budgets: `ci/budgets.sh` holds the release builds to their limits; its header names
each binary, its limits and the path it is read from. Every build it needs is in the jobs `budgets-1`
and `budgets-2` of [`ci.yml`](../../.github/workflows/ci.yml); `PASEKA_BUDGETS_ONLY` runs only the
sections it names. What to run before a push: [AGENTS.md, Commands](../../AGENTS.md#commands).

## Tooling

`cargo xtask <command>`:

- `arch` — crate-graph boundaries and source rules;
- `gen-contracts [--check]` — generate Rust types from `contracts/`;
- `contracts [--base REV]` — validate schemas and fixtures, compatibility against `REV`;
- `module-map [--check]` — regenerate the module map;
- `adr [--base REV]` — ADR format and "architecture changes need an ADR";
- `adr-index` — regenerate `docs/dev/architecture/adr/INDEX.md`, which `adr` checks;
- `units` — every user service of `deploy/systemd/` sets a class slice;
- `personal` — no path fragment of the owner's host under `deploy/`;
- `names` — no old name of the core outside its allowlist;
- `lang [--base REV]` — no Cyrillic outside the locales and `xtask/lang-allowlist.txt`;
- `routes` — every route alias of the code and the templates is a route of the gateway template;
- `check` — all of the above in check mode.

## Python hive (`hive-py/`)

The task hive that runs today (cards, heads, gate, schedules and series, delivery of results) is
Python in [`hive-py/`](../../hive-py/) until the Rust hive of step P6 replaces it
([ADR-0068](architecture/adr/0068-python-hive-in-hive-py.md)): the package `hive/`, its CLI and
scripts `scripts/hive*.py`, the tests `tests/hive/`, the neutral text samples `texts/*.sample` and
`config.example.toml`. Every hive process reads its config from `--config` or `HIVE_CONFIG` and fails
without one; the deployment's own config and texts live outside the repository.

```sh
HIVE_CONFIG=/path/to/config.toml python3 hive-py/scripts/hive.py list
```

[`hive-py/AGENTS.md`](../../hive-py/AGENTS.md) gives the local test command, the same as the CI job `hive-py`.
