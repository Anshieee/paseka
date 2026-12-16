# ADR-0140: The background head: a long owner turn goes on as a hive card, and a new head takes the chat

Status: accepted
Date: 2026-12-01
Affects: crates/engine, crates/core, crates/channels, crates/hive-mcp, hive-py, contract:C2, contract:C6, contract:C8, contract:C9
Takes over: ADR-0149 (the last section).
Relates to: ADR-0028 (C6 session methods: one turn at a time, no steer), ADR-0102 (the owner call
budget and the engine's background jobs), ADR-0068 and ADR-0071 (the hive and its typed tools),
ADR-0036 and ADR-0135 (the owner inbox's delivery into the session), ADR-0093 (remote MCP servers),
ADR-0095 (disputes of hive cards), ADR-0138 (core prompts in a store), `hive-py/hive/LIVE_STEER.md`
(the hive's steer of a running head without a kill)

## Context

An owner turn runs to its end while the chat waits: a session runs one turn at a time (ADR-0028
section 1) and the owner's next message queues behind it. ADR-0102 bounds one tool call of such a
turn and offloads a long `terminal` call into a background job, but a turn that is long for other
reasons (many steps, long thinking, waiting on a card) still holds the chat. The old workaround was
a prompt rule ("delegate anything that can hang") plus a short limit after which the assistant was
cut off. It is unknown in advance whether a request is long, so the rule both delegates small work
and lets large work block the chat.

The owner's design (2026-11-27 and 2026-11-30):

- Instead of cutting a long turn off, the running turn goes to the background without being
  interrupted, and a new head takes its place in the chat with exactly the same context.
- The background turn goes to the hive board as a card, so that no new kind of entity appears.
  There is then no split of requests into long and short: it happens by itself.
- The flow:
  1. The owner gives a task.
  2. When the assistant sees that the task is clearly big, it creates a card at once and says that
     the result will come later.
  3. When it cannot tell how long the task will take, it does the work itself, as well as it can,
     without looking at a timer. The main agent has every tool from the start, web search and the
     browser included.
  4. The machinery waits for the answer. When the time is over, the head goes to the background and
     a new head grows in its place, with the full context and a message that the task went to the
     hive; the new head says that the task is running and that it will report when it is done.
- N, the time after which a turn goes to the background, is a setting; the owner's value is
  90 seconds: a turn that finishes within a minute answers inline, and only genuinely long work
  is detached.
- N counts from the turn's start (the assistant answers nothing at the start, so the start of the
  turn and the start of the wait are the same moment).
- The card is created with a proper description of what it does, and the hive's standard handles
  reach it: a nudge, and a judge if the owner wants to assign one.
- Earlier the owner asked that MCP tool schemas not ride in every request but only when a server
  is in use (2026-11-27): the browser server alone added about 41 tools to each request. The
  browser therefore left the owner turn and runs today only in a separate one-shot turn.

Who decided what (2026-12-01):

- The owner delegated the technical questions of this record to the assistant as product owner;
  only product questions go to the owner.
- The owner decided two product questions. Every message to the owner goes through the active
  head, and any head of the hive, however it was created, must be able to ask the owner a
  clarifying question, its card waiting in the waiting column with the status "waiting for the
  owner's answer" (sections 3 and 11). A background task is a hive card, and the hive's card limit
  applies to it, with no smaller cap of its own; a turn already working takes its slot outright,
  and the hive must guard against several such tasks at once overloading the host (sections 3
  and 4).
- The product owner decided the rest on that delegation: the hand-off line (section 2), the card
  class and its defaults, its title and description (section 4), the "now in the background" block
  (section 2), which turns detach (section 1), the steer through the hive's existing delivery
  (section 6), lazy MCP servers (section 7), the prompt's wording (section 8), and on the owner's
  answer about the card limit the one overload rule shared by detached turns and urgent cards, its
  slot taken through the urgent lane (sections 3, 4 and 9).

What the code has today, and what a detach has to respect:

- The engine's lane holds at most one running turn per session and a FIFO queue
  (`crates/engine/src/serve.rs`, `Lane`, `MAX_QUEUE`); `submit` starts a turn only when the lane has
  none running.
- A turn reads the session's history at its start and appends its messages once, at its end, under
  the turn number it took at its start; a second append of the same number fails with `StaleTurn`
  (`crates/engine/src/journal.rs`). A compaction inside a turn archives the session's whole live set.
  So two turns of one session must never be in flight against the same journal session.
- The channel reads each accepted turn's `turn_events` in acceptance order, one turn after the other
  (`crates/channels/src/tg/follow.rs`): a reply of a newer turn is not shown before the older turn's
  `end`.
- Reactions are emitted at the turn's end; interim texts stay in the turn's events and only its
  final text goes to the chat (ADR-0034 section 2).
- C6 has no steer (ADR-0028 section 8); `interrupt` stops the session's running turn only.
- The hive starts every run itself; an external executor is sent a job by the dispatcher and polled,
  and its run holds no slot. There is no way to register a run that is already running, and a card
  on an external executor refuses a steer.
- The hive steers a running head without a kill (`hive-py/hive/LIVE_STEER.md`): the runner hands
  the steer's text to the head over its live channel and journals `steer_queued` and `steer_live`,
  and the dispatcher waits for the head to take it (`steer_waits`) instead of stopping the run.
- A card whose head disputes the task waits `blocked` for its author's decision (`disputed`,
  ADR-0095), shown in the board's column `waiting`; a head's report line `RESULT: needs-owner`
  says what the owner must do.

## Decision

The owner's points above are decided, and so is every question of the mechanism, by the owner or
on the owner's delegation as listed in Context. This section fixes the mechanism.

### 1. Which turns go to the background, and when

- A turn goes to the background (is *detached*) when it is still running N seconds after its start.
  N is the C9 key `engine.detach_after`, seconds, default 90; 0 turns the detach off and keeps
  today's behaviour.
- Only top-level owner turns detach: origin `TopLevelOwner` in `paseka-engine serve`. Turns of inbox
  events (a card result being retold among them), of other channels and of `paseka-engine run` keep
  their session as today.
- The engine detaches, not the model: no tool, prompt rule or model step decides it, and the model
  is not told about a timer.
- A turn that ends before N is an ordinary turn. A turn that the assistant hands to the hive on its
  own (point 2 of the flow) ends with its reply and is an ordinary turn too.

### 2. The detach

At N the engine first registers the turn's card, which takes a hive slot at once (sections 3 and 4).
Then the engine, under the lanes lock:

1. Takes the running turn out of the owner session's lane without stopping it. Its thread, its
   in-memory messages, its model call in flight and its tool calls in flight go on unchanged: the
   turn is not restarted and nothing it already did runs again.
2. Re-homes the turn on a background session of its own in the journal, a child of the owner
   session that records the parent session and the detached turn's id. From here on the detached
   turn appends and compacts only there; it never writes the owner session. This is what keeps the
   journal invariant of the Context: the owner session again has at most one turn in flight.
3. Appends to the owner session, as one completed turn, the owner's input of the detached turn and
   the hand-off as the assistant message. The next turn of the owner session therefore has the
   request and the hand-off in its history.
4. Emits on the detached turn's `turn_events` a new terminal event `detached` with the card id and
   the hand-off, so that the channel shows the hand-off and its reader moves on to the next turn.
5. Starts the owner session's next queued turn, if any. Its model and context are those of the owner
   session; the new head is simply the owner session's next turn.

The hand-off is a fixed line in `engine.language` that names the card and says that the task went
to the hive and its result will come; the machinery writes it, with no model call, so the chat has
it within N. The owner's next message starts a turn at once and is answered without waiting for the
detached turn.

Each owner turn's context carries a block "now in the background": for each detached turn of the
session its card, what it does, how long it has run and its last step. The active head answers "how
is it going" from it and steers the turn through the card (section 6).

### 3. The detached turn

- It runs with the same model, route and tools it had, to its own end. The owner call budget of
  ADR-0102 bounds the calls of an attached owner turn only; after the detach it no longer applies,
  and the calls the turn already offloaded stay background jobs.
- Every message to the owner goes through the active head. After the detach the turn writes nothing
  to the chat: its interim texts are not sent, its reactions are not emitted and its tools that
  message the owner directly are off. Its final answer is the card's result (section 5), which the
  active head retells; a question it has for the owner goes through its card (section 11).
- A detached turn has no cap of its own. Its card is an ordinary hive card and holds a slot of the
  hive's common slot limit. The limit lives in the hive; the engine keeps no number of its own in
  code or config.
- The common slot limit is one count of every run holding a head slot of the hive's task lane:
  ordinary head runs, urgent cards' runs and `turn` cards of detached turns alike. An ordinary start
  needs the count below `concurrency`. A start through the urgent lane needs it below `concurrency`
  plus the urgent headroom, the hive's constant `URGENT_HEADROOM` (2; no config key, nothing the
  engine reads). The headroom is shared by both kinds and bounds no number of urgent cards: urgent
  runs fill free ordinary slots first, and ordinary cards never use the headroom.
- A detached turn is already running, so it never waits for a slot: at the detach its card takes one
  unconditionally, the way an urgent card takes one, through the hive's existing urgent lane
  (`hive-py/hive/dispatcher.py` `urgent_room`, `urgent_bypass`, `record_urgent`, `URGENT_SLICE`),
  not a mechanism of its own (section 4).
- One overload rule covers every start through the urgent lane, a detached turn's registration and
  an urgent card's launch alike. Whenever the count is above `concurrency` plus the headroom, the
  newest head holding its slot through the urgent lane is hard-stopped and its card goes back to
  the queue ahead of ordinary cards with its context kept. An urgent card that has not started is
  simply not started and stays first in the queue; only a detached turn, already running, is
  registered and then stopped. The card starts again as soon as the count is below the limit,
  before any ordinary card. The count therefore never stays above `concurrency` plus the headroom,
  and an ordinary head is never stopped by this rule. A stopped `turn` card keeps its background
  session and the stopped turn's journal; the engine runs it again as a new turn of that background
  session, which may resume from the stopped turn's recorded steps instead of starting over where
  that is cheap. The stop is a guard against overload and must be rare.
- An engine stop or restart ends the detached turn with the engine. The journal is the source of
  truth across restarts: it keeps a record of each detached turn with the end of its last run. At
  the next start the engine ends every detached turn whose record has no end as `lost`: its
  background session gets the turn's request and a fixed text in `engine.language` as one turn,
  and its record that text as its answer. That result is delivered as any other, through the
  executor's `get`, so the owner always hears of it. A lost turn is never run again
  automatically: `rerun` refuses it.
- A run of a detached turn that ends `completed` without an answer (none, a blank one, or the
  `(empty)` stand-in of a model that kept answering nothing) does not end the turn. The engine runs
  the turn once more, as a new turn of its background session with the owner's original message as
  its input, and the turn stays running meanwhile, so the executor's `get` keeps exiting 2. The
  turn's journal record keeps that it had this run (column `unanswered_rerun`, beside the fields of
  C8 `Detached`), so a turn gets it once whatever restarts. When a run ends so a second time, the
  turn ends `failed` with a fixed line saying the model gave no answer twice. `get` marks every
  ended turn without an answer `failed`, and the hive ends its `turn` card as a failure, never
  done (`hive-py/hive/RESULTS_AND_GATES.md`, Turn cards).

### 4. The card

- The engine creates the card at the detach through the hive's typed tools (ADR-0071), with a new
  call that registers a run already running and takes its slot in one step, instead of asking the
  dispatcher to start one. Under the dispatcher's lock the call takes the slot through the urgent
  lane, as an urgent card's launch does, and always registers: it creates the card `running`, its
  run belonging to the executor `engine` with the detached turn's id as the run's job id and holding
  that slot until the run ends. The overload rule of section 3 then applies to it as to any urgent
  start. Unlike the run of any other external executor, a `turn` card's run holds a slot.
- Card fields: `goal` is the owner's words verbatim; `details` names the owner session and the
  detached turn's id. The card is registered with the first words of the owner's message as its
  title and description; the cheapest model tier of the qb gateway then writes the title and the
  description from the owner's message and the steps done so far, and they replace the first words
  when that call returns. A failed call leaves the first words.
- The engine reaches the typed tools as its MCP server named `hive` (`[engine.mcp.hive]`); without
  that server no turn detaches. The card is registered before the detach commits: a refused or
  failed registration leaves the turn attached, said in one stderr line, and a turn that ended,
  was interrupted or lost its seat meanwhile stays attached and its card is withdrawn with
  `hive_cancel`. The title and description of the cheap tier come from the gateway's route alias
  `small` with the owner's message, the turn's interim texts and the tools it called so far, and a
  second `hive_register_turn` of the same turn sets them; without that route the first words stay.
- The hive's executor `engine` runs `paseka-engine turn [--config PATH] VERB JOB [--json]`, JOB the
  detached turn's id, over C6: `get` exits 2 while the turn runs and, once it ended, 0 with
  `{"text", "files": [], "failed"}`, the answer, or a fixed line of its outcome with `failed` true
  when the turn ended without an answer; `status` prints `state`, `step`, `elapsed_s`,
  `last_tool`, `card` and `session`; `cancel` is `interrupt` with the turn;
  `rerun` is `rerun_detached`; `steer` reads the steer's text on stdin and is `steer_turn`
  (section 6), exit 0 once the text is queued or the turn holds it already and 1 when it is
  refused; `answer` reads the owner's answer on stdin and is `answer_detached` (section 11), exit 0
  once that turn started; any other verb exits 1.
- The card belongs to its own class `turn`, one owner-visible card per detached turn: the same model
  as the turn, no judge and no ladder (no escalation to another model).
- The dispatcher never starts or re-dispatches a `turn` card's run itself; it learns the run's
  state from the engine (C6) and journals it as for any run. After an overload stop (section 3) it
  asks the engine to run the card again when a slot frees.
- When a detached turn ends, the engine tells the hive with `hive_turn_ended` (C2, `turn_id` the
  turn's id; `hive.py turn-ended JOB`): the hive marks the active run of the `turn` card whose job
  is JOB due and wakes its dispatcher, whose next pass polls that run with `get` at once. A repeat
  changes nothing; a job of no `turn` card and a run that already ended are refused. The engine
  calls it once per end, on the thread that ran the turn, right after the end is recorded in memory
  and the journal, so `get` already answers the end, and outside the lanes lock; a run without an
  answer that the engine runs once more (section 3) is no end and sends none. The turns the engine
  ends `lost` at its start are told on a thread of their own, so the server starts without waiting.
  Connecting to the hive and its answer each wait at most 5 s (`hive::TURN_ENDED_TIMEOUT`); the
  call holds up no journal write, no turn of any session and no drain. A runtime without the `hive`
  server, a refused call and a failed one each write one stderr line and change nothing else.
  Polling stays the fallback: without the notice (a failed call, no listening dispatcher) the
  dispatcher still polls the run every `poll_s`.
- The standard handles reach the card, through the engine:
  - inspect shows the detached turn's state, step, elapsed time and last tool;
  - cancel interrupts the detached turn by its id (C6 `interrupt` gains a target turn) and the card
    ends cancelled;
  - nudge and steer deliver their text into the detached turn (section 6);
  - a judge can be assigned to the card after its creation (`accept_review`); the card has none by
    default.

### 5. The result

- When the detached turn ends, its final answer (or its `interrupted`, failed or `lost` outcome) is
  written as the card's result, and the hive delivers it to the owner inbox as one event, by the
  existing card-result path (kind `task_result`, idempotent by its event id).
- The hive reads the result with the executor's `get` on the pass that follows the engine's end
  notice (section 4), sent for every end including `lost`, or, without one, on its next poll of the
  run within `poll_s`.
- The owner session's current head receives the event when the session is free and tells the owner
  the result, as it does for every card today. It does not run the task again unasked.
- A result is delivered once: the card's result is written once, and a re-published event with the
  same id changes nothing (C1 idempotence).

### 6. Steer of the detached turn

- The steer and the nudge of a `turn` card use the hive's existing steer delivery without a kill
  (`hive-py/hive/LIVE_STEER.md`), not a mechanism of their own. The hive journals the steer as for
  any card, hands its text to the engine, journals `steer_queued` once the engine accepted it and
  `steer_live` once the turn took it; the dispatcher waits for `steer_live` (`steer_waits`) and
  never stops or restarts the run (section 4).
- The engine's side is one thin C6 method: it delivers a steer's text into a running turn by the
  turn's id, and the turn's next model request carries it after the results of the tool calls in
  flight, without interrupting the model call or tool call in flight; a model step that would end
  the turn takes it as one more step instead. It answers once the text is queued; a turn that has
  ended or not started refuses it. A text the turn already holds, queued or in its journaled
  conversation (a turn run again after an overload stop), is acknowledged and not added again.
  The text lands in the turn's own journal session, a detached turn's background session.
- The engine does not port the reference's own steer.

### 7. Tools of the owner turn

Deferred by the owner and not implemented (issue:ee8d6abbc02dc000a20d): the engine has no lazy
MCP servers; every configured server's tools are registered when a run starts (ADR-0026). When it
is taken up, the owner turn has every tool from its start, web search and the browser included,
and the engine ports the reference's lazy servers (`tools/mcp_tool.py` `_resolve_server_lazy`,
`_register_from_cache_sync`, which ADR-0026 did not port): a server's schemas are cached, the
turn's request names the server, and its schemas join the request from the step that uses it.

### 8. The prompt

- The assistant's prompt states the flow: a clearly big task goes to a card at once with a short
  answer that the result will come; any other task the assistant does itself, fully, without
  timers or self-imposed time limits; the machinery may move the turn to the background, and then
  the card's result comes back as an event; the assistant does not say that background work is
  done before its result has arrived.
- The prompt holds no rule to delegate anything that can hang and no time limit in seconds.
- The text is the core prompt `background_work`, a guidance text of the core prompt store
  (ADR-0138) whose seed the engine ships in both install languages and takes in `engine.language`;
  the owner edits it as any core prompt.
- The text reaches the prompt only when the engine has an MCP server `hive` (amendment of
  2026-12-06): without it the card cannot be registered, so no turn detaches and the flow would
  name a `hive_create` the model does not have. The store then lists the prompt as not enabled.

### 9. Contracts

Every contract change of this record is additive. The versions, as `contracts/index.json` and
`contracts/CHANGELOG.md` hold them:

| Version | Change | Sections |
|---|---|---|
| C2 0.8.1 | Descriptions only: `hive_create`'s `urgent` takes a free head slot or the urgent headroom; `hive_health` and `hive_inspect` describe version 3 of the hive's `health --json` and `inspect --json`, whose `slots` give `concurrency`, `headroom` and `used`, the one count | 3 |
| C2 0.9.0 | `hive_register_turn` (`hive.py register-turn`) registers the running turn as a card of class `turn` on the external executor `engine`; `hive_accept_review` (`hive.py accept-review`) assigns its judge after creation; `hive_list` filters the class | 4 |
| C2 0.11.0 | `hive_ask` and `hive_answer`, the owner question | 11 |
| C2 0.13.0 | `hive_turn_ended` (`hive.py turn-ended`), the engine's notice that a detached turn ended | 4, 5 |
| C6 0.18.0 | The terminal turn event `detached` with the hand-off in `text` and an optional `card` | 2 |
| C6 0.19.0 | `interrupt` gains `turn`, a detached turn of the session to stop alone; `detached_turn` reads one detached turn by its id (state, step, elapsed seconds, last tool, card, and its outcome and answer once ended); `rerun_detached` runs a turn an `interrupt` stopped again under the same id | 4 |
| C6 0.20.0 | `TurnOutcome` gains `lost`; `DetachedTurn.answer` of a `lost` turn is its fixed text; `detached_turn` answers from the journal a turn memory no longer holds; `rerun_detached` refuses a `lost` turn and one held only in the journal | 3 |
| C6 0.21.0 | `steer_turn` with `SteerTurnRequest` (`turn`, `text`) answered by `Ack` queues a steer's text for a running turn, attached or detached, by its id | 6 |
| C6 0.22.0 | `answer_detached`, the owner's answer to an ended detached turn | 11 |
| C8 0.12.0 | `Session.parent` and `Session.detached_turn`, the background session; recorded in ADR-0149 | 2 |
| C8 0.13.0 | `Detached`, the record of a detached turn, table `detached` of journal schema version 12 | 3 |
| C9 0.30.0 | `engine.detach_after` | 1 |

The rows of section 11 name versions whose methods that section describes. The executor client
`paseka-engine turn VERB JOB` of section 4 and the hive's class `turn` are interfaces of the hive's
external executor and its config, not contracts. The core prompt `background_work` (section 8) is
an id of the core prompt store (ADR-0138), not a contract.

### 10. Differences from the reference

| Behaviour | Reference module | Why |
|---|---|---|
| A top-level owner turn still running at `engine.detach_after` is detached onto a background session and a hive card, the chat gets the machinery's fixed hand-off line, and the session takes its next turn | `run_agent.py` `run_conversation`; the gateway's `busy_input_mode` (queue, steer, interrupt) | The owner's design of this record: a long turn must not hold the chat, and it must not be cut off or restarted. The reference keeps the turn attached until it ends. |
| The detached turn's interim texts, reactions and direct messages do not reach the chat; its final answer is a card result | the reference's per-turn delivery of interim and final messages | The owner's decision: every message to the owner goes through the active head (section 3). |
| A steer of a detached turn comes through the hive's steer delivery and a C6 method that hands its text to the turn's next model request | `run_agent.py` `steer`; `agent/agent_runtime_helpers.py` `apply_pending_steer_to_tool_results` | The detached turn is a hive card, and the hive already steers a running head without a kill, journalled and acknowledged; one steer path for every card (section 6). |
| A head asks the owner on its card (`hive_ask` or `RESULT: needs-owner`); the card waits `blocked` with wait `owner`, the active head relays the question and the answer comes back as a steer or as one more turn of the ended detached turn | `tools/clarify_tool.py` `clarify_tool`; `gateway/run.py` `_clarify_send_then_wait` | The owner's decision: every message to the owner goes through the active head, and any head of the hive can ask. The reference's turn asks in the chat itself and blocks until the answer or a timeout (section 11). |
| An engine stop or restart ends a detached turn; the next start ends it `lost` with a fixed text as its card's result and never runs it again (`rerun_detached` refuses it) | `gateway/session.py` `mark_resume_pending`; `gateway/run.py` `_schedule_resume_pending_sessions`, `build_resume_recovery_note` | A detached turn is a hive card whose result the owner hears through the active head; a restart that ran it again unasked could repeat its side effects. The reference marks an interrupted session and continues its turn on the next start (section 3). |

### 11. A head asks the owner a question

- Any head of the hive, however its card was created (a detached turn or an ordinary card), can ask
  the owner a clarifying question. This is mandatory, not an option of a class or an executor.
- The head asks on its card through the hive's typed tools, while it runs or as its round's last
  report (`RESULT: needs-owner` with the question). The card then waits for the owner in the hive's
  existing owner wait, the `blocked` state a `disputed` card waits in, with no wait state of its
  own: the board shows it in column `waiting` with the status "waiting for the owner's answer".
- The question reaches the owner through the active head only: the hive publishes it to the owner
  inbox by the existing card path, the active head receives it when the session is free and asks the
  owner, and no head of the hive writes to the chat itself.
- The owner's answer returns through the active head to the card and to the head that asked. A head
  still running gets it by the hive's steer delivery (section 6 for a `turn` card). A head that has
  already ended gets it as the instructions of the card's next round, as an author's `rework`
  decision on a disputed card does; for a `turn` card the engine runs one more turn of the card's
  background session with the answer as its input, and that turn ends with the card's result
  (section 5). The card leaves the owner wait when the answer is delivered.
- The hive's side is C2 0.11.0: `hive_ask` (`hive.py ask`) asks while the head runs and
  `hive_answer` (`hive.py answer`) brings the answer back; the owner wait is the `blocked` state
  with wait `owner`, and the engine client's verb `answer JOB` takes the answer of an ended `turn`
  card's turn on stdin.
- The engine's side is C6 0.22.0: `answer_detached` with `AnswerDetachedRequest` (`turn`, `text`),
  answered by `DetachedTurn`, which `answer JOB` calls, runs one more turn of the ended detached
  turn under the same id as a new turn of its background session with the answer verbatim as its
  input, and `get` answers that turn's end; a turn that runs, ended `lost` or is held only in the
  journal is refused, as `rerun_detached` refuses it. A detached turn asks with the hive's
  `hive_ask` on the engine's MCP server `hive`: the engine sets the call's `card_id` to the turn's
  own card, which the turn does not know, and offers the tool without `card_id` to a request built
  once the card is known. An attached turn's call goes through as the model made it.

## Consequences

- The owner's chat is never held by one turn for longer than N plus the detach itself: a detach
  never waits for a slot.
- Detached turns run beside other heads against the same model subscriptions; the hive's common
  slot limit bounds them together with every urgent card by one overload rule (section 3), and the
  engine holds no limit of its own. A head stopped by that rule loses the work of its run unless the
  restart resumes from the kept journal; the rule is a guard that should rarely fire.
- The owner session's history holds the request and the hand-off at once, and the result when it
  lands; the detached turn's own steps stay in its background session and on its card.
- The owner hears only the active head: results and questions of every card reach the chat through
  it (sections 5 and 11).
- ADR-0102's per-call offload stays. With N below the call budget it rarely fires; it still bounds
  the calls of an owner turn when the detach is off (`engine.detach_after = 0`).
- Acceptance of the implementation, fail before and pass after: a fake slow owner turn longer than
  N gets the hand-off in the chat within N plus a second; the owner's next message is answered
  without waiting; the detached turn is not run twice and its tool calls are not repeated unless
  the overload rule stopped it; its card is on the board and holds a slot, and inspect, cancel,
  nudge and steer reach it; several detaches or urgent starts in a row above the hive's common slot
  limit never keep more heads running than the limit, each stopped one goes back to the queue with
  its context kept and runs again when a slot frees; its result reaches the owner
  as one event; both sessions' journals are consistent after the result lands; an engine restart
  during the detached turn ends its card `lost` and the owner hears of it once.

## Alternatives

- **Abort a turn after a time limit.** Loses the work done and makes the owner repeat the request;
  the owner rejected it (2026-11-27).
- **Restart the turn in a hive run from a snapshot of the history.** Repeats the tool calls already
  made (double side effects) and loses the call in flight; the owner asked for the turn to go on
  without interruption.
- **A second, read-only responder beside the running turn.** A second kind of head; the owner asked
  for the background work to be a card on the board, not a new entity.
- **Only the per-call offload of ADR-0102.** It frees the chat when one tool is long, not when the
  turn is long for other reasons.

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0149: A running turn's journal home moves to a background child session

- Decision 1: C8 `Session` has two optional fields, present on a background session only: `parent`,
  the session it was started from, and `detached_turn`, the C6 id of the turn it holds.
- Decision 2: a session with a `parent` is never the current session of its key. The current one
  has the highest id among the key's sessions without a parent, so the owner's next turn still
  resolves to the owner session, and the key's last stored turn is that session's.
- Decision 3: `Journal::background_session` creates the child in one transaction, only while the
  turn is still the session's next one (else `StaleTurn`). The child has the owner's key, system
  prompt and route, and starts with a copy of the owner's live set as its turn 1 with origin
  `compaction`, outside the history index, so a search never finds a message twice.
- Decision 4: a running turn writes through `journal::Home`, the turn it took at its start, until
  `Home::rehome` moves it to the child session's next turn. The final append and a compaction go
  through it; a write and a re-home never interleave. The re-homed append signs the marks of the
  turn's start with the child's turn, and its steps keep their request ids.
- Decision 5: the detach of section 2 calls `Home::detach`: the re-home and, in the same
  transaction, the turn's request and hand-off appended to the owner session under the turn's start
  number, without signing the turn's marks.
