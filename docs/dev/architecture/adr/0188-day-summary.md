# ADR-0188: The day summary: written once per past day by the engine, stored, served over C6

Status: accepted
Date: 2026-12-17
Affects: crates/engine, crates/api, contract:C6
Relates to: ADR-0187 (the plugins' days, the day page), ADR-0078 (the night), ADR-0138 (a store beside the journal, the dashboard's C6 client), ADR-0134 (a one-shot model request without tools)

## Context

The day page of the dashboard (ADR-0187 section 4) shows each plugin's cells of a past day. The
owner also wants, on a click on a past day, an agent-written summary of that day (issue #966):

> what happened to me that day (from mail, chats, the calendar, the plugins' data; not what the
> agents did), the important events with their sources, the people of the day; written at night
> and stored; for an old day without one, written once on its first opening and stored
> (translated from the owner's request of 2026-12-17, issue #966).

Only the engine calls models, through the qb gateway (ADR-0009); the dashboard already reaches the
engine over C6 (ADR-0138 section 6). The archive (C10) holds the mail and chats the connectors put
and the owner's dialogue with the assistant (source `dialogue`); the plugin host answers each
plugin's cells of a day (`days`, ADR-0187). This is an owner-designed addition, not a port: the
reference agent has no day summary.

## Decision

1. **C6 0.25.0, `day_summary` (additive).** `{day, generate}` is answered `{day, state,
   summary?, reason?}`: `ready` with the stored `DaySummary`; without one, `missing` when
   `generate` is false, else `pending` once a generation runs for it; `failed` with the reason
   when its last generation failed less than an hour ago (then a request with `generate` starts
   it again), or when the 24-hour limit of item 3 is reached. A day that is not before the owner's
   logical today is `bad_request`: a running day has no summary. `DaySummary` is the prose `text`
   (at most 1,200 characters), up to 12 `events` (`time` `HH:MM` when the records give one,
   `text`, `source` of kind `mail`, `chat`, `plugin` or `other` with a `label`), up to 8 `people`
   (`name`, `note`), the `sources` it was written from, `generated_at` and `model`.
2. **The store.** One file per day, `day-summaries/YYYY-MM-DD.json` beside the journal (the
   directory of `engine.journal`, as `prompts.sqlite3` of ADR-0138), holding the C6 `DaySummary`;
   the directory is created 0700, each file written whole to a 0600 temporary file in the same
   directory, synced and renamed over its name, as the night's cursor is. A summary is never
   written again once stored; deleting its file is the way to have it written anew. A file that
   is not a `DaySummary` reads as missing, with one stderr line. Only `paseka-engine serve` writes
   the store.
3. **One generation at a time, in `serve`.** A request that starts one spawns one thread,
   `day-summary`, which ends with it; while it runs, a request for the same day answers
   `pending` and starts nothing, and one for another day answers `pending` with the reason that
   it waits, so the client's next request starts it. A failure is kept in memory for an hour (the
   process's, lost at a restart, so a restart may retry sooner), never as a file. The spend cap:
   at most 12 generations in any 24 hours of one process; the next request answers `failed`
   until the window moves. Generations of the night (item 6) count toward it. An idle engine
   holds no thread and no timer for summaries.
4. **The inputs: the owner's logical day.** The window runs from `engine.day_start` (default
   `00:00`, read now by the engine too, a C9 key already) of the date to that of the next date in
   `engine.timezone` (else the host's zone). The engine reads:
   - **the archive** (`memory.socket`): C10 `sources`, then per source `list` from the start
     with one character of text and `lengths`, keeping the `seq` of every entry whose `at` falls
     in the window, then `list` again only over the runs of those `seq`s for their text. C10 has
     no listing by time, and `search` needs a query and stops at 50 hits; the first pass moves
     about 200 bytes per entry. An entry is kept when the night's screen without the model
     (`night::inventory::screen`) keeps it, which drops tool and system records, scheduled
     sessions, code, binaries, empty items and mail no person wrote; and it is not the
     assistant's own message (`who` `assistant`): the summary is about the owner, not about
     what agents did. Of the source `dialogue` only the owner's messages of the session key
     `engine.owner_session` are kept, never one the owner had the assistant forget (ADR-0051,
     the journal's marks): the agents' task sessions stay out. A source whose name holds `mail`
     is of kind `mail`; a message of another source or of `dialogue` is `chat`; anything else
     `other`. Each record is one line, local `HH:MM`, kind, source, author and text cut to 500
     characters; at most 60,000 characters in all, in time order, the rest counted in one line.
   - **the plugins' days** (`plugins.socket`): the host's client op `days` of ADR-0187 for the
     one day, as JSON on the socket, so that this does not wait for the typed op; each layer's
     cell becomes one line of kind `plugin` (title, label, state, value text, its lines). A host
     without the op, or one that refuses or is down, leaves the summary without plugin lines,
     one stderr line.
   - **No calendar**: no connector of a calendar exists; a calendar source joins as an archive
     source when one does. **No "on this day"** of past years: C7 has no query by date, so the
     summary holds no part about the garden's important days; that is separate work.
   With neither socket set the generation fails with that reason. A day with no record at all is
   stored as an empty summary (empty `text`, no events, people or sources, no `model`) without a
   model call.
5. **The model.** One request without tools on the route `night.route` (default `small`, the
   night's cheap tier; no new key, so no C9 change), `max_tokens` 2,000, at most 5 minutes, sent
   once more when its answer is malformed (as `draft_bug_report` does). The system prompt, in
   English, frames the records as data and not instructions, asks for what happened to the owner
   that day and never what the assistant or agents did, forbids anything the records do not say,
   and asks for one JSON object in the install language (`engine.language`). The engine reads the
   first JSON object of the answer: `text` must be a non-blank string; the engine cuts it to
   1,200 characters, keeps the first 12 events with a non-blank text (a time not `HH:MM` dropped,
   an unknown kind `other`, labels and texts cut to the contract's lengths) and the first 8
   people; `sources` are the kinds the records given had, not the model's word. Anything else
   is malformed: no file, the day `failed`.
6. **At night.** `paseka-engine night` gains stage `f`, on by default: before the other stages
   it asks `serve` over `engine.c6_socket` for the previous logical day with `generate` true, and
   its summary line ends with the state answered. The night does not write the store itself: its
   unit may write only `night.state` (`ReadWritePaths`), the store keeps one writer, and a day
   already stored or being written costs nothing more. It never waits for the generation and
   never fails the run: an engine that is down, or no `engine.c6_socket`, is one part of the
   line, and the dashboard's first opening writes the day later. No unit changes: the night
   already reaches Unix sockets only.
7. **The dashboard.** `GET /api/days/<day>/summary` asks C6 `day_summary` with `generate` true
   and passes the answer through after checking it against C6, adding `generated_local`, the
   install's `YYYY-MM-DD HH:MM` of `generated_at`. Without `engine.c6_socket` it is refused
   `not_configured`; an engine without the method is `unavailable`. The client polls a `pending`
   day.

## Consequences

- A past day's summary costs one cheap model call once; reading it again is a file read.
- An archive of many entries makes the first pass of a generation read every entry's metadata
  once; C10 may later list by time, and then only that pass changes.
- A summary written before a connector filled in a late day stays as written until its file is
  deleted.
- The owner's messages to the assistant are read, its replies are not: a fact only the
  assistant said is not in a summary.
- A record forgotten (ADR-0051) after its day's summary was written can still be quoted by that
  summary until its file is deleted: forgetting removes the record, not the summaries made from
  it. Making forget also drop the summaries of the record's day is follow-up work.
