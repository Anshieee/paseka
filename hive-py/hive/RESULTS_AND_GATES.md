# Results, acceptance, loop detection and owner capacity

Worker and synthesis reports start with a single sentence, for example:

    RESULT: done — nothing is needed from the owner.
    RESULT: partial — owner: confirm the remaining scope.
    RESULT: needs-owner — owner: grant access to the project.

The first line is the first payload field (`result_line`), and `report_excerpt`
contains that line plus the last 2500 characters for long reports. Short reports
are preserved whole. This is a report contract, not a new card state; historical
reports remain readable without a RESULT line. A `needs-owner` line asks the owner the
rest of the line and parks the card waiting for the answer (`hive-py/AGENTS.md`, Owner
questions).

Every outbox row reaches the secretary through the delivery interface `hive/delivery.py`. The
dispatcher's publish loop picks the row's destination (`owner-inbox` or `local`) and hands an
`owner-inbox` row to the adapter the required config key `delivery` names as one event: the row's
kind, event id and source time, and its payload with the card's `card_class` and `owner_visible`,
`result_line` cut to 2000 and `report_excerpt` to 2500 characters, and the last worker report as
`text` (cut to 8000 characters, with `text_truncated`). The steward's model-error alert goes the
same way, once per error. The adapter `drop` publishes the C1 packet through the deployment's
inbox library (the module `inbox` in the directory `inbox_library` names, opened on `inbox`) and
reads it back through `get`. The adapter `paseka` signs the same packet bytes with the 32-byte key in
the owner-only file `inbox_producer_key_file` names and sends one C1 `publish` on the owner inbox's
socket `inbox_socket` names; an event counts as delivered when C1 `get` returns its row. Only the
selected adapter's keys are required, and a config naming any other adapter is refused at load.
An adapter failure (for `paseka` also a non-2xx C1 `Error` such as `conflict`, an unreachable socket
or an answer outside C1) leaves the row unpublished with `error` set to the exception's class and
message, and the next publish tries it again. A delivered row gets a `secretary_event` event, a
`local` row a `result_delivered` one.

`api.validate` rejects bare `test -s REPORT.md` (also quoted paths and the `[ ]`
form) without review or judge criteria. Use `--accept-review CRITERIA` (the judge
checks the report; no reviewer), `--review`, or write a command that checks the
deliverable. Existing historical cards are not rewritten.

Review is off by default: only `--review` (`review=True`, hive-mcp `review: true`)
turns on the independent reviewer. `--accept-review`, the card's kind, class, step
and the config never do; the card's author decides.

The dispatcher persists a gate claim and detaches `python -m hive.gate`. Both
initial acceptance and scheduled rechecks execute outside the tick process.
`--gate-timeout SECONDS` / API `gate_timeout` overrides `gate_timeout_s` for a
card and is inherited by series instances. On deadline the complete shell process
group is killed. A stale worker result cannot change a cancelled or newer card
version. Already running acceptance is allowed to finish after cancellation, so
acceptance commands should observe results rather than mutate external systems.
Claims survive dispatcher restarts and expire after timeout + 90s startup grace.

An acceptance exits 0 for true, any other code for false, and 75 (EX_TEMPFAIL) for «do not
know»: the external system it asks is unreachable, or its answer is unreadable. Unknown is no
verdict. The gate keeps the card in `check` with `retry_at` one `recheck_every` (900 s without
it) ahead, and a due recheck keeps the card `done` with `recheck_due` moved one `recheck_every`
on and the attempt not spent. Either records a `gate_unknown` event (`round` or
`recheck_attempt`, `unknowns` in a row, the next time, the output tail) and no gates row, no
`retry`, no `blocked` and no `task_blocked`. Unknown is decided as a failure only at the 96th
unknown in a row of the same round or attempt, or when the next ask would fall at or past
`recheck_until`.

An acceptance that cannot be started, because the card's workspace is gone for example, is a
failure with exit 126 and the error as its output: it spends the round or the recheck attempt like
any other false answer and is never asked again on every tick.

A failed gate fails the round with its output as feedback and calls no model. A head card whose
gate passed goes to its reviewer if it has `--review`, then to the one-shot judge
(`hive/judge.py`); a script card and an epic finish on the gate, and a round an external
executor ran finishes on the gate or, with `--review`, on its reviewer's PASS or FAIL. The judge
runs detached under a `gate_jobs` claim of mode `judge` (the gate worker whose gate passed takes
it over in the same process; otherwise the next tick detaches it) and sends one C4G turn
(`hive/c4g.py`) to the qb gateway socket `gateway_socket`, on the route alias `[judge] routes`
maps from the card's step, with `[judge] max_tokens` and `[judge] timeout_s` for the whole turn.
The turn carries the card's user tag in the field `tag` when the card has one (`create --tag`,
`hive.py tag`), and has no such field otherwise. Its prompt holds the task (title, goal,
details, acceptance command, `judge_criteria`), the worker report of the round, the gate output,
and the reviewer's verdict and text. The judge and the reviewer judge substance, not form: a
rework or a FAIL is for work that falls short (a goal not met, a wrong result, a claim without
evidence, a change, test, doc, check or merged PR the criteria require and the work lacks, a
broken rule of the task). A gap only in how the report presents finished work is a note, and so
is, for a question or a research, an item that widens the owner's question; a record (an issue,
a ref) missing next to a finished and correct deliverable is a note that names it. The owner's
clarifications outrank the criteria: after a request for speed or a minimal change, everything
beyond the deliverable it names is a note. The first `VERDICT:` line of the
answer decides: `done` finishes the card (a steer that arrived meanwhile queues a steer round
instead); the text after it is the judge's notes on minor gaps, kept as the `reason` of the
`judge` event and handed to the author as `judge_notes` of the result with the reason
`judge done with notes`, and it starts no round; `rework`
followed by a reason fails the round through the normal retry path with the reason as the next
worker's feedback, spending `max_rounds`. The reason is a numbered list of at most 3 essential
defects, each naming the criterion, the part of the goal or the rule it fails; minor gaps go after
it under a `Notes:` line. The dispatcher cuts the text at that line (`judge.split_notes`): only
the list becomes the feedback, the notes stay in the `notes` field of the `judge` event for the
author, and a `rework` with notes only counts as `done` with those notes. The reviewer writes its
minor items under `## Notes` in REVIEW.md the same way, and a review FAIL that becomes feedback
directly (an external executor's round) loses its notes the same way. A rework takes no backoff, so the next round starts on the
next tick, and neither does a round whose report does not quote a claimed clarification (`hive/LIVE_STEER.md`); a
failed worker round or gate still waits `[retry_backoff]`. A failed turn is no
verdict, and nothing else is tried: no other route, vendor or CLI, and never the request without its tag. A
retryable class keeps the card in `check` with `retry_at` at the gateway's `resets_at`, else
now + `retry_after`, else now + `[judge] retry_s`, and the judge runs again from then with the same
route and tag. A non-retryable class (among them `no_login_for_tag`, and `bad_request` from a qb
that does not know the `tag` field), or an answer without a verdict (or a `rework` without a
reason), blocks the card with `wait_reason` `judge` and a `block_reason` naming the class
(`unparseable` for the answer) and, for a tagged card's failed turn, the tag. A transport or
protocol failure of the gateway counts as retryable `unavailable`. Every judgement writes one
`judge` event with the route, the tag if any, and the verdict or the failure.

A tagged card's heads carry the tag the same way, through the configured launcher, by the
launcher contract of ADR-0068 section 2.6, item 4. Every head of the card (worker, reviewer,
panel member, synthesis) runs only on a vendor whose `[vendors.<v>] tag_launcher` is true, in
every pick: worker, reviewer, provider failover, the assignee's `on_unavailable` fallback and
`review_same_vendor_fallback`; it gets the tag in `HIVE_TAG`, which an untagged card's heads
never get. When none of the vendors a head may choose is enabled and tag-capable, the card
blocks with `wait_reason` `tag` and a `block_reason` naming the tag and the vendors; a
tag-capable vendor held back by budget, cooldown or limits keeps the card waiting for it. A
launcher refusal blocks the card with `wait_reason` `tag` and a `block_reason` of the form
`launcher <class> for tag <tag>: <message>`; it is no provider failure, and no other vendor,
retry or run without the tag follows. Any other failure of a tagged head takes the normal
retry path (stuck rule included) on tag-capable vendors. `hive.py cancel CARD` ends such a wait.

Two consecutive identical gate failures (exit and full-output fingerprint) or
fresh worker/synthesis reports stop the card in failed `blocked`, with a
`loop_stopped` audit event. No round cap is introduced. A new steer between
attempts resets the comparison. The normal `task_blocked` event includes
`loop_stopped=true` and goes to the secretary inbox even for local-delivery cards.
The normal audited cancellation still closes such cards.
A report that misses the same steers in two consecutive rounds loop-stops as well (`LIVE_STEER.md`).
Cards with `recheck_every`, recurring containers, and their instances are exempt
from both identical-result stops: unchanged results are expected while waiting.
Normal retry limits, recheck bounds, cancellation and timeouts still apply.

A run is active while its process lives, whatever its heartbeat: `hive/liveness.py` reads
`cgroup.events` of the run's unit under the user manager (systemd launcher) or checks the
runner's pid (popen). The board shows a `running` or `review` card in progress only while
such a run lives, and a `check` card only while its gate job runs.
A run whose process is gone before its runner wrote the exit record
and report has no result; the reaper ends it at once (a `starting` run after
`spawn_grace_s`). A head run has no timeout: neither the reaper nor the runner ends a head
because its step's `[timeouts]` passed. A dead head is stopped instead (`hive/head_liveness.py`,
`Dispatcher.stop_quiet_heads`): at most once a minute the dispatcher samples every running head
run with a unit (a worker, reviewer or panel run of a vendor head) through `inspect.Probe`: the
size of its `head.log` and the summed CPU time (utime+stime of `/proc/<pid>/stat`) and I/O byte
counts (`/proc/<pid>/io`) of its unit's processes but the runner, and the command in flight, the one
`wait_nudge.longest` reports (`LIVE_STEER.md`, Wait nudge), with the CPU time of its process tree.
Any change is activity, and so is every check that finds a command in flight: a head waiting on a
command is never quiet, however long and silently the command runs, and its count starts when no
command is in flight. The last sample, the activity time and the last check at which the command's
CPU time or `head.log` grew are kept per run in `meta` (`head_activity:<run>`). With no activity
for `[head_liveness] quiet_s` (default 1200, 0 = off) the card gets one `head_quiet` event (run,
round, role, how long it was quiet, whether the run has a live channel, a text), which the runner
hands to a live head as a wait nudge (`LIVE_STEER.md`); activity after it starts the count again.
With still no activity `quiet_s` after that event the unit is stopped with
`systemctl --user stop --no-block` and the run ends `crashed` with an error naming the inactivity,
even when its runner caught the stop and recorded an exit; a stop that cannot be queued is a
`head_quiet_stop_failed` event and is tried at the next check. A head of the popen launcher has
no unit and ends only when its process is gone. A watch tick (`hive/watch.py`) whose child is
past its lease keeps waiting while the child's worker run is running and the last check did not
find its head quiet `quiet_s`; a child with no running worker run or a quiet head is cancelled and
its items stay owed, so the dead-head stop bounds the wait. A script run `heartbeat_stale_s` (at least
120 s) past its `script_timeout` is killed and ended as a `timeout` without a result, even when
its runner caught the stop and recorded an exit; a script the runner itself stopped at its
`script_timeout` (status `timeout`) has no result either. Such a run fails its round through
the normal retry path, and the next worker's feedback is the break context: the reason, the run id and the last 20
lines (at most 2000 characters each) of its `head.log` and of its last message. The second
such round in a row, with no round that produced a result between them, blocks the card
with `wait_reason` `stuck` instead, and its one `task_blocked` event carries `stuck`: the
two runs with their reasons. `hive.py cancel CARD` takes a card out of `stuck`.

A worker head of a card without a panel that exits on its own may leave processes running,
for example a long build. Its runner stays the main process of the run's unit until the
unit's cgroup holds only the runner, so systemd, which kills the cgroup only when the main
process exits or the unit is stopped, leaves them running, and no timeout or quiet stop applies
to them. Only a head that handed its work to such a process waits on it: by the workspace rule
for a long step, its report has no `RESULT:` first line (case, leading markdown marks and a BOM
aside), or one whose status right after `RESULT:` is a placeholder (`RESULT: running in the
background`); a finished line that names a process further on (`RESULT: done — the browser is
left running`) is a result. Leftovers of a head that wrote its result, such as
the browser of its browser tool, MCP servers or tool daemons, are not waited on. A stop of the
unit is queued with `systemctl --user stop --no-block`, which ends every process in its cgroup,
the runner included, and recorded as a `process_stopped` event with the run, the round, the
processes (pids and command lines) and `gate_passed`; a stop that could not be queued is a
`process_stop_failed` event with the error instead, and the gate tries again. When the
dispatcher handles a run's exit record while the unit's `cgroup.procs` lists other processes:

- a run that ended on a vendor error (a provider failure, or a non-zero exit after an error terminal
  event; `AGENTS.md`, Provider failures), whatever its report: the unit is stopped (`gate_passed` null)
  and the run is handled as a provider failure or a failed exit, a failed round getting the run's break
  context as feedback; such a head never hands its work off;
- a report with a `RESULT:` first line: the unit is stopped (`gate_passed` null) and the round
  goes on as if none were left: exit 0 to the gate, any other exit to the retry path;
- no `RESULT:` first line and exit 0: the card goes on to its gate, which reads the leftovers
  before and after the acceptance. A passed gate stops the unit (`gate_passed` true) and
  closes the card as usual. A gate that does not pass, while the processes ran when it
  started, records only its `gate` event, not a `gates` row, and the card waits as below; if
  they ended during the acceptance, the next tick wakes it as after any wait. A card that
  does not reach its gate (a loop stop, a retry for unquoted steers, an unknown send outcome)
  has the unit stopped right after the exit is handled;
- no `RESULT:` first line and another exit: the card waits as below.

A waiting card is `blocked` with `wait_reason` `process` and a `process_wait` event with their
pids and command lines (each cut to 500 characters). Once the unit's `cgroup.procs` lists none of
those pids, the next tick queues the card for a new worker round with a `process_ended` event; its
feedback names the processes, when the run exited, when they were seen ended, and the last 20 lines of
the head's last message. A steer the waited run did not see queues the card on the next tick as well,
whatever still runs, with a `steer_round` event; that round's prompt carries the steer. Either way
the unit is stopped first when it still holds other processes (a polling loop forks a new child on
every pass, which the wait never named), recorded as `process_stopped` even when the card moved
meanwhile (a concurrent cancel); a stop that cannot be queued is a `process_stop_failed` event, at
most one per tick, and the card waits on until a later tick's stop is queued. The stop ends a
process a waited one started after the park as well (a child of a launcher it named), even while
that child still works: only the named pids hold the card. That
round spends no `max_rounds`, takes no backoff, and the stuck count skips the waited run. Cancel of a waiting card, or of a card whose last worker run
exited and still has its unit, stops the unit and with it the processes. The popen launcher
has no unit, so its heads' processes are neither waited on nor stopped.

A script run's exit code is its result. Exit 0 moves the card to `check`, where
the acceptance command, if any, decides. Exit 75 (EX_TEMPFAIL) defers it: the card
returns to `queued` with `retry_at` = now + `script_defer_s` (default 900), spends
no failure round, and gets a `deferred` event with the run, the deferral count and
the last 500 characters of its stderr. The script is not launched again before
`retry_at`, and a start window that ends first cancels the occurrence as usual. Once
a card has `script_defer_max` (default 6) deferrals, its next exit 75 blocks it with
the count in the reason. Every other exit, a timeout or a crash blocks the card.

One-off cards of class `owner_task`, whoever created them, default
to priority 100 (explicit priority is retained). Series instances are never owner tasks,
even if the owner created their container.

Admission launches candidates by class, highest first, across all lanes before
the next class: external-executor sends, then head lanes, then the script pool.

- `urgent`: an `owner_task` created urgent (`hive.py create --urgent`, C2 `hive_create`'s
  `urgent`, which the engine accepts only on a turn of the owner on the main channel,
  ADR-0103) in `queued` or `review`, at any step, or a card whose source is in
  `[admission] urgent_sources` or is such a source with `:conditional`. An urgent card is a
  one-off `owner_task` run by a head: no epic, series, script, reminder or external executor.
  A `turn` card is `urgent` too (Turn cards, below).
- `owner`: any other `owner_task`.
- `followup`: card class `followup`.
- `priority`: source in `[resources] priority_sources` or its `:conditional`.
- `background`: everything else.

`[admission] urgent_sources` has no default; `urgent_floor_mb` defaults to 768 MiB. Within
a class, reviews go before queued work, then higher `priority`, then older `created_at`. The
`claimed` event of a head, script or external run records `admission_class`, and
`hive.py list` prints it.

The other classes share the local ceilings: the shared `[resources] max_local_runs`
(heads, scripts and detached gates), each lane's `slots` and `script_concurrency`; a launch
or gate needs active < ceiling on each ceiling it counts against. The resource gate closes
them on IO pressure felt by the protected services: `some avg10` of `io.pressure` at or
above `[resources] protected_io_some_pct` (default 10) in any cgroup of
`[resources] psi_cgroups` (paths under `/sys/fs/cgroup`, required when `[resources]` is
enabled, as is `disk`, the path whose filesystem the free-space floor samples), with a
reason naming that cgroup. A missing or unreadable cgroup file does not close the gate and
is listed in `sample.missing_cgroups` of Hive meta `resource_gate`. Host IO PSI at
`io_some_pct`/`io_full_pct`, CPU iowait at `iowait_pct`, RAM reserve, disk, cooldown and the
missing second CPU sample close it too; the host IO thresholds are the emergency stop.

A lane's head runs, ordinary and urgent-lane alike, are one count (`Dispatcher.active_runs`).
An ordinary head starts only while the count is below the lane's `slots` (`concurrency`); a
head on the urgent lane only while it is below `concurrency` plus `api.URGENT_HEADROOM` (2),
the headroom both kinds share, whatever the number of urgent cards (`Dispatcher.head_room`).
Urgent-lane runs therefore fill free ordinary slots first, and ordinary cards never use the
headroom. A count above `concurrency` plus the headroom (a run that took its slot outside
this admission) stops the newest urgent-lane head run before the next launch
(`Dispatcher.shed_overload`, event `overload_stop`, the run `interrupted`). When that run
ends its card goes back to the queue with its workspace, round and feedback (event
`overload_requeue`): a worker's card to `queued` for a worker of the same round, whose
prompt says an earlier head of the round was stopped, a reviewer's card staying in `review`
for a new reviewer. As an urgent card it starts again before any ordinary card once the
count is below the limit. Ordinary runs and panel members are never stopped by this rule.

Turn cards. The engine registers an owner turn it detached, already running, with
`hive.py register-turn` (C2 `hive_register_turn`, ADR-0140 section 4): under the dispatch lock
it creates a card of class `turn`, owner-visible, in state `running` with one worker run of
the external executor `engine` whose job is the turn's id, claimed on the urgent lane. That run
is in the one count, the one external run that is, and the registration never waits for room
and stops no run; the overload rule above may stop it on the next tick. The card's `goal` is
the owner's words verbatim, its body the description and the details (owner session and turn).
Registering the same turn again changes only the title and the description (event
`turn_described`). The dispatcher never sends a turn card and never starts a head for it: it
polls the run with `get` like any external run, and the answer is the card's result. When
`get` marks its answer `failed`, the turn ended without an answer (ADR-0140 section 3: the
engine's one run again on the owner's message gave none either, the turn failed, or an interrupt
stopped it): the run ends `exited` with outcome `unanswered`, and the card blocks as for a failed
round, published as `task_blocked` for the secretary. Its reason tells the secretary that the
owner's request got no answer and the owner no reply, to answer the owner now (doing the request
or saying plainly that it failed) and not to settle the event silently, and ends with the
engine's text. The engine's notice that the turn ended, `hive.py turn-ended JOB`, takes no dispatch lock: it marks
the active run of the turn card whose job is JOB due (`runs.end_notice`, event
`turn_end_notice`, once per run) and wakes the daemon through the FIFO `dispatcher.wake` beside
the store (`hive/wake.py`). The daemon waits `--interval` or until a byte arrives there, and a
byte sent during a pass ends its next wait at once, so the next pass polls that run whatever
`poll_s`, and the gate and the publication follow as for any polled answer. A pass skipped
because a CLI write held the lock is retried after `wake.RETRY_S` (1 s) while a notice is
due. A job of no turn card exits 2 and a run that already ended 3, each changing nothing; a
repeat changes nothing and wakes the daemon again until the notice is polled. Without a
listening daemon the notice waits for the next pass, and without a notice `poll_s` still
polls the run. Its gate
is `true` with no placeholder check, and it has no judge until `hive.py accept-review` (C2
`hive_accept_review`) gives it criteria, after which the judge runs as for a head's round. A
failed round, gate or judge blocks the card instead of a retry. The overload stop and `cancel`
end the turn with the client's `cancel JOB` (`turn_stop_failed` while it does not answer exit
0; the overload stop asks again each tick); a card the overload stop requeued runs again
through the client's `rerun JOB`, with a new run of the same round and job, as soon as the
urgent lane has room. A run past the executor's `timeout_s` ends as a `timeout` once the
client's `cancel JOB` stopped the turn, asked again each tick. The client's `404 not_found` on
`get` or `cancel` (`api.turn_gone`: the engine holds no such turn) means the turn is over: a
`get` ends the run as `crashed` (outcome `error`, so the card blocks), a `cancel` ends it as if
it stopped. A run of a final card holds no slot (`api.HEAD_SLOT`), and the dispatcher reaps it
(`Dispatcher.reap_external`): with the client's `cancel JOB`, or, while that does not answer,
once its last poll is `heartbeat_stale_s` (at least 120 s) older than `poll_s` or it ran that
long past `timeout_s`, as `run_reaped`; a run past `timeout_s` is reaped the same way. `inspect` shows `turn`: the
client's `status JOB --json` (`state`, `step`, `elapsed_s`, `last_tool`) or its error. A steer
and a wait nudge reach the running turn through the client's `steer JOB`, the text on stdin
(`hive/LIVE_STEER.md`, Turn cards); a turn card that is not running refuses a steer. The owner's
answer to a question the turn asked reaches a turn that has ended through the client's `answer
JOB`, the answer on stdin, with a new run of the same round and job (`hive-py/AGENTS.md`, Owner
questions). The engine client's verbs are `get`, `status`, `cancel`, `rerun`, `steer` and
`answer`.

An urgent head or script counts against no other ceiling (`max_local_runs`,
`script_concurrency`); an urgent script holds no head slot. An urgent launch passes the IO
PSI gate and its cooldown and needs only three hard floors: the host sample was read, free
disk is at least `[resources] min_free_mb`, and MemAvailable minus starting runs ×
`per_run_mb` is at least `[admission] urgent_floor_mb` (this floor replaces the
`reserve_mb` arithmetic for urgent work). The detached gate of an `owner_task` or owner-visible
card passes a closed gate and a full pool too, held only by the free-disk and MemAvailable
floors; any other detached gate never does. No ordinary run is stopped, paused or frozen
to make room. The `claimed` event of a head or
script carries `bypass`: `"pressure"` when the host gate admitted no ordinary run, else
`"cap"` when a ceiling it skipped was full, otherwise `null`. Hive meta `resource_gate`
keeps the last urgent admission under `last_urgent`: card, run, bypass, the gate reasons it
bypassed and the time. Panels count each head, including synthesis; external executors keep
their own limits.

A systemd head or script runs in `hive-heads.slice` at the idle IO class and nice 10, or,
when claimed on the urgent lane, in `hive-urgent.slice` with `CPUWeight=1000` and the
best-effort IO class at level 0; both slices and their caps ship in `deploy/systemd`
(ADR-0103). `[resources] head_io_read_iops` and `head_io_write_iops` with `head_io_device`
cap each head's unit (`IOReadIOPSMax`, `IOWriteIOPSMax`). A config that names
`urgent_reserve`, `urgent_max_step`, `head_io_read_max` or `head_io_write_max`, which the hive no
longer reads, is refused naming the key (`store.REMOVED_KEYS`).
