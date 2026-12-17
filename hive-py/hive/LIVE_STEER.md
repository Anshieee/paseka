# Live steer delivery

New ordinary worker runs keep a bidirectional CLI connection open. The runner polls
SQLite for clarifications, so dispatcher restarts do not sever the input channel.
Panels and external/script executors keep their existing contracts; a `turn` card's running turn
takes its steers and nudges through the engine client (Turn cards, below).

- Codex: `app-server` over stdio, initialized once, one thread and turn. Each steer
  uses `turn/steer` with `expectedTurnId`; only its matching successful RPC response
  records `steer_live`.
- Claude: `-p --input-format stream-json --output-format stream-json --verbose
  --replay-user-messages`; input UUIDs correlate with replayed user messages.
  Queued input stays in the same process and session. Only a matching replay records
  `steer_live`; stdin remains open while queued input is outstanding.
- Neither a pipe write nor a heartbeat proves receipt. Protocol refusal, EOF, a one-shot run without a live
  channel, a run still `starting`, or a steer the runner has not taken within `live_steer_grace_s` (default
  90 seconds, `LIVE_STEER_GRACE_S`) uses stop/handoff; for Codex, so does a missing `turn/steer` answer.
  `steer_restart` records why.
- A Claude head replays queued input only when its running tool call returns or its turn ends, so a head in
  one long foreground command (a poll loop) stays silent for longer than the grace and is not dead. Once the
  runner has written the whole steer line into the head's stdin it journals `steer_queued` (run, steer,
  vendor, session): the CLI of the same process and session holds it. Past the grace the dispatcher does not
  stop such a run; it waits for the replay (`steer_live`). A head that exits without replaying hands the
  steer to the next round, as a live failure does.
- Set `live_input = false` in a vendor section for one-shot runs: a steer then stops the head and hands off to
  the next round.

`hive.py show CARD` and the JSON API expose `pending-live`, `queued-live`, `delivered-live`, or
`restarted` during delivery. The final report must still quote every clarification (`api.quotes`):
the steer's text appears in the report once both are compared with each line's leading whitespace and
`>` blockquote markers dropped and every whitespace run as one space, so a blockquoted, re-wrapped or
indented quote counts; nothing else is normalised. A round whose report misses steers fails and the next
round gets them as feedback; that failure takes no `[retry_backoff]`, so the next round starts on the next
tick. When it misses the same set as the previous worker round and no steer arrived
since that round started, the card loop-stops instead (`loop_stopped`, `blocked`, the reason naming the
steer ids), whatever `max_rounds` is. The report's `acknowledged`/`unacknowledged` status is separate from
`method`, which retains `delivered-live`/`restarted`, and `reason`, which explains a fallback. Crash recovery
can replay input whose CLI acknowledgement was lost before the journal committed;
this is an at-least-once delivery contract, not exactly-once execution.

The card tool policy applies to both transports. Codex thread startup preserves
sandbox and network policy and disables search for browser/network restrictions;
Claude retains denied tools and strict MCP config. Timeouts and cancellation still
terminate the complete head process group. Raw protocol output stays in `head.log`;
usage and fallback reports retain the existing runner format.

Protocol references:
- https://learn.chatgpt.com/docs/app-server (initialize, thread/start, turn/steer)
- https://code.claude.com/docs/en/cli-reference (stream input and replay flags)
- https://code.claude.com/docs/en/agent-sdk/streaming-vs-single-mode (persistent queued input)

## Turn cards

A `turn` card's run is a detached owner turn the engine runs (`hive/RESULTS_AND_GATES.md`, Turn cards), with no head
process and no runner. `api.steer` accepts a steer only while the card is `running`. On each tick
`Dispatcher.steer_turn` hands every steer of the card the running turn has not taken to the client's `steer JOB`, the
text on stdin, oldest first, and journals `steer_queued` (run, steer, vendor `engine`, session the job) once the
client answered exit 0; `steer_deliveries` shows `pending-live` before and `queued-live` after. A failed call is
journaled `turn_steer_failed` and leaves that steer and the later ones for the next tick. The dispatcher never stops,
restarts or reopens a turn for a steer: `steer_waits` and the grace do not apply, and an answer that does not quote
the steer is no failure. A turn that ends after the engine took a steer counts as the run that got it.

## Wait nudge

A head can sit for an hour in one command that will never end (a wait loop whose exit condition cannot become
true, a hung process) while nothing in the hive notices. The dispatcher's insurance is a nudge, not a stop
(`hive/wait_nudge.py`, `Dispatcher.nudge_waits`):

- At most once a minute (`wait_nudge.CHECK_S`) the dispatcher reads the cgroup and `/proc` of the unit of every head
  run of the current round (`wait_nudge.NUDGE_RUNS`): a worker or panel member of a running card, the reviewer of a
  card in review. It reads the same view `hive.py inspect` shows under `waiting_on` and takes the command the head
  has run longest (`wait_nudge.longest`): a descendant of the head process, neither the runner nor a helper the
  vendor CLI started with itself. It does not look at what the command is or what it waits for.
- When that command has run `[head_wait_nudge] interval_s` (default 1200) or longer, the dispatcher journals
  `wait_nudge` on the card: run, pid, command line (redacted, cut), how long it ran, `count`, whether the run has a
  live channel, `silent`, and the text, the config's `text` with `{minutes}`, `{command}` and `{silence}` filled in.
  `silent` is true when no activity check of the dead-head stop (`RESULTS_AND_GATES.md`) within the last
  `interval_s` saw the command's process tree use CPU time or the run's `head.log` grow, false when one did, and
  null when the last check saw another command or there is none (a turn, `[head_liveness] quiet_s = 0`);
  `{silence}` says which in one line, empty for null. A text without `{silence}` stays valid. The next nudge for
  the same command (same pid and command line) is due `interval_s` after the last one; another command starts at
  `count` 1 once it has itself run `interval_s`. Whether the command was silent changes neither. `interval_s = 0`
  turns the nudge off; an absent section means the defaults.
- The runner hands each `wait_nudge` of its run, and each `head_quiet` of a quiet head (`RESULTS_AND_GATES.md`), to
  the head once, over the live channel, as a user message (Claude) or `turn/steer` (Codex), and journals
  `wait_nudge_live` on the vendor's acknowledgement or `wait_nudge_failed` when it is refused. A nudge is not a steer: the report need not quote it, an unacknowledged
  nudge holds no exit, disables no channel and brings no stop or restart. A head with a command in flight is never
  stopped as dead (`RESULTS_AND_GATES.md`): the nudges and the watchdog's `wait_nudge_repeat` alert are all it gets. A run without a live channel (one-shot,
  `live_input = false`) gets the journal event only.
- A Claude head receives the message when its running tool call returns, within the same turn, or at once when its
  turn has ended while a background task runs; a Codex head through `turn/steer` during its turn.
- A running `turn`, which has no unit to read, is nudged on its own running time in its place (`Dispatcher.nudge_turns`):
  the command is `engine turn JOB` with no pid, and the dispatcher hands each nudge to the engine client's
  `steer JOB` once, journaling `wait_nudge_live` on exit 0 or `wait_nudge_failed`.

Claude Code's own guards are timeouts that end or background a command, not a reminder: the Bash tool's
`BASH_DEFAULT_TIMEOUT_MS` (2 minutes) and `BASH_MAX_TIMEOUT_MS` (10 minutes), after which a foreground command moves
to the background, and a time limit on background commands in unattended sessions (30 minutes by default, at most 2
hours), https://code.claude.com/docs/en/tools-reference. A head can still wait for longer (a raised limit, a
background task it keeps waiting for, a Codex head), and a stopped command tells the head nothing about why it
hung; the nudge asks the head to look, and leaves the decision to it.
