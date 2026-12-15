# ADR-0033: the C6 client of `ulei-tg`: wire, timeouts, session key and owner commands

Status: accepted
Date: 2026-11-19
Affects: crates/channels, dep:rustix
Amended by: the amendments of 2026-12-06 below (the engine thread holds work while the engine is away; the drain's code `stopping` next to its text, and the turns it hands back)
Amended by: ADR-0085 (section 8: images reach the model as image blocks, so the note "You cannot
view images yet" is gone).

## Context

`ulei-tg` (ADR-0032) hands every ingress `Output` to one seam on its loop thread. Turns and the
owner commands `/new`, `/stop`, `/status`, `/model` must reach `ulei-engine serve` over C6
(ADR-0028, ADR-0031 section 4), whose texts the ingress already ports (`run_command`,
ADR-0018). The reference (`THIRD_PARTY_NOTICES.md#ref-agent`) runs the gateway and the agent in
one process: it keys sessions in `gateway/session.py` `build_session_key`, queues a busy
session's input with `busy_input_mode: queue` in `gateway/run.py`, and answers the commands in
`gateway/slash_commands.py` (`_handle_reset_command`, `_handle_stop_command`,
`_handle_status_command`, `_handle_model_command`). A C6 client already exists in
`crates/runtime-adapters`, which `ulei-channels` may not depend on (ADR-0001).

## Decision

### 1. Client

`ulei_channels::c6::Client` speaks the ADR-0008 wire on the generated `ulei-contracts` C6
types: one `POST /v1/<method>` per connection, canonical JSON, the 8 KiB head and 512 KiB body
limits, `Content-Length` framing read to the end of the stream, and the `SO_PEERCRED` check that
the engine runs as the client's effective uid before a byte is sent. It serves `submit_turn`,
`interrupt`, `status` and `set_route`; a non-200 answer is its C6 `Error`.

It is a copy of the framing of `ulei_runtime_adapters::client`, not a shared crate: a module
crate may depend only on `ulei-contracts`, which holds no logic (ADR-0001), and a third crate
for about 250 lines of framing costs more than the copy. The copy differs in its two timeouts
and in its answer checks, which cover only what the channel reads.

### 2. Timeouts

| Key | Default | Bounds |
|---|---|---|
| `telegram.engine_connect_timeout` | 2 s | The connect, as the socket's send timeout before `connect`: a Unix connect waits only while the listen backlog is full. |
| `telegram.engine_call_timeout` | 10 s | The whole call from connect to the end of the answer, as the socket's read and write timeouts. |

The call timeout is above the engine's 5 s request timeout, which also bounds its journal reads
and writes for `status` and `set_route`; every C6 method the channel calls but `turn_events`
answers without waiting for a turn. A held `turn_events` that reaches the call timeout is made
again with the same cursor (ADR-0034 section 1). A timed-out `submit_turn` is not repeated
(ADR-0028 section 2).

### 3. Session key and channel

The owner chat's session key is the reference's key of a direct chat in the default namespace,
`agent:main:telegram:dm:<chat id>` (`build_session_key`). Every turn carries `channel`
`telegram`, the reference's platform name; a deployment that wants the chat's turns to be
top-level owner turns sets `engine.main_channel` to it (ADR-0022).

### 4. Turns and commands

| Input | C6 | Owner sees |
|---|---|---|
| A turn | `submit_turn` with the turn's text as `prompt`, its `context` (absent when empty) and `new` after `/new` | Nothing here; replies are `turn_events` (ADR-0031) |
| A turn while the session runs one | The same `submit_turn`; the engine queues it (`busy_input_mode: queue`, ADR-0028 section 2) | Nothing; the client never drops a turn |
| `/new` | `status`; `interrupt` when a turn runs; the next accepted turn carries `new` true | The reset banner when the key has a running, queued or ended turn, else the new-session banner |
| `/stop` | `interrupt` | The stopped text when a turn was interrupted, else the nothing-to-stop text |
| `/status` | `status` | Session key, last activity (`since`), route, running, queue depth |
| `/model` | `status` | The route |
| `/model <alias>` | `set_route` | The switched text, or `Ошибка: ` and the engine's C6 error message |

Every reply goes out through `Outbox::deliver` as the final reply to the command message.

### 5. Failures

An engine that cannot be reached (no socket, connection refused, timeout, wrong peer uid), a
malformed answer, a C6 error answer, or a refused turn (a full queue) gives the owner one notice
where the reference answers a failed agent run (`gateway/run.py` `_handle_message_with_agent`),
as the final reply to the message, in the install language `engine.language` (C9, ADR-0114
section 3): `` ⚠️ The paseka engine is unreachable. Check on the server: `paseka doctor` `` for `en`
or an unset key, `` ⚠️ Движок Пасеки недоступен. Проверьте на сервере: `paseka doctor` `` for `ru`.
`paseka-tg` reads the key once at start through `Config::language`; another value stops the
start with the decoder's line and exit 1. The cause goes to stderr. Nothing is retried; the
process keeps running and the next message calls the engine again. The one exception is the C6
error answer of `set_route`, which `/model <alias>` shows as the reference shows a failed
switch.

### 6. Threads

`tg::Link` queues turns and commands for its `engine` thread (ADR-0032 section 2); the loop
thread never waits for a C6 call. Attachment downloads and speech to text stay inside
`Ingress::accept` on the loop thread, and this meets the rule that blocking I/O must not hold
accepting or polling:

- `getUpdates` runs on the poller thread and the engine calls on the `engine` thread; neither
  waits for the loop thread beyond the one batch the poller hands over, and Telegram keeps the
  updates queued meanwhile, so nothing is lost.
- The reference handles one update at a time: its application is built without concurrent
  updates, and `_handle_media_message` awaits the download before the next update is processed.
  The text of a turn depends on that order (coalescing, media groups, forward labels above
  transcripts), so a download or a transcript belongs before the next update of the chat.
- Each download is bounded by the media read timeout and the media cap (ADR-0017); the STT
  client is bounded by its own timeout when it plugs in as the `Transcriber`.

### 7. Dependency

| Crate | Features | Why |
|---|---|---|
| `rustix` (workspace) | `std`, `net` | The socket created with its send timeout before `connect` (`net::socket_with`, `net::sockopt::set_socket_timeout`, `net::connect`), which `UnixStream::connect` cannot do, and the `SO_PEERCRED` uid of the engine and of a socketpair peer (`net::sockopt::socket_peercred`); as ADR-0008 section 4 admits it for `crates/runtime-adapters`, already in the lock. |

### 8. Differences from the reference

| Reference (module) | Here | Why |
|---|---|---|
| `/new` rotates the session at once (`_handle_reset_command`, `reset_session`) | The new session starts with the chat's next accepted turn; a `/model` before that turn is stored with the old session, and a restart of `ulei-tg` in between forgets the `/new` | C6 0.4.0 starts a session only through `submit_turn` `new` (ADR-0028 section 1). |
| `/new` clears the conversation's queued follow-ups (`_clear_conversation_scope`) | `interrupt` drops only the queue head; the other queued turns run in the old session first | C6 0.4.0 has no method that clears a queue. |
| The `/new` banner names the model and its context (`_reset_notice_session_info`) | Header only | C6 `status` tells neither whether its route is stored or the default nor the context window. |
| `/status` shows the session id, title, creation time, context use and billed tokens (`_handle_status_command`) | The session key and the `SessionStatus` fields; the other lines are left out | C6 0.4.0 `SessionStatus` carries none of them. |
| `/stop` answers that the agent had not started yet (`_handle_stop_command`, pending sentinel) | Never | C6 `interrupt` does not tell a pending turn apart. |
| `/model <alias>` checks the model and shows its context (`_handle_model_command`) | The engine stores any valid alias; no context line | ADR-0028 section 5: qb refuses an unknown alias at the next turn. |
| A prompt over the queue cap is dropped with a log warning (`_queue_or_replace_pending_event`) | The owner gets the failure notice | ADR-0028 section 8: the caller learns that the prompt will not run, and the caller here is the owner. |
| The failure answer is `Sorry, I encountered an unexpected error.` with `Try again or use /reset to start a fresh session.` and a hint by the provider's HTTP status (`_handle_message_with_agent`) | The engine-unreachable notice of section 5 in the install language, naming `paseka doctor`, without a hint or `/reset` | The engine reaches models through qb (port map R1); the channel sees only the C6 failure, which neither a retry nor `/reset` mends, and `paseka doctor` names its cause. The owner's decision: a friend's install answers in the language it was installed in. |
| Images reach the model natively or as a `vision_analyze` description with the path (`gateway/run.py` `_prepare_inbound_message_text`, `_enrich_message_with_vision`) | The images of a turn go to the engine as image blocks with their saved paths (C6 `images`, ADR-0085); later turns see them by label through `view_image` (ADR-0184) | `vision_analyze` does not exist here: the model itself sees the image. |

## Consequences

- The `turn_events` reader takes the `TurnId` of `submit_turn` to deliver a turn's texts and
  drives the typing indicator around it.
- C6 0.4.0 carries no attachments: a photo-only turn's prompt is its image notes (section 8).

## Amendment of 2026-12-06: the engine thread holds work while the engine is away

Date: 2026-12-06

Section 5 answered every failed call at once, so a message sent while the engine restarted (an
upgrade, `systemctl restart`, a crash restart) or drained at a stop (ADR-0170 section 2) got the
engine-unreachable notice, though the engine was back within seconds. This amendment is the
follow-up ADR-0170 names under its consequences and replaces its sentences on the channel's
engine-failure text there; the reference keeps follow-ups across a gateway restart in queue mode
(`gateway/run.py` `_queue_during_drain_enabled`), and this is that behaviour for a channel in its
own process.

- **Away, not failed.** A call finds the engine away (`c6::Error::engine_away`) when the socket is
  missing, the connection is refused or closed before any byte of the answer
  (`Error::Unreachable`), or the engine answers code `internal` with a message starting `the engine
  is stopping` (its `serve::STOPPING`). No running engine took such a call, so it may be made again.
  A timeout, a wrong peer uid, a malformed answer, any other C6 error, a full queue and every
  failure of an accepted turn stay section 5's failures with their replies.
- **Hold.** A turn or command whose call finds the engine away is held by the `engine` thread,
  and so is every later one while any is held: they keep arrival order and nothing goes to the
  owner. The oldest is tried again every second; once the engine takes it, the next ones follow
  in order, so each reaches the engine once. A voice turn's transcripts are echoed when it arrives,
  not on each attempt.
- **Bounds** (`tg::Hold::DEFAULT`). A job is held at most 180 s from its arrival: the engine
  units' `TimeoutStopSec`, which covers the longest drain (150 s), and the restart 2 s after it.
  At most 20 jobs are held; a job that finds them all taken is answered at once. A job past either
  bound gets one reply instead of the engine-unreachable notice: `FailureReply::EngineRestarting`,
  `` ⏳ The paseka engine is restarting or unavailable, so this message did not reach it. Send it
  again in a minute; if this repeats, run `paseka doctor` on the server. `` for `en`, its Russian in
  the locale file `crates/channels/src/tg/restarting.ru.txt` for `ru`.
- **The channel's own stop.** Held work lives in memory only. At a stop the `engine` thread tries
  the held jobs once more and answers the rest with the same reply at once, without waiting for
  the engine. Their updates' offset is confirmed as before (ADR-0032), so a restarted channel
  neither loses them unanswered nor submits them a second time. Holding them across the restart
  instead would mean not confirming their updates, which replays the other updates of the batch
  (stash requests, notices) on the next start. A channel killed while it holds work loses it, as
  it loses any queued job.
- **Logs.** One stderr line when a job is held (with the error of the refused call), when a held
  job is handed to the engine (with how long it waited) and when one is given up (with why); each
  names the job by its message and chat, never by its text.
- Tests: `crates/channels/tests/c6.rs` (an engine away and back gets the held turns and a command
  once each in order; the drain's refusal is submitted again; the wait and the cap give the
  restarting reply; a stop answers a held turn at once in the install language; a timeout, an
  error answer and a full queue keep the engine-unreachable notice).

## Amendment of 2026-12-06: the drain's code `stopping` next to its text, and the turns it hands back

Date: 2026-12-06

The first amendment of this date told the drain's refusal by the start of its message, and a turn
the engine had queued before its drain was lost with the process. ADR-0170's amendment of
2026-12-06 adds the C6 code `stopping` (C6 0.23.0) and hands such a queued turn back unstarted.
The engine keeps answering the drain with code `internal` and its message while v0.1.0-alpha.9 is
supported, whose C6 client does not parse an unknown code (the compatibility policy of
2026-12-06), and a channel of this release may talk to an alpha.9 engine during an upgrade.

- **The code, and the text as a fallback.** `c6::Error::stopping` is the code `stopping`, or
  `internal` with a message that starts with `c6::STOPPING` (`the engine is stopping`), the
  latter marked in the code as compatibility with v0.1.0-alpha.9. `c6::Error::engine_away` is
  `Error::Unreachable` or `Error::stopping`. Any other `internal` error is a failure. The text
  match goes once the engine answers `stopping` (ADR-0170, amendment of 2026-12-06, point 1).
- **A handed-back turn is held.** A chat's reader whose `turn_events` answers the drain's error
  (`follow::Read::HandedBack`) got back a turn the engine accepted and queued but never started.
  It shows the owner nothing and gives the turn back to the `engine` thread through `link::Back`,
  a weak handle of that thread's queue, so the readers never keep the thread from its stop. The
  thread holds it as `Job::HandedBack`: among the held jobs in the order the turn first arrived,
  its wait of `Hold::wait` counted from the hand-back, within the same cap, without a second echo
  of its transcripts, and submitted again with `new` when its first submission carried it (the
  turn after `/new`). Once the link is finished, at the channel's stop, the reader gives the
  owner the restarting reply instead.
- **Exactly once.** Only the drain's error gives a turn back. A cut connection, a timeout or
  `unknown` while a turn is read still gives the engine-unreachable text, because that turn may
  have run. The engine never runs a turn it handed back, so the second submission is its only
  run. An alpha.9 engine never answers `turn_events` with the drain's text, so reading from it
  gives nothing back.
- Tests: `crates/channels/tests/c6.rs` (a handed-back turn is submitted again and answered once;
  it goes to the engine before a turn held after it; it keeps `new` after `/new`; held past the
  wait it gets the restarting reply once; the code `stopping` holds a refused turn and hands back
  a queued one as the text does).
