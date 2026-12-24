# Runbook: the secretary's backup onto `paseka-backup`

A procedure run on a live host, never in CI: the owner, or an agent on the owner's behalf, runs it on the host of the
secretary, as the account that runs its backup and the paseka user units, with root only where a
step says so. It moves the secretary's restic backup (`backup_restic.py`, run by the user unit
`secretary-restic-backup.service` and its timer) onto `paseka-backup` (ADR-0118), so that the same
snapshot series goes on in the same repositories and the old unit can be disabled. Every step
names its command, what it must show, and how to roll it back. A step that fails stops the run:
record the command, its output and exit code, then roll back from that step upwards.

Placeholders. Fill them on the host only; never write a value into this repository.

| Placeholder | Meaning |
|---|---|
| `<PASEKA_CHECKOUT>`, `<RELEASE_DIR>` | A checkout of the release's commit and the release directory, as in `docs/dev/runbooks/mvp-pilot-cutover.md` 1.3. |
| `<CONFIG_HOME>`, `<STATE_HOME>`, `<CACHE_HOME>` | `$XDG_CONFIG_HOME` (default `$HOME/.config`), `$XDG_STATE_HOME` (default `$HOME/.local/state`) and `$XDG_CACHE_HOME` (default `$HOME/.cache`) of the account. |
| `<OLD_SCRIPT>`, `<OLD_MANIFEST>` | The secretary's `backup_restic.py` and the manifest it reads by default (its `[[state]]`, `[[pre]]`, `[[repository]]` and `[retention]`). |
| `<SERIES_HOST>` | The host of the existing series: the `HOST` constant of `<OLD_SCRIPT>`, the Host column of its snapshots. |
| `<PASSWORD_FILE>` | The restic password file the old unit gives the script as `RESTIC_PASSWORD_FILE`. |
| `<FOREVER_TAG>` | The tag of the snapshots the owner keeps forever, e.g. `final-2026`. |
| `<MODULE>` | The module name of the manifest's states, e.g. `example`. |
| `<REMOTE>`, `<COPY>` | The names of the old manifest's repositories: the one read from disk and the one that names it in `copy_from`. |
| `<WORK_DIR>` | A scratch directory of the account for this runbook's outputs, e.g. `$HOME/backup-switch`. |
| `<PASEKA_UID>` | The account's uid (`id -u`). |
| `<ID>`, `<ROOT_PROGRAM>` | A `paseka-priv` command id for one root command state, e.g. `example-vault-export`, and the program that `sudo` ran for it. |
| `<STABLE_FILE>` | An absolute path of a `file` state, or a file inside a `dir` state, that does not change between the manual run and the restore test, e.g. `/srv/example/settings.json`. |

## 1. Prerequisites

```sh
~/.local/bin/paseka-backup --version
restic version
systemctl --user is-enabled paseka-backup.timer
systemctl --user show -p RestrictAddressFamilies paseka-backup.service
ls <CONFIG_HOME>/paseka/backup.env <CONFIG_HOME>/paseka/backup.toml
test -r <PASSWORD_FILE> && echo readable
systemctl --user list-timers secretary-restic-backup.timer --no-pager
mkdir -p -m 0700 <WORK_DIR>
```

Expected: `paseka-backup <identity>` of a release that installs the binary (`deploy/install.sh`
of `docs/dev/runbooks/mvp-pilot-cutover.md` 1.3); restic 0.16.0 or newer (`apt-get install restic` on
Ubuntu 24.04); the timer `disabled`; the unit's address families holding `AF_INET` and
`AF_INET6` (ADR-0118 section 12), which sftp and rclone need; neither `backup.env` nor
`backup.toml` present; `readable`; the old timer's next run.

An enabled `paseka-backup.timer`, from profile `full` of `deploy/bootstrap.sh`, backs up the core
into the default local repository: `systemctl --user disable --now paseka-backup.timer` before
step 2. Once `backup.toml` names repositories, that local repository is no longer written and stays
as it is. A `backup.env` makes every command of `paseka-backup` exit 1: move its values into
`backup.toml` in step 2 and remove it.

Pass: all hold. Fail: an older restic, or the unit without `AF_INET`: install a newer release
first.

Roll back: `systemctl --user enable --now paseka-backup.timer` when it was enabled before.

## 2. Write `backup.toml`

Take the repositories and the retention from `<OLD_MANIFEST>`, the host from `<OLD_SCRIPT>`, the
forever tag from the snapshots:

```sh
grep -n '^HOST' <OLD_SCRIPT>
sed -n '/^\[\[repository\]\]/,$p' <OLD_MANIFEST>
```

Write `<CONFIG_HOME>/paseka/backup.toml` with mode 0600. The url, key and names below are the
example values of ADR-0118 section 5; use the old manifest's, with the repository names unchanged:

```toml
[backup]
# The series' host, so that forget, the parent snapshot and restore-test find the old snapshots.
host = "<SERIES_HOST>"
password_file = "<PASSWORD_FILE>"

[[repository]]
name = "<REMOTE>"
url = "sftp:backup@backup.example.org:/srv/example/restic"
ssh_key = "~/.ssh/backup_example"

[[repository]]
name = "<COPY>"
url = "rclone:example-remote:example-bucket/restic"
copy_from = "<REMOTE>"

[retention]
keep_daily = 7
keep_weekly = 4
keep_monthly = 6
keep_tags = ["<FOREVER_TAG>"]
prune_weekday = "sun"
```

An sftp url has two forms: `sftp:user@host:/path`, or `sftp:alias:/path` with `alias` a `Host` of
`~/.ssh/config` that gives the user, the address and, without `ssh_key`, the key. `copy_from` names
an earlier repository without `copy_from`, and not both of them `sftp:`. The spool stays at its
default `<CACHE_HOME>/paseka-backup/spool`: `/tmp` and `/var/tmp` are refused, so an old spool
under `/var/tmp` is not carried. Its file system needs room for the copies of every database the
manifest names: `df -h <CACHE_HOME>`.

```sh
chmod 0600 <CONFIG_HOME>/paseka/backup.toml
rm -f <CONFIG_HOME>/paseka/backup.env
~/.local/bin/paseka-backup plan | grep -E '^(config|repository|retention)'
```

Expected: the config line, one `repository` line per repository with its key and its `copy from`,
and `retention daily 7, weekly 4, monthly 6, keep tags <FOREVER_TAG>, prune on sun`. A refused file
prints one line `paseka-backup: config: <file> line <n>: <reason>`: fix that line.

Roll back: `rm <CONFIG_HOME>/paseka/backup.toml`.

## 3. Write the manifest under `backup.d`

```sh
install -d -m 0700 <CONFIG_HOME>/paseka/backup.d
cp <OLD_MANIFEST> <CONFIG_HOME>/paseka/backup.d/<MODULE>.toml
chmod 0600 <CONFIG_HOME>/paseka/backup.d/<MODULE>.toml
```

Edit the copy by the table below: remove `[[repository]]` and `[retention]` (step 2 holds them),
the states of paseka's own directories (the core's manifest holds them), write out every `{repo}`
and turn each `sudo` into `paseka-priv run` (step 6). The file is read in the strict subset of
ADR-0118 section 4.1: a single-quoted or multi-line string, an inline table or a dotted key is
refused with its line. Then:

```sh
~/.local/bin/paseka-backup plan > <WORK_DIR>/new-plan.txt 2>&1; echo "exit $?"
grep -n 'paseka-backup:' <WORK_DIR>/new-plan.txt
```

Expected: `exit 0` and no failure line. A refusal names the file and line; a required state that
is missing prints `paseka-backup: plan: missing ...` and exit 1.

| Old manifest | `paseka-backup` | What changes |
|---|---|---|
| `[[state]]` `module` | `module` | Any `[a-z][a-z0-9-]{0,31}` instead of the fixed list. `paseka` and `qb` are the core's and refused here while `core = true`. |
| the module `host` (paths of the host outside the home) | `module = "host"` | Carried as a name; it has nothing to do with restic's `--host`. The unit reads such a path read-only as far as the account may; a database there needs its directory in step 5's drop-in, which `plan` prints. |
| the states of paseka's own state and config directories, with `sqlite` states of their databases | none | Not carried while `core = true`: the core's manifest backs up `$XDG_STATE_HOME/paseka`, `$XDG_CONFIG_HOME/paseka`, `~/.local/share/paseka` and qb's directories, each with `scan_sqlite`, so every database in them is copied (`sqlite found` in `plan`) and its live files are excluded. Their other excludes are not applied; to keep them, set `core = false` in `[backup]` and declare those directories here as `module = "paseka"` and `"qb"` `dir` states with `scan_sqlite = true` and the excludes, taking the paths from the `plan` of `core = true`. |
| `path`, `~` from the script's home variable or the passwd entry | `path`, `~` is `$HOME` | A path given twice across the manifests and the core's is refused. |
| `kind` | `kind` | Unchanged: `dir`, `file`, `sqlite`, `command`. |
| `optional` | `optional` | Unchanged. |
| `exclude` | `exclude` | Unchanged: restic patterns relative to `path`, no leading `/`, no `..`. |
| `follow` | `follow` | Unchanged: only the symbolic link at `path` itself is resolved; `plan` shows `-> <resolved>`. |
| `check` | `check` | Unchanged: `auto` (by the copy's size, ADR-0118 section 7.1), `integrity`, `quick`. |
| `name` | `name` | Unchanged; the spool file is `<spool>/<module>/<name>`, so the spool paths in the snapshots change. |
| `argv` with `{repo}` | `argv` | No placeholder is expanded: write the checkout's absolute path in its place, or name the program. A program is found on the unit's `PATH` with `~/.local/bin` first. |
| `argv` starting `sudo -n <ROOT_PROGRAM>` | `argv = ["/usr/local/lib/paseka/paseka-priv", "run", "<ID>"]` | `sudo` gains no root in the unit's user namespace; the root command becomes a `paseka-priv` policy command with `stdout = "caller"` (step 6). |
| `max_mb`, `requires` | `max_mb`, `requires` | Unchanged. |
| `timeout_s` of a command | `timeout_s` | Unchanged, default 1800. A `paseka-priv` command also stops at its policy's `timeout_s`. |
| `[[pre]]` `argv` with `{repo}`, `timeout_s`, `fatal` | `[[pre]]` | `{repo}` as for `argv`; `timeout_s` default 600 and `fatal` unchanged. A `[[pre]]` or a command runs in the unit's sandbox: it writes only where the unit may (step 5) and has the unit's address families. |
| `[[repository]]` `name`, `url`, `ssh_key`, `copy_from` | `backup.toml` | Moved (step 2). A url is a local path, `sftp:` or `rclone:`; any other backend is refused. |
| `[retention]` `keep_daily`, `keep_weekly`, `keep_monthly` | `backup.toml` `[retention]` | Moved, with `keep_tags` added. |
| `[retention]` `prune_weekday` | `backup.toml` `[retention]` `prune_weekday` | Moved; the day is the run's start in UTC, where the old script took the local date. |
| the script's `HOST` constant, tag `nightly`, `--group-by host,tags` | `[backup] host`; tag and grouping fixed | The same host continues the series (step 2). |
| `--dry-run` | `paseka-backup plan` | Different output; step 7.1 compares them. |
| `--config FILE` and its variable | none | One location, `<CONFIG_HOME>/paseka/backup.d/*.toml`. |
| the spool variable, default under `/var/tmp` | `[backup] spool` | Default under the cache directory; `/tmp` and `/var/tmp` refused. |
| `RESTIC_PASSWORD_FILE` of the unit | `[backup] password_file` | One file for every repository. |
| the log file of the last run | the journal | `journalctl --user -u paseka-backup`. |
| restic's cache `~/.cache/restic` | `<CACHE_HOME>/paseka-backup/restic` | The first run rebuilds it, so it reads each repository's index once more. |

Roll back: `rm -r <CONFIG_HOME>/paseka/backup.d`.

## 4. `paseka-backup init` by hand

The unit sees `~/.ssh` read-only, so the sftp host's key goes into `known_hosts` from a terminal
before any run of the unit. `init` writes a new password file when `password_file` is absent, so
step 1's `readable` must hold first.

```sh
test -r <PASSWORD_FILE> && ~/.local/bin/paseka-backup init
ssh-keygen -F <the sftp host or alias>
for r in <REMOTE> <COPY>; do
  ~/.local/bin/paseka-backup snapshots "$r" > <WORK_DIR>/snapshots-before-$r.txt; echo "$r exit $?"
done
grep -c '<FOREVER_TAG>' <WORK_DIR>/snapshots-before-*.txt
```

Expected: `age key <file>: written` on the first `init` (ADR-0118 section 16) and one line `init
<name>: <url> exists` per repository; `ssh-keygen -F` prints the host's key; each `snapshots` exits 0 and lists the old series under Host `<SERIES_HOST>` with tag
`nightly`, and the forever-tagged snapshots, counted by `grep -c`.

Pass: every repository `exists`. Fail: `created` means the url names no existing repository: a
new empty repository was made there, so fix the url in `backup.toml` and remove only that new
repository by hand; a restic error on `cat config` with a wrong password means another
`password_file`.

Roll back: nothing to undo besides a `known_hosts` line, which the old script needs as well.

## 5. The drop-in `20-paths.conf`

`plan` prints, as `ReadWritePaths=` lines, the directories the unit must write and cannot by
default: those of each database outside `<STATE_HOME>/paseka`, a spool or local repository
elsewhere, and rclone's config directory for an `rclone:` repository. Add a line for each
directory a `[[pre]]` or a command state writes into: `plan` does not know them.

```sh
d=<CONFIG_HOME>/systemd/user/paseka-backup.service.d
install -d -m 0755 "$d"
{ echo '[Service]'; grep '^ReadWritePaths=' <WORK_DIR>/new-plan.txt; } > "$d/20-paths.conf"
${EDITOR:-vi} "$d/20-paths.conf"
systemctl --user daemon-reload
systemctl --user show -p ReadWritePaths paseka-backup.service
```

Expected: the unit's `ReadWritePaths` holds its own directories and every line of the drop-in.
A copy that later fails on a read-only file system names the drop-in in its line.

Roll back: `rm "$d/20-paths.conf" && systemctl --user daemon-reload`.

## 6. Root command states through `paseka-priv`

For each command state of the old manifest whose `argv` began with `sudo`, as root, add a policy
command whose stdout goes to the caller (ADR-0118 section 12.1) to `/etc/paseka/priv.toml`, with
`<PASEKA_UID>` in its `allowed_uids` (`docs/dev/runbooks/mvp-pilot-cutover.md` 5.2 installs the helper
and the policy):

```toml
[[command]]
id = "<ID>"
argv = ["<ROOT_PROGRAM>"]
timeout_s = 1800
stdout = "caller"
```

`argv` is the program and the fixed arguments that followed `sudo -n` on the old state's line,
`argv[0]` absolute; `timeout_s` is at most 3600 and bounds a command whose client went away;
`max_output_bytes` caps only its stderr, `max_mb` of the state its stdout. Then:

```sh
sudo systemctl restart paseka-priv.service
sudo journalctl -u paseka-priv.service -n 3 --no-pager
/usr/local/lib/paseka/paseka-priv list
/usr/local/lib/paseka/paseka-priv run <ID> | wc -c
```

Expected: the journal's `ready` line, `paseka-priv run <ID>` in the list, and a byte count above 0
and within the state's `max_mb` MiB.

On a host of ADR-0069 case (b), whose engine runs as the system unit
(`docs/dev/runbooks/mvp-pilot-cutover.md` 6.3), the unit cannot reach the helper's socket from its user
namespace: give it the clients' drop-in, unless `deploy/bootstrap.sh --profile system` already
did:

```sh
d=<CONFIG_HOME>/systemd/user/paseka-backup.service.d
install -m 0644 <PASEKA_CHECKOUT>/deploy/systemd/system/client-no-userns.conf "$d/90-system-engine.conf"
systemctl --user daemon-reload
```

Under `90-system-engine.conf` the drop-in `20-paths.conf` of step 5 has no effect: its empty
`ReadWritePaths=` clears that list and `ProtectSystem=no` leaves the file system writable. On a host
of case (a) the unit connects by path without it.

Fail: `paseka-priv: refused: ...` names the policy line or the uid. Roll back: remove the command
from the policy and restart the helper; `rm "$d/90-system-engine.conf"` when step 6 added it. The
old sudoers rule stays for the old unit until step 9.

## 7. Verify before the switch

### 7.1 `plan` against the old dry run

On the same host, one right after the other:

```sh
cd <WORK_DIR>
python3 <OLD_SCRIPT> --dry-run > old-plan.txt 2>&1; echo "old exit $?"
~/.local/bin/paseka-backup plan > new-plan.txt 2>&1; echo "new exit $?"
awk '$1 == "+" && $2 != "command" {print $4}' old-plan.txt | sort -u > old-paths.txt
awk '($1 == "dir" || $1 == "file") {print ($4 == "->" ? $5 : $3)}
     $1 == "sqlite" {print $3}' new-plan.txt | sort -u > new-paths.txt
awk '$1 == "exclude:" {print $2}' old-plan.txt | sort -u > old-excludes.txt
awk '$1 == "exclude" {print $2}' new-plan.txt | sort -u > new-excludes.txt
diff old-paths.txt new-paths.txt
diff old-excludes.txt new-excludes.txt
grep -E '^\+ command|^pre:' old-plan.txt
grep -E '^command|^pre|^skipped' new-plan.txt
```

A path holding a blank breaks the `awk` fields: compare such a line by eye.

Expected: both exit 0. Each line of either `diff` is explained by the table of step 3 or fixed in
the manifest and step 7.1 run again. The explained differences are only these: the core's paths
that the old manifest did not name (`~/.local/share/paseka`, qb's directories, the store and the
directories `<CONFIG_HOME>/paseka/hive.toml` names, ADR-0118 section 4.4) and the databases found in
them with their `-wal`, `-shm` and `-journal` excludes; the old manifest's own patterns
for the live files of the databases in paseka's directories, replaced by those per-database
excludes; and, with `core = true`, any other exclude the old manifest had in those directories.
Every command and `pre` of the old dry run has its line in `plan`, with the same program, the
checkout's path where `{repo}` was, and `paseka-priv run <ID>` where `sudo` was.

Roll back: nothing to undo.

### 7.2 One manual run

Outside the old timer's window (step 1's `list-timers`):

```sh
systemctl --user start paseka-backup.service
systemctl --user show -p Result paseka-backup.service
journalctl --user -u paseka-backup.service -n 200 --no-pager | grep -E 'paseka-backup:|command |copy |done in'
```

Expected: `Result=success`; one line `command <label> -> <spool file>: <n> B` per command state;
`copy <COPY>: snapshot <id> of <REMOTE>`; and the final line `done in <s> s, 0 failures, ...`. The
first run copies every database and rebuilds restic's cache, so it takes longer than the next.

Fail: `Result=exit-code` with lines `paseka-backup: <step>: <reason>`: a read-only file system names
the drop-in of step 5; a `connect` refusal of a `paseka-priv` command on a host of case (b) is
the missing drop-in of step 6. Fix and run 7.2 again.

Roll back: nothing; the snapshot belongs to the series and the retention handles it.

### 7.3 `restore-test` on each repository

```sh
for r in <REMOTE> <COPY>; do
  rm -rf <WORK_DIR>/restore-test-$r
  ~/.local/bin/paseka-backup restore-test "$r" <STABLE_FILE> <WORK_DIR>/restore-test-$r; echo "$r exit $?"
done
```

Expected: per repository `restore-test: <path> from <snapshot> at <time>: sha256 <digest>`, then
`restore-test: ok, <path> has the same sha256` and exit 0.

Pass: `ok` on both. Fail: exit 1 naming both files. A line that the comparison is skipped
(the file changed after the snapshot or is missing) is no pass: choose another `<STABLE_FILE>`.

Roll back: `rm -r <WORK_DIR>/restore-test-*`.

### 7.4 The series goes on

```sh
for r in <REMOTE> <COPY>; do
  ~/.local/bin/paseka-backup snapshots "$r" > <WORK_DIR>/snapshots-after-$r.txt; echo "$r exit $?"
  diff <WORK_DIR>/snapshots-before-$r.txt <WORK_DIR>/snapshots-after-$r.txt
done
grep -c '<FOREVER_TAG>' <WORK_DIR>/snapshots-after-*.txt
```

Expected: the newest snapshot of each repository is step 7.2's, Host `<SERIES_HOST>`, tag
`nightly`, after the old series' snapshots; `diff` shows it, the changed count line and only
snapshots the retention forgot; the forever-tagged count equals step 4's.

Pass: all hold. Fail: another host means `[backup] host` differs from the series': the old
snapshots are outside the new series' retention and parent; fix step 2 and remove the stray
snapshot by hand with `restic forget <id>`.

## 8. The switch

```sh
systemctl --user disable --now secretary-restic-backup.timer
systemctl --user enable --now paseka-backup.timer
systemctl --user list-timers paseka-backup.timer secretary-restic-backup.timer --no-pager
```

Expected: `paseka-backup.timer` with its next run at 04:30 or within 15 minutes after, the old
timer not listed.

After the first timer run:

```sh
journalctl --user -u paseka-backup.service --since yesterday --no-pager | grep -E 'paseka-backup:|done in'
systemctl --user show -p Result paseka-backup.service
~/.local/bin/paseka-backup snapshots <REMOTE> | tail -n 4
```

Expected: no `paseka-backup:` failure line, `done in <s> s, 0 failures, ...`, `Result=success`, and
a new snapshot of Host `<SERIES_HOST>` and tag `nightly`.

## 9. Rollback

```sh
systemctl --user disable --now paseka-backup.timer
systemctl --user enable --now secretary-restic-backup.timer
systemctl --user list-timers secretary-restic-backup.timer --no-pager
```

Both configurations stay: `<OLD_MANIFEST>` and the old unit, and `backup.toml`, `backup.d`, the
drop-ins and the policy commands of steps 2 to 6. The old script continues the same series under
the same host and tag in the same repositories. No step of this runbook names, forgets or prunes
an older repository or bucket prefix the owner keeps as a fallback: neither `backup.toml` nor the
old manifest lists it, so it stays as it is.

When the switch is confirmed, the old unit's files, its sudoers rule and its spool are the owner's
to remove; this runbook removes none of them.
