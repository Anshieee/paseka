# AGENTS.md: `paseka-backup`

The backup of paseka's modules over restic (ADR-0118, ADR-0122, ADR-0123): `src/config.rs`
decodes `$XDG_CONFIG_HOME/paseka/backup.toml` and the module manifests `backup.d/*.toml` and builds
the core's manifest; `src/plan.rs` is `paseka-backup plan` and the plan of a run, with its
databases and excludes; `src/pattern.rs` matches restic's exclude patterns; `src/spool.rs` is the
spool with its lock; `src/copy.rs` decides by fingerprint which databases to copy, checks the
spool's free space and copies them with `src/sqlite.rs`, the online backup API in one step and
the check by size with its time budget, or with `src/rows.rs`, the rows copy of `copy = "rows"`
(ADR-0118 section 7.5): schema and rows as SQL text in one read transaction, and its rebuild;
`src/restic.rs` finds restic, checks its version, runs it with the children's environment and
gives an `sftp:` repository its ssh options; `src/child.rs` runs every child with stdin
`/dev/null` in a process group of its own, its stdout and stderr polled and read in blocks, the
reading stopped and the group sent SIGINT, then SIGKILL 10 s later, at its timeout or a read error;
`src/command.rs` streams a command state's stdout into the spool;
`src/run.rs` is `paseka-backup backup`: the spool, restic and the password file, the `[[pre]]`
commands, the plan, the copies and the command states, `manifest.json` and the stale spool files,
the two lists, then per repository in order its init when it is a new local one or an `s3:` one its
probe does not find, `unlock` of its stale locks, a `restic copy` of the snapshot its
`copy_from` source got this run, or a direct `restic backup` when it names no source, the source got
none, its init with the source's chunker parameters or the copy fails, and after its
snapshot `forget` and `check`, then the night against `[budget]` (ADR-0176):
`src/budget.rs` turns what each direct backup added (with `--verbose=2`, `restic.rs` sums each
`verbose_status` message's bytes under the deepest path of the run's list) and the run's duration
into the warning lines and the C1 `backup_warning`, which `src/inbox.rs` signs with the producer key
of `inbox.root` and posts to `inbox.socket`; a night over budget keeps the exit code, a warning the
inbox does not take fails the run; `src/day.rs` is the run's UTC day, its weekday and ISO
week; `src/init.rs` is `paseka-backup init`, the key, the age key and the missing repositories;
`src/restore.rs` is `snapshots`, `restore`, which moves the database copies of the restored
`manifest.json` to their source paths under the target, or rebuilds a rows copy there, and checks
them, and `restore-test`, which
compares one restored file with its live copy by sha256, with restic's snapshot time read in UTC.
The repository `r2` comes from the stash entry `CLOUDFLARE_R2_BACKUP` (ADR-0163): `config.rs`
finds the stash through `paseka.toml` and adds it last, an `s3:` url copying the first repository,
and `restic.rs` gives its S3 keys only to its own commands' environment.
`src/replicate.rs` is the Litestream side (ADR-0118 section 16): the replica of each database
`config.rs` lists as replicated while `[replication] enabled` (the core's of `paseka.toml` and
`sqlite` states with `replicate = true`) and `paseka-backup litestream-config`, the YAML whose
keys are only `${LITESTREAM_...}` references; `plan.rs` keeps those databases out of the spool,
gives restic the excludes of their files and shadow directory and, without an R2 target, the
replicas' directory, and prints the age key's line and the lines of the drop-in of
`paseka-backup-replicate.service`. `src/age.rs` writes and reads the replicas' age identity beside the password
file and computes its recipient (X25519 and Bech32 in Rust, no age package); `src/litestream.rs`
is `replicate`, which checks each database's WAL header and runs `litestream replicate` as its
child, so that a stop's SIGTERM ends it cleanly whatever Litestream exits with, and
`replica-restore`, which runs `litestream restore`, checks the output and checkpoints its WAL into
it, leaving no `-wal` or `-shm` beside it; `src/replica.rs` is
`replica-watch`, the lag of each replica from `litestream generations` and the replicate unit's
state from `systemctl --user show`, alerting once per episode through its
state file in the cache directory, and `replica-check`, which restores each replica after the
spool's lock and checks the copy as `src/sqlite.rs` checks one. They find Litestream as restic
is found, require v0.3.14 or a later 0.3, write the config 0600 under the cache directory and give
Litestream the R2 keys and the age key in its environment only. Tests run the fake litestream and
the fake `systemctl` of `tests/common`; the real Litestream, pinned in `deploy/litestream.toml`,
and the real user manager run only in CI job `systemd-units` (`ci/backup_run.py round-trip` and
`ci/units_run.py`, the units).
`ci/release.sh` builds the binary static for musl and `deploy/install.sh` installs it with the others.

Read the root `AGENTS.md` first. Rules specific to this crate:

- The schema, defaults and refusal texts are ADR-0118 section 4; a change of them is a change of
  that ADR. Every refusal is one line `paseka-backup: config: <file> line <n>: <reason>` and exit
  1, raised before anything else runs. `backup.env` refuses every command while it exists.
- The files are read with `paseka-toml-subset` (ADR-0119); this crate holds no TOML parsing,
  except the line scans of qb's `gateway.toml` and of the root keys of the hive's `hive.toml`,
  which are wider TOML than the subset. A bad value of `hive.toml` is a failure line that leaves
  its state out, never a refusal (ADR-0118 section 4.4).
- `plan` reads metadata and, under `scan_sqlite`, at most the first 16 bytes of a file. It opens no
  database, runs no child and writes nothing; `tests/plan.rs` proves it on a snapshot of the tree.
- No path of the owner's host in code, tests or fixtures: tests use their scratch account under
  cargo's target tmp directory and `/srv/example`, `backup.example.org`, `final-2026`.
- Dependencies are `paseka-contracts` for the build identity, the lookup of `paseka.toml`
  (ADR-0109) and C1 (ADR-0176), `paseka-toml-subset` (ADR-0122), `rusqlite` with `backup`, `rustix`
  and `serde_json` (ADR-0123), `sha2` (ADR-0124), `paseka-stash` for the R2 entry (ADR-0163) and
  `hmac` for the C1 MAC (ADR-0176); a new one needs an ADR. Budgets are ADR-0118 section 13.
- A copy never replaces the previous one until it is checked, nor a command output until it is
  whole (exit 0, not empty, within `max_mb`, before `timeout_s`): a failure removes the temporary
  file, keeps the previous copy or output (and a copy's fingerprint entry), and fails the run.
  The one exception: a previous copy above 1 GiB is removed with its fingerprint entry, as are the
  copy's stale temporary files of any pid, before its database is copied, so the spool never holds
  two full copies of a large database (ADR-0118 section 7.1). A rows copy is whole when its read
  transaction ends and gets no check until `restore` rebuilds it (section 7.5).
- The password file's contents are never read; restic gets its path as `RESTIC_PASSWORD_FILE`
  and loses the parent's `RESTIC_PASSWORD`, `RESTIC_PASSWORD_COMMAND`, `RESTIC_REPOSITORY` and
  `RESTIC_REPOSITORY_FILE`. Tests run the fake restic of `tests/common`, a POSIX sh script that
  records its argv and environment; the real restic runs only in CI job `systemd-units`.
- What depends on the day (`--prune`, the sampled data check) is tested through `run::backup` on
  an injected `Day`; tests of the binary compare `restic_calls_any_day`, which leaves it out.
- Helpers used by more than one test file live in `tests/common/mod.rs`.
- Check: as the root `AGENTS.md`, "Commands", says.
