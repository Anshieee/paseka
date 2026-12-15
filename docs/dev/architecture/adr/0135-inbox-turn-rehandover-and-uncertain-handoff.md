# ADR-0135: An inbox turn taken without a report is handed over again, and an `uncertain` event goes to the agent before the owner

Status: accepted
Date: 2026-11-30
Affects: crates/engine, crates/core, crates/channels
Amends: ADR-0036 sections 5, 6 and 11, ADR-0037 section 5, ADR-0097 section 5, ADR-0099 section 3

## Context

On the owner's install an inbox event's answer never reached the owner, and the owner then got
the alerter's raw English notice about it (`paseka inbox: 1 uncertain event, 1 new. They may not
have reached the agent.` with the event's id, kind and reason). The sequence, from the inbox
store, the engine journal and the journal of the units:

1. The consumer injected a `task_result` event; its turn started and `inbox_turns` handed it to
   `paseka-tg` (ADR-0036 section 5).
2. During that turn the agent restarted `paseka-tg` with `systemctl --user restart` after a
   config change. The old process stopped in the middle of reading the turn; a turn not read to
   its end is neither sent nor reported (`tg::Inbox::finish`).
3. The new process held `inbox_turns` again a second later. The engine offers only turns not
   yet handed over, so the turn was never offered again: its answer was never sent and no
   `report_delivery` came.
4. The turn ended without a delivery; the consumer stopped renewing and, once the lease ran out,
   `recover` set the row `uncertain` (`expired-processing`).
5. The alerter (ADR-0097 section 5) sent the raw notice to the owner's chat.

The owner's rule is that nothing technical reaches the chat: a notice like this is a failure of
the machinery, not information for the owner.

## Decision

### 1. The engine offers an unreported inbox turn again (amends ADR-0036 sections 5 and 6)

`inbox_turns` answers, in this order: the oldest inbox turn of the owner session that a channel
took (its answer was written) and for which no `report_delivery` came, running or ended, as long
as it was handed over fewer than `serve::MAX_HANDOVERS` (3) times; else, as before, the oldest
inbox turn not handed over. The channel reads the turn's kept events from the first
(`turn_events` with `after` 0), sends the answer once and reports it, and the consumer acks as
section 7 of ADR-0036 says.

Why a new request means that the previous taker is gone: `paseka-tg`'s `inbox` thread is one
thread that asks again only after `take` of its last turn returned, that is after the answer was
sent and `report_delivery` answered, or after its read was lost (engine gone, turn unknown); and
a newer request releases any older hold. So a request while a turn is taken and unreported comes
from a process that restarted, or from the same thread after a lost read, which was never sent.

Edge cases:

- **A report that came and failed.** The engine marks the turn reported when a
  `report_delivery` names it while it is handed over, before it writes the delivery record, so a
  refused write (`journal write failed`) never leads to a second send. The channel may report it
  again; the report is stored as before.
- **A read that keeps failing.** At most three handovers, so a turn whose read fails every time
  (an event too large for a page) ends the loop; the consumer then settles it `uncertain` after
  the lease (section 3 hands it to the agent).
- **A send that went out before the taker died.** A process killed between Telegram's answer and
  `report_delivery` leaves the turn unreported; the next process sends it again. The window is
  one C6 call; the at-least-once rule of C1 already allows the duplicate.
- **Kept reports.** A turn is offered again only while the session keeps its report
  (`KEPT_REPORTS`, 64 ended turns); a forgotten one reads `unknown`, the channel's read is lost
  and the consumer settles it `uncertain`.
- **`is_idle`, `channel` and `free`.** Unchanged. A re-offered turn is answered at once to the
  request that would otherwise hold, so the session is not free while one waits, and `channel`
  still says whether a channel holds or follows.

### 2. The consumer does not renew past the turn's end

The consumer keeps the rule of ADR-0036 section 11: it stops renewing once the turn has ended
and leaves the row to `recover` after the lease left (at least 118 s). A channel that restarts
takes the turn again within seconds (`systemctl restart` at once, `Restart=on-failure` after
5 s), so section 1 settles it inside the lease. Renewing while a channel holds would keep a row
`processing` for good when the turn can no longer be handed over (three handovers, a failed
report), and with it every later event, since the loop follows one turn at a time.

### 3. An `uncertain` event is handed to the agent (amends ADR-0099 section 3)

At every step that reaches `recover` the consumer reads the `uncertain` events (oldest first, at
most 100) and publishes, for each one without it, one event of its own signed with the root's
producer key (`Inbox::publish_own`):

- id `inbox:uncertain:<event id>`, or `inbox:uncertain:` and the lowercase hex SHA-256 of the
  event id when that would pass C1's 96 bytes (`inbox::uncertain_event_id`); its source is
  `inbox`;
- kind `watchdog_alert`, an existing internal kind, so C1 does not change;
- `source_ts` the event's stored time, trust `untrusted-source-data`;
- payload `{"uncertain_event": <id>, "kind": <kind>, "source": <source>, "reason":
  <UncertainReason>, "created": <time>}`, never the event's payload.

The same event gives the same packet, and an id the store holds is not published again, so each
event is handed on once. An `uncertain` event whose id has the prefix is never handed on: a
handoff that itself ends `uncertain` while its event is still open goes to the alerter alone
(section 4). A failure of the
handoff never fails the step; one stderr line says when it starts failing
(`deliver::HANDOFF_FAILED`). An event already `uncertain` before an upgrade is handed on at the
first step.

`prompt::model_text` gives an event with the prefix its own policy instead of the reminder
policy of its kind, under the usual internal background header: the event named in
`uncertain_event` may not have reached the owner; look for its turn in the conversation
(`session_search` when it is out of view); if the owner still needs what it said, say the
essentials now; if it was never handled, handle it; then close it with
`paseka inbox reconcile <uncertain_event> --outcome reconciled-delivered --note "..."` and never
mention the inbox, event ids or this check to the owner; `NO_REPLY_DONE` when nothing is left
to say. The agent's `reconcile` runs as the install's account, so ADR-0099's peer check and
audit line hold as they are; the audit line names the agent's process. `reconcile` is no longer
the owner's only way out of `uncertain`: the agent closes such an event on the owner's behalf.

A handoff never outlives its event. `Inbox::reconcile` of an event settles, in the same
transaction, its handoff `inbox::uncertain_event_id(<id>)` when that is `uncertain` or `pending`
(not yet claimed): the handoff becomes `done` with the same outcome and gets its own audit line,
note `original <id> reconciled`, reason its former `UncertainReason` or `pending`. A handoff
under a claim (`leased`, `processing`) is left to its turn, which finds the event closed. When
a handoff becomes `uncertain` (an `uncertain` ack of its turn, or `expired-processing` or
`deferred-exhausted` in `recover`) and the event its payload names in `uncertain_event` is
already `done`, it is settled the same way in that transaction, the audit line naming the
store's own process. Every update that sets `uncertain` runs through one function of
`inbox`, `update_events`, which applies this rule.

`paseka-inbox serve` takes the test-only flag `--uncertain-handoff on|off` (default `on`, a
usage error without `inbox.deliver`, as the flags of ADR-0037 section 5). Only the delivery kill
test passes `off`: it counts the turns of its own events, and a handoff turn would also take
its forced kill points.

### 4. The alerter is the last resort (amends ADR-0097 section 5)

`paseka-tg uncertain` still makes one C1 `uncertain` call per run and keeps its state file and
repeat rules, but it tells the owner only of the events the agent did not settle
(`alert::direct`):

- a handoff (id prefix `inbox:uncertain:`) that is itself `uncertain`, at once;
- any other event still `uncertain` `alert::AGENT_SECS` (6 h) after it was stored: the agent had
  it and did not close it, or the handoff never ran (`inbox.deliver` off). A `deferred-exhausted`
  event takes about 3 h of offers, so the agent has at least about 3 h.

Every other `uncertain` event is with the agent: it is neither counted nor put into `reported`,
so it comes back as new once it is due. The "cannot read the inbox" notice is unchanged. The
events notice is the one sentence of ADR-0097 section 5, the count of the events the agent did
not settle and nothing of each event, and both notices are worded in `engine.language`
(`AlertSettings.language`, Russian or English, English without the key; the Russian in the
locale files `crates/channels/src/uncertain.ru.txt` and `uncertain_full.ru.txt`), the language
of the channel's own failure replies.

### 5. Deviations from the reference

| Behaviour | Reference | Why |
|---|---|---|
| An inbox turn taken without a delivery report is handed over again to the next `inbox_turns`, at most three times in all | `Bridge.tick` hands the event to the adapter in the same process that sends it; a restart loses consumer, agent and send together and `recover` settles the row | The channel is a process of its own that the agent may restart during the turn (ADR-0008, ADR-0031); without the handover the answer is lost though the turn ran. |
| The consumer hands each `uncertain` event to the agent as an internal event, and the alerter tells the owner only of what the agent left | The reference has no alerter; its operator tool settles rows by hand (ADR-0099) | An owner-designed addition: the owner's chat gets no machinery text while the agent can settle the event. |

## Consequences

- A channel restart during an inbox turn, the agent's own `systemctl --user restart paseka-tg`
  included, no longer loses the answer: the new process sends it once and the event is acked.
- The owner sees an `uncertain` event only through the agent's words, or, when the agent path
  failed, through the alerter's direct notice after at most 6 h (at once for a failed handoff).
- An answer may be sent twice when the channel dies between Telegram's answer and its report.
- Each `uncertain` event adds one turn of the owner session; the step reads the `uncertain`
  rows once more, a read the loop already pays in `recover`.
- On the first start after the upgrade, events already `uncertain` are handed to the agent; those
  older than 6 h are also counted once by the alerter.
- Changed binaries: `paseka-engine` (section 1), `paseka-inbox` (section 3), `paseka-tg`
  (section 4).
