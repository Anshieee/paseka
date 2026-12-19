# AGENTS.md — `paseka-connector-custom`

The custom connector wrapper of C11 (ADR-0193): an MCP server over stdio serving `paseka_pull`
that runs the user's own source, an MCP server (`--kind mcp`) or a program that prints JSON
(`--kind cli`), or reads an HTTPS source through the run's broker (`--kind api`), and maps its
answer to a `Page` by the connector's `recipe.json`.

Read the root `AGENTS.md` first. Rules specific to this crate:

- Speak only C11 to the runner: `paseka_pull` results whose `structuredContent` is a `Page` built
  from the generated `paseka_contracts::generated::c11` types, or an `Error` with `isError`. Its
  argv, recipe and error codes are in the docstring of `src/main.rs` and ADR-0193.
- The read-only rule is the one function `read_only::read_only`, called before any tool call or
  program start. Never add a call or a start that bypasses it, and never relax it without an
  ADR: an MCP tool passes only with `readOnlyHint` true and `destructiveHint` not true in the
  live `tools/list`; a cli program passes only when the owner's record (`--granted`, set by the
  runner) widens neither network nor write paths; an api call passes only as `GET` or `HEAD` to
  the host of `api.json`.
- An api source never holds its key: it sends `BrokerCall`s without credentials and the broker's
  holder adds the key. Never read a stash, a key file or an environment variable for one.
- A connector without a recipe is unexplored: the runner starts the wrapper with `--explore`,
  which prints one listing of the source with small samples, every call under the same read-only
  rule (ADR-0193 section 11); a `paseka_pull` without a recipe is `internal`, never an empty page.
- An item's text is data: nothing the source returns chooses a tool, a command or an argument.
- A page holds at most the request's `limit` items; the runner ends a run with more `protocol`.
- An mcp or cli source is a child with a cleared environment (`PATH`, `HOME`, `TMPDIR`, `LANG`
  only), and the broker fd is closed before it starts.
- `paseka-connector-mcp-synthetic` is the synthetic source of the tests and of
  `ci/connectors_run.py`; its `--count N` records are the test connector's items, so the runner's
  tests compare the two connectors' `put` bodies byte for byte. `--calls FILE` logs what it was
  asked, so a test proves a refused tool was never called.
- Dependencies are the ones ADR-0193 names; no MCP SDK, and a new one needs an ADR. The release
  ships `paseka-connector-custom` among `BINS` of `ci/release.sh` (issue #1016), so it answers
  `--version`; `paseka-connector-mcp-synthetic` is never released (`ci/release_bins.py`). Its binary
  is held to its row of `ci/budgets.sh`.
- Check: as the root `AGENTS.md`, "Commands", says.
