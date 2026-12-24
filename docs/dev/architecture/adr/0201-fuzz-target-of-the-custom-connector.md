# ADR-0201: The fuzz crate links the custom connector wrapper

Status: accepted
Date: 2026-12-24
Affects: dep:paseka-connector-custom, crates/connector-custom
Relates to: ADR-0198 (the fuzz targets of the other parsers), ADR-0193 (the custom connector)

## Context

`paseka-connector-custom` maps whatever the owner's MCP server or CLI program prints to C11 items by
the connector's recipe. ADR-0198 left it without a fuzz target (issue #1012): the crate was only a
binary, and its mapping could be reached only by starting a process.

## Decision

- The wrapper's code moves from `src/main.rs` to the crate's library. `src/main.rs` only calls its
  `run`; the program's argv, answers and name stay the same.
- The library has one more public function, `page_of`, hidden from the docs: the page of given
  output by a given recipe, through the functions `paseka_pull` uses. It exists for the fuzz crate,
  and no module calls it.
- `fuzz/Cargo.toml` depends on the crate by path, and the target `connector_custom` runs in the fuzz
  matrix of `assurance.yml` for 15 minutes, as the targets of ADR-0198 do.

## Consequences

- The target reads one JSON document or one tool result. The JSON-RPC exchange with an MCP server
  before it stays covered by the crate's tests only, since it needs a process.
- `fuzz/Cargo.lock` also locks `listenfd` and what it needs.
- The fuzz job's matrix grows to 25 entries.
