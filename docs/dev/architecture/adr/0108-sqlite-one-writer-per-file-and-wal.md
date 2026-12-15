# ADR-0108: SQLite: one writer per file and WAL

Status: accepted
Date: 2026-11-28
Affects: crates/engine
Amends: ADR-0014 section 2 (the journal's pragmas and connections), ADR-0037 section 1 (the
journal mode a SIGKILL meets)

## Context

On the pilot an owner turn finished its model work and was then reported failed with
`ulei-engine: journal SQLite: database is locked` (#290), the fifth "database is locked" of the
pilot. Only `ulei-engine serve` held the journal file, so the contention was inside the engine
process. The journal ran the rollback journal (`journal_mode=DELETE`), and the process held many
independent read-write connections to `journal.sqlite3`: the C6 server's, one per turn, one per
call of `session_search`, `forget`, `archive_search` and `set_model`, and one per operation of the
background jobs; every `Journal::open` also ran the schema check in a `BEGIN IMMEDIATE`. In the
rollback journal a reader blocks a writer's commit and a pending writer blocks new readers, so
the lanes of the engine (an owner turn beside an inbox, hive or probe turn, a tool call, a C6
`status` poll, the jobs) queued on one file lock; past the busy timeout of 10 s the turn's
`append` failed and the finished turn was lost. The failure left no line on stderr.

## Decision

1. **Stay on SQLite.** The journal is one owner's history on one host; its load is a few writes
   a minute. A server database (Postgres) would add a daemon, a dependency and an ops surface for
   a contention that is ours, not SQLite's.
2. **One writer connection per file per process.** `journal::Writer::open(path)` hands out the
   process's one read-write `Journal` of a file (a process-wide registry by path; the C6 server,
   or `ulei-engine run`, holds it for the process's life). It is `Journal::open`: the file is
   created, its schema checked and migrated and its mode set once, at the start of `serve` and
   of `run`. Every write of the engine goes through `Writer::write`, which holds the writer's
   mutex for one operation only (a turn's `append`, `store_system_prompt`, a session's creation,
   a delivery record, a route, a mark or lift, a job's start, end or confirmation), never across
   a model call, a tool run or network I/O.
3. **Readers are read-only.** `Journal::open_read_only` opens with `SQLITE_OPEN_READ_ONLY`, checks
   only `user_version` and never takes a write lock nor migrates: the C6 server's reads (`status`,
   `has_session`, routes, `last_turn`, deliveries, raw pages), the turn's reads (live set, next
   turn, usage), `session_search`, the reads of `forget`, `archive_search` and `set_model`, and the
   jobs' reads. A read-only open of a missing file or of one at another version is an error the
   caller already reports; `serve` and `run` open the writer first.
4. **WAL.** The writer sets `journal_mode=WAL` and checks the answer is `wal`; the mode is
   persistent in the file, so a journal an older engine left in the rollback journal converts on
   the first open, keeping its rows (`tests/journal_wal.rs`). In WAL readers never block the
   writer and the writer never blocks readers. `synchronous` stays `FULL`, unlike the garden and
   the archive (`NORMAL`): the journal's commits are what C6 answers on (a delivery record before
   `inject` is accepted, a turn before its reply, ADR-0037), and `FULL` keeps a commit through a
   power loss at one `fsync` of the WAL per commit, fewer than the rollback journal made.
   `cache_size=-512` and `foreign_keys=ON` stay. The bundled SQLite of `libsqlite3-sys` 0.40.0 is
   3.54.1, past the WAL-reset fix (3.44.2, 3.45.3, 3.46.0); a test holds it there.
5. **No retry.** A write that still meets `SQLITE_BUSY` fails as before; it is not retried. It
   writes one stderr line naming the operation and its wait, for example
   `ulei-engine: journal busy: append session=3 turn=38 waited=10002ms`, so the next one is
   diagnosable from the engine's journald.

### The one exception: `ulei-engine run` beside `serve`

`ulei-engine run` (one CLI turn; on the host a script runs it) is a second process that writes
the same journal while `serve` lives. It holds its own writer, so the file has two writers then.
In WAL each of its writes is one short transaction (a session, its system prompt, the turn's
append) serialized with `serve`'s by SQLite's write lock under the busy timeout of 10 s; readers
of either process are never blocked. That bound is accepted instead of IPC to `serve`; a
`run` that meets the lock past it writes the busy line and fails, as any turn would.

### Inventory of the other SQLite files

| File | Mode | Writers |
|---|---|---|
| engine `journal.sqlite3` (C8) | WAL, `FULL` (this ADR) | one writer per engine process; `ulei-engine run` as above |
| garden store (`crates/garden/src/store.rs`, C7) | WAL checked at open, `NORMAL`, busy 5 s | `ulei-garden serve`'s one `store::Writer`, shared by the server and the background worker, each write holding it for one operation; their reads that write nothing go through read-only connections (`Store::open_read_only`); `ulei-garden decisions` and `ulei-garden owner namesakes` as second processes |
| archive (`crates/memory/src/archive.rs`, C10) | WAL, `NORMAL`, busy 5 s | `ulei-memory serve`'s one `Archive`; `ulei-memory delete` as a second process |
| owner inbox `events.sqlite3` (`crates/core/src/inbox.rs`, C1) | rollback journal, `FULL` (ADR-0007, byte-compatible with the Python inbox) | `ulei-inbox serve`'s `Inbox` and its delivery consumer's own `Inbox` (`src/deliver.rs`), `ulei-inbox shadow`'s store; on the pilot the secretary's Python inbox writes the same file |
| inbox shadow store (`crates/core/src/inbox/shadow.rs`) | rollback journal, as the inbox | `ulei-inbox shadow` only; its live reads are read-only |
| hive `hive.db` (`hive-py/hive/store.py`, Python) | WAL | the hive's processes, each its own connection |

Stores added since follow the same rule, one writer connection per file and process, and are
described by their own ADRs: the plugins' registry and stores (ADR-0129), feedback and the intake
(ADR-0127, ADR-0137), the core prompts (ADR-0138).

Follow-up, not done: the owner inbox moves to WAL and one writer per process. It waited for the
Python inbox to stop sharing the file (the mode is a file property, so it changes for both sides at
once, ADR-0007).

## Consequences

- No reader of the journal can fail a turn's append again, and the lanes of one engine never
  wait on each other at the file lock; they wait at most one write operation on the writer's
  mutex.
- The schema check and migration run once per process instead of once per turn and tool call.
- Beside the file live `journal.sqlite3-wal` and `-shm` while a connection is open; the last
  close checkpoints and removes them. A copy of the file alone while the engine runs can miss the
  latest commits in the WAL; `state-db-guard` already treats both sidecars as the database.
- Holders of the journal path outside the engine (CI drivers) open it read-only, which WAL
  allows.

## When to revisit

Move to a server database (Postgres) only if one host is no longer enough for one owner, if
several hosts must write one history, or if a single writer's serialized writes measurably delay
turns (a busy line under the normal load, or `append` time a visible part of a turn).
