# Contributing to paseka

Thanks for helping. The organization-wide guide is
[pasekahq/.github CONTRIBUTING](https://github.com/pasekahq/.github/blob/main/CONTRIBUTING.md);
this file adds what is specific to `paseka`. Coding agents (and humans) also follow
[AGENTS.md](AGENTS.md): module boundaries, ADR-first for new crates, dependencies, pins and
contracts, budgets.

## Before you start
- Bugs and feature ideas: open an issue first. Code starts once a maintainer has labelled the issue
  `accepted`; only a typo, a docs fix or a small bug fix with a test needs no issue.
- New crates, dependencies, pins or contract changes need an ADR in `docs/dev/architecture/adr/`
  before code (`cargo xtask adr` enforces it).
- Security issues: never in public issues, see the
  [security policy](https://github.com/pasekahq/.github/blob/main/SECURITY.md).

## Checks
```sh
cargo install --locked cargo-nextest   # once: broad_check runs the tests with it
python3 -m ci.broad_check     # fmt, clippy -D warnings, tests, cargo xtask check
cargo deny check advisories bans licenses sources
```
Running the tests locally, the fixtures and fakes, and the optional live tests: [docs/dev/testing.md](docs/dev/testing.md).
CI also runs gitleaks, MSRV, budgets, contract and kill tests, and refuses a commit whose address is
at localhost or a machine's host name (`identity`). `main` is protected: every change lands through
a pull request with green CI.
Link the issue in the PR description with `Fixes #N` so it closes on merge.

## License
`paseka` is licensed under [AGPL-3.0-only](LICENSE). Contributions are accepted under this license; there is no CLA and no sign-off is required.
