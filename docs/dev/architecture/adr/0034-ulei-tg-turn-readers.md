# ADR-0034: `ulei-tg` reads its turns: readers, rendering, stop and the typing thread

Status: accepted
Date: 2026-11-19
Affects: crates/channels
Amended by: ADR-0036 (`NO_REPLY_DONE` is a silence marker; `ulei-tg` reads and delivers inbox turns quietly).

## Context

`ulei-tg` submits each owner turn with C6 `submit_turn` on its `engine` thread (ADR-0033) and
must show the owner what the turn says. C6 0.4.0 serves a turn's events by cursor with a held
answer (ADR-0031 sections 2 and 3); `tg::Outbox` delivers texts and drives the typing indicator
(ADR-0032). The reference (`THIRD_PARTY_NOTICES.md#ref-agent`) renders a turn inside its gateway:
`gateway/run.py` `_interim_assistant_cb` sends interim assistant messages
(`interim_assistant_messages`, on for Telegram in `gateway/display_config.py`), the final-response
path (`_handle_message_with_agent`, `_normalize_empty_agent_response`, then
`gateway/platforms/base.py` `_process_message_background`) sends the answer, and `_keep_typing`
refreshes the indicator concurrently with every send, `_send_with_retry` back-off included.

## Decision

### 1. Readers

- Every turn the engine accepts goes to the `follow` thread of its chat, started with the chat's
  first accepted turn. The thread reads its chat's turns one at a time in the order they were
  accepted, which is the order the session runs them, so a turn's `start` never overtakes the
  previous turn's `end`. With no turn to read it sleeps in its channel's receive.
- The `engine` thread only hands the `TurnId` over; `/stop`, `/status` and the next submit never
  wait for a held `turn_events`.
- A reader calls `turn_events` with `after` 0, then with the `seq` of the last event it got,
  until `end` or `dropped`, or an empty page in `ended`, `dropped` or `unknown`. A request is
  held only for a turn the reader was given, so none is held when no turn runs.
- Wait bound: `telegram.engine_call_timeout` (ADR-0033 section 2, default 10 s) bounds each
  `turn_events` call like every other C6 call. A call that reaches it, at connect or while held,
  is closed and made again with the same `after` (ADR-0031 section 2); while a turn runs that is
  one wake-up per bound, next to the typing cadence's one per 2 s.

### 2. Rendering

| Event | Owner sees |
|---|---|
| `start` | `Outbox::turn_started`: typing from now on |
| `interim` | Nothing; typing runs on (`interim_assistant_messages` off, section 6). The event stays in the turn's events and journal |
| `final` | `Outbox::turn_ended`, then the text as the final reply to the turn's message; a silence marker sends nothing; the reply to the `(empty)` stand-in, the reference's no-response notice (`gateway/run.py`, the `"(empty)"` sentinel check), and to a blank text is held to the turn's `end`, or sent before the notice of a read that ends without one; a text shaped like a provider failure becomes its category reply (section 6) |
| `end` `completed`, `max_steps`, `halted` | `turn_ended`; the answer was the `final`, and without one nothing is sent |
| `end` `interrupted` | `turn_ended`; nothing (an interrupted run's silence is intentional in `_normalize_empty_agent_response`; ADR-0031 section 6 for a run without model calls) |
| `end` `quota_exhausted` | `turn_ended`; one final reply (port map R5) in `engine.language`, `ru` from the locale files `crates/channels/src/tg/quota_reset.ru.txt` and `quota.ru.txt`: the quota text with the reset time of `line`'s `nearest reset <YYYY-MM-DD HH:MM:SS> UTC` in the zone of `engine.timezone` (else the host's), or the text without a time when `line` gives none; the route and the raw line never reach the chat (amendment of 2026-12-24, issue 889); the turn is not submitted again |
| `end` `failed`, `context_exhausted` | `turn_ended`; the failed branch of `_normalize_empty_agent_response` over `line`: the session-storage texts when it names session storage, the busy-gateway reply (section 6) when it is qb's own busy answer (`gateway error overloaded: qb gateway busy, not the vendor`), the transient reply (section 6) when it names a transient gateway class (`gateway error unavailable:` or `gateway error overloaded:`, what the engine's resends could not mend), the auth reply (section 6) when it names the gateway's `auth` class (`gateway error auth:`) or `no_route` (`gateway error no_route:`, which qb answers once it has marked every login of the route dead, as after a skipped `qb login`), the context-window text when it names context, tokens, size, length, excess or payload, else its provider category reply (section 6); the line itself never reaches the chat |
| `end` `signals` | `refusal`: `⚠️ The model declined to answer this request.`, with ` (category: <category>)` when it names one, in place of the held reply to an empty `final`, also for a turn without `final`, else after the answer; then the outcome's text; then `model_switch`: `ℹ️ Answered by <answered> instead of <requested>.` Each its own message in `engine.language`, `ru` from the locale file `crates/channels/src/tg/signals.ru.txt`. Without `signals` the held reply goes before the outcome's text. A `signals` naming no signal is a malformed answer |
| `dropped` | Nothing |

Every reply goes through `Outbox::deliver` with its retries (ADR-0032 section 7); no event is
read again to resend it.

A silence marker is a `final` text that is exactly `[SILENT]`, `SILENT`, `NO_REPLY`,
`NO REPLY` or `NO_REPLY_DONE` (the owner inbox patch of the reference, ADR-0036) after trimming, upper-casing and collapsing whitespace, either as it is or without the
Unicode punctuation (general category `P`) at its ends, square brackets excepted; a text over 64
characters never is one (`gateway/response_filters.py` `is_intentional_silence_response`). The
owner gets no message and no other line for it, and typing ends as for any `final`. A blank text
is not a marker, and prose that mentions one is delivered. The reference checks it on the
completed-turn path of `_handle_message_with_agent` and before sending the first response of a
queued follow-up; both are this `final`, as every turn here is read to its own `final`. The
journal keeps the marker.

### 3. Engine gone

Any `turn_events` failure but the wait bound (no socket, refused, reset, a closed connection, a
malformed answer, a C6 error), and a read of `unknown` (the engine restarted and forgot the turn),
ends the read: typing ends and the owner gets the ADR-0033 section 5 notice once, as the final
reply to the turn's message. The reader then reads the chat's next turn.

### 4. Stop

`Link::finish` waits until every queued C6 call is made, then cancels every reader: the held
connection is shut down, the reader ends typing for its turn and ends, and its thread is
joined. A cancelled reader drops its `Outbox` clone, so `Outbound::finish` returns once the
queued messages are sent. A turn the engine still runs is not read again after the next start.

### 5. Typing thread (amends ADR-0032 sections 2 and 4)

The typing cadence runs on a `typing` thread of its own instead of the `outbound` thread, on
the `Clock` of the shared `Sender`, so a delivery that sleeps in `_send_with_retry` back-off or
flood pacing holds no `typing` back, as in the reference. The thread owns the per-chat
`TypingRefresh` state. The `typing` after a silent message is handed to it by the `outbound`
thread, which waits until it is sent or skipped, so it never follows the next message. In the
same way `Outbox::turn_ended` returns only once the thread has stopped the turn's refresh, and
the reader delivers the turn's final reply after it, so no `typing` of the turn reaches Telegram
after that reply.

### 6. Differences from the reference

| Reference (module) | Here | Why |
|---|---|---|
| `gateway/display_config.py` turns `interim_assistant_messages` on for Telegram, and `_interim_assistant_cb` sends each interim assistant message as a silent message | No `interim` reaches the chat, and no setting turns it back on | The owner's decision (paseka issue 659): the text between tool calls is noise in the chat; the typing indicator shows the turn is still working, and the final text is the answer. |
| The agent runs in the gateway process; there is nothing to wait for | A held `turn_events` is bounded by the call timeout and called again | The engine is another process (ADR-0031 section 2); the bound keeps a stuck socket from holding the reader for good. |
| `gateway/response_filters.py` `is_autonomous_silence_response`, the loose marker match of cron and webhook lanes | Not ported | `ulei-tg` has no such lane. |
| `gateway/run.py` `_sanitize_gateway_final_response` removes lone UTF-16 surrogates | Not ported | No counterpart: a Rust `String` cannot hold one. |
| `_sanitize_gateway_final_response` suppresses the interrupt sentinel | Not ported | No counterpart: an interrupted turn has no `final` (ADR-0031). |
| `_sanitize_gateway_final_response` redacts secrets and reduces provider failures to short categories; `_prepare_gateway_status_message` redacts a status message the same way | Ported in two places. The engine's `user_facing` in `serve.rs` ports `_redact_gateway_user_facing_secrets` and is the only redaction of turn text handed to C6: its port of the reference redactor (`redact_sensitive_text`, forced), then the seven `_GATEWAY_SECRET_PATTERNS` as the second pass, each match replaced by its group 1 and `[REDACTED]`, so a bare `Bearer <token>` becomes `Bearer [REDACTED]`. `Running::interim` runs it over each `interim` text as it appends the event, and `Running::end` over each `reaction` emoji, the `final` text and the failure `line` as it hands them to C6, so `turn_events` and `status` carry them masked. The channel's `tg/provider.rs` ports `_gateway_provider_error_reply` and `_looks_like_gateway_provider_error` with the reference's patterns, category order (auth, provider policy, rate limit, connection, generic), 400-character and 4-newline limits and marker at the start: a `final` of that shape and every failure line no section 2 branch takes become the category reply. The category replies are in the install language `engine.language` (`ru`, else `en`; ADR-0033 section 5), the commands in them the same in both. The auth reply says the model is not connected because qb is not signed in or has no working login, and gives the paseka fix to run on the server as the install account, one command a line: `qb login --config $HOME/.config/qb/gateway.toml anthropic-1`, then `XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user reload qb-gateway.service` (as `paseka doctor`'s hint, so it works after `su - <account>`, which leaves `XDG_RUNTIME_DIR` unset), then `paseka doctor` as the check, instead of the reference's "check the configured credentials"; `ru` (locale file `tg/auth.ru.txt`): the same content, that the model is not connected because the qb sign-in was not done or does not work, the two commands to run on the server as the install account, and the `paseka doctor` check. The other categories say in `ru` what the reference's texts say | Redaction runs in the engine because a class-2 crate cannot link another's redactor. The second pass's word boundaries are ASCII (`regex-lite`), so a token touching a non-ASCII letter is masked too. A failure line is categorised even when it is not shaped like an envelope, since the engine's lines (`gateway error <class>: ...`) never are. The gateway's `auth` and `no_route` classes are checked before the context branch, since a login error may name a token. The channel matches the patterns by hand: it has no regex dependency. |
| `_normalize_empty_agent_response` sends `Processing completed but no response was generated` for an empty answer after model calls | A turn without `final` sends nothing | The engine's empty-response guard turns every empty answer into the `(empty)` `final` (ADR-0031 section 3), which shows the reference's notice; a turn left without `final` is the empty response `_process_message_background` does not send. |
| The reference's gateway shows no line of its own for a provider refusal or for another model answering than the route pins | `end` `signals` shows the refusal and model-switch lines of section 2 | The owner's addition on C6 `signals` (ADR-0031): an empty refused answer would read as the generic no-response notice, and a fallback model would answer unnoticed. |
| The context branch also matches `400` with over 50 history messages | Only the wording | The channel does not know the history length. |
| The failed branch shows `The request failed: <error>` and `/reset` for every other failure | A failure line naming `unavailable` or `overloaded` shows `FailureReply::Transient`: `⚠️ Could not answer: the connection to the model broke several times in a row. It is a temporary provider failure; send the message again in a minute.`, in `engine.language`, `ru` from the locale file `crates/channels/src/tg/transient.ru.txt` | The owner's decision (2026-11-29): the engine has already resent the step, the session is sound, and `/reset` would only lose context. The line carries the C4G class, the only error kind `end` gives the channel; the text was Russian, the owner's language, and since 2026-12-17 follows `engine.language` like the other failure replies, so an English install no longer gets Russian. |
| The reference has no gateway of its own between it and the vendor | A failure line that is qb's own busy answer (`overloaded` whose message starts with qb's `GATEWAY_BUSY`, `qb gateway busy, not the vendor`) shows `FailureReply::GatewayBusy`: the local model gateway is busy, send the message again in a minute; `ru` from the locale file `crates/channels/src/tg/gateway_busy.ru.txt` | qb refuses a turn when its own turn limit is full; that is not a provider failure, and the owner should not look for one. The C4G contract has no class for it, so the channel tells it apart by qb's message prefix, as qb does. |
| A turn the gateway loses has no answer; the gateway is the agent | `unknown` gives the failure notice | A restarted engine forgets the turn (ADR-0031 section 3); the owner must learn that the message got no answer. |
| A gateway stop ends the agents running in it | A stop leaves the engine's turn running and unread | The engine outlives `ulei-tg` restarts; reading a missed turn after a start needs the followed turns kept across restarts, which no state of `ulei-tg` holds. |

## Consequences

- `ulei-tg` threads: `poller`, the loop, `signals`, `engine`, `outbound`, `typing`, `inbox`
  (ADR-0036), and one `follow` thread per owner chat that sent a turn.
- The `follow` threads read only the turns `ulei-tg` submitted; inbox turns of the owner session
  are read by the `inbox` thread and rendered quietly (ADR-0036 section 6).
