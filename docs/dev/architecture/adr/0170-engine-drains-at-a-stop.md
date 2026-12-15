# ADR-0170: The engine drains at a stop: no turn starts, the running ones end within a bound and their outcomes are read

Status: accepted
Date: 2026-12-06
Affects: crates/engine, deploy/systemd, contract:C6
Takes over: ADR-0029 (the last section).
Amends: ADR-0029 (section 3, `serve` registers no handler), ADR-0028 (section 8, the rows on the queue across a restart and on the signals of `serve`), ADR-0042 (sections 6 and 7, the engine's stop), ADR-0008 (section 3, the status of the code `stopping`)
Amended by: ADR-0033 (amendment of 2026-12-06: the channel holds an owner message refused during the drain and submits it once the engine is back, instead of the engine-failure text); the amendment of 2026-12-06 below (C6 0.23.0: the code `stopping`, which the clients read now and the engine answers once v0.1.0-alpha.9 is no longer supported; a queued turn is handed back unstarted instead of lost with the process)
Relates to: ADR-0037 (windows 3 and 5: a turn cut by an engine restart ends `uncertain`), ADR-0036 (the delivery loop and its tick), ADR-0140 (section 3, a detached turn the engine stopped with it), ADR-0102 (background jobs), ADR-0114 (`deploy/bootstrap.sh` waits for the owner's turn before it restarts the engine)

## Context

`paseka-engine serve` registers no signal handler (ADR-0029 section 3): SIGTERM ends it at
once. A turn reaches the journal in one transaction at its end (ADR-0037 fact J), so a turn
running at that moment leaves nothing, its reader gets a cut connection, and an inbox turn cut
so ends `uncertain` until the owner reconciles it (ADR-0037 windows 3 and 5). A turn that ended a
moment before can be lost to its readers as well: the channel may not have read its last event or
reported its delivery yet, and the delivery loop reads the report of its turn once a tick (2 s,
ADR-0036); after the restart the report is gone and the turn reads `unknown`.

The engine is restarted by `deploy/install.sh` on an upgrade, by every run of
`deploy/bootstrap.sh` and by systemd at any time. Since wave 1 the bootstrap waits up to 120 s
while `paseka status` shows an owner turn running or queued before it restarts the engine, but a
turn that starts after that check, a turn of another session and a detached turn are still
killed, and so is the outcome of a turn that just ended. On 2026-12-06 a rerun of the bootstrap
killed a turn (`last turn: ... ended, outcome not kept`).

The units leave `KillMode=` at its default, `control-group`: a stop sends SIGTERM to every process
of the unit at once, so even an engine that waited would lose the running turn's terminal
commands and helpers.

The reference stops its gateway through `gateway/run.py` `shutdown_signal_handler`, which
schedules `runner.stop()`, and resumes an interrupted session at the next start
(`gateway/session.py` `mark_resume_pending`, `gateway/run.py` `_schedule_resume_pending_sessions`).
Its consumer, agent and channel are one process. Here they are three (ADR-0036 section 11): the
owner inbox and the channel outlive the engine and have to read what it finished, and a detached
turn is never resumed (ADR-0140 section 3). A stop therefore cannot be a port of one runner's
stop; this record is the owner's fix of the restart, a deviation recorded in section 7.

## Decision

### 1. Signals

- `serve` registers SIGTERM and SIGINT once it has bound its socket, before its ready line, the
  way `run` does (ADR-0029 section 2): `signal-hook`'s pipe handler writes to a Unix socket pair
  whose reader, a thread named `signals`, sleeps in `read`, so there is no timer and no idle
  wake-up. SIGHUP keeps its default action, as do both signals before the registration, while
  nothing runs yet.
- The first of them drains the server (`serve::Stopper::drain` with `serve::Drain::DEFAULT`,
  sections 2 to 5); later ones change nothing. Once the drain returns, the thread takes the
  journal's writer, so that no write of another thread is cut, writes `paseka-engine: stopped`
  (with the number of turns cut, when there are any) and exits 0. Under the units'
  `Restart=on-failure` an exit 0 restarts nothing, as the death by SIGTERM did not.

### 2. No turn starts

From the drain's start, decided under the lanes lock:

- `submit_turn`, `rerun_detached` and `answer_detached` answer the C6 error `internal` with
  `serve::STOPPING` ("the engine is stopping; send it again once the engine is back"). The
  channel answers the owner with its engine-failure text, as it does while the engine is down.
- `inject` is refused as by a busy owner session (`accepted` false, `retry_after_s` 15), before
  any delivery record is written, and `is_idle` answers busy. The delivery loop `retry`s the event
  (ADR-0036 section 2): it stays `pending` in the inbox and is claimed after the start with the
  next `attempt` and no record, so it runs once, as a new turn (ADR-0037 section 3, step 3). C6
  needs no change: a free owner session already includes that the runtime can deliver the turn's
  answer. An `inject` accepted before the drain started has started its turn, which the drain
  waits for (sections 3 and 5).
- A turn queued in a session does not start, neither when the running turn ends nor when it is
  detached. It stays queued until the process ends; its reader's held `turn_events` is cut then,
  and the channel tells the owner the engine was unreachable. ADR-0028's row on the queue across a
  restart stands.
- Every other method is served as before, the ones the readers need among them: `turn_events`,
  `inbox_turns`, `report_delivery`, `status`, `interrupt`, `steer_turn`.

### 3. The running turns end within a bound

- The running turns are the attached turn of each session and the detached turns without an
  ending (ADR-0140). They go on to their end until `bound`, 120 s: the wait the bootstrap gives
  the owner's turn.
- At the bound every attached turn still running is interrupted as C6 `interrupt` interrupts it:
  its tool groups get SIGTERM and, after 1 s, SIGKILL, and its gateway turn is cancelled. It ends
  `interrupted`, journaled with every message it has (ADR-0029 section 2), and its readers get
  its `end`. The drain gives them `unwind`, 10 s.
- A detached turn is not interrupted: an `interrupted` detached turn can be run again only by the
  engine that holds it. Left running, it ends with the process, and the next start ends it `lost`
  with its fixed text (ADR-0140 section 3), as before.
- Background jobs (ADR-0102) are not waited for; the next start ends them `lost`, as before.

### 4. The outcome is read

- A turn's outcome is kept once its reader took it. For an inbox turn that is a `status` answer
  that carried its stored delivery: the delivery loop settles the event by that answer (ADR-0036
  section 7). For any other turn it is a `turn_events` page that holds its last event, `end` or
  `dropped`: a held page counts once it is written; an immediate one is written by the accepting
  thread after the call returns, which the drain waits for (section 5).
- Each turn that ended less than `handoff`, 15 s, ago is waited for until its outcome is read:
  the channel sends the answer and reports its delivery, then the delivery loop's next tick reads
  it. This also covers the turn that ended just before the signal, which is when the bootstrap's
  wait lets the restart go.
- A turn nobody reads, of a caller that does not follow its turns or an inbox turn whose channel
  went away, costs at most `handoff` after its end.

### 5. The end

- Once no turn is waited for and no outcome is pending, the drain waits for the connection the
  accepting thread is serving, at most `linger` (`serve::READ_TIMEOUT`, 5 s), then marks the
  server stopped: the accepting thread closes every later connection unserved. Its client sees a
  closed connection, as from a stopped engine: the delivery loop replays or retries (ADR-0037
  section 1, fact C), and the channel connects again.
- The three conditions are checked together under the lanes lock, so an `inject` between its
  free check and the start of its turn keeps the drain waiting.
- The longest drain is 120 + 10 + 15 + 5 = 150 s. Idle, with every ended turn read, the engine
  exits at once.

### 6. The units

`deploy/systemd/paseka-engine.service` and `deploy/systemd/system/paseka-engine.service` set:

- `KillMode=mixed`: SIGTERM goes to the engine alone, so the running turn's tools go on; SIGKILL
  goes to every process of the unit still left once the engine exits or the timeout passes.
- `TimeoutStopSec=180s`: the longest drain and 30 s to spare.

The bootstrap's wait before a restart stays, as a second guard.

### 7. Deviations from the reference

These rows replace ADR-0028 section 8's row "`serve` ends at once on SIGINT and SIGTERM".

| Behaviour | Upstream | Why |
|---|---|---|
| SIGTERM or SIGINT drains `serve`: no turn starts, the running turns end within 120 s, the attached ones left are interrupted, every ended turn is waited for until its reader took its outcome, then the process exits 0 | `gateway/run.py` `shutdown_signal_handler` schedules `runner.stop()` | The owner inbox and the channel are processes of their own (ADR-0036 section 11) that outlive the engine; a turn is finished for them only once they read it, and the restarts of an install or a bootstrap must not cut a turn. |
| An inbox event offered during the drain is refused and stays in the inbox; a turn queued in a session does not start and is lost with the process | `gateway/run.py` `_queue_during_drain_enabled` keeps follow-ups across a gateway restart in queue mode | The inbox is durable and offers the event again after the start; the engine's queue is in memory (ADR-0028 section 8). |
| A detached turn still running at the bound is left to the next start, which ends it `lost` | `gateway/session.py` `mark_resume_pending`, `gateway/run.py` `_schedule_resume_pending_sessions` resume an interrupted session at the next start | ADR-0140 section 3: running it again unasked could repeat its side effects. |

## Consequences

- A rerun of the bootstrap, an upgrade and a stop no longer cut a turn that ends within 120 s,
  and they let its reader take its outcome: the owner gets the answer, the inbox settles the
  event by its delivery instead of `uncertain`. An attached turn longer than that is journaled
  with what it did.
- A stop with a turn running takes up to 150 s; an idle stop is as fast as before.
- An owner message that arrives during the drain is refused with the engine-failure text, as it
  is while the engine restarts. The channel could keep it and submit it once the engine is back:
  a follow-up of `crates/channels`.
- Follow-up: in the root mode the bootstrap also restarts `qbd.service` and the account's
  `qb-gateway.service` on a change, and `user@<uid>.service` when the account joins qb's group.
  A qb restart cuts the model call in flight, so the running turn fails, and the drain cannot
  help; a restart of the user manager stops the inbox and the channel, and a user engine unit
  with them under the manager's own stop timeout. Those restarts should come after the engine
  has drained (stop the engine first, restart qb, start the engine), or the engine should retry
  a step whose gateway went away.
- ADR-0042 sections 6 and 7 name the default stop timeout and SIGTERM with no handler as the
  engine's stop; for the engine they read as this record now.
- Tests: `crates/engine/tests/drain.rs` (the built binary: SIGTERM during a turn keeps its outcome
  and exits 0 within the bound, SIGTERM or SIGINT while idle exits at once, an event offered
  during the drain runs once after the restart; the library server: the bound interrupts an
  attached turn, the drain waits for an ended turn's last event and for an inbox turn's delivery
  to be read).

## Amendment of 2026-12-06: the code `stopping`, and a queued turn is handed back

Date: 2026-12-06

Section 2 refused a call that would start a turn with the code `internal` and the message
`serve::STOPPING`, and the channel told the drain from a failure by the start of that message
(ADR-0033, amendment of 2026-12-06): a reworded message would turn every held owner message back
into the engine-failure text. And a turn queued in a session before the drain began stayed queued
until the process ended, so its reader's `turn_events` was cut and the owner got the
engine-unreachable text for a message the engine never ran, while the channel held every message
sent during the drain itself. Since v0.1.0-alpha.9 an upgrade has to work while one component
already runs the new binary and another still runs the old one (the compatibility policy of
2026-12-06, baseline v0.1.0-alpha.9), so each change below keeps the wire an alpha.9 component
reads.

1. **C6 0.23.0: `ErrorCode` `stopping`, status 503** (`Service Unavailable`; ADR-0008 section 3
   gains the row). It says that the runtime drains at a stop and took nothing, so the call may be
   made again once it is back. The clients of this release read it: the channel's
   `Error::stopping`, and the status maps of the core's and the runtime adapters' C6 clients.
   The engine does not answer it yet. The C6 client of v0.1.0-alpha.9 parses the code into a
   closed enum and takes an unknown code as a malformed answer, so its channel would answer an
   owner message refused during the drain with the engine-failure text instead of holding it.
   The engine therefore still answers `submit_turn`, `rerun_detached` and `answer_detached` from
   the drain's start with code `internal`, status 500 and the unchanged `serve::STOPPING`
   (`serve::DRAINING`), and the channel takes `internal` with a message that starts with
   `the engine is stopping` as it takes `stopping`, a fallback marked as compatibility with
   v0.1.0-alpha.9; the C6 schema says so under `ErrorCode`. Once v0.1.0-alpha.9 is no longer
   supported, the engine answers `stopping` and the text match goes, in one change amending this
   record. `inject` stays refused as by a busy owner session (section 2), which the inbox
   already retries.
2. **A queued turn is handed back.** When the running turn of a session ends during the drain, or
   is detached, the session's queued turns do not start: they leave the queue as handed back
   (`Lane::hand_back`), one stderr line each, and none of them ever runs in this process.
   `turn_events` naming such a turn answers the drain's error with `serve::HANDED_BACK`, which
   starts as `serve::STOPPING` does, at once, and a held one is woken with it; `status` reads the
   turn `unknown`, as a turn the engine no longer holds. The drain waits for each turn it handed
   back less than `handoff` ago until such an answer was written, as it waits for an ended turn's
   last event (section 4). The hand-back happens when the running turn ends, not at the drain's
   start, because a session's reader reads its turns in order: it comes to the queued turn right
   after the running one, which is when the wait for it begins. The start line counts the queued
   turns as `{n} queued turns are handed back unstarted`. An alpha.9 channel takes the answer as
   a failed read and gives the engine-unreachable text, as it did for the cut connection.
3. **Exactly once.** The engine never starts a turn it handed back, and its queue goes with the
   process. The caller submits such a turn again only on the drain's error, never on a cut
   connection or a timeout, after which the turn may have run (ADR-0033, amendment of
   2026-12-06, second part). So a turn runs once: on this engine before the drain, or on the next
   one after its second submission. A hand-back lost on the wire leaves the turn unrun and the
   owner with the engine-unreachable text, as before: lost, never doubled. An alpha.9 engine
   never answers `turn_events` with that text, so a channel of this release reading from it
   resubmits nothing: its queued turn is lost with the process, as in alpha.9.
4. **Handed back, not kept.** The engine's queue is in memory (ADR-0028 section 8). Keeping it
   across the restart would need a journal table of queued requests, a journal migration, and an
   idempotency key shared with every caller, because a caller whose read was cut cannot tell
   whether its turn still runs after the start; the restarted engine would also run a message the
   owner may have followed up meanwhile. The callers outlive the engine, and the channel already
   holds work for an engine that is away, in order and within its bounds (ADR-0033): handing the
   turn back reuses that hold and persists nothing, so the journal stays at version 12 and both
   releases read it.
5. **Limits.** A queue behind an attached turn that did not unwind within `unwind` is not handed
   back and dies with the process, as before. A handed-back turn whose caller never reads it costs
   at most `handoff`.

This replaces section 2's third bullet on a queued turn, the first sentence of the consequence on
an owner message that arrives during the drain, and section 7's second row, which now reads:

| Behaviour | Upstream | Why |
|---|---|---|
| An inbox event offered during the drain is refused and stays in the inbox; a turn queued in a session is handed back unstarted to its caller, which submits it again once the engine is back | `gateway/run.py` `_queue_during_drain_enabled` keeps follow-ups across a gateway restart in queue mode | The inbox is durable and offers the event again after the start; the engine's queue is in memory, and the channel, a process of its own, holds the turn across the restart (ADR-0033). |

Tests: `crates/engine/tests/drain.rs` (the built binary: a turn queued behind the running one is
handed back to its held reader with `serve::HANDED_BACK` once that turn ends, never runs, and the
engine exits 0 once both were read; the library server: the drain waits for the hand-back to be
read; the drain's answers keep code `internal`, status 500 and the text of v0.1.0-alpha.9),
`crates/channels/tests/c6.rs` (ADR-0033), `crates/runtime-adapters/tests/c6_client.rs` (the
`stopping` fixture with its status) and the drain check of `ci/units_run.py` (the refusal and the
hand-back under systemd, by their status, code and text).

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0029: signals of `paseka-engine run` through `signal-hook`

- Section 1: `signal-hook` 0.4 without default features, declared once in the workspace. The engine
  forbids `unsafe`, std has no signal API, and the signal functions of `rustix` are `unsafe`;
  `low_level::pipe::register` installs a handler that only sends one byte on a socket. `paseka-tg`
  (ADR-0032) and `paseka-connectors serve` (ADR-0056 section 4) use the same crate in the same way:
  one socket pair, one reader thread `signals`, no timer and no idle wake-up.
- Section 2, `paseka-engine run`: before the turn starts, SIGINT, SIGTERM and SIGHUP get that
  handler. The first of them fires the turn's interrupt handle, as the C6 `interrupt` does (the
  reference's one-shot mode calls `request_hard_interrupt`): the running tool groups get SIGTERM
  and after 1 s SIGKILL, the local gateway stream ends, and the turn's thread cancels the gateway
  turn at qb as it unwinds. A first MCP connect that waits for a retry ends at once. The turn ends
  `interrupted` and is journaled with every message it has, the input included.
- The process then exits 130 with the line `paseka-engine: the turn was interrupted`. No tool
  process group outlives it: a tool call returns once its group is gone, or 2 s after the SIGKILL.
  Later signals change nothing. A signal that arrives before the handler is registered, while the
  arguments and the config file are read, has its default action.
- Section 3, `serve` without a handler, is what the decision above replaced.
