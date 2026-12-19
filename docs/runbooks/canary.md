# Runbook: the canary

An optional procedure for an owner who wants their own install to run the newest builds first:
every night the install is updated to the newest nightly (on Friday and Saturday to the open
release candidate), and an update whose `paseka doctor` is red is undone from a restic snapshot
taken just before it. The decisions are ADR-0153 (amendment of 2026-12-08); the project's own
canary is the maintainer's secretary, as `RELEASING.md` of `pasekahq/.github` says.

It is **off by default**: `deploy/bootstrap.sh` neither installs nor enables it. It needs the
backup of [backup-restore.md](backup-restore.md) set up and green, `python3` 3.11 or newer, and,
for `bootstrap = "root"`, password-less `sudo` for the account. It never downgrades: a release
that is not newer than the installed one by semver is no update.

## What a night does

`paseka-canary.timer` starts `paseka-canary run` at about 04:00 local time.

1. **Choose.** Release candidates on the days of `candidate_days` (Friday and Saturday: after the
   Thursday cut until the Saturday release): the newest open `v0.M.P-rc.N`. Every other day: the
   newest release GitHub lists that is no candidate (the nightly of `main`). Nothing newer than the
   installed release (the identity of `~/.local/bin/paseka-install.record`): the night ends here
   and reports nothing.
2. **Snapshot.** `systemctl --user start paseka-backup.service`, then its new snapshot in
   `repository` tagged `canary` and `canary-<YYYYMMDDTHHMMSS>`, the run's own tag (restic gives a
   snapshot a new id when its tags change, so the run finds it again by that tag); `canary` must be among `keep_tags` of
   `[retention]` in `backup.toml`, so that no retention forgets it.
3. **Update.** The install command of the README for this account with `--channel nightly --tag
   <release>`: the script of `bootstrap_url` piped into `sudo -n timeout ... sh -s -- --user
   <account>` (`bootstrap = "root"`, as the README installs) or into `timeout ... sh -s` as the
   account (`"account"`, without the root steps such as qb). An install that runs over an hour is
   stopped with everything it started and counts as failed.
4. **Doctor.** `paseka doctor`, retried for `doctor_wait` seconds while the units start; one that
   does not end within 5 minutes is red.
   **Green:** the update stays, and the older snapshots tagged `canary` go back to the retention.
   **Red** (or a failed update): [backup-restore.md](backup-restore.md) steps 4 to 7 by the
   script: the account's active units of paseka and qb stopped, the snapshot restored into
   `~/paseka-canary-restore-<STAMP>`, each of its paths (and each database `restore` moved) put
   into place with the replaced one kept as `<path>.before-restore-<STAMP>`, the previous release
   installed again with `--tag <previous>` (no downgrade of the data: it is that release's own),
   the units started, and the doctor again. When a path cannot be moved, the moves before it are
   undone, the units start on the files of the new release, and the outcome is `restore-failed`.
5. **Report.** The run's report goes to `~/.local/state/paseka-canary/last.json` (outside the
   restored paths) and a line to `history.log` beside it. `paseka-canary-report.timer` at about
   08:00 publishes it once to the owner inbox as a `task_result` event, so the secretary tells
   the owner in the morning which release runs, or what failed and what was restored.

Step 8 of the backup runbook stays with the owner: once the restored state is confirmed, remove
the `<path>.before-restore-<STAMP>` files and `~/paseka-canary-restore-<STAMP>`. Then remove the
tag `canary` of a snapshot no longer needed (`restic ... tag --remove canary <id>`).

Not covered: an engine that runs as the system unit (case (b) of `mvp-pilot-cutover.md` 6.3),
and repositories that need keys in restic's environment (the `r2` copy of the stash); name a
local, `rclone:` or `sftp:` repository of `backup.toml` as `repository`. Root's files outside the
account (qb's `/etc/qb/qbd.toml`, `/usr/local/bin/qb`) are not put back: the reinstall of the
previous release writes its own. Those a manifest of `backup.d` adds to the snapshot stay in
`~/paseka-canary-restore-<STAMP>`, and the report names them.

## Turn it on

From a checkout or the source archive of the release you run:

```sh
python3 deploy/canary/paseka-canary.py install
install -m 0600 deploy/canary/canary.example.toml ~/.config/paseka/canary.toml
${EDITOR:-vi} ~/.config/paseka/canary.toml ~/.config/paseka/backup.toml   # repository; keep_tags with "canary"
~/.local/bin/paseka-canary run --dry-run; echo "exit $?"
```

Expected: `install` prints the script and the four units it put in place and `enabled nothing`;
the dry run prints `canary: dry-run: would update <installed> -> <release> after a snapshot of
<repository>` (or `canary: unchanged: ...` when nothing is newer), exit 0. A line `canary:
failed: no update: ...` names what is missing.

Then, once:

```sh
systemctl --user enable --now paseka-canary.timer paseka-canary-report.timer
systemctl --user list-timers 'paseka-canary*' --no-pager
```

Expected: the canary's next run at about 04:00 and the report's at 08:00.

An update of paseka does not update the canary itself. When `deploy/canary/` changes, run
`python3 deploy/canary/paseka-canary.py install` again from a checkout or the source archive; it
keeps `canary.toml` and the timers as they are.

## Watch it

```sh
~/.local/bin/paseka-canary status
journalctl --user -u paseka-canary -n 100 --no-pager
cat ~/.local/state/paseka-canary/history.log
```

The outcomes: `unchanged` (nothing newer), `updated` (kept, doctor green), `restored` (the
release failed; the snapshot and the previous release are back and green), `restore-failed`
(the release failed and the restore did not end green: the install needs a hand, by the backup
runbook from step 4 with the snapshot the report names), `failed` (no update was tried: the
reason is in the summary, e.g. the backup run failed).

A run or a report that exits non-zero fails its unit, whose `OnFailure=` starts
`paseka-alert@paseka-canary.service` (or `@paseka-canary-report.service`): the failure goes to the
agent as a `unit_failed` event of the owner inbox with the unit's `Result` and its journal's tail,
and only when the inbox cannot take it does the owner get a Telegram notice directly ([the
systemd units](../systemd.md)).

## Turn it off

```sh
systemctl --user disable --now paseka-canary.timer paseka-canary-report.timer
```

Or set `enabled = false` in `canary.toml`: a run then prints `the canary is off` and changes
nothing. Remove `~/.local/bin/paseka-canary`, the four `paseka-canary*` units in
`~/.config/systemd/user` and `~/.local/state/paseka-canary` to remove it.

## Checked in CI

Workflow `canary.yml` (`ci/canary_run.py`) runs the script on a disposable install on a fresh
runner VM: an install of an older release, a red night (an update with a doctor that fails,
restored from its snapshot to the older release, the files of after the snapshot gone, a root's
directory of the snapshot left alone, every unit active and the real doctor green), a red night
whose install fails with the engine stopped, a green night (the update kept, only its snapshot keeping the
tag `canary`) and the morning report, published once.
