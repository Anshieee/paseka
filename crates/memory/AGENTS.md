# AGENTS.md — `paseka-memory`

Memory below the garden: the archive of raw items (immutable, compressed, FTS5) and the forest of
session summaries the night makes from it (ADR-0051 section 1, ADR-0079), served as C10 by
`paseka-memory serve`. The garden and its seedbed live in `crates/garden` (ADR-0043, ADR-0055). The
crate holds the archive store, `src/archive.rs`, the stored bodies, `src/archive/body.rs`, the forest in the same file,
`src/archive/forest.rs`, the dialogue pull, `src/pull.rs`, the daemon's transport, `src/serve.rs`, the
import client, `src/import.rs`, and the binary `paseka-memory` with `serve`, `delete` and
`import`, `src/main.rs`; [`README.md`](README.md)
describes the file, the operations, the daemon, the pull and the command.

Read the root `AGENTS.md` first. Rules specific to this crate:

- The archive is raw material as it came: a stored item's bytes never change, and only C10
  `delete`, the owner's command, removes an item, writing an audit row that is never removed.
  The schema's triggers refuse every other update or delete; keep them.
- `src/archive/query.rs` ports the reference's FTS5 query sanitizer
  (`THIRD_PARTY_NOTICES.md#ref-agent`), the same port as the engine's history search; both run
  the pairs of `crates/engine/tests/fixtures/fts5-query.json`, so a fix goes into both ports.
- The archive reads the engine's dialogue only through C6 `raw_sessions`, never the journal's
  database (ADR-0051 section 3). It pulls at start, before `search` and on `sync`, never on a
  timer, and keeps every skipped reference.
- The archive parses no source format: the putter gives the text it indexes.
- The socket never serves `delete`; only the owner's command `paseka-memory delete` removes an item.
- `paseka-memory import` puts through the daemon's socket only; it never opens the archive file
  (ADR-0070).
- A stored body over 64 KiB goes to and from SQLite a block at a time (`src/archive/body.rs`), and the
  daemon decodes and encodes `bytes_b64` without a second copy: a bound or fetched value of that size is
  copied by SQLite twice, which passes the RSS budget.
- An original over one request body goes in parts (ADR-0076): no code path of the daemon or of
  `paseka-memory import` may hold a whole original or a whole import line in memory, nor store an
  original as one SQLite value; the daemon never opens a path a client names.
- The archive has one schema, created whole in a new file (`archive::SCHEMA_VERSION` 5, the one
  v0.1.0-alpha.9 writes; `tests/fixtures/archive-v0.1.0-alpha.9.schema` pins it). An older file
  is refused at open. Archives of alpha.9 must keep opening: a schema change bumps the version
  and upgrades a file of version 5 to the schema a new file gets, in the open transaction.
- An entry's `seq` (`entry_seq`, ADR-0078) is given by trigger in the transaction of its insert
  and never given twice; `list` walks a source by it, reads only and never pulls.
- The forest (ADR-0079) only adds rows: a newer record of a session supersedes the records it
  overlaps, which stay in the file; a forget mark is only ever lifted, never removed. Its
  triggers refuse every other update and delete; keep them. A record's links must name stored
  entries of its source. Only the night (`paseka-engine night`) calls `forest_put`; no engine tool
  writes the forest.
- `src/serve.rs` follows the garden's daemon (`crates/garden/src/serve.rs`, ADR-0047 section 2)
  in its bind, peer check, deadlines and HTTP framing; a fix in one is checked against the other.
- The daemon is a static musl binary, built by `cargo build --release --locked -p paseka-memory
  --bin paseka-memory --target x86_64-unknown-linux-musl` and held to the `paseka-memory` section of
  `ci/budgets.sh` (ADR-0051 section 7), which `ci/memory_run.py` drives. It is released by
  `ci/release.sh` and runs under `deploy/systemd/paseka-memory.service` (ADR-0070); a change of
  what it writes or reaches keeps that unit and `ci/units_run.py` in step.
- Talk to other modules only through `paseka-contracts` and the wire; a new dependency needs an ADR.
- Check: as the root `AGENTS.md`, "Commands", says.
