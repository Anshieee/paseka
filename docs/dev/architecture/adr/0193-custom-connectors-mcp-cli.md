# ADR-0193: Custom connectors: the user's MCP server or CLI as a C11 source, read-only by code

Status: accepted
Date: 2026-12-18
Affects: crates/connector-custom, dep:listenfd, dep:paseka-contracts, dep:serde_json, crates/core, crates/engine, crates/contracts, ci/budgets.sh, ci/connectors_run.py, .github/workflows/ci.yml
Relates to: ADR-0056 (the runner, its isolation and the MCP wrapper example of section 7, which
this crate replaces), ADR-0159 (the connector registry), ADR-0189 section 10 (the goals' archive
sources), ADR-0191 (the broker's grant)

## Context

The owner wants a source paseka has no connector for: a service the owner already reaches through
an MCP server, or a command-line program that prints JSON. Writing a Rust connector per source is
the developers' work; the owner should register one with what they already have. ADR-0056 section 7
already had an MCP wrapper, an example that took its field mapping from argv and called any tool
it was told to. A source the owner adds is untrusted twice over: its server decides what its tools
do, and its items are text that may give orders to the model that later reads them. A source must
never write, send or delete, whatever its items say.

## Decision

### 1. Kinds and the wrapper

A custom connector is one of two kinds: `mcp`, an MCP server over stdio, or `cli`, a program that
prints one JSON document per run. Either runs as an ordinary C11 connector of transport MCP whose
program is the wrapper `paseka-connector-custom` of the crate `crates/connector-custom` (the crate
`connector-mcp-example` renamed; its binary `paseka-connector-mcp-synthetic` stays as the synthetic
source of the tests). Its argv:

`paseka-connector-custom --kind mcp|cli --recipe PATH [--granted KEYS] -- PROGRAM [ARG...]`

The wrapper serves `paseka_pull`. For `mcp` its first call starts PROGRAM as a child over stdio,
initializes it and reads its whole `tools/list` (following `nextCursor`, at most 64 pages); each
call then calls the recipe's tool with the cursor and limit. For `cli` each call runs PROGRAM with
its ARGs, the recipe's `after` flag and the cursor when there is one, and the recipe's `limit` flag
and the request's limit when the recipe names one, and reads the one JSON document it prints
(at most 64 MiB). Both children get a cleared environment holding only `PATH`, `HOME`, `TMPDIR` and
`LANG`, and the wrapper closes the broker fd before it starts one (ADR-0056 section 7). The goals
run reads the connector's items from the archive like any connector's (ADR-0189 section 10). The
crate's dependencies stay `paseka-contracts`, `serde_json` and `listenfd`; no dependency is added.

### 2. Registration and discovery

Two operations of the plugin host's client (`ClientOp`, outside C12): `connector_custom_add
{connector, kind, command}` and `connector_custom_remove {connector}`.

- `add` refuses `invalid` a name that is not a connector name (`^[a-z][a-z0-9_-]{0,63}$`, not
  `dialogue`), a kind other than `mcp` or `cli`, and an empty command or argument; `duplicate` a
  name of the connector registry (ADR-0159) and a name whose directory exists in
  `connectors.dir`. It creates `<connectors.dir>/<name>/` (0755; `connectors.dir` 0700 when
  missing), copies the wrapper there from the install's binaries as `bin/paseka-connector-custom`
  (Landlock gives a run read and execute in its own directory, not in the install's), writes
  `connector.json` with the command `bin/paseka-connector-custom --kind <kind> --recipe
  <dir>/<name>/recipe.json -- <command>`, version `0.1.0`, transport `mcp`, `every` 3600 and no
  source addresses, and writes the empty marker file `custom` last. A failure after the directory
  exists removes the directory, which `add` created. It answers the manifest.
- `remove` refuses `not_allowed` a directory without the marker, so it never deletes a connector
  the owner installed by hand, and then deletes the directory and `<connectors.state>/<name>/`.
- The marker is the record of registration. Discovery in `paseka-connectors` connects the names of
  `connectors.enabled`, now optional, and after them, in name order, every directory holding the
  marker, without an edit of `paseka.toml`. A marked directory whose command does not start with
  `bin/paseka-connector-custom` is refused, so the marker cannot connect a program that bypasses
  the rule of section 4. For a marked connector the runner passes `--granted` with the keys of
  the owner's `[connectors.<name>]` widenings (`allow`, `read`, `write`, `network`, `landlock`,
  comma-separated, or `none`) before the wrapper's other arguments.
- The goals run `paseka-aims` adds the marked directories of `connectors.dir` to its connector
  sources after `connectors.enabled`, so a registered source reaches the goals without a config
  edit. `paseka-connectors serve` reads the directory at start; a connector registered later runs
  on schedule after its restart, and at once with `paseka-connectors run`.

### 3. The recipe

`recipe.json` in the connector's directory maps the source's answer; each value names a field of
the answer, or a tool argument or program flag. A connector without one is unexplored: each run
ends `internal` ("unexplored: no recipe at ..."), never an empty page.

| Field | Required | Meaning |
|---|---|---|
| `tool` | `mcp` only; a `cli` recipe naming one does not parse | the listing tool to call |
| `entries` | yes | the array of entries in the tool's `structuredContent`, or JSON text, or the program's document |
| `id` | yes | the entry's string or integer that is the item's `external_id` (1 to 512 bytes) |
| `text` | yes | the entry's string that is the item's `text` |
| `cursor` | yes | the field whose value on the page's last entry is the page's cursor |
| `after` | yes | the tool argument, or the program flag, that carries the cursor |
| `limit` | no | the tool argument, or the program flag, that carries the request's limit |
| `who`, `at`, `kind`, `bytes` | no | the item's `who`, its Unix time `at`, its media type (default `text/plain`) and its padded base64 bytes (default the text's) |

An unknown field, a missing required one or a value that is not a string does not parse. A page
keeps at most `limit` entries and has `more` when the answer held `limit` or more; an empty page
keeps the request's cursor. An entry's text is stored as text: nothing in an answer chooses a
tool, a command or an argument.

### 4. The read-only rule

One function, `read_only` in `crates/connector-custom/src/read_only.rs`, decides before every call
and every start; a refused call is never sent and a refused program never starts.

- `mcp`: the recipe's tool may be called only when the server's live `tools/list` names it with
  `annotations.readOnlyHint` `true` and `annotations.destructiveHint` not `true`. A tool without
  annotations, with `readOnlyHint` false or absent, or with `destructiveHint` true is refused. The
  list is read at the start of each run, so a server that drops the hint is refused on its next
  run.
- `cli`: the program may start only when `--granted` is given and names none of `network`,
  `write`, `allow` or `landlock`; `read` is allowed. Without `--granted` the owner's record is
  unknown and the program is refused.

MCP annotations are the server's own claim, and a server can lie; the rule refuses every tool that
does not claim to be read-only, the case that matters for a server the owner chose (a mail
server's `send_message`). The runner's isolation (ADR-0056 section 5) stays the limit for a lying
server: no socket unless the owner grants `network = "direct"`, and writes only to its data
directory and the owner's `write` paths.

### 5. A cli source's isolation

A `cli` program runs inside the run's unit with the runner's isolation and no widening: no socket
of any family, no broker, read and execute on the system paths and its own directory, writes only
to its data directory (its `HOME` and `TMPDIR`). The wrapper refuses a `cli` connector whose owner
record widens it, because a command line has no annotation that says what it does: with
`network`, `allow` or `write` it could send or write outside, and with `landlock = "off"` its file
limits are gone. `landlock` is refused beside the three widenings that give network or write
paths for that reason. A source that needs the network is registered as an MCP server, whose tools
carry the annotations of section 4.

### 6. Errors

The C11 `Error` codes of the wrapper: a `Request` that is not C11, `bad_request`; an argv that does
not parse, an unexplored connector, a recipe that does not parse, a refused tool or command (its
message names it: "refused tool NAME: ..." or "refused command PROGRAM: ..."), a program that does
not start, an answer without the entries array, an entry that maps to no `Item` or a cursor over
4096 bytes, `internal`; the server ending or answering anything but its JSON-RPC 2.0 result, a
`cli` program that exits unsuccessfully or prints over 64 MiB, `source_unavailable`; a tool's
`isError` result passes on its `structuredContent` when that is a C11 `Error` and is
`source_unavailable` otherwise. The runner records the run's outcome `error` with the code, and the
goals run shows the source's status `error` with the run's reason.

### 7. Budget

`paseka-connector-custom` has its own row in `ci/budgets.sh`, measured in job `budgets-1`: the
static release binary at most 1 MiB (1,048,576 B), and statically linked. It has no RSS or wake-up
row: it lives only during a run, bounded by its unit's `MemoryMax` (ADR-0056 section 8).

### 8. What plugs in later

- The API-key kind: an HTTP source reached with the owner's key. The key stays in the broker as a
  grant of a registry entry (ADR-0191 section 3); the wrapper sends only `GET` and `HEAD`
  `BrokerCall`s, checked by `read_only` as a third `Call` variant, and never sees the key.
- Exploration: a run of the wrapper that only lists (the `mcp` tools with their annotations, a
  `cli` program's document) under the same rule, from which the agent proposes the recipe and
  writes `recipe.json`. Until then the owner writes the recipe.
- Remote MCP over HTTPS, dashboard views and release packing of the wrapper are separate changes.

### 9. Tests

All on synthetic data: the synthetic server logs each method it is asked (`--calls`) and takes its
tools and annotations from a file (`--tools`). The crate's tests prove that a tool not annotated
read-only, annotated destructive or not annotated is refused before the server sees a call to it,
that a read-only tool passes and one whose hint is dropped is refused on the next run, that a `cli`
connector with a widening never starts its program, that an unexplored connector or a recipe that
does not parse is `internal`, and that an item whose text gives orders is stored as text and calls
nothing. `crates/core` tests registration, discovery without `connectors.enabled`, removal with
the state, the refused names and removals, and an unexplored run's `internal` record;
`crates/engine` tests the goals' sources from `connectors.dir` and the status `error`.
`ci/connectors_run.py` runs a `cli` connector whose program runs the test connector's socket and
file probes of ADR-0056 section 5.7 in a real unit: the sockets are refused and a write outside
the data directory is `EACCES`.

## Consequences

- The owner adds a source without a new crate, and the rule that it only reads is code in one
  function, not the source's goodwill or the model's.
- A `cli` source cannot reach the network; such a source has to be an MCP server.
- `connectors.enabled` is optional; existing configs keep working, and a registered connector runs
  without being listed there.
- A server that lies in its annotations is limited by the run's isolation only.
