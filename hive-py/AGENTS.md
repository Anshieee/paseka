# AGENTS.md: `hive-py/`

The Python task hive (cards, heads, gate, schedules and series, delivery of results). Rules: ADR-0068
(`docs/dev/architecture/adr/0068-python-hive-in-hive-py.md`).

Read the root `AGENTS.md` first. Rules specific to this tree:

- This is the one Python tree outside `ci/`, granted to the hive until the Rust hive of step P6
  replaces it. It is no cargo package and shares no code, build or files with `crates/hive`.
- The hive reaches paseka and qb only over their contracts (C1, C4G) with stdlib clients. `module.toml`
  names the contracts it uses; `cargo xtask arch` checks them against `contracts/index.json`. The one
  out-of-tree import is the deployment's owner-inbox library, loaded only by the `drop` adapter
  in `hive/delivery.py` from the directory config `inbox_library` names. Hive code hands events
  to the delivery interface (`delivery.open_adapter`, `delivery.Event`) and never names an
  adapter.
- A host runs the hive of a release, never a checkout (ADR-0158): `deploy/install.sh` installs it
  with a venv of its own; a runtime package must be a pure-Python `py3-none-any` wheel, which the
  installer unpacks without pip.
- Packages: `requirements.lock` (runtime, the only lock the live host installs) and
  `requirements-test.lock` (tests only), each pin with its sha256 hash and its license id. A new
  package needs an ADR naming `hive-py` and `dep:py:<name>`, and its license must be in the
  allow list of `deny.toml`; in `requirements-test.lock` it may also be PSF-2.0 (ADR-0197).
- No personal data (ADR-0068 section 4): no home paths, host names, user, chat or card ids, unit
  names or dates in code, comments or tests; tests use synthetic values under their temporary
  directory. `cargo xtask arch` scans `**/*.py` and `**/*.toml` here for personal paths, the old
  runtime's name, model-vendor hosts and credential paths.
- What v0.1.0-alpha.9 (`store.OLDEST_STORE_RELEASE`) and later releases write keeps working with every later one:
  the hive's store, its config and its cards. The store changes only additively (ADR-0068 section 5): a new table,
  index or column, which `store.connect` then adds to an existing store too, so the dispatcher of the previous release
  (`hive/previous`, ADR-0158), still running until an upgrade restarts it, works on a store the newer one opened. `store.connect` writes `store.SCHEMA` into a new
  file and refuses, naming the file and what it lacks, a store without all of it (`store.OldStore`): one older than
  v0.1.0-alpha.9, which that release's `migrate` brings up to it; `store.connect_readonly` refuses it too. A config
  written from v0.1.0-alpha.9's template loads (`tests/hive/alpha9_config.toml`): a key the hive stops reading is
  ignored, and only a key no template since then holds goes into `store.REMOVED_KEYS`, whose config is refused with the
  key's name. `create --deliver telegram`, the spelling of owner-inbox that v0.1.0-alpha.9's usage showed, stays.

## Layout

| Path | What |
|---|---|
| `hive/` | The package, imported as `hive`: store, API, dispatcher, delivery interface, run liveness probe, heads, runner, the wait nudge (`wait_nudge.py`), the dead-head stop (`head_liveness.py`), the head isolation shim (`isolate.py`), reminders (`reminder.py`, ADR-0100), the stall watchdog (`watchdog.py`, ADR-0101), the daemon's wake-up (`wake.py`), gate, judge and its C4G client, schedules, steward, watch, the read-only snapshots `inspect.py` (ADR-0086) and `reader.py`, the long-lived read-only reader of the dashboard's `paseka-api` (`hive.py reader`, ADR-0145). |
| `bin/paseka-hive` | The hive's command in a release (ADR-0158): `sh`, resolves its own link to its release directory and runs `scripts/hive.py` (or, as `steward` and `rotation`, `hive_steward.py` and `hive_worktree_rotation.py`) with that release's `venv/bin/python`; `--version` prints `paseka-hive` and `VERSION`. `ci/release.sh` ships it with `hive/`, `scripts/`, `texts/`, `config.example.toml`, `requirements.lock`, `VERSION` and the lock's wheels; `deploy/install.sh` installs them. |
| `scripts/hive.py` | The CLI (`migrate`: connect, which makes the store or checks that it holds the schema, and exit; the installer runs it before it switches releases); `hive_steward.py` and `hive_worktree_rotation.py` (Rotation, below). Each puts this directory on `sys.path` itself. |
| `tests/hive/` | The tests. `fake_inbox.py` stands in for the owner-inbox library and `fake_inbox_library/` is the library directory the tests' config names; `fake_c1_inbox.py` is the owner inbox's C1 daemon on a unix socket the `paseka` adapter's tests use, checking every request against C1 and accepting every C1 kind; `fake_delivery.py` is a delivery adapter that keeps the events it is handed; `fake_paseka_tg.py` is the `paseka-tg notify` the tests' config names, recording each call's argv and stdin and answering a receipt or a scripted failure; `fake_source.py` is an outside source of the watchdog (its journal or escalation command), recording each argv and printing a scripted answer; `journal_watch.py` checks the journal contract (below) on every store connection of a test; `fake_gateway.py` is the scripted qb gateway on a unix socket the judge's and the steward's tests and the tests' config use; `golden_c1_packets.json` pins the packets the real library makes, `alpha9_store.json` the schema and a few cards of a store v0.1.0-alpha.9 wrote and `alpha9_config.toml` the keys of that release's config template, which every later release opens and loads. |
| `mutants-equivalent.toml` | The missed mutants of the mutation run (ADR-0197) that change no observable behaviour, each with its reason; the format is in the header of `ci/mutants_summary.py`. |
| `config.example.toml` | Every config key with a synthetic value. |
| `texts/` | Neutral samples (`<name>.sample`, each with a SAMPLE note on its first line) of the texts the config names under `[texts]`; a running hive reads its own files, not these. |

## Config

Every hive process reads one TOML config: the path its `--config` names, else `HIVE_CONFIG`; there
is no other default. The released command `bin/paseka-hive` sets an unset `HIVE_CONFIG` to
`${XDG_CONFIG_HOME:-$HOME/.config}/paseka/hive.toml` when that file exists. A deployment value (paths, the owner's time zone and actor name, the
environments of heads, gates and scripts, the delivery adapter and its keys, the texts) has no
default, and a config without it is refused with the key's name. `delivery` names the adapter of
`hive/delivery.py`, and any other value is refused at load. `drop` publishes through the inbox
library and reads `inbox` and `inbox_library`; `paseka` is the C1 client of the owner inbox and reads
`inbox_socket` and `inbox_producer_key_file`, a 32-byte key file open to no group or other user.
Only the selected adapter's keys are required. `[reminders]` is required: `tg_binary` and `tg_config` have no default,
its timings do, and a key it does not name is refused (Reminders, below). `[watchdog]` is optional and checked at
load: every key has a default but its three
outside sources, without which their condition is off (Watchdog, below). `[head_wait_nudge]` (`interval_s`, `text`) has defaults (1200 s, an English text) and is checked at load:
a non-negative interval, 0 for off, and a text naming no placeholder but `{minutes}`, `{command}` and `{silence}` (`hive/LIVE_STEER.md`, Wait nudge).
`[head_liveness] quiet_s` (default 1200) is optional and checked at load: a non-negative number, 0 for off; a head
of the systemd launcher quiet that long gets one `head_quiet` event, and one still quiet that long after it is stopped
as crashed (`hive/RESULTS_AND_GATES.md`). `[timeouts]` stops no head: it is the expected length of a head run of each
step, which `hive.py observe` reads for its `stuck` anomaly and a watch lease must exceed. `[head_isolation]` (`enabled`,
default true) is optional and checked at load (Head isolation, below). `HIVE_DB` overrides `db`.
The live config and texts are the deployment's and are never in the tree; `config.example.toml` lists every key.

## Via: a card's own access path of its heads (ADR-0157)

`create --via NAME` (C2 `hive_create` `via`) names a `[via.<name>]` of the config, checked at load by `store.check_via`
(`vendor`, `env`, `env_files`, `models`). A via card's heads run only on the via's vendor (`heads.allowed_vendors`),
with the via's `env` (`heads.head_env`), its `env_files` read by the runner at launch (`runner.read_env_files`; never
in `job.json`, a missing or empty file fails the launch) and its ladder model mapped by `models` (`heads.command`). It
has its own provider cooldown (`heads.cooldown_key`, `<vendor>-via-<name>`), the vendor's weekly-limit rule does not
hold it, and it never falls back to the plain vendor or another one. A card without `via` runs as before.

## Admission and head classes (ADR-0103)

`hive/RESULTS_AND_GATES.md` (Admission) is the canonical description. In short: `api.admission_class` ranks
cards; an `owner_task` created with `urgent` (the engine passes it only from the owner's main chat) and the cards
of `[admission] urgent_sources` form the urgent lane. Ordinary and urgent-lane head runs are one count: an ordinary
start needs it below `concurrency`, an urgent one below `concurrency` plus `api.URGENT_HEADROOM`, past the IO PSI gate
and every other ceiling, held only by the RAM and disk floors; above that limit `Dispatcher.shed_overload` stops the
newest urgent-lane run and its card is requeued first. A `turn` card's run (`register-turn`, the engine's detached
owner turn) is the one external run in that count; the dispatcher reaches it only through the `engine` client.
`Dispatcher.spawn` puts a systemd head into `hive-heads.slice`, an urgent one into `hive-urgent.slice` with
`CPUWeight=1000` and the best-effort IO class; no `IOWeight`. A config naming a key of `store.REMOVED_KEYS` is refused.

## Head isolation

While `[head_isolation] enabled` is true (the default), every head of a card that is not `privileged` starts through
the exec shim `hive/isolate.py`: `Dispatcher.head_isolation` puts the workspaces root and the card's directory into
the job's `isolation`, and the runner runs `python3 -I isolate.py --root ROOT --own DIR --workdir CWD -- ARGV`. The
shim sets no_new_privs, restricts itself with a Landlock ruleset that handles only `LANDLOCK_ACCESS_FS_READ_DIR`
and execs the head. Listing is granted beneath each directory present at start at every level from `/` down to the
root, except the root and its ancestors, and beneath the card's directory and the head's cwd; reading and writing
files stay unrestricted. A failed setup exits 126 before the head runs. Both launchers and both vendors go through
it, a script never does, and the head's prompt ends with `heads.NO_ROOT_NOTE`. With isolation on, `hive.py tick`
and `daemon` first probe Landlock (`isolate.probe`, ABI 1 or later) and, without it, exit 1 before any claim with
one line naming the kernel or LSM cause and the key. A `privileged` card (`create --privileged`, set only by the
secretary or `owner_actor`, not on an epic, script, reminder or external executor; its series' runs inherit it)
runs its heads with neither, and the runner journals one `privileged_head` event with the run at each head start.
No hive code lists the workspaces root inside a head; the read views of other cards (`hive_inspect`, `hive_file`)
run in `paseka-hive-mcp`, outside every head. The owner's side is `docs/install.md` (Head isolation).

## Snapshots (ADR-0086)

`inspect.card`, `inspect.health`, `inspect.find` and `inspect.read_file` are the read-only views behind `hive.py
inspect CARD`, `health`, `list` with a filter and `file CARD PATH`, and the MCP tools `hive_inspect`, `hive_health`,
`hive_list` and `hive_file`. They write nothing, signal nothing and stream nothing: one store read per call, the
unit cgroups of the user manager and `/proc` through `inspect.Probe` (tests hand a fake root), at most three `gh ...
--json` reads of the pull requests and workflow runs the heads' command lines name, `git` and one `gh pr list` in at
most `inspect.MAX_REPOS` repositories of the workspace (`--no-github` skips every `gh` read), the engine client's
`status JOB --json` for a turn card, and
the owner inbox through the delivery adapter's `status(event_id)`. Every text is capped (`inspect.REPORT_CHARS`,
`OUTPUT_CHARS`, `STEER_CHARS`, `FILE_CHARS`); `health` shows the config's limits, never an environment, a path, a
command or a text. `read_file` stays in the card's workspace or in the results files the card's own text names: no
`..`, no symlink, no secret-looking name (`inspect.SECRET_NAME`). A new field goes into the JSON under the same
`inspect.VERSION`; a changed or removed one bumps it.

## Board

`api.board(conn, now, archive_limit, alive, cgroup_root)` is the one board projection; `hive.py board [--json]
[--archive [--limit N]]` prints it with the process probe `liveness.alive` under `liveness.CGROUP_ROOT`. It
reads the existing card columns, links, active runs and gate claims and stores nothing: the archive is
computed, not flagged. A card has three places: one column (`in_progress`, `waiting`, `done`), the
archive, or off the board.

It finds its cards through the indexes `cards_board` and `links_followup` (`store.BOARD_INDEXES`) and reads only those
rows by key, never a scan of `cards` (`api.BOARD_CARDS`, `tests/hive/bench_board.py`).

Off the board, in no column and not in the archive: a `recurring` card (the rule of a schedule or series)
and a `series_run` card without a `followup` link (a run of a schedule or series; `show` of its rule lists
it under `instances`). A card created with `--followup-of` has that link and is placed like any other card,
whatever class it inherited.

Beside the columns, `series` lists the open rules (`api.board_series`, query `api.BOARD_SERIES` through `cards_board`): every
`recurring` card not `done` or `cancelled`, not stopped and with a next start (`series_open`), soonest first, each with
`id`, `title`, `card_class`, `source`, `created_by`, `reminder` (the text of a reminder series, else null),
`next_start`, `every`, `cron` and `tz`. A dashboard reads its upcoming reminders here (paseka-api, Home's "next").

Every other card is placed by the first matching row:

| State | Also | Place | Badge | `cause` | Reason fields |
|---|---|---|---|---|---|
| `running`, `review` | a `turn` card with a `starting` or `running` run of its `executor` (the engine runs the turn, not probed) | `in_progress` | | | |
| `running`, `review` | a `starting` or `running` run with `vendor` the card's `executor` (an external executor job, not probed) | `waiting` | `external` | `executor` | `reason`: the executor |
| `running`, `review` | a `starting` or `running` run whose process the probe finds alive | `in_progress` | | | |
| `running`, `review` | otherwise, `retry_at` after `now` (backoff) | `waiting` | `external` | `retry` | `until`: `retry_at` |
| `running`, `review` | otherwise (waiting for a worker, panel member or reviewer slot) | `waiting` | `slot` | `queue` | |
| `check` | a `gate_jobs` row (its gate or judge runs) | `in_progress` | | | |
| `check` | otherwise, `retry_at` after `now` (a judge turn failed with a retryable class) | `waiting` | `external` | `retry` | `until`: `retry_at`; `reason`: `tag <tag>` for a tagged card |
| `check` | otherwise (waiting for gate room) | `waiting` | `slot` | `queue` | |
| `done` | finished at or after `now - DONE_WINDOW_S` (2 days) | `done` | | | |
| `done` | finished earlier | archive | | | |
| `cancelled` | | archive | | | |
| `created` | `not_before` after `now` (a hold) | `waiting` | `external` | `hold` | `until`: `not_before` |
| `created` | no hold | `waiting` | `slot` | `queue` | |
| `queued` | `executor_wait` set | `waiting` | `external` | `executor` | `reason`: the executor and its wait reason |
| `queued` | `retry_at` after `now` (backoff or script deferral) | `waiting` | `external` | `retry` | `until`: `retry_at` |
| `queued` | otherwise | `waiting` | `slot` | `queue` | |
| `blocked` | `wait_reason` empty (failed) | `waiting` | `external` | `failure` | `reason`: `block_reason` |
| `blocked` | `wait_reason` `stuck` (rounds in a row ended without a result) | `waiting` | `external` | `stuck` | `reason`: `block_reason` |
| `blocked` | `wait_reason` `process` (the worker exited leaving processes in its unit) | `waiting` | `external` | `process` | `reason`: `block_reason` |
| `blocked` | `wait_reason` `judge` (a judge turn failed with a non-retryable class or answered no verdict) | `waiting` | `external` | `judge` | `reason`: `block_reason`, naming the class and, for a tagged card's failed turn, the tag |
| `blocked` | `wait_reason` `tag` (the launcher refused a tagged head, or no tag-capable vendor may run it) | `waiting` | `external` | `tag` | `reason`: `block_reason`, naming the tag and the refusal class or the vendors |
| `blocked` | `wait_reason` `disputed` (the worker or the judge disputes the task itself; its author decides with `resolve`) | `waiting` | `external` | `disputed` | `reason`: `block_reason`, `disputed:` and who disputes what |
| `blocked` | `wait_reason` `owner` (a head asked the owner a question; the active head brings the answer with `answer`) | `waiting` | `external` | `owner` | `reason`: `block_reason`, `waiting for the owner's answer: ` and the question's first line |
| `blocked` | `wait_reason` `dependency` | `waiting` | `card` | `dependency` | `cards`: blockers not done or cancelled; `reason`: `block_reason` |
| `blocked` | `wait_reason` `children` (an epic) | `waiting` | `card` | `children` | `cards`: required children not done or cancelled; `reason`: `block_reason` |
| `blocked` | `wait_reason` `reminder` (a due reminder) | `waiting` | `external` | `reminder` | `reason`: the reminder's state, `due` or `claimed` |

Any other combination, such as `blocked` with `wait_reason` `schedule` on a card that is not `recurring`,
raises `ValueError` naming the card. Every entry carries the card's user `tag` (null without one). A probe that finds no unit cgroup counts the run as gone; a missing user
manager cgroup raises, as in the reaper. A finish time is `finished_at`, or `updated_at` for a row finished
without it.

Every `waiting` entry also carries `waiting_since`: when the card entered the state it waits in (a `blocked` card:
its `wait_reason`), the `at` of its latest event of the kinds below (`api.WAITING_SINCE_EVENTS`), else its
`updated_at`, clamped to `[created_at, now]`. Only these cards read their events, one indexed query each
(`events_card`). A `running`, `review` or `check` card waits when it is not in progress, and its kinds start or end
its claim, run or gate job, so the latest marks when it last stopped being in progress. Notes written while a card
stays where it is (`steer`, `tagged`, `assigned`, `executor_wait`, `panel_wait`, `budget_wait`, `launch_error`, ...)
do not count.

| State | Events |
|---|---|
| `created` | `created`, `dependency_cleared` |
| `queued` | `queued`, `retry`, `deferred`, `assignee_provider_wait`, `provider_outage_wait`, `provider_failover`, `external_unsent`, `steer_handoff`, `steer_round`, `process_ended`, `dispute_resolved`, `owner_answered` |
| `running` | `claimed`, `run_reaped`, `run_finished`, `panel_report`, `retry` |
| `review` | `review_requested`, `claimed`, `run_reaped`, `run_finished` |
| `check` | `run_finished`, `panel_synthesized`, `children_done`, `gate`, `judge`, and `process_wait` (a card parked on its head's processes after an exit 0 goes on to `check` without an event) |
| `blocked`, `wait_reason` empty, `stuck`, `judge`, `tag`, `disputed`, `owner` | `blocked` |
| `blocked`, `process` | `process_wait` |
| `blocked`, `dependency` | `dependency_wait` |
| `blocked`, `children` | `children_wait` |
| `blocked`, `reminder` | `reminder_due` |

`in_progress` is in queue order (priority, then age); `waiting` is longest waiting first (`waiting_since`, then
`created_at`, then id); `done` and the archive are newest finish first, the archive cut to `archive_limit`. The
text board prints each waiting entry's time since `waiting_since` (`for 3h`).

## Reminders

A card created with `--reminder TEXT` (`api.create(reminder=...)`) is a reminder (ADR-0100): the text, verbatim, not
blank and at most 32 KiB, is in `cards.reminder`. It needs `--not-before`, `--hold` or a schedule and runs no head, so
it takes no script, executor, model, effort, panel, assignee, review, judge acceptance, recheck, dependency, epic or
parent; its acceptance is optional. Each instance of a recurring reminder copies the text and is a reminder.

At `not_before` the dispatcher writes, in one transaction, the reminder's row in table `reminders` (state `due`), the
card's move to `blocked` with `wait_reason` `reminder`, the event `reminder_due` and one outbox event of kind
`reminder_due` (`hive:<card>:reminder_due`) whose payload carries `text`; it starts no head. Then:

- `hive.py reminder claim CARD` makes a `due` reminder `claimed`; `reminder send CARD [--text TEXT]` sends a claimed one
  through `paseka-tg notify` (the original without `--text`) and prints the receipt; `reminder withdraw CARD --reason
  TEXT` makes a claimed one `withdrawn` and cancels its card, sending nothing. The actor (`--by`) is `secretary` or
  `owner_actor`. Each verb holds the dispatcher's lock file; a refusal (not a reminder, not due, wrong state, card no
  longer waiting) is one stderr line and exit 2, a failed send exit 1.
- The fallback: every tick, a `due` reminder `[reminders] unclaimed_s` (180) after it fell due, or a `claimed` one
  `claim_silence_s` (300) after its claim, is sent with its original text, `[tg_binary, "notify", "--config",
  tg_config]` with the text on stdin; once delivered the secretary gets a `reminder_fallback` event naming the text,
  why, and the receipt.
- Delivered means a receipt with a message id: the row keeps who sent what and the receipt, the card is `done` with the
  text as its result, and no `task_result` is written. A failed send (any non-zero exit, a timeout after
  `notify_timeout_s`, exit 0 without a receipt) keeps the state, counts an attempt and is retried by the fallback after
  `retry_s`; the `max_attempts`-th blocks the card as a failure (state `failed`, a `task_blocked` event).
- A send that reached Telegram but was not recorded (a crash in between) is sent again: a reminder may come twice,
  never not at all. A cancelled reminder card is never sent.

`hive.py show CARD` prints the reminder's state and text; `api.get` returns its row as `reminder_state`.

The secretary reaches the verbs through `paseka-hive-mcp`'s `hive_reminder` and creates a reminder with `hive_create`'s
`reminder` (ADR-0101). The kinds `reminder_due`, `reminder_fallback` and `watchdog_alert` need the `paseka` delivery
adapter: the `drop` adapter's older inbox library refuses them, and then only the fallback reaches the owner.

## Provider failures

The runner gives a worker head run that did not end well its class in `runs.provider_failure`
(`heads.provider_failure`). The vendor's terminal event in the head's root stream decides (`heads.terminal_event`): a
Claude head's last `result`; a codex head's last `turn/completed` or final `error` notification (app-server), else
its last `turn.completed`, `turn.failed` or `error` (exec). The text of an error event is matched against
`heads.PROVIDER_FAILURES` in order: `http_429`, `usage_limit` (a billing `credit balance` refusal too), `http_401`
(`heads.HTTP_401`), `http_5xx`, `network`, `session_poisoned` (a 400 invalid-request error: the vendor refuses the
transcript, which cannot go on). Text of the
head's own work (assistant messages, tool calls and results) never decides: only a log without a terminal event is
matched, and then only its lines that are no stream event. A run no pattern matches is `before_first_token` when it
wrote no output token; the reaper gives that class to a head that was gone before it wrote a log line.

`session_poisoned` fails the round (`Dispatcher.fail`, one retry) with the run's break context as the next worker's
feedback, and the next head is a new session: the hive passes no resume flag. The retry starts at once, unless the
card's previous worker run was a poisoned session too: then it waits for `[retry_backoff]`. It opens no cooldown,
fails over to no vendor and waits on no outage. Every other class opens the vendor's cooldown
(Cooldowns, below), then requeues an assignee card that waits on its executor (`assignee_provider_wait`), else fails
over once to the other vendor in the same round (`provider_failover`), else, when the step has more
than one enabled vendor, waits while every one of them cools down (`provider_outage_wait`), else fails the round with the break context, without backoff. The processes
such a head left running: `hive/RESULTS_AND_GATES.md`.

## Cooldowns

A vendor's provider failures but `session_poisoned` open `provider_cooldown:<vendor>` in `meta` (`Dispatcher.record_provider_failure`,
`[provider_cooldown] base_s` doubling up to `max_s`; a run of the vendor that exits 0 deletes it), and an external
executor's refused login `executor_cooldown:<name>` (`Dispatcher.start_cooldown`, its `cooldown_s`). While one is
active (`until` after now), `heads.allowed_vendors` leaves the vendor out and `admit_external` holds the executor's
sends; both are read on every tick, so a card waits no longer than the key. `hive.py cooldown list [--json]` prints the
active ones (kind, name, until, failures or reason; `dispatcher.cooldowns`). `hive.py cooldown clear NAME --reason TEXT
[--by ACTOR]` (`Dispatcher.clear_cooldown`), under the dispatcher's lock file, deletes both keys of NAME that are
active and journals one `cooldown_cleared` event (`name`, `keys`, `until`, `failures`, `reason`) with the actor and no
card; the next tick may start the cards that waited for it. A blank reason or no active cooldown of NAME is one stderr
line and exit 2, and nothing is written. Clear it once the cause (an expired login, an outage) is fixed.

A failed round's `[retry_backoff]` is no cooldown: `hive.py retry-now CARD [--by ACTOR]` (`api.retry_now`) clears
the `retry_at` of a queued card and journals `retry_now` (the lifted `retry_at`) with the actor, so the next tick
launches its next round; the failure budget and `retry_streak` stay. Any other card is one stderr line and exit 2.

## Watch collectors

A watch tick (`hive/watch.py`) runs its job's collector, a script at the configured path that prints
`{"signals": [...]}`. A collector of one owner's own sources is profile pack and stays outside this tree
(ADR-0068 section 3). The tick runs it with this tree's root first on `PYTHONPATH` (`watch.collector_environment`),
so such a collector imports `hive.watch_collect`, the store and the API of the very release that runs the tick, with
no `sys.path` entry of its own. A `.py` collector without the executable bit runs on the release's own interpreter.

## Watchdog

`hive.py watchdog` (`watchdog.Watchdog.run`, ADR-0101) is one run of the stall watchdog, a oneshot outside the
dispatcher that the user timer `paseka-hive-watchdog.timer` starts every 5 minutes. It calls no model. A run:

1. sends the overdue alerts: the reminders' fallback (Reminders, above) over the open reminders the actor `watchdog`
   created, as `watchdog`, under the dispatcher's lock file tried every second for `lock_wait_s` (150) and without it
   past that (a dispatcher stuck in a tick);
2. checks each condition and makes one alert per de-duplication key that holds and is past its condition's
   `cooldown_s`: `queue_stalled` (cards that may launch waited `stall_s`, 900, while the dispatcher has not ticked or
   no head started for as long), `vendor_cooldown:<vendor>` (its text names `hive.py cooldown clear`, Cooldowns,
   above), `vendor_auth:<vendor>` (among the newest `watchdog.AUTH_RUNS`, 200, runs read by primary key, the
   vendor's newest decisive run is a handled one with provider failure `http_401`, a refused or expired login, and
   not one that exited 0; the text quotes the failure, redacted and cut to 300
   characters: a Claude head's last `result` text in its `head.log`, else the last log line matching
   `heads.HTTP_401`; it fires at the first run after the first such failure), `qb_limit:<provider>` (`qb_usage_pct`, 90, of the weekly
   limit by `heads.weekly_left`, of `qb_providers` or all), `series_superseded:<series>` (the last `superseded_runs`,
   3, ended instances cancelled as superseded), `escalation_unread:<id>` (`escalations_command`'s JSON list of
   `{"id", "created_at", "read"}`, unread `escalation_age_s`, 1800), `bridge_token_refused` (a line of
   `journal_command --unit=<bridge_unit> --since=@T --output=json --no-pager --quiet` within `bridge_window_s`
   matching `bridge_pattern`), `wait_on_finished:<card>:pr:<n>` or `:run:<id>` (a running or review card's active head,
   or a unit its command lines name, has run a command `finished_wait_s`, 600, or longer that waits on a pull request
   merged, closed or with every check completed, or a workflow run completed, `finished_wait_s` or longer ago; read
   through `inspect.head_waits`, the same code as `hive.py inspect`, with `gh_command`, `["gh"]`, at most
   `inspect.MAX_PULLS` lookups per card; a command without `--repo` is looked up with the explicit `--repo` of its
   cwd's GitHub origin, else of the card workspace's only GitHub repository (`inspect.default_repo`); a failed lookup
   skips that card only: a `skipped` entry, not an error) and
   `wait_nudge_repeat:<card>:<pid>` (`nudge_repeats`, 3, `wait_nudge` events in a row on one pid of a running or review card
   whose head waits on no pull request or workflow run that is still pending; once per card and pid);
3. publishes its own unpublished outbox rows through the delivery adapter.

An alert is a reminder card of the actor `watchdog` (class `system`, title `watchdog: <condition>`, idempotency key
`watchdog:<key>:<n>`), due at once with the outbox event `hive:<card>:watchdog_alert` whose payload carries the text,
`condition`, `key` and `facts`; the meta row `watchdog:<key>` keeps the last alert of the key. The text is a fixed
template of the facts, never model output. The secretary claims, sends and withdraws it as a reminder; the dispatcher's
tick sends it as an overdue reminder too. The summary `{sent, lock, fired, published, errors, skipped}` is one JSON
line on stdout; a source that fails is one stderr line each, the other conditions still run, and the exit is 1; a card a
condition could not check (`skipped`) is one stderr line `hive: watchdog: skipped: ...` each and leaves the exit 0.

## Rotation

`scripts/hive_worktree_rotation.py` is a oneshot of the deployment's timer (every 4 hours); it writes nothing to
`hive.db` and needs no dispatcher restart. A dry run by default, `--apply` to act; nothing inside the backup window
03:00-05:00 of `owner_tz`. Each run takes two batches of at most `--batch` (1000) cards from `hive.db` in finish order
(`finished_at`, else `updated_at`, then id) through the index `cards_finished` (`store.ROTATION_INDEXES`), on a
read-only connection (`store.connect_readonly`), each after its own cursor in the state file (`--state`,
default `<rotation_log without suffix>.state.json` beside the log, `{"cards": [finish, id], "series_runs": [finish,
id]}`). Only an applied run moves a cursor, and a card is looked at once (`--reset-cursor` starts over). After
`--max-seconds` (600) it takes no new card and the cursors stop before the first card it did not finish.

- `cards`: final cards (`done`, `cancelled`, `blocked` without `wait_reason`) finished `--min-age-hours` (6) ago. Their
  workspace `<workspaces>/<id>` is walked `--max-depth` (4) levels down, never through a symlink, `.git`, `target`,
  `node_modules`, `venv` or `.venv`. Build output (`target`, `venv`, `.venv`, `node_modules`) is removed, inside a
  checkout only when `git ls-files` lists nothing in it (even when the checkout stays). A checkout below the root is
  removed when clean, pushed, without a stash, hosting no other worktree and lending its objects to no clone under the
  workspaces root; a linked worktree through `git worktree remove`.
- `series_runs`: cards of class `series_run`, not `owner_visible`, `done` or `cancelled` `--series-age-hours` (24) ago,
  with no `[NEWS]` or `[SERIES-STOPPED]` in `result` or any run's `report`, no `series_stopped` and no `loop_stopped`
  event. The whole workspace is removed when it holds no git checkout. Their reports stay in `runs.report`; `inspect`
  shows the workspace as not existing and `hive.py file` refuses with "no longer exists".

A workspace must be a real directory directly inside the workspaces root; a symlink or anything resolving outside is
skipped and logged. Each removal or skip is one JSON line in `rotation_log` (`what`: `checkout`, `build`,
`workspace`); stdout is one summary `{apply, skipped_window, cards, series_runs, removed, skipped, build_removed,
build_skipped, workspaces_removed, workspaces_skipped, more, deadline_hit, freed_bytes, elapsed_s, cursor,
skip_reasons}` (`removed`/`skipped` count checkouts; `more` means the next run has cards waiting).

## Disputes

A dispute is about the task itself (its premise, an artifact it requires, its acceptance), not about the work, and
it is never a failure. The worker raises one with a report whose first line has the status `disputed`
(`RESULT: disputed ...`, `dispatcher.DISPUTED_RE`); the judge with `VERDICT: disputed` and its reason. A round whose
worker disputes is not reworked: a failed acceptance goes to the author without a judge turn, and a judge `rework`
of it counts as `disputed` (a judge `done` still finishes the card: the result counts, not the artifacts).
`Dispatcher.dispute` writes the event `disputed` (round, by, reason) and blocks the card with `wait_reason`
`disputed`; the secretary gets one `task_blocked` event `hive:<card>:disputed:<round>` with `disputed`
(round, by, reason, author) and a note (`dispatcher.DISPUTE_NOTE`), always through the inbox. Only the card's
author, the secretary or the owner actor can run `resolve`: `hive.py resolve CARD accept [TEXT]` finishes it `done`,
`hive.py resolve CARD rework TEXT` queues the next round with TEXT as its feedback and spends no failure (event
`dispute_resolved`); `cancel` drops it. `release` refuses a disputed card.

Who decides a dispute: the card's author, usually the secretary. The worker and the judge are the two sides and
never decide it; neither has the context in which the card was written. The author reads the evidence in
`disputed` and picks one of three: `resolve accept` (the worker's result stands), `resolve rework TEXT` (a new
round with corrected instructions) or `cancel` (the card was not worth doing). The author asks the owner only
when the decision needs knowledge that only the owner has, and then in one sentence; every other dispute is
settled without the owner.

## Owner questions

Any head of the hive, whatever its card's class or executor, can ask the owner a clarifying question on its card
(ADR-0140 section 11). It asks while it runs with `hive.py ask CARD QUESTION` (C2 `hive_ask`; a CLI head, which has no
hive MCP server, gets the `paseka-hive ask` instruction in its generated CLAUDE.md / AGENTS.md, `heads.prepare_workspace`), or ends its round with a
report whose RESULT line has the status `needs-owner` (`dispatcher.NEEDS_OWNER_RE`), the rest of that line being the
question (`Dispatcher.owner_question`; the whole line when nothing follows the status). A report that asks goes to no
gate; a steer that arrived meanwhile gets its round first, as before a dispute. `Dispatcher.ask_owner` writes the event
`owner_question` (round, run, by, question) and blocks the card with `wait_reason` `owner` and `block_reason` `waiting
for the owner's answer: <question>`, the hive's owner wait with no state of its own; a head still running goes on, and
a run that ends meanwhile is ignored (`run_ignored`). The secretary gets one `task_blocked` event
`hive:<card>:owner_question:<event id>` with `owner_question` (round, by, question, author) and a note
(`dispatcher.OWNER_QUESTION_NOTE`), always through the inbox; `ask` publishes it at once. `ask` refuses a card without a
running worker run of its round and one whose head takes no steer (a script, a panel, an external executor other than
a `turn` card's engine).

The active head asks the owner and brings the answer back with `hive.py answer CARD TEXT` (C2 `hive_answer`); only
the card's author, the secretary or the owner actor can, and a card not waiting `owner` is refused. `Dispatcher.answer`
writes the event `owner_answered` (round, question, text, by, delivery) and the card leaves the wait: with a worker run of
its round still running, the card is `running` again in the same round and the answer is a steer to that head
(delivery `steer`, `hive/LIVE_STEER.md`; a `turn` card's through the engine client's `steer JOB`); otherwise the card is
`queued` (delivery `round`): an ordinary card's next round has the answer and the question as its feedback, as after a
`resolve rework`, and a `turn` card's engine gets the answer on stdin of the client's `answer JOB` when the card is
launched again (`Dispatcher.rerun_turn`, event `turn_answered`). `release` refuses a card waiting `owner`.

## Journal contract

Readers outside the hive follow `hive.db` incrementally. A dashboard importer, for example, opens it read-only every
minute and reads only rows past its last `rowid`/`id` marks, the runs that are open or not yet handled, and the cards
it last saw outside `done`/`cancelled`. That is enough only while hive code keeps these rules:

- `events` are append-only: never updated or deleted. Cards are never deleted. A gate row is never updated in
  place; a retry replaces it with `INSERT OR REPLACE` and so gets a new id.
- Any change to a `done` or `cancelled` card writes an event on that card in the same transaction. So does any
  change or removal of a link, on its `card_id`, and any change to a run that has ended and been handled.
- A new card, link, run, gate or event needs no event of its own.
- An event without a card (`card_id` NULL) records a change of hive-wide state outside the board; the one kind is
  `cooldown_cleared` (Cooldowns, above).

`tests/hive/journal_watch.py` checks this on every store connection of every test. It adds TEMP triggers to the
connection and wraps `store.tx`; writes made by test code that arranges a board are skipped. A change that breaks
a rule fails the test that made it. Either journal the change, or name the new exception here and in
`journal_watch.py`, and tell the readers.

## Local check

CPython 3.12, from the repository root, the same installs and pytest call as the CI job `hive-py`:

```sh
venv="${TMPDIR:-/tmp}/hive-py-venv"
python3.12 -m venv "$venv"
"$venv/bin/pip" install --require-hashes --no-deps -r hive-py/requirements.lock
"$venv/bin/pip" install --require-hashes --no-deps -r hive-py/requirements-test.lock
"$venv/bin/python" -m pytest hive-py/tests -q -p no:cacheprovider
```

The tests write their own config under their temporary directory; they need no `HIVE_CONFIG`.
`python3 -m ci.broad_check` does not run this suite.

## Mutation testing

Workflow `hive-mutants.yml` changes one expression of `hive/` at a time and runs the tests that reach
it (ADR-0197). It runs weekly over every module. By hand, over the named modules and functions, or without
`-f` over all of them:

```sh
gh workflow run hive-mutants.yml -f modules="judge.py dispatcher.py:claim dispatcher.py:acceptance"
```

`FILE:NAME` is every function and method called NAME at the top level of the module or of its classes; job `plan`
stops the run when mutmut can mutate none there (a nested function, or one with a decorator other than
`staticmethod` and `classmethod`). An entry of `mutants-equivalent.toml` for a function outside the run is not
stale.

The step summary of its job `summary` and the artifact `hive-mutation-summary` list each missed mutant with its file and line;
`no covering test` marks one that no test reaches in its own process. The summary also counts, by test, the failures under a
mutant that passed when repeated: these tests are unstable. `tests.json` in a shard's artifact `hive-mutants-NN` names the
mutant of each such failure and the test that killed each caught mutant.
