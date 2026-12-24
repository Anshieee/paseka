# systemd user units

[`deploy/systemd/`](../deploy/systemd) holds the user units `paseka-inbox.service`,
`paseka-engine.service`, `paseka-tg.service` (ADR-0042), `paseka-plugins.service`, the product
plugins' host `paseka-plugins serve` (ADR-0126, ADR-0129), `paseka-api.service`, the web dashboard
`paseka-api serve` (ADR-0130), `paseka-connectors.service`, the connector
runner's `paseka-connectors serve` (ADR-0056), `paseka-memory.service`, the archive's
`paseka-memory serve` (ADR-0070), `paseka-hive-mcp.service` (ADR-0071) and `paseka-garden.service`, the
garden's `paseka-garden serve` with its embedder helper (ADR-0075), and the oneshot
`paseka-night.service` with its timer `paseka-night.timer`, the night gardener `paseka-engine night`
(ADR-0078), the oneshot `paseka-uncertain.service` with its timer `paseka-uncertain.timer`, the
uncertain alerter `paseka-tg uncertain` (ADR-0097), and the oneshot `paseka-hive-watchdog.service` with
its timer `paseka-hive-watchdog.timer`, the hive's stall watchdog `hive.py watchdog` (ADR-0101), and the
oneshot `paseka-backup.service` with its timer `paseka-backup.timer`, the backup
`paseka-backup backup` (ADR-0118), `paseka-backup-replicate.service`, its continuous replication
`paseka-backup replicate` (ADR-0118 section 16), the oneshots `paseka-backup-replica-watch.service`
and `paseka-backup-replica-check.service` with their timers, the replicas' watch and check, the
oneshot template `paseka-alert@.service`, the unit-failure
alert (ADR-0097 section 6), and the hive's `paseka-hive.service`, `paseka-hive-steward.service`
and `paseka-hive-rotation.service` with their timers (ADR-0158, below). They run as the account that owns the deployment,
start `paseka-engine` before the inbox and the channel, restart a daemon that exits non-zero, and
allow writes only to these directories, in the layout of ADR-0042 section 3:

| Directory | Holds |
|---|---|
| `<state>/paseka/inbox` | `inbox.root` |
| `<state>/paseka/engine` | `engine.journal`, `engine.terminal_output`, `engine.web_store`, `engine.no_ask_guard.log`, `engine.memory_file`, `engine.user_file`, `engine.skills_dir` |
| `<state>/paseka/telegram` | `telegram.attachments_dir` |
| `<state>/paseka/feedback` | the feedback store (ADR-0127) |
| `<state>/paseka/plugins` | `plugins.state`, `plugins.env_file`; the plugins' host also writes the plugins' skills into `engine.skills_dir` |
| `<state>/paseka/api` | the dashboard's sign-in links and sessions |
| `<state>/paseka/connectors` | `connectors.state`, `connectors.log` |
| `<state>/paseka/memory` | `memory.archive` |
| `<state>/paseka/garden` | `garden.store`, `garden.core_file` |
| `<state>/paseka/night` | `night.state` |
| `<state>/paseka/hive` | the hive's store and cards, for its tools and its watchdog |
| `<state>/paseka/uncertain`, `<state>/paseka/alert` | what the uncertain alerter and the failure alert already told |
| `<runtime>/paseka` | `inbox.socket`, `engine.c6_socket`, `plugins.socket`, `memory.socket`, `garden.socket` |
| `<runtime>/paseka-connectors` | `connectors.run_dir` |

`<state>` is `$XDG_STATE_HOME` (default `$HOME/.local/state`), `<runtime>` is `$XDG_RUNTIME_DIR`,
and each unit reads `$XDG_CONFIG_HOME/paseka/paseka.toml` (default `$HOME/.config/paseka/paseka.toml`)
through `PASEKA_CONFIG`. `deploy/install.sh` (see [Release and install](install.md))
puts the binaries into `$HOME/.local/bin` and the units into `$XDG_CONFIG_HOME/systemd/user/`
(default `$HOME/.config/systemd/user/`); then, as that account:

```sh
systemctl --user daemon-reload
systemctl --user enable --now paseka-engine.service paseka-inbox.service paseka-tg.service \
  paseka-plugins.service paseka-api.service
~/.local/bin/paseka status
~/.local/bin/paseka doctor
```

A written path outside the table needs its directory in a drop-in
(`systemctl --user edit <unit>`, `ReadWritePaths=<dir>`). The units' mount options need a host
that lets the user manager create unprivileged user namespaces.

`paseka-engine.service` is the exception (ADR-0117): by default it has no sandbox and runs as a
plain process of the account, so the engine's tools read and write what the account can and run
`sudo` where the account's sudoers allows it; paseka writes no sudoers rule. Its sandbox, the
hardening of the other units with `NoNewPrivileges=yes`, `ProtectSystem=strict`, the system call
filter and the writes limited to the table, is the drop-in
[`paseka-engine.service.d/05-sandbox.conf`](../deploy/systemd/paseka-engine.service.d/05-sandbox.conf),
which `deploy/install.sh --sandbox <release-dir>` (or `deploy/bootstrap.sh --sandbox`) adds; a run
without `--sandbox` keeps an installed one and names it. With the sandbox root commands go through
`paseka-priv` (`docs/dev/runbooks/mvp-pilot-cutover.md` part 5). The engine's system unit has the same
option: `deploy/install.sh --system <account> [--sandbox ...]` (part 6.3).

A stop or restart of `paseka-engine.service` lets the engine drain (ADR-0170): it starts no new
turn, lets a running one end within 120 s (interrupting an attached turn still running then), waits
up to 15 s for the channel and the inbox to take each ended turn's answer and exits 0. An inbox
event that arrives meanwhile stays in the inbox for the restarted engine, and `paseka-tg` holds a
message to the bot, and one the engine had queued behind a running turn and hands back unstarted,
and hands it to the engine once it is back; a message held longer than 180 s is answered that the
engine is restarting. SIGTERM goes to the engine alone (`KillMode=mixed`), so
a running turn's commands go on until then, and `TimeoutStopSec=180s` covers the drain; idle, the
engine stops at once.

`paseka-connectors.service` starts each run as a transient unit of the same manager through
`systemd-run --user`, so it allows `AF_UNIX`, `AF_INET` and `AF_INET6` (the user bus, C10 on
`memory.socket`, the broker's TCP connections). A stop sends SIGTERM to `serve` alone
(`KillMode=mixed`), which stops its runs' units, writes their records and exits 0 within
`TimeoutStopSec=30s`. Once `paseka.toml` has `[connectors]` and `memory.socket`:
`systemctl --user enable --now paseka-connectors.service`.

`paseka-memory.service` allows `AF_UNIX` only (its socket and the engine's C6 socket). It starts
after the engine when both start, and without it too: a failed pull is no failure to start, and
C10 `health` names it. Once `paseka.toml` has `[memory]`:
`systemctl --user enable --now paseka-memory.service`, then restart the engine so its archive tools
reach `memory.socket`. Setting it up and importing the old runtime's history:
[docs/dev/runbooks/memory-archive.md](dev/runbooks/memory-archive.md).

`paseka-garden.service` allows `AF_UNIX` only (its socket and the inbox's) and starts the embedder
helper as its child, inside its limits. It starts without the embedder and its model: `health` then
answers `dense: off` and `search` is lexical. `deploy/bootstrap.sh` with profile `full` installs the
release's model and turns the embedder on (ADR-0171). Once `paseka.toml` has
`[garden]`: `systemctl --user enable --now paseka-garden.service`. Enabling it, adding the
embedder and moving from a hand-made unit:
[docs/dev/runbooks/garden-service.md](dev/runbooks/garden-service.md).

`paseka-night.service` runs `paseka-engine night` once: it clears the garden's forget queue, sorts
the seedbed and the history of the archive into the garden through the model on `night.route`,
within `night.weekly_share` of the weekly limit of the route's subscriptions a run or a fixed
`night.max_usd`, and exits. `night.sources` names the sources it reads, or `*` for all of them; it
reads their files, mail, calendar events and conversations, what matters most first. It allows
`AF_UNIX` only (the gateway, qbd, the garden and the archive) and has no `[Install]`;
`paseka-night.timer` starts it each night. Once `paseka.toml` has `[night]`, after a dry run:
`systemctl --user enable --now paseka-night.timer`.
[docs/dev/runbooks/night-gardener.md](dev/runbooks/night-gardener.md).

`paseka-uncertain.service` runs `paseka-tg uncertain` once: it asks the owner inbox over C1 for its
`uncertain` events and tells the owner through the bot when one is new, every 24 h while any stay,
and when the inbox cannot be read; it keeps what it told in `<state>/paseka/uncertain`. It has no
`[Install]`; `paseka-uncertain.timer` starts it every 10 minutes and is enabled with the inbox and
the channel.

`paseka-hive-watchdog.service` runs the hive's `hive.py watchdog` once: it sends the hive's overdue
stall alerts through `paseka-tg notify`, checks the stall conditions of the hive config's
`[watchdog]` and publishes an alert for each new one to the owner inbox. The interpreter, `hive.py`
and the hive's config come from `$XDG_CONFIG_HOME/paseka/hive-watchdog.env` (`HIVE_CLI`,
`HIVE_CONFIG`), and a drop-in names the directory of the hive's store in `ReadWritePaths=`. It
allows `AF_UNIX`, `AF_INET` and `AF_INET6` and has no `[Install]`; `paseka-hive-watchdog.timer`
starts it every 5 minutes: [docs/dev/runbooks/mvp-pilot-cutover.md](dev/runbooks/mvp-pilot-cutover.md)
part 7. With the hive of the release, `HIVE_CLI` is `<home>/.local/bin/paseka-hive`.

`paseka-hive.service` is the hive's dispatcher, `paseka-hive daemon --interval 10` of the release
`deploy/install.sh` made current (ADR-0158). It runs in `paseka.slice` with `Nice=5`, the idle IO
class and `KillMode=process`: each head runs in a transient unit of its own in `hive-heads.slice` or
`hive-urgent.slice`, so a restart stops no head. `paseka-hive-steward.service` (`paseka-hive steward
--apply`, its timer every morning at 07:30 host time) and `paseka-hive-rotation.service`
(`paseka-hive rotation --apply`, its timer every 4 hours from 07:10) are oneshots in
`background.slice`. All three read `HIVE_CONFIG=$XDG_CONFIG_HOME/paseka/hive.toml`, start only
while that file exists, and have no sandbox: the hive runs the cards' gates, scripts, git and model
turns as the account (exposure threshold 9.4 in job `systemd-units`). A drop-in with an empty
`ExecStart=` and a new one changes their arguments, such as the steward's `--vendor`; an empty
`OnCalendar=` and a new one moves a timer. [Install: Hive](install.md#hive).

`paseka-backup.service` runs the release binary `paseka-backup backup` once (ADR-0118): it reads
`$XDG_CONFIG_HOME/paseka/backup.toml` and the module manifests `backup.d/*.toml` beside it, the
paseka state, config and model directories and qb's directories built in, copies each SQLite
database it finds there with SQLite's online backup API into its spool, reusing an unchanged copy,
and makes one restic snapshot per repository, by default the local repository
`~/.local/share/paseka-backup/repo`, or copies the snapshot of a repository's `copy_from` source,
the R2 repository `r2` of the stash entry `CLOUDFLARE_R2_BACKUP` among them (ADR-0163),
then applies the retention and checks the repository. It needs the Ubuntu package `restic` 0.16 or
newer and refuses to run while a `backup.env` of ADR-0115 exists. The unit runs at `Nice=19`, idle
IO and `SCHED_BATCH` within `MemoryHigh=2G`, `MemoryMax=3G`, `TasksMax=128` and 8 h, allows
`AF_UNIX`, `AF_INET`, `AF_INET6` and `AF_NETLINK` for remote repositories, writes only the default
repository, the state directory and its cache directory plus the directories of the drop-in
`paseka-backup.service.d/20-paths.conf` whose lines `paseka-backup plan` prints, and has no
`[Install]`; `paseka-backup.timer` starts it each night: `systemctl --user enable --now
paseka-backup.timer`. A failed run starts `paseka-alert@paseka-backup.service` through its
`OnFailure=`. Setting it up and restoring:
[docs/runbooks/backup-restore.md](runbooks/backup-restore.md).

`paseka-backup-replicate.service` runs `paseka-backup replicate` (ADR-0118 section 16), which
runs `litestream replicate` on the databases `backup.toml` replicates while
`[replication] enabled = true`. A stop ends it cleanly, though Litestream 0.3.14 exits 1 when its
closing checkpoint is cancelled. It runs in `background.slice` at `Nice=19` and idle IO within
`MemoryHigh=1G`, restarts 5 s after a failure and, after its fifth start within 10 minutes, stays
failed and starts `paseka-alert@paseka-backup-replicate.service` once. Its sandbox is the backup's:
the families for R2, writable `~/.local/share/paseka-backup` (the default file replicas),
`<state>/paseka` (the core's databases and Litestream's shadow directories beside them), its cache
directory for `litestream.yml`, and the directories of the drop-in
`paseka-backup-replicate.service.d/20-paths.conf` whose lines `paseka-backup plan` prints. On profile
full `deploy/bootstrap.sh` installs the pinned Litestream of `deploy/litestream.toml` and enables the
unit with the two timers below once replication is on, the age key exists and the unit's
`litestream` is v0.3.14 or a later 0.3, and disables them together:
[docs/runbooks/backup-restore.md](runbooks/backup-restore.md) part 9.

`paseka-backup-replica-watch.timer` starts the oneshot `paseka-backup-replica-watch.service` every
30 minutes: `paseka-backup replica-watch` compares each replicated database's modification time with
its replica's end, alerts above `[replication] lag_alert` (default 20 minutes), and alerts when the
replicate unit is not active or restarted since the last run; only the second bad check in a row
fails the unit, once per episode, and starts `paseka-alert@paseka-backup-replica-watch.service`.
`paseka-backup-replica-check.timer` starts the oneshot `paseka-backup-replica-check.service` each
Wednesday: `paseka-backup replica-check` waits for the nightly backup's spool lock, restores each
replica's latest position into its cache directory, checks it by size and removes it; a failure
starts `paseka-alert@paseka-backup-replica-check.service`. Both run in `background.slice` with the
backup's nice, IO class and sandbox and write only their cache directory; a spool outside it needs
its directory in `paseka-backup-replica-check.service.d/20-paths.conf`.

`paseka-alert@.service` is the failure alert every paseka user service names in
`OnFailure=paseka-alert@%N.service`, the canary's two services and the intake's among them. Each
start, as `paseka-alert@<name>.service` with the failed service's name without its suffix as the
instance (so `paseka-alert@paseka-backup.service`), runs `paseka inbox unit-failed <unit>`
([CLI](cli.md)), `<unit>` being `<name>.service`: the failure goes to the agent as a `unit_failed`
event of the owner inbox with the unit's `Result` and its journal's tail, and the agent looks into
it. The manager starts it on each crash of a daemon, on a give-up at a start limit, on an exit
`RestartPreventExitStatus=` names, on a failed oneshot and on a stop that times out. The daemons
with `StartLimitIntervalSec=0` keep the default `RestartMode=normal`, which passes the failed
state before each automatic restart, so each crash starts the alert;
`paseka-backup-replicate.service`, with a start limit, sets `RestartMode=direct` and alerts only
when the manager gives up. The inbox keeps one event per unit, `Result` and UTC day, so a crash
loop reaches the agent once a day. Only when `unit-failed` exits non-zero, the inbox down or
refusing, does the alert pipe three lines into `paseka-tg notify`: `paseka: <unit> failed on
<host>, Result <result>.`, `The owner inbox could not take its event.` and the `journalctl --user
-u <unit> -n 50 --no-pager` that shows the failure; it sends that notice at most once per unit,
`Result` and UTC day, keeping the day of the last one in its state directory `paseka/alert`
under the user's state home, its one written path. It runs in `paseka.slice` with the hardening
of `paseka-uncertain.service`. A failed notice fails it with the line of `paseka-tg notify` in its
journal (`journalctl --user -u 'paseka-alert@*'`), where the reason the inbox did not take the
event also is, and writes no day; it has no `Restart=`, no `OnFailure=` and no `[Install]`, so
nothing enables it and it never retries or triggers itself. A start by hand fails: it needs the
`$MONITOR_SERVICE_RESULT` the manager passes only to a unit `OnFailure=` starts.

The system units of [`deploy/systemd/system`](../deploy/systemd/system), the engine's
`paseka-engine.service`, the root helper's `paseka-priv.service` and the gateway proxy's
`paseka-qb-proxy.service`, name `paseka-system-alert@.service` in
`OnFailure=paseka-system-alert@%N.service` instead: a system unit cannot start a user unit.
Running as the paseka account, it runs that account's `paseka inbox unit-failed <unit> --system`,
which reads the tail of the system journal, and on its failure sends the same notice with `journalctl -u <unit> -n 50
--no-pager`, with the same daily bound in `/var/lib/paseka-system-alert`
(`journalctl -u 'paseka-system-alert@*'`). `deploy/install.sh --system <account>` installs it with
the engine's system unit; `paseka-priv.service` reaches the agent only on a host where that ran.
