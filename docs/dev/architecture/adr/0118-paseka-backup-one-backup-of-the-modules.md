# ADR-0118: `paseka-backup` is the one backup of paseka's modules: a Rust binary over restic with module manifests, several repositories and reused SQLite snapshots

Status: accepted
Date: 2026-11-29
Affects: crates/backup, crates/toml-subset, crates/priv, bin:paseka-backup, dep:paseka-contracts, dep:paseka-toml-subset, dep:rusqlite, dep:sha2, dep:serde_json, dep:rustix, Cargo.toml, Cargo.lock, deploy/backup.sh, deploy/systemd/paseka-backup.service, deploy/systemd/paseka-backup.timer, deploy/systemd/paseka-backup-replicate.service, deploy/litestream.toml, deploy/install.sh, deploy/bootstrap.sh, ci/release.sh, ci/budgets.sh, ci/backup_run.py, ci/install_run.py, ci/bootstrap_run.py, ci/units_run.py, ci/litestream_pin.py, .github/workflows/ci.yml, docs/runbooks/backup-restore.md, docs/dev/architecture/module-map.md, ci/priv_run.py, README.md, AGENTS.md
Amended by: ADR-0176 (sections 4.2, 6 and 11: the nightly budget is a warning the secretary passes
on), ADR-0163 (the R2 target of the replicas, set up from the saved Cloudflare token).
Takes over: ADR-0115, ADR-0122, ADR-0123, ADR-0124 (the last section).
Amends: ADR-0115 (sections 2 to 10: the program, its config, the covered paths, the database copies, the retention, the unit, the restore, the failures and the CI check), ADR-0073 (sections 2 and 4 to 7: a command whose stdout is the caller's file descriptor; section 2: its TOML subset moves into a library crate)
Relates to: ADR-0057 (the encrypted external copy in the same binary), ADR-0072 (library crates), ADR-0103 (the background class), ADR-0108 (WAL databases), ADR-0117 (`sudo` and the sandbox of a user unit), ADR-0163 (the R2 target of the replicas)

## Context

ADR-0115 backed up one account's paseka and qb state into one local restic repository with the
POSIX sh script `deploy/backup.sh` (values from `%E/paseka/backup.env`, written by hand or by
`ci/backup_run.py`), and failed a whole night for a database gone between discovery and copy. The
owner's secretary runs its own restic backup, `backup_restic.py` (the reference implementation),
with what ADR-0115 lacks: snapshots of unchanged databases reused, one disk read for two
repositories, sftp and rclone, declared states of four kinds, forget by the nightly tag only, a
weekly prune with a sampled data check, a restore test by sha256. ADR-0057 plans `crates/backup`
with a `paseka-backup` binary and keeps backup code out of `paseka` and daemons.

## Decision

### 1. Language and place

The backup is the Rust crate `crates/backup`, package `paseka-backup`, class 2 with
`contracts = []` (the crate ADR-0057 names), one binary `paseka-backup`. Workspace dependencies:
`paseka-contracts` (the build identity of `--version`) and the library crate of section 4.1;
others, all already in `Cargo.lock`: `rusqlite` with the `backup` feature, `sha2`, `serde_json`,
`rustix` with `fs`. It is synchronous; restic, ssh and rclone are child processes. Not chosen:
POSIX sh (no sound form for arrays of tables, restic's JSON stream, fingerprints, sha256, child
timeouts or a free-space check), Python (AGENTS.md), a subcommand of `paseka` (held to 512 KiB, 40
syscalls and no file open at `--version`), a binary of `paseka-core` (would compile ADR-0057's
crypto crates into every build). `ci/release.sh` builds it static for musl with the other
binaries; `deploy/install.sh` installs it into `~/.local/bin`, lists it in `--verify` and its
install record; `deploy/backup.sh` is gone; command and unit keep the name `paseka-backup`.
ADR-0057's own commands (its section 1 names `init` and `restore`) are named apart in its ADR.

### 2. Commands

| Command | What it does |
|---|---|
| `paseka-backup backup` | The nightly run of section 6. The unit's `ExecStart`. |
| `paseka-backup plan` | The plan of section 6 step 5 without running anything: every state with its kind, the path restic gets and its excludes, each optional state skipped and each required one missing, the preparation commands, the repositories, the retention and the `ReadWritePaths=` lines of section 12 the unit lacks. Reads metadata and, under `scan_sqlite`, the first 16 bytes of files; opens no database, runs no restic, writes nothing. Exit 1 when a required state is missing. |
| `paseka-backup init` | Writes the password file and the age key of section 16 when they are absent (section 8), then for each repository runs `restic cat config` and, unless it answers 0, `restic init`, with `--copy-chunker-params` from its `copy_from` repository; restic refuses an existing one (restic 0.16 has no exit 10). One line per repository. Run by hand, outside the unit, it also records an sftp host's key. |
| `paseka-backup snapshots [REPO]` | `restic snapshots` of one repository, by default the first. |
| `paseka-backup restore REPO TARGET [SNAPSHOT]` | Section 10. |
| `paseka-backup restore-test REPO PATH DEST` | Section 10. |
| `paseka-backup litestream-config` | Prints the Litestream config of section 16 to stdout; while `[replication] enabled` is false one line saying replication is off and how to turn it on, with no replicated database one line `no database is replicated`, both exit 0. An R2 entry that cannot be read is its failure line of ADR-0163 and exit 1. |
| `paseka-backup replicate` | Runs `litestream replicate` on that config (section 16). |
| `paseka-backup replica-restore DB OUTPUT [TIME]` | Runs `litestream restore` of the replicated DB into the absent OUTPUT at the RFC 3339 TIME, by default the latest position, then `PRAGMA integrity_check` and `PRAGMA wal_checkpoint(TRUNCATE)` on OUTPUT, which it leaves without `-wal` or `-shm` (section 16). |
| `paseka-backup replica-watch` | The lag of each replica and the state of `paseka-backup-replicate.service`; the second bad check in a row exits 1, once per episode (section 16). |
| `paseka-backup replica-check` | Restores each replica's latest position under the cache directory, checks it by size and removes it, after the spool's lock (section 16). |

Usage errors exit 2. `--version` prints `paseka-backup <identity>` (ADR-0109).

### 3. Files

- Config: `$XDG_CONFIG_HOME/paseka/backup.toml` (`%E/paseka/backup.toml`), where to back up to and
  how long to keep it, read from this one place (no `--config`). Absent, every key has its default
  and the one repository is ADR-0115's local one. Not a C9 key: C9's subset has no arrays of tables.
- Module manifests say what to back up. The core's is built in (section 4.4). A module outside
  this repository adds files `$XDG_CONFIG_HOME/paseka/backup.d/*.toml`, read in byte order of their
  names, a symbolic link read through. The owner's paths live only there, never in this repository.
- `$XDG_CONFIG_HOME/paseka/backup.env` is refused, not read: while it exists every command exits 1
  with `paseka-backup: config: <file> is the format of ADR-0115; write its values into backup.toml
  (ADR-0118) and remove it`, so the change shows on the first night and no second reader stays.
- The manifest format is defined here and enforced by `paseka-backup` alone; it is not a contract
  under `contracts/` (those are the wire and `paseka.toml`; `paseka-contracts`' hand-written code
  is limited to the two decoders of C9).

### 4. Schema

#### 4.1 Syntax

Both files are read in one strict TOML subset: `[table]` and `[[array]]` headers; `key = value`
with bare keys of `[A-Za-z0-9_-]`; values a basic string in double quotes with the escapes `\t`,
`\n`, `\"` and `\\`, a decimal integer, `true` or `false`, or an array of strings or of integers
that may span lines, with comments and a trailing comma inside; `#` comments; blank lines.
Literal and multi-line strings, inline tables, dotted keys, floats, dates and nested arrays are
refused with their line, as are a key given twice in one table and a single table given twice.

The reader is the library crate `crates/toml-subset`, package `paseka-toml-subset`, class `"lib"`,
users `paseka-priv` and `paseka-backup`: the reader of `crates/priv/src/policy.rs` (ADR-0073
section 2) moved there and extended with booleans, `[table]` headers and arrays across lines.
`paseka-priv` reads its policy with it with the same results (a module cannot link another
module, and a second copy would drift). Every error is one line
`paseka-backup: config: <file> line <n>: <reason>`. ADR-0136 (2026-11-30): the second entry point
`parse_lenient` reads every TOML form, for the qb gateway config of `paseka doctor` only; these
files are read with `parse` and keep refusing floats.

#### 4.2 `backup.toml`

Top level: only the tables below. Another table is refused with `unknown table [<name>];
backup.toml holds [backup], [[repository]], [retention], [replication] and [budget]`; `[[state]]`
or `[[pre]]` there with `<name> belongs in a manifest under backup.d`. A key outside a table's list
is refused with `unknown keys in [<table>]: <keys>; the keys are <the table's keys>`, a value of
another type with `<key> must be <type>` (`a string`, `an integer`, `a bool`, `an array of
strings`; a path is a string), a missing required key with `<key> is required`.

`[backup]`, optional:

| Key | Type | Default | Rule |
|---|---|---|---|
| `host` | string | `"paseka"` | `[A-Za-z0-9._-]+`; restic's `--host` of every snapshot, fixed so that the series goes on after a move to another machine |
| `password_file` | path | `~/.local/share/paseka-backup/password` | not under a backed-up `dir` state |
| `spool` | path | `$XDG_CACHE_HOME/paseka-backup/spool` | not under `/tmp` or `/var/tmp` (the unit's `PrivateTmp=` hides them between runs), not under a backed-up `dir` state |
| `core` | bool | `true` | `false` leaves the built-in manifest of section 4.4 out, so that a manifest under `backup.d` names those paths itself |

`[[repository]]`, zero or more, in order; none means one repository `local` with url
`~/.local/share/paseka-backup/repo`:

| Key | Type | Default | Rule |
|---|---|---|---|
| `name` | string | required | `[A-Za-z0-9_-]+`, unique |
| `url` | string | required | no whitespace; one of: an absolute path or `~/...` (a local repository, not under a backed-up `dir` state), `sftp:user@host:/path` or `sftp:host:/path` (`host` an ssh alias whose user and address come from the ssh config; neither user nor host starts with `-`), `rclone:remote:path`. Other restic backends are refused: their credentials come from environment variables the unit does not pass, and rclone reaches the same stores through its config file |
| `ssh_key` | path | none | only with an `sftp:` url; no whitespace |
| `copy_from` | string | none | the name of an earlier repository without `copy_from`; not when both are `sftp:` (restic has one `sftp.command` for both ends of `copy`) |

`[retention]`, optional:

| Key | Type | Default | Rule |
|---|---|---|---|
| `keep_daily` | integer | 7 | at least 0 |
| `keep_weekly` | integer | 4 | at least 0 |
| `keep_monthly` | integer | 6 | at least 0; at least one `keep_*` above 0 |
| `keep_tags` | array of strings | `[]` | each `[A-Za-z0-9._-]+`, not `nightly`; a snapshot carrying one of them is never forgotten |
| `prune_weekday` | string | `"sun"` | `mon` to `sun`: the weekday of the run's start in UTC that adds `--prune` and the sampled data check; a timer earlier in the local day than the host's UTC offset starts on the previous UTC day, so with the timer at 04:30 on a UTC+5 host `"sun"` prunes in the local Monday's run |

`[replication]`, optional, Litestream's settings for every replicated database (section 16):

| Key | Type | Default | Rule |
|---|---|---|---|
| `enabled` | bool | `false` | `true` hands the replicated databases of section 16 to Litestream; `false` replicates nothing and the run backs up every database through the spool |
| `sync_interval` | string | `"1m"` | a whole number above 0 followed by `s`, `m` or `h`, else `<key> must be a whole number above 0 of s, m or h, such as 1m`; Litestream's `sync-interval` |
| `snapshot_interval` | string | `"168h"` | the same rule; Litestream's `snapshot-interval` |
| `retention` | string | `"504h"` | the same rule; Litestream's `retention` |
| `lag_alert` | string | `"20m"` | the same rule; the lag of a replica above which `replica-watch` counts a check as bad |
| `dir` | path | `~/.local/share/paseka-backup/replica` | the `file` replicas' directory without an R2 target; not under a backed-up `dir` state while a database is replicated; no `$`, else `dir must not hold $: Litestream expands $ in its config` |

`[budget]` (ADR-0176, 2026-12-07), optional, what a night may cost before the owner is warned; an
absent key is no limit:

| Key | Type | Default | Rule |
|---|---|---|---|
| `max_added_packed` | integer | none | at least 1: MiB one `restic backup` of the run may add, its `data_added_packed` (`data_added` with restic 0.16); while set, `restic backup` gets `--verbose=2` |
| `max_files_new` | integer | none | at least 1: the `files_new` of one `restic backup` |
| `max_duration` | string | none | the duration rule of `[replication]`, else `max_duration must be a whole number above 0 of s, m or h, such as 30m`: the run from its start to the end of its last repository |

While a limit is set, the run reads `inbox.root` and `inbox.socket` of `paseka.toml`, where a
night over budget is reported (section 6).

A `password_file`, the age key beside it (section 16), `spool`, replication `dir` while a database
is replicated, or a local repository under a backed-up `dir` state is refused at its line of
`backup.toml` (the age key at the line of `password_file`) with `<key> <path> lies under the dir
state <dir> of <manifest> line <n>`. A default, which no line gives, is refused at the line of that
`dir` state with `the default <key> <path> lies under the dir state <dir>`, `<key>` being
`password_file`, `age key`, `spool`, `replication dir` or `repository <name>`.

#### 4.3 Manifests

A manifest under `backup.d` holds only `[[state]]` and `[[pre]]`; another table is refused with
`unknown table [<name>]; a manifest holds [[state]] and [[pre]]`. A preparation command lives in
the manifest of the module whose state it prepares.

`[[state]]`, keys of every kind:

| Key | Type | Default | Rule |
|---|---|---|---|
| `module` | string | required | `[a-z][a-z0-9-]{0,31}`; `paseka` and `qb` belong to the built-in manifest and are refused under `backup.d` while `core = true` |
| `path` | path | required | absolute or `~/...` (`~` is `$HOME`), no newline or NUL, normalised; for `command` it is the state's label. A `dir` of `/` or of a path holding the home is refused. The same path twice across all manifests is refused naming both files |
| `kind` | string | required | `dir`, `file`, `sqlite` or `command`; else `kind must be one of dir, file, sqlite, command` |
| `optional` | bool | `false` | `false`: a missing path is a failure of the run, the rest is still backed up; `true`: one line and the state is skipped |

Keys of one kind; a key of another kind, or any other key, is refused with `unknown keys for
kind=<kind>: <keys>; the keys are <the keys of that kind>`:

| Kind | Key | Type | Default | Rule |
|---|---|---|---|---|
| `dir` | `exclude` | array of strings | `[]` | restic patterns relative to `path` (`*` and `?` within a name, `**` across names, a match of a directory excludes its tree); no leading `/`, no `..` component |
| `dir` | `follow` | bool | `false` | a symbolic link at `path` itself is resolved, as `cp -L` does for the root only; without it a link there is "not a directory" |
| `dir` | `scan_sqlite` | bool | `false` | every regular file under the tree that starts with `SQLite format 3\0` and is not excluded is copied as a `sqlite` state with `check = "auto"` (section 7); off by default because reading a header of every file costs more than the walk on a tree of thousands of files |
| `sqlite` | `copy` | string | `"pages"` | `pages` or `rows`; else `copy must be one of pages, rows`. `pages` copies the database file (section 7.1), `rows` writes its schema and rows as SQL text (section 7.5) |
| `sqlite` | `check` | string | `"auto"` | only with `copy = "pages"`, else `check is for copy = "pages"; restore checks the database it builds from a rows copy`; `auto`, `integrity`, `quick` or `none`; `auto` is `integrity_check` up to 1 GiB of copy, `quick_check` up to 2 GiB and the light check above; `integrity_check` and `quick_check` stop at 1800 s; `none` checks nothing (section 7.1) |
| `sqlite` | `name` | string | basename of `path` | a plain file name: no `/`, not starting with `.` |
| `sqlite` | `replicate` | bool | `false` | `true`: Litestream replicates the database instead of the spool (section 16); neither its path nor its name holds `$`, else `a replicated database's path and name must not hold $: Litestream expands $ in its config` |
| `command` | `argv` | array of strings | required | non-empty; run without a shell, its stdout is the state |
| `command` | `name` | string | required | a plain file name |
| `command` | `max_mb` | integer | required | at least 1; a longer output fails the state |
| `command` | `requires` | path | none | the command is skipped with one line while this path does not exist |
| `command` | `timeout_s` | integer | 1800 | at least 1 |

The spool name of a `sqlite` or `command` state is `<module>/<name>`, and `<module>/<name>.sql`
for `copy = "rows"`; one name twice is refused with `duplicate spool name <module>/<name>`.

`[[pre]]`:

| Key | Type | Default | Rule |
|---|---|---|---|
| `argv` | array of strings | required | non-empty, no shell |
| `timeout_s` | integer | 600 | at least 1 |
| `fatal` | bool | `false` | `true`: its failure is a failure of the run; either way the run goes on with the data as it is |

No placeholder is expanded in an `argv`; a manifest on the host names its programs.

#### 4.4 The core's manifest

Built into the binary, shown by `plan`, every state `optional = true` and `scan_sqlite = true`:
module `paseka` with the `dir` states `$XDG_STATE_HOME/paseka`, `$XDG_CONFIG_HOME/paseka` and
`~/.local/share/paseka`; module `qb` with the `dir` state `~/.config/qb` and one `dir` state for
the directory of each file its `gateway.toml` names under the keys of ADR-0115 section 4
(`qbd_bearer_file`, `spend_file`, `audit_file`, `credentials`, `file`, `token_file`,
`grace_file`), each read as one quoted absolute path, any other value refused naming the line. A
directory that holds another state's directory is kept and the inner one dropped. These are the
covered paths of ADR-0115 section 4, with its list of what is not covered ("From ADR-0115" below).

The hive (2026-12-07): module `hive` (ADR-0158) from the root keys of
`$XDG_CONFIG_HOME/paseka/hive.toml`, none without that file, every state optional. `db` is a
`sqlite` state with `copy = "rows"` (section 7.5) named by its basename: the cards' journal writes
it all day, and a pages copy changed most of its restic chunks every night. `workspaces`,
`results_dir`, `steward_dir` and the directory of `rotation_log` are `dir` states without
`scan_sqlite`; `workspaces` excludes `**/target`, `**/node_modules`, `**/venv`, `**/.venv` and
`**/__pycache__` (the build output the hive's rotation removes too; `.git` stays, as a card's work
may not be pushed). `inbox` and the hive's texts are under `$XDG_CONFIG_HOME/paseka`, already held.
- `hive.toml` is wider TOML than section 4.1, so it is read as `gateway.toml` is: the lines before
  the first table header, outside multi-line strings, the first line of each key; a value is one
  absolute path in double quotes without `\` or in single quotes, then nothing or a comment.
- Unlike `gateway.toml`, a bad value, or a directory that holds the home, the spool, the password
  file, the age key or a local repository, is not refused: its state is left out with the failure
  line `paseka-backup: plan: <hive.toml> line <n>: <reason>` of `plan` and of a run, which backs up
  the rest, so a file the backup does not own cannot stop every backup.
- A hive directory at one of the manifest's own directories gives that state its excludes; one
  inside another hive directory gives it its excludes under its path; one inside or around a
  directory of `paseka` or `qb` stays a state of its own (restic takes nested paths once). A
  `scan_sqlite` walk does not enter a hive directory unless a scanned tree lies inside it, so card
  workspaces' databases are not copied. A manifest under `backup.d` naming the path or spool name
  of a hive state keeps it, and the core's manifest leaves it out.

### 5. Example

`$XDG_CONFIG_HOME/paseka/backup.toml`:

```toml
[backup]
host = "example-host"
[[repository]]
name = "offsite"
url = "sftp:backup@backup.example.org:/srv/example/restic"
ssh_key = "~/.ssh/backup_example"
[[repository]]
name = "bucket"
url = "rclone:example-remote:example-bucket/restic"
copy_from = "offsite"
[retention]
keep_daily = 7
keep_weekly = 4
keep_monthly = 6
keep_tags = ["final-2026"]
prune_weekday = "sun"
```

`$XDG_CONFIG_HOME/paseka/backup.d/example.toml`:

```toml
[[pre]]
argv = ["/srv/example/bin/dump-database"]
timeout_s = 900
fatal = true

[[state]]
module = "example"
path = "/srv/example/notes"
kind = "dir"
exclude = [
  "*.lock",
  # Rebuilt from the notes.
  "index",
  "**/__pycache__",
]

[[state]]
module = "example"
path = "/srv/example/app.db"
kind = "sqlite"
check = "quick"

[[state]]
module = "example"
path = "/srv/example/settings.json"
kind = "file"
optional = true

[[state]]
module = "example"
path = "/srv/example/vault"
kind = "command"
requires = "/srv/example/vault"
argv = ["/usr/local/lib/paseka/paseka-priv", "run", "example-vault-export"]
name = "vault.tar.age"
max_mb = 64
```

The last state's root command is a command of the host's `paseka-priv` policy (ADR-0073), written
by the owner as root into `/etc/paseka/priv.toml`, whose stdout goes to the caller (section 12.1):
`[[command]]` with `id = "example-vault-export"`, `argv = ["/srv/example/bin/vault-export"]`,
`timeout_s = 1800` and `stdout = "caller"`.

A key `excludes` in the first state gives `paseka-backup: config: <CONFIG>/paseka/backup.d/example.toml
line 10: unknown keys for kind=dir: excludes; the keys are module, path, kind, optional, exclude,
follow, scan_sqlite`.

### 6. A run

`paseka-backup backup`, in this order:

1. Read and check `backup.toml` and every manifest; any error stops the run before anything else.
2. Make the spool a directory of the account's own, mode 0700, not a symbolic link, and take a
   non-blocking `flock` on `<spool>/.lock`; held by another run, exit 1 with one line.
3. Find restic on `PATH` with `$HOME/.local/bin` first, 0.16.0 or newer (`--retry-lock`, `backup
   --group-by`); the password file must be readable, or section 8's first use applies. Each failure
   is one line before any restic call.
4. Run every `[[pre]]` with its timeout, stdin `/dev/null`, its output into the run's; a non-zero
   exit, timeout, exec error or unreadable output is a warning line, a failure when `fatal`.
5. Plan from metadata: each `dir`, `file` and `sqlite` state present, skipped (optional) or
   missing (a failure); each `command` due or skipped by `requires`; the excludes: each state's
   patterns prefixed with its resolved path, and each database's path with `-wal`, `-shm` and
   `-journal`, escaped for restic. `scan_sqlite` trees are walked here; an unreadable file or
   directory is a failure (7.3) and the walk goes on. A replicated database (section 16) is neither
   copied nor found by a walk; its path with `-wal`, `-shm` and `-journal` and its shadow directory
   `.<name>-litestream` are excluded; other databases of its directory are copied as before.
6. Decide which databases need a new copy (7.2) and check the spool's free space (7.4).
7. Copy the databases (7.1, 7.3), then run the command states: stdout streamed into a temporary
   spool file, mode 0600, killed at `timeout_s`; kept only with exit 0, a non-empty output and at
   most `max_mb` MiB, then fsynced and renamed over the previous output. A failed state keeps its
   previous output, which still goes to restic, and is a failure of the run.
8. Delete spool files and fingerprints that no state of this run names (one line with their
   count), except the copies found earlier where step 5 cannot read (7.3); an unreadable spool entry
   is a failure. Write `<spool>/manifest.json` (each spool file's source path, kind and module,
   those copies included; rewritten only when it changes).
9. Write the paths (present `dir` and `file` states at their resolved paths, every spool copy and
   output, `manifest.json`) to `<spool>/.files-from` and the excludes to `<spool>/.excludes`
   (`--exclude-file`: found databases make their count unbounded); neither is in the list.
10. For each repository in order (section 8): a `restic copy` of the new snapshot when it names
    `copy_from` and that repository got one this run, else
    `restic backup --json --files-from-verbatim <spool>/.files-from --exclude-file <spool>/.excludes
    --tag nightly --host <host> --group-by host,tags --compression auto`, without
    `--one-file-system`. Exit 3 (some files unread) is a failure whose snapshot still counts for
    `copy` and retention; another exit is a failure and skips that repository's retention. Then
    `forget` and `check` (section 9); a failed `forget` skips `check`. Then (ADR-0176) `[budget]`:
    each limit over prints one `warning: budget over: ...` line and a C1 `backup_warning` event goes
    to the owner inbox, signed with `inbox.root/producer.key`; it keeps the run's exit code, and a
    warning the inbox does not take is a failure.
11. Remove the two lists and release the lock.

Every restic call that takes the repository's lock passes `--retry-lock 10m`. Each failure in
steps 4 to 10 is recorded and the run goes on; the run exits 1 when any was recorded.

### 7. SQLite snapshots

#### 7.1 Method

Each database is copied with SQLite's online backup API in one step of all pages
(`sqlite3_backup_step(-1)`, rusqlite's `Backup::step(-1)`) from a read-only connection with a 30 s
busy timeout into `.<name>.tmp-<pid>` beside the spool copy, both connections with `cache_size` of
4 MiB and `mmap_size = 0`. One step holds one read transaction, so the copy is one commit's state
while WAL writers go on (ADR-0115 section 5's objection is to the CLI's `.backup` in steps of 100
pages, which restart on another process's write). The copy is set to `journal_mode = DELETE` (one
file), checked, set to mode 0600, fsynced and renamed over the previous copy, its directory fsynced.
`auto` resolves by the copy's size: `integrity_check(20)` up to 1 GiB, `quick_check(20)` up to
2 GiB, above that the light check (the schema read through `sqlite_schema` and `page_count *
page_size` equal to the copy's size). The line `copied <path> -> <copy> (check <name>, <n> ms)`
names `integrity`, `quick`, `light` or `none`. `integrity_check` and `quick_check` read b-tree
pages in random order, so each stops at a wall-clock budget of 1800 s through
`sqlite3_interrupt`, failing the copy (`<pragma> of the copy stopped at its budget of 1800 s`). Any
failure removes the temporary file, leaves the previous copy (which still goes to restic) and
fails the run.

Before a copy, stale `.<name>.tmp-*` of any pid with their `-journal`, `-wal` and `-shm` are
removed (the spool's lock means no other run writes them), and a previous copy above 1 GiB with
its fingerprint entry, so the spool never holds two full copies of a large database. That is the
one exception to keeping the previous copy: a later failure leaves no copy of it in the spool or
this run's snapshot (earlier snapshots keep it).

`check = "none"` (2026-12-04) copies the same way and checks nothing, for a database whose check
cannot finish in a night under the background class: the owner's 5 GB archive took more than
4 hours of `quick_check` at the slice's 75 read IOPS. `restore` checks it (section 10). Only a
manifest's own `sqlite` state can ask for it; a database found by `scan_sqlite` keeps `auto`.

The backup API is chosen over `VACUUM INTO`: an IO-bound copy of pages without rebuilding every
b-tree, index and FTS5 shadow table of a store of several GiB, and an unchanged page layout
between nights, so restic's chunks repeat. The copy keeps the source's free pages; that size is
accepted. The live database and its `-wal`, `-shm` and `-journal` never go to restic. A database in
rollback journal mode holds off its writers for the copy; paseka's stores use WAL (ADR-0108).

#### 7.2 Reuse by fingerprint

A source's fingerprint is inode, size and modification time in nanoseconds of the resolved
database file, the same of its `-wal` when not empty (a reader leaves an empty one), and the
state's `check` (`rows` for a rows copy). `<spool>/.fingerprints.json`, outside every spool module
directory and never in the list, holds per spool name the fingerprint the copy was taken from and
the copy's own inode, size and modification time. When both match, the copy is not made or
checked again and goes to restic as it is, with one line `reused`. A write during a copy changes
the fingerprint taken before it, so the next run copies again. A missing or changed copy, or an
unreadable fingerprint entry, means a new copy.

#### 7.3 Databases found and databases gone

A database found under a `scan_sqlite` tree has the spool name
`<module>/.found/<its absolute path without the leading />`, which no declared name can take. A
found or optional database gone when its copy opens it is skipped with `skipped <path>: it no
longer exists`, its old copy deleted in step 8; any other copy error fails the run. A required
`sqlite` state gone at copy time is a missing state.

A file or directory under a `scan_sqlite` tree the walk cannot read is the failure
`paseka-backup: plan: <path> cannot be read: <reason>` of `plan` and of a run, which goes on. The
copies found earlier at or under that path keep their spool files and fingerprint entries, stay
in `manifest.json` and go to restic: an unreadable subtree never removes its copies.

#### 7.4 Free space

Before the first copy, the spool's file system must have free blocks for this run's copies: over
the databases to copy, the size of the database and its `-wal`, twice that for a rows copy (its
text holds each blob in hex), plus `max_mb` MiB of each due command state; the files removed before
the copies (7.1) count as free. With fewer, the run stops before any copy and restic call with
`paseka-backup: spool: <spool> has <free> MiB free, the copies of this run need up to <need> MiB`,
exit 1, rather than leave a half-written copy.

#### 7.5 Rows copy

`copy = "rows"` (2026-12-07) writes the database as SQL text into `.<name>.sql.tmp-<pid>` beside
its spool copy `<name>.sql`, from a read-only connection with a 30 s busy timeout in one read
transaction, then fsyncs it, renames it over the previous copy and fsyncs the directory; the line
is `copied <path> -> <copy> (rows, <n> ms)`. Why: a store written all day moves its index and
interior b-tree pages through the whole file, so restic's content-defined chunks of about 1 MiB of
a pages copy change nearly everywhere; over 15 hours of the owner's hive a pages copy stored
37.2 MiB of new packed data and its `integrity_check` took 25 minutes. The text writes each
table's rows in b-tree order, one statement per line, so a row written once keeps its bytes:
6.5 MiB over the same 15 hours, without a check.

The text is a script that `sqlite3 new.db < copy` also runs:

- the line `-- paseka-backup rows 1`, whose number changes with the format;
- `PRAGMA foreign_keys=OFF;`, `page_size` and `auto_vacuum`, then `BEGIN TRANSACTION;`;
- each table of `sqlite_schema` in `rowid` order, except `sqlite_sequence` and the statistics
  tables: its `CREATE TABLE`, then its rows read `NOT INDEXED`, one `INSERT` each; a rowid table
  without an `INTEGER PRIMARY KEY` keeps each rowid under the first of `rowid`, `_rowid_` and
  `oid` no column takes (as the shell's `--preserve-rowids`); generated columns are left to SQLite;
- `sqlite_sequence`'s rows, then the indexes, views and triggers in `rowid` order, so indexes are
  built once and triggers do not fire on the rows;
- `user_version`, `application_id` and `COMMIT;`.

Values keep their storage class and bits: an INTEGER in decimal; a REAL as Rust's shortest text
that reads back to the same bits (always with a `.` or an exponent), infinities as `9.0e999`
(SQLite stores no NaN); TEXT in single quotes with each line break as `'||char(10)||'`, TEXT that
is not UTF-8 or holds NUL as `CAST(X'..' AS TEXT)`; a BLOB as `X'..'`. A schema statement that
spans lines follows the line `-- next statement bytes <n>`, so the rebuild reads it without parsing
SQL. A database whose encoding is not UTF-8, or that holds a virtual table (its shadow tables would
not rebuild it), is refused at copy time naming the reason and `copy = "pages"`, keeps the previous
copy and fails the run. The journal mode is not written: the rebuilt database is in rollback mode.

A rows copy gets no check at copy time: corrupt table pages fail the read, and restore rebuilds
the indexes and runs `integrity_check` (section 10). Reuse (7.2), gone databases (7.3) and the
removal of a previous copy above 1 GiB (7.1) apply as to a pages copy. A database found by
`scan_sqlite` is always copied as pages.

### 8. Repositories

- One password file, `password_file`, for every repository and both ends of `copy`
  (`--from-password-file`); `paseka-backup` never reads it, and it is never in an argv, an
  environment value or an output line. Each child gets `RESTIC_PASSWORD_FILE` and loses
  `RESTIC_PASSWORD`, `RESTIC_PASSWORD_COMMAND`, `RESTIC_REPOSITORY` and `RESTIC_REPOSITORY_FILE`;
  restic's cache is `$XDG_CACHE_HOME/paseka-backup/restic`.
- First use, as in ADR-0115: with the password file absent, every repository local and none
  holding a `config`, `backup` writes 32 random bytes in hex with mode 0600 and initialises them
  (one naming `copy_from` with `--copy-chunker-params` from its source). Otherwise a missing
  password file stops the run before any restic call. `backup` initialises a missing local
  repository; only `init` creates a remote one, so a wrong url makes no stray repository.
- `sftp:` gets `-o sftp.command=ssh <user@host or host> [-i <ssh_key> -o IdentitiesOnly=yes] -o
  BatchMode=yes -o ConnectTimeout=15 -o ServerAliveInterval=60 -o
  StrictHostKeyChecking=accept-new -s sftp`; with `copy`, the options of both ends (at most one
  sftp). `rclone:` uses rclone from `PATH` with its own default config file.
- With `copy_from` the disk is read once: the source gets a `backup`, the repository naming it
  `restic copy --from-repo <source url> --from-password-file <file> <snapshot id>` of the
  source's snapshot of this run. A failed copy, or a source without a new snapshot, gives a direct
  `backup` with one warning line, as does a failed init of a new local copy target with
  `--copy-chunker-params`, after which a plain `restic init` creates it. A failure of one
  repository never stops the next.

### 9. Retention and check

After a repository's snapshot: `restic forget --tag nightly --host <host> --group-by host,tags
--keep-daily <d> --keep-weekly <w> --keep-monthly <m>`, a `--keep-tag <t>` per `keep_tags`, and
`--prune` on `prune_weekday`; a snapshot marked by hand with `restic tag --add final-2026` stays
however old. Then `restic check`, and on `prune_weekday` `restic check --read-data-subset=<n>/28`
with `n` the ISO week number modulo 28 plus 1, so 28 weeks read every pack once (weekday and week
of the run's start in UTC). A failed `forget` skips both checks; a failed plain `check` skips the
data check, so that week's part is next read 28 weeks later.

Before `forget` (2026-12-14), `restic unlock` without `--remove-all` removes stale locks only (of a
process of this host that no longer runs, or not refreshed within restic's stale timeout): a restic
killed by a signal leaves its lock, and an exclusive one would make `forget` wait out its
`--retry-lock` and fail. A failed `unlock` is one line `warning: unlock <repo>: <reason>; the run
goes on` and fails nothing.

Amended 2026-12-24 (issue #920): the `unlock` runs before the repository's `copy` or `backup`,
after its init, instead of before `forget`. restic takes no lock over a stale exclusive one, so
such a lock, of a killed `prune` say, failed the `backup` or `copy` and, with it, the retention
that removed it, every night again. A child stopped at its timeout or a read error gets SIGINT,
on which restic 0.16 and later removes its lock (it handles SIGTERM only since 0.17), and its
process group SIGKILL 10 s later.

### 10. Restore

- `restore REPO TARGET [SNAPSHOT]` (default `latest` of the host and tag) restores into an absent
  or empty TARGET with `restic restore --verify`, moves each database copy of the snapshot's
  `manifest.json` to its source path under TARGET (only entries "From ADR-0124" allows), checks
  each with `PRAGMA integrity_check` and leaves command outputs at their spool path. Moving files
  into the live paths is the runbook's (`docs/runbooks/backup-restore.md`), with the units stopped.
- A rows copy (2026-12-07) is `"copy": "rows"` in `manifest.json` (no `copy` is pages). `restore`
  runs its text statement by statement into `.<name>.tmp-<pid>` beside the source path under
  TARGET, checks it with `PRAGMA integrity_check`, renames it to the source path and removes the
  text (`rebuilt <copy> -> <path>: integrity_check ok`). A text that is not a rows copy, ends before
  its `COMMIT` or holds a statement SQLite refuses is a failure naming its line; the text stays and
  no database is put in place. Another `copy` value is the failure `its copy <value> is unknown`.
- That `integrity_check` (2026-12-17) stops at the copies' budget of 1800 s (7.1); a moved
  database then stays at its path, a rebuilt one is not put in place.
- `restore-test REPO PATH DEST`: PATH an absolute file path inside the snapshot, DEST absent or
  empty. It restores PATH alone from the latest snapshot of the host and tag, prints the sha256 and
  compares it with the live PATH: equal is `restore-test: ok`, exit 0; different is exit 1 naming
  both files and the snapshot. A live file missing or modified after the snapshot's time (restic's
  time with nanoseconds, in UTC) skips the comparison with one line, exit 0. An unknown REPO, a
  relative PATH, a non-empty DEST or a failed restore exit 1 with one line. PATH goes to
  `--include` with each `*`, `?`, `[` and `\` escaped by `\`, which restic's filter
  (`filepath.Match` per path component) reads literally, so it matches PATH alone.
- With restic 0.17.0 or newer (2026-12-04), `restore` and `restore-test` pass `--exclude-xattr
  system.posix_acl_access --exclude-xattr system.posix_acl_default`: an ACL names users of the
  snapshot's host, and restic 0.18.1 failed the owner's restore with `xattr.LSet` on the home's
  ACL after restoring every file. Ownership and mode are restored; ACLs are the host's.
- `snapshots`, `restore`, `restore-test` (and its snapshot listing) and `init`'s probe `restic cat
  config` take a non-exclusive lock with `--retry-lock 10m`, so they wait out the weekly prune.

### 11. Output and failures

Progress goes to stdout, one line per step: each `pre`, `copied`, `reused`, `skipped`, command
output and phase with its duration; per repository the summary fields of restic's JSON
(`files_new`, `files_changed`, `files_unmodified`, `dirs_new`, `dirs_changed`, `data_added`,
`data_added_packed`, `total_files_processed`, `total_bytes_processed`, `total_duration`,
`snapshot_id`), up to 20 of restic's error messages and its last 20 non-JSON lines; a final line
with the run's duration, the count of failures, its own read and write bytes from `/proc/self/io`,
its children's block IO and its own `VmHWM`. Each failure is one stderr line
`paseka-backup: <step>: <reason>` (ADR-0115 section 9); usage exits 2. Under the unit all of it is
the journal; there is no log file. No failure is silent; besides those of sections 4 to 10:

- A failed write to stdout is `paseka-backup: output: stdout cannot be written: <reason>`; nothing
  more goes to stdout, and the command exits 1 when it ends (`backup` runs its remaining steps).
- Every child runs in its own process group. At its timeout the group is killed and the reading of
  its pipes stops, also while a process that left the group (`setsid`) holds one; the state or
  `[[pre]]` fails with `timed out after <n> s`. A read error on a child's pipe kills and reaps its
  group and is a failure (`restic output cannot be read` or `its output cannot be read`).
- A spool entry the stale removal cannot read is `paseka-backup: stale: <path> cannot be read:
  <reason>`.
- A night over `[budget]` (ADR-0176) prints `warning: budget over: <limit> <value> <unit> above
  <budget> <unit> (<repository>); most added: <path> <n> MiB, ...` per limit and `budget warning
  sent to the owner inbox as <id>`; one that cannot be published is
  `paseka-backup: budget: the warning cannot reach the owner inbox: <reason>`.

### 12. Unit and sandbox

`paseka-backup.service` keeps ADR-0115's oneshot in `background.slice`, `ExecStartPre=` of the
default repository's directory, `ExecStart=%h/.local/bin/paseka-backup backup`, the XDG
environment and the timer, with:

- `Nice=19`, `IOSchedulingClass=idle`, `CPUSchedulingPolicy=batch`, `MemoryHigh=2G`,
  `MemoryMax=3G`, `TasksMax=128`, `TimeoutStartSec=8h` (restic's index for a remote repository and
  a first upload need more than a local one).
- `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK`: sftp and rclone need the network,
  the resolver's address check uses netlink. The user manager has no `network-online.target`; a
  run before the network is up fails that night's remote repositories.
- `ProtectSystem=strict` and `ProtectHome=read-only`: module paths are readable as far as the
  account may. Writable: `%h/.local/share/paseka-backup` (default repository and key),
  `-%S/paseka` (a read-only connection to a WAL database writes its `-shm`) and
  `CacheDirectory=paseka-backup` (spool, fingerprints, lock, restic's cache). A database, local
  repository, spool or rclone config directory (an OAuth refresh rewrites the config) elsewhere
  needs its directory in `paseka-backup.service.d/20-paths.conf`, whose `ReadWritePaths=-<dir>`
  lines `plan` prints ("From ADR-0122" below); a copy failing on a read-only file system names the
  drop-in. `~/.ssh` stays read-only: `init`, run by hand, records an sftp host's key in
  `known_hosts` first.
- `NoNewPrivileges=yes` stays, and in a user unit every namespace option implies `PrivateUsers=`,
  where no set-uid program gains root (ADR-0117): `sudo` cannot work here. A command state that
  needs root runs `paseka-priv run <id>` against a policy command with `stdout = "caller"`
  (section 12.1), any size up to `max_mb`. Not chosen: dropping the sandbox for `sudo`, as ADR-0117
  does for the engine; `NoNewPrivileges` is also implied by the system-call filter,
  `RestrictAddressFamilies=`, `RestrictNamespaces=`, `MemoryDenyWriteExecute=` and the other
  seccomp options on both host states, which a unit that reads every module's secrets and talks to
  remote hosts keeps, while its root output is a short list the owner's policy names one by one.
- The socket `/run/paseka-priv/priv.sock`, bound by `paseka-priv.service` in its own mount
  namespace, on both host states of ADR-0069; this unit's sandbox alone decides whether its client
  reaches it. Case (a), unprivileged user namespaces unrestricted: the unit runs in its own user and
  mount namespace, sees the host's `/run` read-only and connects by path (`connect()` on a
  read-only mount is not refused, ADR-0073 section 9). Case (b),
  `kernel.apparmor_restrict_unprivileged_userns=1`: the AppArmor profile `unprivileged_userns` of
  its user namespace refuses `connect` to a socket bound in another mount namespace (ADR-0069
  section 2), so the unit takes `deploy/systemd/system/client-no-userns.conf` as
  `paseka-backup.service.d/90-system-engine.conf`, which clears `ProtectSystem`, `ProtectHome`,
  `PrivateTmp` and `ReadWritePaths` (inert on that host anyway). `deploy/bootstrap.sh` installs it
  with `paseka-backup` in `client_units` when the engine is the system unit (ADR-0069 section 2,
  ADR-0114 profile `system`); `docs/runbooks/backup-restore.md` gives the `install` line for a host
  set up by hand. The unit has no namespace option beyond those four, so with the drop-in it runs
  without a user namespace and connects, its seccomp options and `NoNewPrivileges` still on.

#### 12.1 Root output through `paseka-priv`

ADR-0073's policy command gets the key `stdout`: `"capture"` (the default, ADR-0073 as it is) or
`"caller"`, anything else refused at load with `stdout must be "capture" or "caller"`.

- `paseka-priv run <id> [<arg>]` sends its own stdout with the unchanged request line as one
  `SCM_RIGHTS` file descriptor (`rustix`'s `net` feature, already in the workspace declaration).
- For `"caller"` the daemon requires a pipe or a regular file open for writing and gives it to the
  child as stdout; it never reads or holds the output, so `paseka-priv serve` keeps its memory
  budget for any size. A missing descriptor or one of another kind refuses the call with
  `bad_stdout` before the command runs. For `"capture"` a passed descriptor is closed.
- `max_output_bytes` of a `"caller"` command caps its stderr only; the reply header carries
  `"stdout_bytes":0` and the audit line `"stdout":"caller"`; exit, signal, timeout and audit stay
  as ADR-0073 says.
- The size limit is the caller's: `paseka-backup` closes the pipe past `max_mb`, which ends the root
  child with `EPIPE` or `SIGPIPE` as under `| head -c`; the state fails and keeps its previous
  output (section 6 step 7). At the state's `timeout_s` `paseka-backup` ends the client; a
  `"caller"` command whose client went away runs until the policy's `timeout_s` (at most 3600 s),
  which bounds it; step 11 may end it when its client hangs up.
- The descriptor is one the caller already holds open for writing, so the root child writes
  nowhere the caller could not. `SO_PEERCRED` gives the daemon the account's own uid, from outside
  the unit's user namespace, so `allowed_uids` names that uid; `AF_UNIX` is among the unit's
  address families.

### 13. Budgets

| Binary | Static size | Peak RSS | IO |
|---|---|---|---|
| `paseka-backup` | at most 2 MiB (`ci/budgets.sh`, `PASEKA_BACKUP_MAX_BINARY_BYTES`) | its own `VmHWM` at most 14 MiB in a run that copies a 64 MiB WAL database, restic's processes not counted (its final line, checked by `ci/backup_run.py`) | a run whose databases are unchanged writes no byte to their spool copies (same inode and modification time) |

It is a oneshot: no wake-up or cold-start row. `paseka-priv serve`'s `VmHWM` after a 64 MiB
`"caller"` call stays within its own budget (`ci/priv_run.py`, job `budgets`).

### 14. Tools

restic stays the Ubuntu 24.04 package `restic` (ADR-0115 section 2), 0.16.0 or newer required at
run time; it brings its security fixes with the host's updates. `paseka-backup` links SQLite and
needs no `sqlite3` package; an installer may still install it for the runbook's manual inspection.
ssh comes with the host; rclone is the owner's, only for `rclone:` repositories. Litestream is
v0.3.14 or a later 0.3 (section 16), found as restic is; `paseka-backup` writes its config and runs
it, and `deploy/bootstrap.sh` installs it (section 16).

### 15. What changes in ADR-0115

ADR-0115 is retired ("From ADR-0115" below keeps what holds); its sections 2 to 10 are now
sections 14, 1 and 3, 4.4, 7, 9, 12, 10, 6 and `ci/backup_run.py`. `bootstrap.record` no longer
names `paseka-backup` beside the unit files: the install record does, and `--uninstall` removes it
with the other binaries. Snapshots made by ADR-0115's script carry no tag: forget never selects
them, and the runbook names `restic forget <id>` for them.

### 16. Continuous replication with Litestream

Live WAL databases that change every day are replicated by Litestream instead of the spool:
restic re-chunks a whole-file copy each night (a 5 GB archive stored about nine times its real
daily change), Litestream ships only the WAL frames written since its last sync.

- Version: Litestream v0.3.14 or a later 0.3, whose replicas are age encrypted on the client
  (`identities`, `recipients`); the 0.5 line (LTX) has no age, and a replica in R2 must not be
  readable by whoever holds the bucket's keys.
- Opt-in: `[replication] enabled` is `false` by default; then nothing is replicated, `replicate`
  is checked but ignored, `paseka.toml` is read only for the stash, every database goes through the
  spool to restic, and `plan`, `litestream-config`, `replica-watch` and `replica-check` print one
  line saying replication is off and how to turn it on, exit 0 (`replicate` and `replica-restore`
  refuse with it, and with `no database is replicated` without a database). A host turns it on
  once Litestream runs there, so no database is left without a backup in between.
- Which databases: with `core = true`, `memory.archive`, `engine.journal` and `garden.store` of
  `paseka.toml` when set, each an absolute path without `$` (else a config line naming the
  `paseka.toml` line), named by its key in module `paseka`; then each manifest `sqlite` state with
  `replicate = true`, named `<module>/<name>`. One database twice is refused at the second. A
  `paseka.toml` that exists and cannot be decoded is its config line; with replication off it fails
  only the repository `r2` (ADR-0163). Litestream replicates only WAL databases; rollback-journal
  ones stay in the spool, and `replicate` refuses a database whose header is not WAL (bytes 18 and
  19 equal to 2) before Litestream starts (an absent or empty file passes: Litestream waits).
- Replica: with `CLOUDFLARE_R2_BACKUP` in the stash (ADR-0163), an `s3` replica in its bucket at
  `litestream/<module>/<name>` with the entry's endpoint, `region: auto`, `force-path-style: true`;
  otherwise a `file` replica at `<dir>/<module>/<name>` of `[replication] dir`, which is then one
  of restic's paths when it exists, so the encrypted segments leave the host with every restic
  repository. `plan` prints each replica (`-> s3 <endpoint>/<bucket>/<path>` or `-> file <path>`)
  with its excludes, the three intervals and the replica dir.
- In the bucket, restic's repository is at the root and the replicas under `litestream/`. restic's
  layout ("Repository Format") is `config`, `data`, `index`, `keys`, `locks` and `snapshots`; its
  backends list and delete only under those prefixes, through which `init`, `check`, `forget` and
  `prune` work, so restic never reads, removes or reports `litestream/`.
- Secrets: the config holds no key, only `${LITESTREAM_ACCESS_KEY_ID}`,
  `${LITESTREAM_SECRET_ACCESS_KEY}`, `${LITESTREAM_AGE_IDENTITY}` and `${LITESTREAM_AGE_RECIPIENT}`,
  which Litestream 0.3 expands from its environment; every other value is a YAML double-quoted
  string, and a path or name holding `$` is refused (the expansion knows no escape). Every replica,
  `file` included, is age encrypted. An R2 target not set up is the config's first comment.
- Checkpoints: Litestream holds a read transaction to keep the WAL until shipped and checkpoints
  itself. Modules keep SQLite's autocheckpoint (PASSIVE, ADR-0108) and must not run
  `wal_checkpoint(TRUNCATE)` or `wal_checkpoint(RESTART)` on a replicated database, which would
  reset the WAL under Litestream and force a new generation, a full snapshot.
- Age key: `age-identity` beside `password_file`, mode 0600 in a 0700 directory, one X25519
  identity `AGE-SECRET-KEY-1...` as age writes it; `init` writes it from 32 bytes of `/dev/urandom`
  when absent, and the recipient `age1...` is computed at each run (RFC 7748 X25519 and BIP 173
  Bech32 in the crate), so a host needs no age package. Never printed or in an argv; a command that
  needs it while absent stops with
  `paseka-backup: age key: <file> does not exist; paseka-backup init writes it, run it first`.
- Running Litestream: found in `$HOME/.local/bin`, then on `PATH`; `litestream version` must print
  v0.3.14 or a later 0.3, else exit 1 with `paseka-backup: litestream: <program> is version <x.y.z>,
  not 0.3.14 or a later 0.3`. The config goes to a temporary `litestream.yml.tmp-<pid>` of mode 0600
  (concurrent commands never touch each other's), renamed to
  `$XDG_CACHE_HOME/paseka-backup/litestream.yml` and given as `-config`. Litestream's environment is
  the parent's without `PATH` and any `LITESTREAM_...`, plus `PATH` with `$HOME/.local/bin` first,
  `LITESTREAM_AGE_IDENTITY`, `LITESTREAM_AGE_RECIPIENT` and, with R2, `LITESTREAM_ACCESS_KEY_ID` and
  `LITESTREAM_SECRET_ACCESS_KEY`; no key is in an argv, the config or an output line. `replicate`
  runs `litestream replicate -config <file>` as its child and waits for it, exiting 0 when
  Litestream exits 0 and 1 otherwise. A stop of the unit signals every process of its control
  group: `replicate` ends by the SIGTERM, which systemd counts as a clean stop, while Litestream
  gets the same signal and ships its last WAL segments. Amended 2026-12-24 (issue #943): it
  replaced itself with Litestream before, and Litestream 0.3.14 exits 1 when its closing
  checkpoint is cancelled at a stop, which failed the unit on every planned stop.
- `replica-watch` runs once. A database's lag is the newer modification time of it and its `-wal`
  minus the latest `end` of `litestream generations` (0 when later; that output must be the header
  `name generation lag start end` and five columns per generation with RFC 3339 times). A check is
  bad when a lag exceeds `lag_alert`, a replica has no generation, `paseka-backup-replicate.service`
  is not `active` or its `NRestarts` (`ActiveState` and `NRestarts` of `systemctl --user show`) is
  above the previous run's; a lower one (a start by hand) is the new base. The first bad check
  prints its causes, exit 0; the second in a row starts an episode, one stderr line `paseka-backup:
  replica-watch: <cause>` per cause and exit 1, which `OnFailure=` turns into the one notice; later
  bad checks print that the episode goes on, exit 0; a good check prints one line, after an episode
  that it ended. The bad count and `NRestarts` are
  `$XDG_CACHE_HOME/paseka-backup/replica-watch.state` (`bad <n>`, `nrestarts <n>`), written through
  a temporary file and a rename. A watch that cannot run (Litestream missing or of another version,
  an unreadable `generations` output or state file, `systemctl` failing) exits 1 with one line,
  which alerts too, and leaves the state as it was.
- `replica-check` runs once. It takes the spool's lock of section 6, waiting while the nightly run
  holds it, so the two heavy jobs never share background.slice's IO (a nightly run started meanwhile
  stops with its line of section 6). In a fresh `$XDG_CACHE_HOME/paseka-backup/replica-check` it
  restores each database's latest position (`litestream restore -config <file> -o <dir>/<n>.sqlite3
  DB`), checks it as 7.1 does (`check = "auto"`, the same budget) and removes it, one line each. A
  database larger than that directory's free space is refused and not restored; one not yet created
  passes. Any failure exits 1, which alerts.
- `replica-restore DB OUTPUT [TIME]`: DB one of the replicated paths, OUTPUT absent, TIME RFC 3339,
  else refused. It runs `litestream restore -config <file> -o OUTPUT [-timestamp TIME] DB`, then
  `PRAGMA integrity_check` and `PRAGMA wal_checkpoint(TRUNCATE)` on one connection to OUTPUT, an
  error at its close a failure. A `-wal` that still holds frames is a failure; an empty one and the
  `-shm` are removed, so OUTPUT alone holds the database and can be moved into place. Litestream
  0.3 answers `no matching backups found` when no generation spans TIME; for a TIME at or after the
  latest `end` of `litestream generations` the latest position is the state at TIME and is
  restored with one line saying so; a TIME before that is Litestream's failure, exit 1.

The units, each in `background.slice` at `Nice=19` and `IOSchedulingClass=idle` with
`OnFailure=paseka-alert@%N.service`:

| Unit | Start | Limits | Sandbox and writable paths |
|---|---|---|---|
| `paseka-backup-replicate.service` | user unit, `[Install]` `WantedBy=default.target`, `Type=exec`, `ExecStart=%h/.local/bin/paseka-backup replicate`; `Restart=on-failure`, `RestartSec=5s`, `RestartMode=direct`, `StartLimitBurst=5` in `StartLimitIntervalSec=10min`: a restart within the limit passes no failed state; after the fifth start in the interval it stays failed and `OnFailure=` reports it once (ADR-0097 section 6) | `MemoryHigh=1G` (the page cache of a first snapshot of a large database), `TasksMax=64` | section 12's without `CPUSchedulingPolicy=` and `MemoryMax=`: its address families (R2), `ProtectSystem=strict`, `ProtectHome=read-only`; writable `%h/.local/share/paseka-backup` (the default `dir`), `-%S/paseka` (the core's databases, beside each of which Litestream writes its shadow directory `.<name>-litestream` and checkpoints the WAL), `CacheDirectory=paseka-backup` (`litestream.yml`); a replicated database or `file` replica directory elsewhere in `paseka-backup-replicate.service.d/20-paths.conf`, whose `ReadWritePaths=-<dir>` lines `plan` prints after the backup's, with the age key's line while `enabled` |
| `paseka-backup-replica-watch.service` | `Type=oneshot`, every 30 minutes by `paseka-backup-replica-watch.timer` (`OnCalendar=*:00/30`) | `MemoryHigh=256M`, `TimeoutStartSec=10min` | section 12's with `CPUSchedulingPolicy=batch`, without its writable paths: writes only `CacheDirectory=paseka-backup` (`litestream.yml`, the state); reaches the user manager over its Unix socket |
| `paseka-backup-replica-check.service` | `Type=oneshot`, weekly by `paseka-backup-replica-check.timer` (Wednesday 13:00, up to 30 minutes of random delay, `Persistent=true`, away from the nightly run) | `MemoryHigh=1G`, `TimeoutStartSec=12h` (a nightly run's 8 hours of waiting plus the restores and checks) | as the watch, writing only `CacheDirectory=paseka-backup` (`litestream.yml`, the spool's lock, the restored copies) and reading the databases and `file` replicas; a spool elsewhere in `paseka-backup-replica-check.service.d/20-paths.conf` |

Install: `deploy/install.sh` installs the units with the others. `deploy/bootstrap.sh` lists
`paseka-backup-replicate.service`, `paseka-backup-replica-watch.timer` and
`paseka-backup-replica-check.timer` in profile full and enables and starts them together only while
`[replication]` has `enabled = true`, the age key exists and the `litestream` the unit runs
(`$HOME/.local/bin/litestream`, else the first on the user manager's `PATH` of `systemctl --user
show-environment`) prints v0.3.14 or a later 0.3; otherwise one line per unit names what is
missing, and units it enabled earlier are disabled and stopped. While replication is enabled and
no `litestream` is there, it fetches the pinned release asset of `deploy/litestream.toml` (version,
asset and sha256, the one place CI reads too) on x86_64 only, refuses another sha256 before
installing anything, and installs `litestream` into `$HOME/.local/bin`, mode 0755, recorded in
`bootstrap.record`, so `--uninstall` removes it. A host turns replication on by setting the key and
rerunning the bootstrap in the same step (`docs/runbooks/backup-restore.md` part 9).

## Behaviour of the reference implementation

Every behaviour of `backup_restic.py` is carried into the sections above, except: `--config` (one
location, section 3); success as empty stdout and the log `restic-last-run.log` (section 11, no
log file, as there is no cron caller to keep quiet); `RCLONE_CONFIG` (rclone's own default is
`~/.config/rclone/rclone.conf`); a fixed list of four module names, `~` from passwd and a host
constant (4.2, 4.3); any restic url (narrowed, 4.2); the `{repo}` placeholder in argv (4.3); spool,
data and log directories from variables under the owner's home (4.2); excludes as arguments (6
step 9); `init`'s exit 10 (section 2); the wrapper under `ionice -c3 nice -n19` and a unit after
`network-online.target` (section 12); `sudo` in a command state (12.1).

## Implementation steps

Done in 15 steps, each merged with `main` green. Proof: the Rust test lane (CI jobs `test` and
`architecture`) against a fake `restic`, a POSIX sh script the test writes that records its argv
and environment; the real restic only in job `systemd-units` (`ci/backup_run.py`: a local and a
`copy_from` repository while a WAL database is written, the restore round trip, reuse, retention
keeping a `final-2026` snapshot, the `VmHWM` of section 13, a 20 MiB `"caller"` output from inside
the unit under `kernel.apparmor_restrict_unprivileged_userns=1` with the drop-in of section 12 and
refused without it, and under `=0` without it; the hive's rows copy storing a small fraction after
0.5 % more rows; a night over a 1 MiB budget naming the rows copy first, its MAC verified); jobs
`release` and `budgets` (`ci/priv_run.py`). The 55 reference tests (27 functions plus 28
parametrised cases of three of them) are carried over by meaning with synthetic fixtures, except
`test_profile_config_loads_with_expected_policy` and
`test_profile_config_covers_everything_backup_sh_takes`, which read the owner's manifest and older
script outside this repository; the card that switches the secretary's backup compares
`paseka-backup plan` with the reference's dry run on the host.

## Consequences

- One more crate, one library crate, one release binary of at most 2 MiB; no new external crate.
- `paseka-priv`'s module-internal wire carries a file descriptor beside its request line; the
  owner's policy decides which commands hand their stdout to the caller.
- The owner's secretary can drop its own backup unit once its manifest, without its repositories
  and the states the core's manifest now holds, lies under `backup.d` and `backup.toml` names its
  repositories with `host` set to its series' host: the same tag, host and grouping continue that
  series; only the spool paths in the snapshots change.
- `backup.env` stops a v0.1.0-alpha host's backup until the owner moves its values; without it
  such a host goes on into the same local repository, its earlier snapshots outside the retention.
- A repository on the same disk does not survive the host; sftp and rclone ones can, encrypted
  with restic's key only. ADR-0057 stays the plan for copies under the owner's keys.
- Every module path the account can read can be backed up; every directory holding a WAL database
  outside `%S/paseka` needs its drop-in line, which `plan` prints.

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0115: A nightly local restic backup of the account's paseka and qb state, by a user timer

The shell script of that record is gone; a host that still has its `backup.env` is refused with one
line naming it (section 3 above). What holds:
- Decision 1: a copy in a repository on the same host answers a deleted directory or a broken
  upgrade, not a lost host. Restic always encrypts its repository; its key is a generated password
  file beside it, so a local copy is only trivially keyed, as the owner's rule allows for data on
  the server. Whoever can read the account's files can read it.
- Decision 2: losing the password file loses the repository.
- Decision 4, the covered paths of qb, the keys of its `gateway.toml` whose files' directories are
  backed up: `credentials` of each login, `qbd_bearer_file`, `spend_file`, `audit_file`, `[usage]
  file`, `[batches] file`, `token_file` and `grace_file`, beside qb's config directory
  `~/.config/qb`. They have no default location. A path that does not exist is skipped with one
  line; a path that holds the home is refused.
- Not covered: the system `qbd` state under `/var/lib/qb` and its config under `/etc/qb`, which the
  account cannot read; the vendor CLI credentials a `qb agent` reads; the gateway's files when it
  runs as another account; anything outside the named paths, such as a hive root elsewhere.
- Decision 5: the writing units are not stopped for a backup. The owner's assistant would be down
  each night, and the hive's heads write outside the paseka units. Each copy of a database is the
  state of one commit, taken while its writers go on (section 7), and is one file in rollback
  journal mode.
- Decision 8: moving restored files into the live paths is the runbook's, with the units stopped
  and the replaced directories kept (`docs/runbooks/backup-restore.md`).

### From ADR-0122: the crate `paseka-backup` with its config decoder and `plan`

- Decision 3: `plan` prints one `ReadWritePaths=-<dir>` line per directory the unit of section 12
  cannot write by itself: the directory of each database, each local repository outside
  `$HOME/.local/share/paseka-backup`, the spool outside the unit's cache directory, and
  `$XDG_CONFIG_HOME/rclone` for an `rclone:` repository. An inner directory is dropped for the one
  that holds it.

### From ADR-0123: the spool and the database copies of `paseka-backup`

- Decision 3: a database under two nested `scan_sqlite` trees is found by the first tree in the
  order of the plan, under its module, and copied once.

### From ADR-0124: `snapshots`, `restore` and `restore-test` of `paseka-backup`

- Decision 3: `restore` moves only the entries of `manifest.json` whose spool name is relative and
  whose source is absolute, both without `.` or `..`, so a manifest cannot move a file out of the
  target; another entry is a failure line.
