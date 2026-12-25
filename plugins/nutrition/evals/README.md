# Evals of the nutrition plugin (ADR-0125 section 6.10)

Each directory is one scenario `plugin.nutrition.<name>` with its `scenario.toml` in the format
of ADR-0125 section 4 and its fictional gold. Every scenario of the 6.10 table is present except
the prompt edit: the plugin's texts are `text_long` settings (ADR-0177 section 1).

- `run.py` is not shipped here: this repository holds Python only in `ci/`, `deploy/` and
  `hive-py/` (AGENTS.md), so the runner `paseka-evals` supplies the scenario code when it runs a package.
- The mechanical assertions that need no model already run in CI as Rust tests:
  `.contract` and `.toggle` in `crates/core/tests/plugins.rs` (the host with the real program),
  `.zeros` and the store's assertions of ADR-0126 section 12 in
  `crates/plugin-nutrition/tests/tools.rs`.
- Scenarios tagged `gated` depend on what phase 1 does not ship yet (the photo gold, the attack
  corpus); the runner reports them as `gated`.
- All data is fictional: generic products of `seed/products.json`, barcodes in the restricted
  prefixes 200 to 299.
