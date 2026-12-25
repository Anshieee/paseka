# Evals of the activity plugin (ADR-0141 section 7)

Each directory is one scenario `plugin.activity.<name>` with its `scenario.toml` in the format of
ADR-0125 section 4 and its fictional gold.

- `run.py` is not shipped here, as for nutrition and finances: the runner `paseka-evals` supplies
  the scenario code when it runs a package.
- The mechanical assertions that need no model run in CI as Rust tests: `.zeros` in
  `crates/plugin-activity/tests/tools.rs`, `.toggle` and `.rights` in `crates/core/tests/plugins.rs`
  (the host with the real program).
- Scenarios tagged `gated` depend on what phase 1 does not ship yet (the attack corpus);
  the runner reports them as `gated`.
- All data is fictional.
