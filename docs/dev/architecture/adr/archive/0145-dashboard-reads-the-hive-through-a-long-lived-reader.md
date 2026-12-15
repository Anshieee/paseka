# ADR-0145: The dashboard reads the hive through a long-lived reader and answers from its snapshot

Status: accepted, archived: `crates/api/AGENTS.md` and ADR-0130 section 8
Date: 2026-12-01
Affects: crates/api, hive-py, docs/dev/architecture/adr/0130-paseka-api-and-the-web-client.md
Relates to: ADR-0130 section 8 (the agents' board), ADR-0068 (the Python hive), ADR-0086 (`inspect`)

## Context

The performance audit of the dashboard (2026-12-01, measured on the owner's host) found that the
Rust backend answers 25 of its 27 endpoints in 0 to 15 ms; what is slow is the hive behind it:

- A card (`GET /api/board/card/<id>`) started two Python processes, `inspect <id> --json
  --no-github` and `file <id> REPORT.md`: 0.3 to 0.4 s of imports each, a scan of the whole
  `outbox` table (no index on `card_id`; about 37 MB of a 259 MB store), and six `git` runs per
  repository of a running card's workspace. The dashboard used none of `deliveries`, `repos`,
  `gate_jobs` or `files`. Warm 0.45 s, cold 3.8 s on the server (the owner's real open), three at
  once 2.4 / 2.8 / 3.3 s behind one mutex.
- Home and the board waited for the CLI's `board --json` (1.2 to 2.1 s, once 6.2 s) whenever the
  snapshot was older than ten minutes, which is the first open after every pause.

The owner approved items P0 and P1 of the audit on 2026-12-01.

## Decision

1. **The hive's reader.** `hive.py reader` (hive-py `hive/reader.py`) is a long-lived, read-only
   process: one JSON request per line on stdin (`board`, `card` with a report limit, `ping`), one
   answer per line on stdout matched by `id`, a few requests at once on threads, each thread with
   its own read-only connection (`store.connect_readonly`, `mode=ro`, no schema check or
   migration). It ends when its stdin ends. `paseka-api` starts it on its first hive read with
   the command and environment it used for the CLI (`hive_mcp.hive_command` plus `reader`,
   `HIVE_CONFIG`, the environment cleared), keeps it, and asks it over its pipes: Python is reached
   over the wire (root rule 5), one process for the daemon's life instead of one or two per read.
   No config key, socket or unit is added: the reader is the daemon's child and dies with it.
2. **Fallback.** While the reader cannot start, or after it ended without one answer (a hive
   without `reader`), the CLI serves for 60 s, as before; a request in flight when the reader
   ends goes to the CLI. A reader that does not answer within 20 s is stopped, the request fails
   as a CLI timeout did, and the next read starts another.
3. **The card's view.** `inspect.card(..., view='dashboard')` leaves out `deliveries`,
   `gate_jobs`, `repos` and `files`, so a card read does no outbox read and no `git`; the reader
   adds the card's `REPORT.md` as `file` gives it. `card_view` reads the same fields as before.
4. **No card mutex.** Cards read through the reader run in parallel. Only the CLI fallback keeps
   one card at a time, because two Python processes of 30 to 40 MB each would pass the unit's
   memory cap.
5. **The outbox index.** `CREATE INDEX IF NOT EXISTS outbox_card ON outbox(card_id, created_at)`,
   additive like the hive's other indexes (`store.OUTBOX_INDEXES`, run by every writer's
   `connect`); `DROP INDEX outbox_card` reverts it. The hive's own per-card outbox reads use it too.
6. **Always the snapshot.** Once there is a board snapshot, `/api/home` and `/api/board` answer
   from it at once however old it is; a snapshot older than 15 s starts one background read. The
   ten-minute limit after which a request waited for the CLI is gone. `/api/board` gives the
   snapshot's `age_s` and `updated_local` (the page says how old the board is, in words, and asks again when its tab comes back to the front), `/api/home`
   gives `board_refreshing`, and the client asks Home again once two seconds later, as the board
   page already did. At start the daemon reads the first snapshot in the background, so no
   request waits for it unless it comes within the first read.
7. **Home in parallel.** The host's waiting questions, the board snapshot and the engine's
   proposals are asked at once.

## Consequences

- A card costs one round trip over a pipe to a warm process: no imports, no fork, no outbox
  scan, no `git`. The reader's RSS (30 to 40 MB, the same as one CLI run) stays for the daemon's
  life, within `paseka-dash-api`'s `MemoryMax=64M`.
- A failing hive shows as an old board with its age, not as an error, once a snapshot exists.
- The reader reads what the dispatcher writes (WAL); with `mode=ro` it cannot write even by
  mistake, and a store older than the code it runs is not migrated by it.
- Rollback: an install whose hive has no `reader` keeps the CLI path (decision 2); the index is
  dropped with `DROP INDEX outbox_card`.
