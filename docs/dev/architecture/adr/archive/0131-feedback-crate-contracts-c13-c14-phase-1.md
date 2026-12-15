# ADR-0131: the crate `paseka-feedback`, contracts C13 feedback batch and C14 bug report, phase 1

Status: accepted, archived: ADR-0127, "From ADR-0131"
Date: 2026-11-30
Affects: crates/feedback, bin:paseka-feedback, dep:paseka-contracts, dep:rusqlite, dep:serde_json, dep:sha2, dep:regex-lite, contract:C13, contract:C14, contract:C9, Cargo.toml, Cargo.lock, docs/dev/architecture/module-map.md, AGENTS.md
Relates to: ADR-0127 (feedback and anonymous statistics, accepted; this implements its phase 1 crate step), ADR-0116 (the event journal), ADR-0108 (one SQLite writer), ADR-0109 (build identity), ADR-0097 (`paseka-tg notify`)

## Context

ADR-0127 designs the feedback block and leaves each crate, dependency, contract and key to its own
ADR (its section 14). This record is the first step of its phase 1: the crate with its store, its
commands, the outward projection, the guards of bug reports, the two new contracts and the
`[feedback]` keys. It changes neither the engine nor the channel: their fields, the C6 call
`DraftBugReport`, `/bug`, `/feedback` and the reaction marks are the second step.

## Decision

1. **The crate.** `crates/feedback`, package and binary `paseka-feedback`, class 2,
   `contracts = ["C1", "C9", "C13", "C14"]` (C1: the `unit_failed` events it reads, ADR-0127
   section 8.10). Dependencies: `paseka-contracts` (the C9 decoder, the generated C1 kinds and the
   C13 and C14 types, the build identity), `rusqlite` (the store, the workspace's bundled
   SQLite, no extra feature), `serde_json`, `sha2` (the hash the owner approves) and `regex-lite`
   (the scrub of section 8.5; the engine already links it). No network code, no async, no daemon:
   every command is one short process. `paseka feedback <command>` runs it from the directory of
   `paseka`, as `paseka report` runs the engine.
2. **The store** is `$XDG_STATE_HOME/paseka/feedback` (`@STATE@/feedback` of the install
   template): `feedback.sqlite` in WAL mode, mode 0600, under the
   lock file `feedback.lock` (an exclusive `flock` that every writer holds: `collect`, `digest`,
   `draft`, `approve`, `reject`, `export`, `forget`); the spool `spool/` of marks; `out/` of
   exported documents. Tables: `meta` (the install id and its birth, the last inbox row read),
   `cursor` (the journal file's
   inode and offset), `turn` (one row per journal turn: its shape, kept 90 days, internal: the case
   of section 5.1 refers to it instead of copying it), `signal` (turn, name), `mark` (the spool's
   marks once read; a mark waits there until its turn is known), `case` (a turn with a signal, its
   local comment, the batch or report that offered it), `day` (one row per UTC day and route alias,
   the C13 `Day` as already projected, kept 400 days), `doc` (batches and reports: kind, period,
   exact bytes, sha256, state `pending`, `approved`, `sent`, `rejected`, `expired` or `replaced`)
   `sent` (what left the host, with its bytes, kept 400 days) and `unit_offer` (each unit failure's
   signature and build offered, with its document; ADR-0127 section 8.10).
3. **Commands**: `collect`, `mark`, `digest`, `preview [--json] [SHA]`, `approve SHA`,
   `reject SHA`, `export [--out FILE] [SHA]`, `sent`, `forget [--all]`, `insights [DAYS]`,
   `cases [DAYS]` (the local cases with their numbers, for `draft`) and
   `draft CASE [--words TEXT] [--story FILE] [--exact FILE] [--window FILE] [--no-error-texts]`.
   `mark` writes one file (write, fsync, rename, 0600) and opens no database. A SHA is the full
   sha256 or a prefix of at least 8 hex digits; `approve` and `reject` act only on a `pending`
   document whose hash starts with it, and `approve` first parses the stored bytes into the closed
   C13 or C14 type and rebuilds them through `outward.rs`: other bytes are refused, as are an
   expired (7 days) or replaced document. What `export` writes is the approved bytes.
4. **Linking marks to turns.** A mark names the C6 turn identity of the message it is about. The
   journal does not carry it yet; the engine's step adds the token `c6_turn` to its `turn` line.
   Until a turn carries it, a mark attaches to the newest turn that started before it, and a mark
   with a turn identity no journal line names waits 10 minutes for it before doing the same.
5. **Outward** (`src/outward.rs`) is ADR-0127 section 6: paseka's own tool names compiled in
   (the engine's built-in tools and the hive's), `mcp__*` as `mcp`, anything else as `other`; route
   aliases other than `main`, `compact` and `small` as `custom`; vendor and model only as journal
   tokens; lengths as buckets; the UTC day and hour only. It also projects the journal lines of a
   bug report's context, with the same mapping, whatever build wrote the journal; the engine's
   `events::project` maps MCP names and owner aliases the same way since the report-export
   hotfix, and both apply (ADR-0127 section 6.5).
6. **Days are UTC days.** The crate links no time zone database, so a day of the aggregates and a
   batch's period are UTC days; `ask_at` is the local time of the digest's timer, which systemd
   resolves.
7. **The guards of ADR-0127 section 8.5** are `src/guard.rs`, a pure module with its own tests:
   the shape caps, the normalisation, the removal of control, zero-width and bidirectional
   characters, of markup, links and mentions, the scrub, the quote guard and the warning line.
   Deviation, recorded here: the normalisation is NFKC for the compatibility characters that can
   hide a scrubbed shape (fullwidth and halfwidth ASCII, the ideographic and other wide spaces,
   Latin ligatures, superscript and subscript digits), not full NFKC, which needs the Unicode
   tables of a new dependency; the secret scrub is the reference's vendor prefixes, auth headers,
   assignments, private keys and JWTs, not every pass of `agent/redact.py`.
8. **Phase 1 transport** (ADR-0127 section 9.1 as accepted) is `export`: the approved batch or
   bug report written to a file the owner forwards by hand. For a bug report `export` also prints
   a link that opens a new issue in `pasekahq/paseka` with its title and body filled from the
   approved bytes (the story and a short summary of the technical context, cut so the link stays
   within 6,000 characters); picked messages travel only in the file. The preview of a report says
   the issue will be public. The crate never opens a socket. The digest prints its summary with
   `/feedback send <8 hex digits>`; sending it through `paseka-tg notify` comes with the channel's
   step.
9. **Consent mode.** `feedback.share` is `ask` (the default) or `off`; `auto` is reserved and
   refused by C9 and by the decoder in the alpha and the beta (ADR-0127 section 7.1). The install
   id rotates every 90 days and on `forget --all` (section 6.3).
10. **Budget**: the static musl binary at most 2 MiB (`ci/budgets.sh`). ADR-0127 section 12 set a
    target of 1.5 MiB; the first build measured 1,926,832 bytes, most of it the bundled SQLite,
    which `paseka-backup` also carries under the same 2 MiB budget. Shrinking it (a smaller SQLite
    build, opt-level `z`) is left for later.

## Left out of this step, and why

- The C9 keys of later phases (`ask_every`, `endpoint`, `agent_notes`, `night_labels`,
  `bug_offer_delay`) and a key for the store's directory: every binary that reads `paseka.toml`
  links the key catalogue, and `paseka-tg` sits within a page of its size budget; the keys come
  with the phases that read them.

- The timers `paseka-feedback-collect.timer` and `paseka-feedback-digest.timer`: `digest`,
  `draft`, `cases` and `insights` run `collect` first, so phase 1 works by hand and from the
  channel without them; they come with the channel's step.
- The engine's fields (`received_at`, `stt_ms`, `queue_ms`, `first_visible_ms`, `total_ms`,
  `reply_chars`, `similar_to_previous`, `gap_s`, `c6_turn`, the kinds `interrupt` and `reset`)
  and `DraftBugReport`: the second step. `collect` already reads them when present and works
  without them; until then `slow`, `rephrased` and `reset_after_reply` do not fire, and `stopped`
  comes from a turn that ended `interrupted`.
- `card_not_done`, `reminder_missed` (the hive's records) and `delivery_uncertain` (the inbox):
  readers of other modules' CLIs, later in phase 1.
- `agent_note` and `night_label`: phase 3. Upload, `endpoint`, `share = auto` sending: phase 2.
- The hardware profile in the header: ADR-0091 has no install-side record of it yet.
- Insights parts the reference has and paseka has no data for (skills, platforms, sessions by
  name) are left out.
- Error texts in a report's context: the journal holds classes only; the engine hands texts over
  with `DraftBugReport`.

## Consequences

- An install collects signals and aggregates and can show, approve and export a batch and a bug
  report by hand now; the engine and channel step makes it reachable from the chat.
- One more short-lived binary and two timers; zero idle cost.
