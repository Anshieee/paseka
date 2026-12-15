# Runbook: restore paseka on a fresh host from the R2 backup

A procedure run on a live host, never in CI. The owner, or an agent on the owner's behalf, runs it to move an install
to a new host, or to bring it back after the old host is lost, from the old host's backup in its R2
bucket: the nightly restic snapshots of `paseka-backup` (ADR-0118) and the Litestream replicas of
the replicated databases (ADR-0118 section 16), both in the bucket of the stash entry
`CLOUDFLARE_R2_BACKUP` (ADR-0163). The old host, when it still exists, stays untouched until the
owner confirms the new one (step 8). Every step names its commands, what they must show and what
to do on a failure. A step that fails stops the run: record the command, its output and exit code,
and go to step 8.

It applies to an old host whose `paseka-backup plan` lists the repository `r2` and, with
replication on, each replicated database `-> s3 <endpoint>/<bucket>/litestream/...`. The new host
runs the same account name with the same home directory and the same XDG directories as the old
one: the snapshot and `paseka.toml` hold absolute paths, `restore` puts every file back at its old
path, and `replica-restore` takes the databases of the restored `paseka.toml`.

The proof: CI job `systemd-units` runs `ci/backup_run.py round-trip`, whose notice
`fresh host restore` rehearses steps 1, 2, 5, 6 and the replicator's start of step 7 on two
synthetic homes at the same path, in the order below, with a file repository and a file replica
directory standing in for the bucket. It checks that the new home's files equal the old home's
snapshot and that each database holds every row committed at least one `sync_interval` before the
old replicator stopped, and it starts the new replicator on them.

Placeholders. Fill them on the hosts only; never write a value into this repository.

| Placeholder | Meaning |
|---|---|
| `<PASEKA_CHECKOUT>`, `<RELEASE_DIR>` | A checkout of the release's commit and the release directory, as in `docs/dev/runbooks/mvp-pilot-cutover.md` 1.3. |
| `<CONFIG_HOME>`, `<STATE_HOME>` | `$XDG_CONFIG_HOME` (default `$HOME/.config`) and `$XDG_STATE_HOME` (default `$HOME/.local/state`) of the account. |
| `<KEY>` | `password_file` of `[backup]` in `backup.toml`, default `~/.local/share/paseka-backup/password`: the restic password of every repository. |
| `<AGE_KEY>` | The file `age-identity` beside `<KEY>`: the age identity of the replicas. |
| `<STASH>` | The stash directory: `stash.dir` of `paseka.toml`, else `<STATE_HOME>/paseka/telegram/stash`. |
| `<HOST>` | `host` of `[backup]` in `backup.toml`, default `paseka`: restic's `--host` of every snapshot. |
| `<OLD_BUCKET>` | The old host's bucket, `paseka-<old hostname>` (the hostname lowercased, every other character than `a-z`, `0-9` and `-` turned into `-`). |
| `<KEEP_DIR>` | A directory off the old host that only the owner reads, such as encrypted removable storage. |
| `<SNAPSHOT>` | The ID of the old host's last snapshot in `r2`, from step 5. |
| `<RESTORE_DIR>` | A directory that does not exist yet, on the same file system as the restored paths, e.g. `$HOME/paseka-restore`. |
| `<DB>` | Each replicated database, the paths of the `replicated` lines of `paseka-backup plan`. |
| `<STAMP>` | The UTC time of step 5, `date -u +%Y%m%dT%H%M%SZ`. |
| `<FROZEN_AT>` | The UTC time the old host's writers stopped in step 1, RFC 3339. |
| `<DROPINS>` | `<CONFIG_HOME>/systemd/user`, where the units' drop-ins `paseka-backup.service.d/20-paths.conf` and `paseka-backup-replicate.service.d/20-paths.conf` lie when the host has them. |

## 1. Keep the keys and the config off the host

Without `<KEY>` no snapshot can be read, and without `<AGE_KEY>` no replica can: nothing in the
bucket is restorable without both, and neither can be made again. `paseka-backup init` on the new
host would write new ones that read nothing of the old backup. Keep them apart from the host from
the day the backup starts (`docs/runbooks/backup-restore.md` parts 1 and 9); for a lost host, take
them from there.

On the old host, as the account that runs the units:

```sh
~/.local/bin/paseka-backup plan > <KEEP_DIR>/plan.txt; echo "exit $?"
grep -E '^(repository|replicated|age key) ' <KEEP_DIR>/plan.txt
grep -E '^[[:space:]]*(host|password_file)[[:space:]]*=' <CONFIG_HOME>/paseka/backup.toml
sed -n '/^\[stash\]/,/^\[/p' <CONFIG_HOME>/paseka/paseka.toml
hostname
ls -l <KEY> <AGE_KEY> <CONFIG_HOME>/paseka/backup.toml <STASH>
ls -l <CONFIG_HOME>/paseka/backup.d
```

Expected, each value read from these lines:

- the restic password file: `<KEY>` is the `password_file` line, or the default when there is none;
- the age identity: the line `age key <AGE_KEY>`, without `: it does not exist`;
- the R2 entry: the line `repository r2 s3:<endpoint>/<OLD_BUCKET> (copy from <first repository>)
  (from the stash entry CLOUDFLARE_R2_BACKUP)` gives the endpoint and the bucket; its two S3 keys
  are sealed in the stash, in `<STASH>/secrets.json` under the store key `<STASH>/key`, and no
  command prints them;
- `backup.toml` and the manifests under `backup.d` (none when `ls` finds no directory);
- the `host` value: the `host` line, or `paseka` when there is none;
- the old bucket name: `<OLD_BUCKET>` of the `repository r2` line, which is `paseka-` and the
  `hostname` as the placeholder table maps it;
- each line `replicated <module> <path> -> s3 <endpoint>/<OLD_BUCKET>/litestream/<module>/<name>`.

Copy them into `<KEEP_DIR>`:

```sh
install -d -m 0700 <KEEP_DIR>/keys <KEEP_DIR>/config <KEEP_DIR>/stash
cp -p <KEY> <AGE_KEY> <KEEP_DIR>/keys/
cp -p <CONFIG_HOME>/paseka/backup.toml <KEEP_DIR>/config/
cp -pr <CONFIG_HOME>/paseka/backup.d <KEEP_DIR>/config/
cp -p <STASH>/key <STASH>/secrets.json <KEEP_DIR>/stash/
for u in paseka-backup paseka-backup-replicate; do
  f=<DROPINS>/$u.service.d/20-paths.conf
  if [ -e "$f" ]; then cp -p "$f" "<KEEP_DIR>/config/$u.20-paths.conf"; fi
done
ls -l <KEEP_DIR>/keys <KEEP_DIR>/config <KEEP_DIR>/stash
```

Skip the `backup.d` line when there is none. Expected: `password` (or the name of `<KEY>`),
`age-identity`, `backup.toml`, `key` and `secrets.json`, each mode 0600, and each unit's
`20-paths.conf` the host has. The drop-ins are kept to compare with the ones step 6 writes from
`plan` on the new host.

When the old host still runs, freeze it: stop its units and its backup as in
`docs/runbooks/backup-restore.md` part 4, which leaves the replicator running, then take a last
snapshot of the stopped state, wait two `sync_interval`s so the replicator ships the last writes,
and stop it:

```sh
date -u +%Y-%m-%dT%H:%M:%SZ | tee <KEEP_DIR>/frozen-at.txt
```

Stop the units as in part 4 right after this line; its time is `<FROZEN_AT>`. Then:

```sh
systemctl --user start paseka-backup.service
systemctl --user show -p Result paseka-backup.service
sleep 120
systemctl --user stop paseka-backup-replicate.service
systemctl --user list-units 'paseka-*' 'qb-*' --state=active --no-pager
```

Expected: `Result=success`, and no unit listed. `sleep 120` is two of the default `sync_interval`
of `1m`; wait two of the value `backup.toml` sets. Nothing on the old host is changed or removed
until step 8. Its bot stays stopped: one Telegram bot answers only one poller.

Fail: a missing `<KEY>` or `<AGE_KEY>` in a kept copy and on the host means the backup cannot be
restored; stop. A failed last run leaves the previous night's snapshot as the newest.

## 2. Install paseka on the new host

As the same account name, with the same home path as the old host (`echo $HOME`). Put the kept
password and config in place first, and leave the age identity out until step 6:

```sh
sudo apt-get install restic sqlite3
install -d -m 0700 "$(dirname <KEY>)" <CONFIG_HOME>/paseka
install -m 0600 "<KEEP_DIR>/keys/$(basename <KEY>)" <KEY>
install -m 0600 <KEEP_DIR>/config/backup.toml <CONFIG_HOME>/paseka/backup.toml
cp -pr <KEEP_DIR>/config/backup.d <CONFIG_HOME>/paseka/
sh <PASEKA_CHECKOUT>/deploy/bootstrap.sh --release-dir <RELEASE_DIR> --profile full
systemctl --user stop paseka-backup.timer
```

Skip the `backup.d` line when none was kept. Answer the bootstrap's questions as on the old host
(language, bot token, owner id, bot name); its `paseka.toml` is replaced by the old one in step 5.
Give it the old host's flags too: `--system-engine` when the old host's engine ran as the system
unit (`docs/dev/runbooks/mvp-pilot-cutover.md` 6.3, case (b)). The `bootstrap.record` it writes beside
`paseka.toml` is the one step 7's rerun reads.

Expected: the bootstrap installs Litestream into `~/.local/bin` (replication is on in the kept
`backup.toml`) and the units of profile full, and its line `left out until what each lacks is there,
then rerun bootstrap.sh: ...` names `paseka-backup-replicate.service`,
`paseka-backup-replica-watch.timer` and `paseka-backup-replica-check.timer` with the reason `no age
key <AGE_KEY>; run $HOME/.local/bin/paseka-backup init`, `$HOME` expanded. Run as the account it
installs no package, hence the first command. Do not run `init`, and do not put `<AGE_KEY>` in place yet: the
replicator would replicate this host's new, empty databases into the old replicas' paths as a newer
generation, and `replica-restore` restores the newest one. The timer is stopped so that no run
snapshots the new host's empty state into the old bucket as its newest nightly snapshot.

Fail: a bootstrap failure is one line `bootstrap.sh: <step>: <reason>`; fix it and rerun the
bootstrap. Never run `paseka-backup init` here.

## 3. Point the new host at the old bucket

`paseka-backup` reads its R2 target from the stash entry `CLOUDFLARE_R2_BACKUP`, which holds the
endpoint, the bucket and the S3 keys; nothing derives the bucket from the new hostname at that
point. Put the old stash in place:

```sh
ls -A <STASH>
install -d -m 0700 <STASH>
install -m 0600 <KEEP_DIR>/stash/key <KEEP_DIR>/stash/secrets.json <STASH>/
~/.local/bin/paseka-backup plan | grep -E '^(repository|age key) '
~/.local/bin/paseka-backup snapshots r2
```

`<STASH>` on the new host is `<STATE_HOME>/paseka/telegram/stash`: the bootstrap's `paseka.toml`
sets no `stash.dir`. The first `ls` must print nothing or that the directory does not exist: a stash the new host's bot already wrote is
sealed under another key, and its secrets are lost when the old `key` replaces it.

Expected: `repository r2 s3:<endpoint>/<OLD_BUCKET> (copy from <first repository>) (from the
stash entry CLOUDFLARE_R2_BACKUP)` with the bucket of step 1, not `paseka-<new hostname>`;
`age key <AGE_KEY>: it does not exist; paseka-backup init writes it`; and restic's table of the
old host's snapshots, Host `<HOST>`, the newest from step 1.

Fail: no `repository r2` line means the stash was not found or holds no entry (the `plan` line
`r2: ...` says which); `snapshots r2` failing with restic's `wrong password or no key found` means
`<KEY>` is not the old one.

Instead of the stash files, the entry alone can be saved through the bot once `paseka-tg` runs:
`/secret`, the name `CLOUDFLARE_R2_BACKUP` and the value
`{"endpoint":"https://<ACCOUNT_ID>.r2.cloudflarestorage.com","bucket":"<OLD_BUCKET>","access_key_id":"<TOKEN_ID>","secret_access_key":"<TOKEN_SHA256>"}`,
where `<ACCOUNT_ID>` is the Cloudflare account, `<TOKEN_ID>` the id of the Cloudflare API token
of the old host (its line in the dashboard's API tokens) and `<TOKEN_SHA256>` the output of
`printf '%s' '<TOKEN>' | sha256sum | cut -d' ' -f1`.

Precondition for the life of the new host: `/secret CLOUDFLARE_API_TOKEN` saved on it rewrites
`CLOUDFLARE_R2_BACKUP` with the bucket `paseka-<hostname>` of the machine it runs on, and the code
offers no setting that names another bucket. On a host whose hostname differs from the old one,
the next run then creates a new repository in a new bucket and Litestream starts new replicas
there, while the series in `<OLD_BUCKET>` stops. Do not send that token again on the new host,
or give the new host the old hostname first (`sudo hostnamectl set-hostname <old hostname>`).

## 4. Stop the units

Stop what the bootstrap started, as in `docs/runbooks/backup-restore.md` part 4, and check that
the replicator is not running:

```sh
systemctl --user is-active paseka-backup-replicate.service
```

Expected: part 4's list names no unit, and `inactive`.

## 5. Restore the files

```sh
~/.local/bin/paseka-backup snapshots r2
~/.local/bin/paseka-backup restore r2 <RESTORE_DIR> <SNAPSHOT>
```

Take `<SNAPSHOT>` from the table: the newest snapshot of Host `<HOST>` whose time is before the
old host stopped in step 1, never `latest` unchecked.

Then follow `docs/runbooks/backup-restore.md` part 5 from its comparison on (`<REPO>` is `r2`,
`<PATHS>` the snapshot's paths outside the spool) and part 6, which moves each restored path into
place and keeps what the new host had there as `<path>.before-restore-<STAMP>`. Part 7 belongs to
step 7 here.

Expected: part 5's lines, ending `restore r2: snapshot <SNAPSHOT> into <RESTORE_DIR>, 0
failures`, and part 6's. The restored `<CONFIG_HOME>/paseka` brings back the old `paseka.toml`,
token file, `backup.toml` and `bootstrap.record`, and `<STATE_HOME>/paseka` the old stash; the
bootstrap's files stay beside them as `.before-restore-<STAMP>`. The replicated databases are in no
snapshot, so their paths are empty until step 6.

Then put this host's own `bootstrap.record` back, keeping the old host's beside it for step 7's
check:

```sh
mv <CONFIG_HOME>/paseka/bootstrap.record <CONFIG_HOME>/paseka/bootstrap.record.old-host
cp -p <CONFIG_HOME>/paseka.before-restore-<STAMP>/bootstrap.record <CONFIG_HOME>/paseka/
sed -n 's/^enabled //p' <CONFIG_HOME>/paseka/bootstrap.record
```

The record must describe this host's install: with the old one, step 7's bootstrap counts every
unit the old host enabled as already enabled here and never enables the replicator. Expected: the
units step 2's bootstrap enabled, without `paseka-backup-replicate.service`.

Fail: as parts 5 and 6 say; roll back by step 8.

## 6. Restore the replicated databases

With the writers and the replicator stopped (step 4), put the age identity in place and list the
databases of the restored `paseka.toml`:

```sh
install -m 0600 <KEEP_DIR>/keys/age-identity <AGE_KEY>
~/.local/bin/paseka-backup plan | grep -E '^(replicated|age key) '
```

Expected: one line `replicated <module> <DB> -> s3 <endpoint>/<OLD_BUCKET>/litestream/<module>/<name>`
per database, as in step 1, and `age key <AGE_KEY>`.

For each `<DB>`, restore its latest position beside it, check it, then put it in place with its
old `-wal`, `-shm` and Litestream shadow directory moved aside:

```sh
db=<DB>
install -d -m 0700 "$(dirname "$db")"
~/.local/bin/paseka-backup replica-restore "$db" "$db.replica-restore"
for f in "$db" "$db-wal" "$db-shm" "$(dirname "$db")/.$(basename "$db")-litestream"; do
  if [ -e "$f" ]; then mv "$f" "$f.before-restore-<STAMP>"; fi
done
mv "$db.replica-restore" "$db"
ls -l "$db"*
rm -f "$db.replica-restore.tmp-wal" "$db.replica-restore.tmp-shm"
```

Expected: `replica-restore: <DB> -> <DB>.replica-restore (latest): integrity_check ok`, exit 0,
with the restored WAL checkpointed into `<DB>.replica-restore` and no `-wal` or `-shm` beside it;
then `<DB>` and the kept `.before-restore-<STAMP>` files, no `-wal` or `-shm` of `<DB>`, and
`<DB>.replica-restore.tmp-wal` of 0 bytes with its `-shm`: Litestream applies the replica's WAL to
a temporary file, checkpoints it and renames only the database, so these two are empty leftovers
that `rm` removes.

Fail: `paseka-backup: replica-restore: <DB> is not a replicated database; plan lists them` means
the restored `paseka.toml` does not name it; `paseka-backup: age key: ...` means `<AGE_KEY>` is
missing or unreadable, and Litestream's last lines naming a decryption error that it is not the
old one; `no matching backups found`
means the bucket holds no replica of it; `wal_checkpoint was blocked by another connection` or
`leaves <DB>.replica-restore-wal with <n> bytes after its checkpoint` means another process opened
the output, which must not be moved into place. Remove `<DB>.replica-restore` and its `-wal` and
`-shm` before a retry. Roll back by step 8.

Last, write the units' drop-ins from `plan` on the restored config, as
`docs/runbooks/backup-restore.md` parts 1 and 9 do, and compare them with the kept ones:

```sh
plan=$(~/.local/bin/paseka-backup plan)
lines=$(printf '%s\n' "$plan" | grep '^ReadWritePaths=')
if [ -n "$lines" ]; then
  install -d -m 0755 <DROPINS>/paseka-backup.service.d
  printf '[Service]\n%s\n' "$lines" > <DROPINS>/paseka-backup.service.d/20-paths.conf
fi
lines=$(printf '%s\n' "$plan" | sed -n 's|^paseka-backup-replicate\.service\.d/20-paths\.conf ||p')
if [ -n "$lines" ]; then
  install -d -m 0755 <DROPINS>/paseka-backup-replicate.service.d
  printf '[Service]\n%s\n' "$lines" > <DROPINS>/paseka-backup-replicate.service.d/20-paths.conf
fi
for u in paseka-backup paseka-backup-replicate; do
  if [ -e "<KEEP_DIR>/config/$u.20-paths.conf" ]; then
    diff "<KEEP_DIR>/config/$u.20-paths.conf" <DROPINS>/$u.service.d/20-paths.conf
  fi
done
systemctl --user daemon-reload
```

Expected: a drop-in for each unit whose `plan` lines name a directory outside its built-in writable
ones, none otherwise, and no `diff` output. A `diff` line names a path that differs from the old
host's; `plan`'s line is the one that holds for the restored config.

## 7. Start the units and the replicator, and check them

Start the units as in `docs/runbooks/backup-restore.md` part 7, then rerun the bootstrap with the
flags of step 2. It now finds the age identity, so the replicator is among the profile's units,
and this host's record does not list it, so it enables and starts it as a new unit:

```sh
sh <PASEKA_CHECKOUT>/deploy/bootstrap.sh --release-dir <RELEASE_DIR> --profile full
systemctl --user is-enabled paseka-backup-replicate.service
systemctl --user status paseka-backup-replicate.service --no-pager
for u in $(sed -n 's/^enabled //p' <CONFIG_HOME>/paseka/bootstrap.record.old-host); do
  printf '%s ' "$u"; systemctl --user is-enabled "$u"
done
systemctl --user start paseka-backup.service
systemctl --user show -p Result paseka-backup.service
~/.local/bin/paseka-backup snapshots r2
~/.local/bin/paseka-backup restore-test r2 <CONFIG_HOME>/paseka/paseka.toml <RESTORE_DIR>-test
rm -r <RESTORE_DIR>-test
```

After two `sync_interval`s, check one replica against the live database:

```sh
~/.local/bin/paseka-backup replica-restore <DB> $HOME/replica-check.sqlite3
rm $HOME/replica-check.sqlite3
```

Expected: the bootstrap's line `systemctl --user: enabled and started ...` naming
`paseka-backup-replicate.service`, with any other unit the restored config now lets it start (for
example `paseka-connectors.service`, with the old `[connectors]`); `is-enabled` prints `enabled`; `status` shows the
replicator `active (running)`; each unit the old host's record lists prints `enabled`. The rerun
enables every unit of the profile that its record lacks and whose needs are met, so a unit of the
old record that prints otherwise was left out: the bootstrap's line `left out until what each lacks
is there, then rerun bootstrap.sh: ...` names it with what it lacks; supply that and rerun the
bootstrap. Then part 7's `exit 0`
lines; the replicator runs `litestream replicate` as its process: finding no shadow directory beside a database, Litestream starts a new generation
with a full snapshot of it, beside the old host's generations under the same replica path; the run
`Result=success`, which creates the first repository anew on this host when it is a local one and
copies its snapshot into `r2`; `snapshots r2` with the new snapshot of Host `<HOST>` after the old
host's; `restore-test: ok`; and `replica-restore: <DB> -> ... (latest): integrity_check ok`.

Fail: the replicator failing is `journalctl --user -u paseka-backup-replicate -n 50 --no-pager`
with one line `paseka-backup: <step>: <reason>`, e.g. a database not in WAL mode; a failed run as
in `docs/runbooks/backup-restore.md` part 1. Roll back by step 8.

## 8. Confirm, or roll back

When the owner confirms the new host, remove the kept files on it as in
`docs/runbooks/backup-restore.md` part 8, per `<DB>` its `.before-restore-<STAMP>` files, and
`<CONFIG_HOME>/paseka/bootstrap.record.old-host`. Only
then may the old host be decommissioned: its units stay disabled, since its backup and replicator
write the same bucket and replica paths as the new host's.

Roll back, instead of confirming: stop the new host so that it writes nothing more into the bucket,
then start the old host again:

```sh
# on the new host
systemctl --user disable --now paseka-backup.timer paseka-backup-replicate.service
# on the old host
systemctl --user start paseka-backup-replicate.service
```

On the new host also stop the units as in `docs/runbooks/backup-restore.md` part 4; on the old host
start its units as in part 7 there. Expected: the old host runs as before step 1, and its next
nightly snapshot continues the series. What was written on the new host after step 7 does not go
back to the old one.

After the new host's run and replicator of step 7, `r2` holds the new host's snapshot as the
newest of Host `<HOST>`, and each replica's newest Litestream generation is the new host's. Until
the old host's next nightly run has ended and its replicator has synced a write of each database,
`latest` and `replica-restore` without a `TIME` still give the new host's state. A restore meant
for the old host in that time takes the snapshot by its ID, `<SNAPSHOT>` of step 5, and a database
at `<FROZEN_AT>`, which the old host's generation spans and the new host's starts after:

```sh
~/.local/bin/paseka-backup restore r2 <RESTORE_DIR> <SNAPSHOT>
~/.local/bin/paseka-backup replica-restore <DB> <DB>.replica-restore <FROZEN_AT>
```

A database with no write in the last segment before `<FROZEN_AT>` answers `no matching backups
found`; its live file on the old host, untouched since step 1, is then its state.

## Expected data loss

Files, every path the nightly run snapshots: everything written after the last nightly snapshot
that reached `r2`. The run starts by `OnCalendar=*-*-* 04:30:00` with `RandomizedDelaySec=15min` of
`paseka-backup.timer`, and copies its snapshot into `r2` (`copy_from` the first repository) at its
end, so the window is up to one day plus the run's length. The last run of a frozen old host in
step 1 closes it to nothing.

Replicated databases: writes after their last synced segment. Litestream ships the WAL every
`sync_interval` of `[replication]` (default `1m`), so with the replicator healthy the window is at
most about one `sync_interval`; waiting two of them before stopping the replicator in step 1 closes
it. `snapshot_interval` (default `168h`) and `retention` (default `504h`) bound only how far back a
`TIME` of `replica-restore` can reach, not the latest position.

What widens them:

- a failed night: each night whose run fails, or whose copy into `r2` fails while the first
  repository succeeds, adds a day to the files' window; the owner gets one notice per failed run
  (`docs/runbooks/backup-restore.md` part 1);
- a lag episode: while the replicator is down, restarting (`RestartSec=5s`) or failed after its
  fifth start in ten minutes (`StartLimitBurst=5`, `StartLimitIntervalSec=10min`), or cannot reach
  R2, nothing of the replicated databases leaves the host, and no nightly snapshot holds them: the
  window grows by the whole episode;
- a new generation, after a WAL reset under Litestream or a replicator start without its shadow
  directory: its full snapshot must upload before later writes count, so a large database widens
  the window by that upload.
