# Runbook: the backup and its restore

A procedure run on a live host, never in CI: the owner, or an agent on the owner's behalf, runs it on the deployment
host, as the account that runs the paseka units. It sets up the nightly backup `paseka-backup`
(ADR-0118), checks it, keeps a snapshot for good, and restores the latest or a chosen snapshot over
the live state. Every step names its command, what it must show, and how to roll it back. A step
that fails stops the run: record the command, its output and exit code and
`journalctl --user -u paseka-backup -n 50`, then roll back from that step upwards.

Placeholders. Fill them on the host only; never write a value into this repository.

| Placeholder | Meaning |
|---|---|
| `<PASEKA_CHECKOUT>`, `<RELEASE_DIR>` | A checkout of the release's commit and the release directory, as in `docs/dev/runbooks/mvp-pilot-cutover.md` 1.3. |
| `<CONFIG_HOME>`, `<STATE_HOME>`, `<CACHE_HOME>` | `$XDG_CONFIG_HOME` (default `$HOME/.config`), `$XDG_STATE_HOME` (default `$HOME/.local/state`) and `$XDG_CACHE_HOME` (default `$HOME/.cache`) of the account. |
| `<REPO>` | The name of a repository of `backup.toml`; `local` when it names none. |
| `<REPO_URL>` | That repository's `url`; `~/.local/share/paseka-backup/repo` for `local`. |
| `<KEY>` | `password_file` of `backup.toml`, default `~/.local/share/paseka-backup/password`. |
| `<SPOOL>` | `spool` of `backup.toml`, default `<CACHE_HOME>/paseka-backup/spool`. |
| `<SNAPSHOT>` | The ID of the snapshot to restore, from step 3, or `latest`. |
| `<RESTORE_DIR>` | A directory that does not exist yet, on the same file system as the restored paths, e.g. `$HOME/paseka-restore`. |
| `<PATHS>` | The paths to move back, from step 5: the snapshot's paths outside `<SPOOL>`, and the source path of each database `restore` moved that lies under none of them. |
| `<STAMP>` | The UTC time of step 6, `date -u +%Y%m%dT%H%M%SZ`. |
| `<TAG>` | A tag that keeps a snapshot for good, e.g. `final-2026`. |
| `<DB>`, `<OUTPUT>` | A replicated database as `plan` lists it, and a path that does not exist yet for its restored copy, e.g. `$HOME/replica-check.sqlite3`. |

What the backup does. `paseka-backup backup`, the unit's command, reads
`<CONFIG_HOME>/paseka/backup.toml` (where to back up to and how long to keep it; absent, one local
repository `~/.local/share/paseka-backup/repo` and the default retention) and the module
manifests `<CONFIG_HOME>/paseka/backup.d/*.toml` (what to back up; the core's manifest, the paseka
state, config and model directories, qb's directories and the hive's store and data directories
named by `<CONFIG_HOME>/paseka/hive.toml`, is built in). It runs the manifests'
`[[pre]]` commands, copies every database into `<SPOOL>` with SQLite's online backup API while the
units run, or as SQL text of its rows for a state with `copy = "rows"` such as the hive's store,
reusing a copy whose database is unchanged, streams each command state's output into
`<SPOOL>`, and makes one restic snapshot per repository, or copies the snapshot of a repository's
`copy_from` source. Before the snapshot or copy it removes the repository's stale locks with
`restic unlock` (those of a restic of this host that no longer runs, or not refreshed for 30
minutes); after it, it forgets the host's
`nightly` snapshots by the retention, never one carrying a tag of `keep_tags`, and runs
`restic check`. A failed `unlock` is one `warning: unlock <REPO>: ...` line and the run goes on.
The schema and its refusals are ADR-0118 section 4. A `<CONFIG_HOME>/paseka/backup.env` makes
every command exit 1 with one line naming it: its values go into `backup.toml` and a manifest,
then remove it.

Keep `<KEY>` apart from the host as well: no repository can be read without it.

## 1. Install, configure and the first snapshot

```sh
sudo apt-get install restic
<PASEKA_CHECKOUT>/deploy/install.sh <RELEASE_DIR>
systemctl --user daemon-reload
~/.local/bin/paseka-backup plan; echo "exit $?"
```

Before `plan`, write `backup.toml` and any module manifest with mode 0600 when the defaults are
not enough, e.g. a remote repository and a module outside paseka, as in ADR-0118 section 5.

Expected: the install prints `installed ~/.local/bin/paseka-backup` and the two units; `plan`
prints the config and manifests it read, every state with the path restic gets and its excludes,
each database with its spool copy, each optional state it skips, the `[[pre]]` commands, the
repositories, the retention, and one `ReadWritePaths=-<dir>` line for each directory the unit must
write and may not by default, then `exit 0`. It opens no database, runs nothing and writes nothing.

The unit writes only `~/.local/share/paseka-backup`, `<STATE_HOME>/paseka` and
`<CACHE_HOME>/paseka-backup`. A database, a local repository or a spool elsewhere, or the config
directory of an rclone remote, needs its directory in the drop-in
`<CONFIG_HOME>/systemd/user/paseka-backup.service.d/20-paths.conf`: `[Service]` and the
`ReadWritePaths=` lines `plan` printed. `plan` prints them against the unit's built-in writable
directories only and does not read an installed drop-in, so write the drop-in whole from the lines
of the latest `plan`, then `systemctl --user daemon-reload`.

A command state that needs root runs `/usr/local/lib/paseka/paseka-priv run <ID>` against a policy
command with `stdout = "caller"` (ADR-0118 section 12.1; `docs/dev/runbooks/secretary-backup-switch.md`
step 6 adds one). On a host of ADR-0069 case (b), whose engine runs as the system unit
(`docs/dev/runbooks/mvp-pilot-cutover.md` 6.3), the unit reaches the helper's socket only without its
user namespace: give it the clients' drop-in, unless `deploy/bootstrap.sh --profile system` already
did:

```sh
d=<CONFIG_HOME>/systemd/user/paseka-backup.service.d
install -d -m 0755 "$d"
install -m 0644 <PASEKA_CHECKOUT>/deploy/systemd/system/client-no-userns.conf "$d/90-system-engine.conf"
systemctl --user daemon-reload
```

Without it such a state fails with the line `command <module>/<name> stderr: paseka-priv: daemon
unavailable at /run/paseka-priv/priv.sock: Permission denied (os error 13)`. Under this drop-in the
unit's file system is not read-only and `20-paths.conf` has no effect. On a host of case (a) the
unit connects by path without it.

With `CLOUDFLARE_R2_BACKUP` in the stash of `paseka.toml` (`stash.dir`, else
`<STATE_HOME>/paseka/telegram/stash`), which the bot saves when the owner sends `/secret
CLOUDFLARE_API_TOKEN`, `plan` lists one more repository, `r2`, an `s3:` url on the R2 bucket that
copies the first repository; its S3 keys reach restic only in the environment of its own commands.
A run probes it with `restic cat config`, creates it with `restic init` when the probe fails, then
copies to it. An entry that cannot be read is one failure line naming it, and the other
repositories still run. `backup.toml` may not name a repository `r2` (ADR-0163).

With an `sftp:` or `rclone:` repository, create the repositories by hand once; for sftp this also
records the host's key in `~/.ssh/known_hosts`, which the unit cannot write:

```sh
~/.local/bin/paseka-backup init
```

Expected: one line per repository, created or already there, and `<KEY>` written with mode 0600
when it was absent. A local repository needs no `init`: the first run writes `<KEY>` and creates
it when `<KEY>` is absent and no repository exists yet.

Then the first run and the timer:

```sh
systemctl --user start paseka-backup.service
systemctl --user show -p Result paseka-backup.service
journalctl --user -u paseka-backup -n 50 --no-pager
~/.local/bin/paseka-backup snapshots <REPO>
systemctl --user enable --now paseka-backup.timer
systemctl --user list-timers paseka-backup.timer --no-pager
```

Expected: `Result=success`; the journal names each database `copied` or `reused`, each skipped
state, per repository restic's summary and the snapshot ID, and ends with a line `done in <s> s, 0
failures, ...` with the run's IO and `VmHWM`; one snapshot per repository; the timer's next run at
04:30 or within 15 minutes after.

Pass: all hold. Fail: `Result=exit-code` with one line `paseka-backup: <step>: <reason>` per
failure in the journal. `restic` as the step means the package is missing or older than 0.16; a
copy that fails on a read-only file system names the drop-in, whose line `plan` prints.

Every failed run, this one and each night's, also starts
`paseka-alert@paseka-backup.service` (ADR-0097 section 6), which puts the failure into the owner
inbox as a `unit_failed` event with its `Result` and the journal's tail: the agent looks into it
and, if it cannot fix it, mentions it once in its next reply. When the inbox cannot take the
event, the alert sends the owner a Telegram notice instead: `paseka: paseka-backup.service failed
on <host>, Result <result>.`, `The owner inbox could not take its event.` and the `journalctl`
command above. `systemctl --user status paseka-alert@paseka-backup.service` shows how the alert
ended, and its journal has the event id it published, or the line of `paseka-tg notify` naming
why the notice failed too, e.g. a missing `telegram` key of `paseka.toml`.

Optional, a nightly budget (ADR-0176): a night that adds or takes more than you expect is not a
failure, so it sends no notice. To hear of it, add to `backup.toml` any of:

```toml
[budget]
max_added_packed = 300   # MiB one repository's backup may add
max_files_new = 20000    # new files one repository's backup may add
max_duration = "1h"      # the whole run
```

`paseka-backup plan` then prints `budget: ...; a night over it is a warning to the owner inbox
<socket>`. A night over it prints `warning: budget over: ...` lines with the paths that added most,
keeps its snapshot and its `Result`, and sends the secretary a `backup_warning` event. The secretary
sends nothing at night and mentions the warning once in its next reply to you. When the event
cannot reach the inbox (`inbox.root` or `inbox.socket` missing from `paseka.toml`, the inbox
down, its `producer.key` unreadable), the run fails with `paseka-backup: budget: ...` and the
notice above goes out instead.

Roll back: `systemctl --user disable --now paseka-backup.timer`, remove the drop-ins, then `rm -r
~/.local/share/paseka-backup <CACHE_HOME>/paseka-backup` to drop the local repository and its key.

## 2. Check a snapshot against the live files

At any time, with the units running:

```sh
~/.local/bin/paseka-backup restore-test <REPO> <FILE> <RESTORE_DIR>
rm -r <RESTORE_DIR>
```

`<FILE>` is the absolute path of a file in the snapshot that rarely changes, e.g.
`<CONFIG_HOME>/paseka/paseka.toml`.

Expected: the restored file's sha256 from the latest `nightly` snapshot and `restore-test: ok`,
exit 0; or, when the live file is missing or changed after the snapshot, one line saying the
comparison is skipped, exit 0.

Fail: exit 1 with `paseka-backup: restore-test: <restored> and <FILE> differ (snapshot <id> of
<REPO>)`: the snapshot does not hold the live bytes; restore nothing from it and look at the
journal of its run.

Roll back: nothing to undo.

## 3. Choose the snapshot

```sh
~/.local/bin/paseka-backup snapshots <REPO>
```

Expected: restic's table with one line per snapshot, its ID, time, host, tags and paths: the
newest of each of the last 7 days, 4 weeks and 6 months, the oldest while there are fewer, and
every snapshot carrying a tag of `keep_tags`. Snapshots without the tag `nightly` are no run's
and no retention touches them; remove one with
`restic -r <REPO_URL> --password-file <KEY> forget <id>`.
Take `<SNAPSHOT>` from it.

To keep a snapshot for good, list its tag in `keep_tags` of `[retention]` in `backup.toml`, then
tag it:

```sh
restic -r <REPO_URL> --password-file <KEY> tag --add <TAG> <SNAPSHOT>
```

Roll back: nothing to undo; `tag --remove <TAG>` gives the snapshot back to the retention.

## 4. Stop the units and the qb gateway

```sh
systemctl --user stop 'paseka-*.timer'
systemctl --user stop 'paseka-engine*'
systemctl --user list-units --plain --no-legend 'paseka-*.service' 'hive-run-*.service' |
  awk '$1 != "paseka-backup-replicate.service" { print $1 }' | xargs -r systemctl --user stop
systemctl --user stop 'qb-*'
systemctl --user list-units 'paseka-*' 'hive-run-*' 'qb-*' \
  --state=active,activating,deactivating --no-pager
```

The patterns match only what the manager has loaded, so a unit this host does not have is passed
over. The timers stop first, so that none starts a run. The engine is next, while the channel and
the inbox still take its running turn's answer (a stop lets the turn end and hand it over, a little
over two minutes at most). Then every other unit stops: the channel, the inbox, the plugin host,
the dashboard, the connector runner, the garden, the archive, and the hive with its running heads
(`hive-run-*`). The qb gateway is last. The replicator of part 9 goes on running, to ship the last
writes; step 6 stops it.

On a host whose engine runs as the system unit (`mvp-pilot-cutover.md` 6.3, case (b)), run
`sudo systemctl stop paseka-engine.service` in place of the second command. Stop anything else that
writes under the restored paths, such as the units of a module whose manifest lies under `backup.d`.

Expected: the last command lists no unit, except `paseka-backup-replicate.service` where
replication is on. A `paseka-alert@...` unit there reports a run the stop cut short and ends by
itself within seconds; repeat the last command until it is gone.

Roll back: start what was stopped, as in step 7.

## 5. Restore into a fresh directory and check it

```sh
~/.local/bin/paseka-backup restore <REPO> <RESTORE_DIR> <SNAPSHOT>
```

Expected: restic's restore and its verification; one line `moved
<RESTORE_DIR><SPOOL>/<copy> -> <RESTORE_DIR><source path>: integrity_check ok` for each database
copy the snapshot's `manifest.json` lists, and `rebuilt <RESTORE_DIR><SPOOL>/<copy>.sql ->
<RESTORE_DIR><source path>: integrity_check ok` for each rows copy, built again from its text, so
each database lies at its own path under `<RESTORE_DIR>`; one line `kept <RESTORE_DIR><SPOOL>/<file>: <kind> output of <source>`, `<kind>`
being `command` and `<source>` the state's `path`, for each command state's output, which stays in the restored spool for its module's own import; `restore:
<n> of <n> databases moved and checked`; and `restore <REPO>: snapshot <SNAPSHOT> into
<RESTORE_DIR>, 0 failures`, exit 0.

Take `<PATHS>`: the snapshot's paths from step 3 outside `<SPOOL>`, and the source path of each
`moved` or `rebuilt` line that lies under none of them (a database a manifest names on its own). Then compare:

```sh
for p in <PATHS>; do ls -ld "<RESTORE_DIR>$p"; diff -rq "<RESTORE_DIR>$p" "$p"; done
```

Expected: every path present under `<RESTORE_DIR>`; `diff` names what changed after the snapshot,
the databases, and the live databases' `-wal` and `-shm` files, which a snapshot never holds.

Pass: exit 0 and every path present. Fail: `paseka-backup: restore: ...` with the reason: a
directory that is not empty, an unknown repository, a failed restic restore, a database copy
whose `integrity_check` fails, or a rows copy that cannot be built again, named by its line
(choose an older snapshot).

Roll back: `rm -r <RESTORE_DIR>`.

## 6. Move the restored files into place, keeping the replaced ones

```sh
systemctl --user stop 'paseka-backup-replicate*'
stamp=<STAMP>
for p in <PATHS>; do
  if [ -e "$p" ]; then mv "$p" "$p.before-restore-$stamp"; fi
  for s in -wal -shm -journal; do
    if [ -e "$p$s" ]; then mv "$p$s" "$p$s.before-restore-$stamp"; fi
  done
  mv "<RESTORE_DIR>$p" "$p"
done
ls -ld <PATHS>
```

Expected: each path holds the restored files, and each replaced path, with a database's `-wal`,
`-shm` and `-journal` beside it, stays as `<path>.before-restore-<STAMP>` until the owner confirms
in step 8. A restored database is one file in rollback journal mode.

With replication on (part 9), run this step two `sync_interval`s (default `1m`) or more after
step 4, so that the replicator has shipped the last writes before the first command stops it. The
snapshot holds none of the databases the `replicated` lines of `paseka-backup plan` name: after the
moves, restore each with the `replica-restore` block in step 6 of
`docs/runbooks/fresh-host-restore.md`. It brings back the latest state; for the snapshot's, give
`replica-restore` the snapshot's UTC time in RFC 3339 as a third argument.

Pass: every `mv` exits 0. Fail: `Invalid cross-device link` or a copy instead of a rename means
`<RESTORE_DIR>` is on another file system; stop and roll back.

Roll back: the rollback of step 8.

## 7. Start the units and check them

```sh
for units in 'qb-*' 'paseka-*.service' 'paseka-*.timer'; do
  systemctl --user list-unit-files --state=enabled --no-legend "$units" | awk '{ print $1 }' |
    xargs -r systemctl --user start
done
~/.local/bin/paseka status; echo "exit $?"
~/.local/bin/paseka doctor; echo "exit $?"
```

The loop starts the enabled units, those that start with the account's manager: one that is not
installed or not enabled stays off. The qb gateway is first, then the services, which systemd
orders by their `After=`. The timers are last, since a nightly run missed meanwhile may start at
once. In case (b), run `sudo systemctl start paseka-engine.service` first. Then start what else
step 4 stopped, such as a module's units.

Expected: `paseka status` prints its lines with every daemon `up` and `exit 0`; `paseka doctor`
prints one `ok` line per check and `exit 0`; a message to the bot gets its answer.

Pass: both exit 0. Fail: a `down` line of `paseka status` or a `FAIL` line of `paseka doctor`:
roll back by step 8.

A snapshot taken before an upgrade brings back that release's data and config, not one release of
the programs: the binaries in `~/.local/bin` and the hive's release can end up on different
releases. After restoring such a snapshot, run the install command again ([Upgrade](../install.md#upgrade)),
with the same flags as the install: it brings every component to one release and migrates the
restored stores forward. Then check:

```sh
~/.local/bin/paseka doctor; echo "exit $?"
```

Expected: the line `ok hive: <release>, the release of these binaries`, no `ok rollout` line naming
a unit that still runs another release, and `exit 0`. `FAIL hive: <release>, but these binaries are
<other>` means the hive and the binaries are on different releases: run the install command again.
An `ok rollout` line names the unit to restart.

## 8. Confirm, or roll back

When the owner confirms the restored state, remove the kept files:

```sh
for p in <PATHS>; do rm -r "$p".before-restore-<STAMP> "$p"-*.before-restore-<STAMP> 2>/dev/null; done
find <RESTORE_DIR> -type f | wc -l
rm -r <RESTORE_DIR>
```

Expected: `find` counts only the files of the restored spool (`manifest.json` and any command
output), so `<RESTORE_DIR>` holds nothing else but the empty parents of the moved paths.

Roll back, instead of confirming: stop the units as in step 4 and the replicator with the first
command of step 6, put the kept files back and start the units as in step 7:

```sh
for p in <PATHS>; do
  if [ -e "$p.before-restore-<STAMP>" ]; then
    mv "$p" "$p.restored-<STAMP>"
    mv "$p.before-restore-<STAMP>" "$p"
  fi
  for s in -wal -shm -journal; do
    if [ -e "$p$s.before-restore-<STAMP>" ]; then mv "$p$s.before-restore-<STAMP>" "$p$s"; fi
  done
done
```

Expected: each path holds what it held before step 6; the restored files stay as
`<path>.restored-<STAMP>` until the owner removes them.

## 9. Continuous replication

Litestream replicates the core's databases and each `sqlite` state with `replicate = true` from
their WAL instead of the nightly copy (ADR-0118 section 16). It is off until `backup.toml` turns it
on, and it is turned on in one step, in this order, so that no database is left without a backup in
between:

```sh
${EDITOR:-vi} <CONFIG_HOME>/paseka/backup.toml   # [replication] with enabled = true
~/.local/bin/paseka-backup plan; echo "exit $?"
test -e "$(dirname <KEY>)/age-identity" || ~/.local/bin/paseka-backup init
sh <PASEKA_CHECKOUT>/deploy/bootstrap.sh --release-dir <RELEASE_DIR> --profile full
systemctl --user status paseka-backup-replicate.service --no-pager
systemctl --user list-timers 'paseka-backup-replica-*' --no-pager
```

Expected: `plan` prints each replicated database with its replica, a line `age key <file>`, and
for each replicated database or replica directory outside `~/.local/share/paseka-backup` and
`<STATE_HOME>/paseka` one line `paseka-backup-replicate.service.d/20-paths.conf
ReadWritePaths=-<dir>`; write those lines without their first word under `[Service]` into
`<CONFIG_HOME>/systemd/user/paseka-backup-replicate.service.d/20-paths.conf` before the bootstrap,
as for the backup's drop-in in step 1. `init` writes the age key with mode 0600 when it is absent;
keep a copy apart from the host with `<KEY>`, since no replica can be read without it. The bootstrap
installs the pinned Litestream into `~/.local/bin` when none is there or on `PATH`, and enables and
starts `paseka-backup-replicate.service` with `paseka-backup-replica-watch.timer` and
`paseka-backup-replica-check.timer` once replication is on, the age key exists and the unit's
Litestream is v0.3.14 or a later 0.3; otherwise its line `left out until what each lacks is there,
then rerun bootstrap.sh: ...` names the three units with what is missing. `status` shows the unit
`active (running)` with `litestream replicate` as its process, and `list-timers` the watch every 30
minutes and the check on Wednesday.

Pass: the unit is active and stays so. Fail: the unit restarts after a failure 5 s later; after
its fifth start within 10 minutes it stays failed and `paseka-alert@paseka-backup-replicate.service`
reports it as in step 1. `journalctl --user -u paseka-backup-replicate -n 50
--no-pager` has the line `paseka-backup: <step>: <reason>`, e.g. a database not in WAL mode.

An alert from the watch, a `unit_failed` event of `paseka-backup-replica-watch.service` (or, with
the inbox down, the notice `paseka: paseka-backup-replica-watch.service failed on <host>`), means two
checks in a row, 30 minutes apart, found a replica behind its database by more than `lag_alert`, a
replica without a generation, the replicate unit not active, or the unit restarting; it comes once
per episode. An alert from the check, of `paseka-backup-replica-check.service`, means a
replica did not restore, its copy failed its check, or the cache directory lacked the space. First
commands:

```sh
journalctl --user -u paseka-backup-replica-watch -n 50 --no-pager
journalctl --user -u paseka-backup-replica-check -n 50 --no-pager
systemctl --user status paseka-backup-replicate.service --no-pager
journalctl --user -u paseka-backup-replicate -n 50 --no-pager
~/.local/bin/litestream generations -config <CACHE_HOME>/paseka-backup/litestream.yml <DB>
systemctl --user start paseka-backup-replica-watch.service; echo "exit $?"
```

The watch's lines `paseka-backup: replica-watch: <cause>` name each cause: `<db> lags its replica by
<n> s, above lag_alert <value>`, `<db> has no generation in its replica`, `paseka-backup-replicate.service
is <state>, not active`, or `... restarted <n> times since the last check`; a line without a cause,
such as Litestream missing, is the watch itself failing. The replicate unit's journal says why it
stopped or restarts; `generations` shows each replica's `end`. Once the cause is fixed and the unit
is active, the next watch prints `replica-watch: the episode ended: ...`. The check's journal has one
line per database; `paseka-backup replica-restore <DB> <OUTPUT>` restores and checks one database by
hand.

Roll back: set `enabled = false` in `[replication]` and rerun the bootstrap, which disables and stops
the unit and its two timers; the next nightly run copies every database again.
