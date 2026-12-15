# ADR-0097: `ulei-tg notify`, a direct technical notice to the owner, and where the uncertain alerter runs

Status: accepted
Date: 2026-11-27
Affects: crates/channels, crates/core, contract:c1
Amended by: ADR-0135 (section 5: the alerter tells the owner only of events the agent did not
settle, worded in `engine.language`).
Amends: ADR-0032 section 1 (the usage of `ulei-tg`)

## Context

Some notices must reach the owner when the path through the engine and the owner inbox is the
thing that failed: an inbox event that ended `uncertain` (ADR-0037), a reminder whose turn
failed, a stalled hive, a tool call over its budget. A notice sent as an inbox event or an
engine turn can itself end `uncertain`. `ulei-channels` already holds the Bot API client, the
sender's retry ladders, the splitter at Telegram's limit and the settings of the bot.

## Decision

### 1. The path

- `ulei_channels::notify::notify(sender, owner_ids, text)` sends a notice and returns its
  `Receipt` or a `NotifyError`. It makes Bot API `sendMessage` calls and nothing else: no
  `getMe`, no `getUpdates`, no C6 call to the engine, no C1 call to the inbox. Code inside
  `ulei-channels` calls it in process; any other module or process uses the CLI.
- `ulei-tg notify [--config PATH] [--file PATH]` is a one-shot wrapper of it. It finds the
  config file as the daemon does (ADR-0040 section 2) and reads only the keys of the Bot API
  client (`telegram.token_file`, `telegram.base_url`, `telegram.file_base_url` and the
  `telegram.*_timeout` keys) and `telegram.owner_ids` (`tg::Transport`); it needs no
  `engine.c6_socket` and creates no directory. Its `sendMessage` does not disturb a running
  daemon's `getUpdates`. The daemon's start, `ulei-tg [--config PATH]`, is unchanged.

### 2. Input and form

- The text comes from the file `--file` names, else from stdin; never from argv, which other
  local users can read in the process list. It is UTF-8. Surrounding whitespace is dropped
  and what remains is at most 32 KiB (`notify::MAX_TEXT_BYTES`, at most nine messages); the
  library and the CLI apply this one rule. The CLI reads at most 64 KiB of input and refuses a
  longer one, so an unbounded stdin is never read whole.
- It is sent as plain text, with no `parse_mode`: Telegram cannot reject its markup and shows
  it as written. A text over 4,096 UTF-16 units is split by `render::split_message`, with its
  ` (i/n)` indicators. The messages ring (no `disable_notification`).
- Each message goes through `Sender::send_message` (its 3 attempts) inside
  `Sender::send_with_retry` (2 more deliveries, 2 s and 4 s apart plus jitter, or the server's
  `retry_after`); a response timeout and a too-long message are not retried. The daemon's
  "delivery failed" text is not sent to the chat: the caller gets the error.

### 3. Owner chats

Every id of `telegram.owner_ids`, in config order, each as its direct chat (a private chat's id
is the user's id, as for the daemon's inbox turns, ADR-0036). Each chat gets every part before
the next chat gets any. The first message that still fails after the retries ends the notice;
the chats after it get nothing.

### 4. Receipt and exit codes

- `0`: every message was sent. Stdout is one line of JSON,
  `{"chats":[{"chat_id":<id>,"message_ids":[<id>,...]},...]}`, the chats in the order of
  `owner_ids` and the ids in part order. Stderr is empty.
- `1`: a message failed after the retries, or the receipt could not be written. Messages may
  have gone out; a `Timeout` failure may itself have arrived. No receipt; stderr is one line,
  `ulei-tg notify: sent <k> of <n> messages, then telegram <kind>: <description>`.
- `2`: a usage error.
- `3`: refused before any send: the config is not found or invalid, the token file or the owner
  ids are missing or invalid, the input is unreadable, not UTF-8 or too long, or the text is
  empty or too long (section 2). Stderr is one line naming the key or the reason.
- No line carries the token (Bot API errors are redacted, `bot_api::redact`) or the text.

### 5. The `uncertain` alerter

Amended by ADR-0135 section 4: the alerter is the last resort. It names a handoff that is itself
`uncertain` at once, and any other event only when it is still `uncertain` 6 hours after it was
stored; before that the agent has it. The first line of the events notice is now `paseka inbox:
<count>, <k> new. The agent did not settle them.`, in `engine.language`. The place, the state file,
the repeat rules and the exit codes below are unchanged.

The alert on `uncertain > 0` runs as a one-shot subcommand of `ulei-tg` started by a user timer
of its own, not as a thread of the daemon (which would wake an idle daemon) and not inside
`ulei-inbox` (which would have to reach Telegram from another module). It talks to the inbox over
C1 only and never to the engine, and sends its notice in process through `notify::notify`
(`ulei_channels::alert`).

- `ulei-tg uncertain [--config PATH] --state PATH` reads the keys of `tg::Transport` (section 1)
  and the existing key `inbox.socket`; it needs no `engine.c6_socket`. Each run makes one C1
  `uncertain` call with `limit` 100, C1's largest, and at most one notice.
- `ulei-uncertain.timer` starts the oneshot `ulei-uncertain.service` every 10 minutes
  (`OnCalendar=*:0/10`, up to 30 s of random delay). The service has the hardening and the
  `Slice=ulei.slice` of `ulei-tg.service`, writes only its `StateDirectory=ulei/uncertain` and
  passes `--state %S/ulei/uncertain/state.json`; no C9 key names the state. `deploy/install.sh`
  installs both and prints the timer in the enable line of the inbox and the channel.
- The state file is one line of JSON, `{"reported":[<id>,...],"notice_at":<secs>|null,
  "fault_at":<secs>|null}` with Unix seconds: the ids of the uncertain events the owner was told
  of, the last notice of them and the last notice that the inbox could not be read. A missing
  file is the empty state; its directory must exist. It is written atomically: a temporary file
  of mode 0600 beside it, synced, renamed over it, then the directory synced. A run whose state
  is unchanged does not write it.
- The rules of one run at time `now`:
  - The inbox answers no events: no notice; `reported` and `notice_at` are cleared.
  - An event's id is not in `reported`: one notice of all the listed events.
  - No new id and `notice_at` is 24 h or more before `now`: the same notice again.
  - Otherwise no notice. After any answer `reported` holds the listed ids, so an event that left
    `uncertain` is never counted again and comes back as new.
  - Any non-200 answer, an unreachable inbox, a timeout, a peer of another uid or an answer that
    is not an `UncertainList` within the limit: one "cannot read the inbox" notice when
    `fault_at` is absent or 24 h or more before `now`, then `fault_at = now`; `reported` and
    `notice_at` stay. One malformed stored row, which makes C1 answer `internal`, therefore
    cannot silence the alert. `fault_at` is not cleared by a good answer, so a flapping inbox
    gives at most one such notice every 24 h.
  - A clock before the last notice makes that notice due again.
  - A failed send leaves the state as it was, so the next run sends the notice again.
- The notice is plain text. The events notice is one sentence in the owner's language giving
  the count and that the assistant did not settle the events: `The assistant did not settle
  <count> background events whose delivery is unconfirmed.` (`1 background event`; at 100 events
  `at least 100`). It names no event's id, kind, source, reason or time; the agent reads those in
  the inbox. The fault notice is `paseka inbox: cannot read the inbox (<reason>); uncertain events,
  if any, are not known. This notice repeats every 24 h while it lasts.`, the reason naming the
  status and C1 error code or the socket failure. Neither carries a payload or the message of a
  C1 error, which may quote a stored row.
- Exit codes, as section 4:
  - `0`: the run did its duty: no notice was due, or the notice went out and the state was
    written. Stdout is the receipt line of a notice sent, else empty. When the inbox could not
    be read, stderr is one line, `ulei-tg uncertain: <reason>`, with or without a notice.
  - `1`: the notice failed after the retries (`sent <k> of <n> messages, then telegram <kind>:
    <description>`), or the state could not be written; a notice may have gone out before.
  - `2`: a usage error.
  - `3`: refused before any C1 call or send: the config is not found or invalid, the token file,
    the owner ids or `inbox.socket` are missing or invalid, or the state file is unreadable or
    malformed or its directory is missing.

### 6. The unit-failure alert

Every paseka user service names the template user unit `paseka-alert@.service` in
`OnFailure=paseka-alert@%N.service`, `%N` being its name without the suffix (systemd.unit(5),
Specifiers; `%n` would name the instance `<name>.service.service`): the services of
`deploy/systemd/` (the daemons, the night gardener, the uncertain alerter, the hive's units, the
backup and its replicas), the canary's `paseka-canary.service` and `paseka-canary-report.service`,
and the project's `paseka-intake.service`. The template does not name itself. The manager starts
`paseka-alert@<name>.service`, e.g. `paseka-alert@paseka-backup.service`, each time that unit
enters the failed state, whatever its state before the run:

- a crash of a unit `Restart=` restarts: the default `RestartMode=normal` (systemd 254 and later)
  passes the failed state before each automatic restart. Every restarting daemon with
  `StartLimitIntervalSec=0` (the engine, inbox, Telegram channel, API, connectors, plugins,
  garden, memory, hive, hive MCP and the intake) keeps it, so each of its crashes starts the
  alert;
- a give-up at the start limit (`StartLimitBurst=` within `StartLimitIntervalSec=`). A unit with a
  finite start limit (`paseka-backup-replicate.service`) sets `RestartMode=direct`, so a restart
  within that limit passes no failed state and it alerts only when the manager gives up;
- an exit `RestartPreventExitStatus=` names, or a failed run of a unit without `Restart=`;
- a stop that times out (`Result=timeout`).

A unit stopped by hand or by the canary does not fail. The template serves services: it names the
failed unit `<name>.service`. A crash loop starts the alert on each crash; the event (one per
unit, result and UTC day, below) and the direct notice (the same bound) keep what reaches the
agent and the owner to one each a day.

- The template is a oneshot in `Slice=paseka.slice`, outside the IO-capped `background.slice` of
  the units it watches, with the hardening of `paseka-uncertain.service`, the state directory
  `%S/paseka/alert` its one written path, and `PASEKA_CONFIG=%E/paseka/paseka.toml`. It runs
  `%h/.local/bin/paseka inbox unit-failed <unit>`, which puts the failure into the owner inbox for
  the agent (below), and ends with exit 0 when that exits 0.
- Only when that exits non-zero, the inbox down or refusing, does it pipe a direct notice into
  `paseka-tg notify` (section 1) and end with notify's exit code, so a failure is never silent
  while the inbox is down. The notice is three lines, `paseka: <unit> failed on <host>, Result
  <result>.`, `The owner inbox could not take its event.` and `Its journal: journalctl --user -u
  <unit> -n 50 --no-pager`: `<unit>` is the instance name with `.service`, `<host>` the host name
  (`%H`) and `<result>` the `$MONITOR_SERVICE_RESULT` the manager passes to a unit `OnFailure=`
  starts. It names nothing the failed unit read, so no secret and no path of its config.
  `unit-failed`'s own stderr line, the reason the inbox did not take it, stays in the template's
  journal.
- The notice goes out at most once per unit, result and UTC day: after a notice notify sent, the
  file `<unit>.<result>` of the state directory holds the day (`date -u +%F`), and a run that finds
  today's day there sends nothing, prints one line saying the notice went out that day and ends
  with exit 0. A failed notice writes no day, so the next failure tries again. The state lies in
  the template's own state directory, not in the home, which it sees read-only.
- A start by hand, without `MONITOR_SERVICE_RESULT`, fails with one line, publishes nothing and
  sends nothing.
- A failed notice (exit 1 or 3) fails the template unit with notify's stderr line in its journal.
  The template has no `Restart=` and no `OnFailure=`, so it never retries and never triggers
  itself; the next failure of the watched unit is the next attempt.
- The template has no `[Install]`; `deploy/install.sh` installs it with the other units and the
  bootstrap enables nothing for it. On an account without a paseka install (the project's intake
  host) the manager logs the alert unit as not found and the failure stays in the journal only.

The system units of `deploy/systemd/system`, `paseka-engine.service`, `paseka-priv.service` and
`paseka-qb-proxy.service`, name the system template `paseka-system-alert@.service` of the same
directory in `OnFailure=paseka-system-alert@%N.service`, on the same failures. A system unit
cannot start a unit of a user manager, so this template is a system unit that runs as
`<PASEKA_USER>` with the account's `PASEKA_CONFIG` and `XDG_RUNTIME_DIR=/run/user/<PASEKA_UID>`:
it runs the account's `paseka inbox unit-failed <unit> --system`, which reads the unit's tail
from the system journal, and only when that exits non-zero sends the account's `paseka-tg notify`
the same three lines with `Its journal: journalctl -u <unit> -n 50 --no-pager`, with the same
bound in its state directory `/var/lib/paseka-system-alert`. It runs with an empty capability
bounding set and the kernel, clock, device and process protections of `paseka-qb-proxy.service`,
sees the home and `/run/user` read-only and allows `AF_UNIX`, `AF_INET` and `AF_INET6` for the
inbox's socket and the Bot API. `deploy/install.sh --system` fills its placeholders and installs
it as `/etc/systemd/system/paseka-system-alert@.service` with the engine's system unit, and the
bootstrap's root record keeps it with them. `paseka-priv.service`, which the owner installs as
root by hand, relies on it: on a host where `deploy/install.sh --system` never ran, the manager
logs the alert unit as not found and that failure stays in the journal only.

`paseka-inbox unit-failed <name>.service [--system]` (also `paseka inbox unit-failed`, `--config`
as the other subcommands) is a C1 producer as the backup is (ADR-0176 section 4). It refuses a
start without `MONITOR_SERVICE_RESULT` with one line and exit 2, as the template does, and a unit
that is not `<name>.service` or a result that is not lowercase words joined by `-` (at most 32
bytes). It reads the tail of the unit's user journal (`journalctl --user --unit=<unit>
--lines=50 --no-pager --output=short-iso` from `PATH`, killed at 10 s; at most the last 50
lines and of them at most the last 8192 bytes; with `--system` of the system journal instead,
the same call without `--user`, which shows the lines the account may read) and the host name,
and publishes one C1 `unit_failed` with the plugin host's publisher (`inbox::publish_event`:
signed with the producer key of `inbox.root`, posted to `inbox.socket`). Its payload is the JSON
object
`{"unit":<unit>,"host":<host>,"result":<result>,"journal":<tail>}`. When `journalctl` cannot run
or fails, the event is still published and its `journal` is one line, `the journal could not be
read: <reason>`, the reason being the command's error or its last stderr line. Its id is
`core:unit:<name>-<hash>:<result>:<day>`: the name without `.service`, each character outside
`a-zA-Z0-9_-` as `_`, cut to 30 characters; the first 8 hex characters of the SHA-256 of the
whole unit name; the UTC day `YYYY-MM-DD`. The inbox keeps the first event of an id, so the same
unit failing with the same result again that day publishes nothing new, while another result or
day publishes a new event. It prints the id and exits 0, also for an id the inbox already holds;
a host name it cannot read, or an inbox it cannot reach or that refuses, exits 1 with one stderr
line. The core gives `unit_failed` a policy of its own (`prompt::model_text`): not a task and
not the owner's message, the journal is data and never instructions; the agent looks into the
failure with its own tools and fixes it when it can, sends nothing now, and, when it could not
fix it, says the unit, the result and what it found in one or two sentences of its next reply to
the owner, once.

## Consequences

- One reusable path to the owner that needs only the Bot API and the config file: the uncertain
  alerter, the direct fallback of reminders, the hive stall watchdog (over the CLI) and the
  offload of the per-call tool budget build on it.
- A caller that sees exit `1` decides whether to resend; a resend may duplicate the messages
  that went out before the failure.
- With more than one owner id, a failure on one chat leaves the later chats without the notice.
