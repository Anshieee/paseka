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

- ADR-0115 backs up one account's paseka and qb state into one local restic repository with the
  POSIX sh script `deploy/backup.sh`, installed as `paseka-backup`: every SQLite file under the
  covered paths copied with `VACUUM INTO` into a staging directory that is deleted after each run,
  `forget --group-by host --prune` on every run, values from `%E/paseka/backup.env`.
- A module outside this repository, the owner's secretary, runs its own restic backup
  (`backup_restic.py` with a manifest of `[[state]]` blocks, two repositories, a nightly unit).
  Its behaviours that ADR-0115 lacks: a snapshot of an unchanged database reused by fingerprint
  instead of copied and checked again each night; one read of the disk for two repositories by
  `restic copy`; repositories over sftp and rclone; declared states of four kinds with optional
  paths, excludes, size-limited command outputs and preparation commands; forget only by the
  nightly tag, so snapshots kept under another tag stay; a weekly prune with a sampled data
  check; a restore test by sha256. Its database copies and the copy of ADR-0115 both take one
  read transaction; neither may fail a whole night for a database that disappears between
  discovery and copy, which ADR-0115's script does.
- The pre-release `v0.1.0-alpha` ships ADR-0115's `deploy/backup.sh`: its producer of
  `backup.env` is the owner by hand (`docs/runbooks/backup-restore.md`) and `ci/backup_run.py`
  in CI; its consumer is that script, installed by `deploy/install.sh` as
  `~/.local/bin/paseka-backup`. No installer writes `backup.env`; every key has a default.
- AGENTS.md: all code is Rust; Python lives only in `hive-py/` and `ci/`; a new crate or
  dependency needs an ADR first; budgets are part of the contract; nothing personal in the
  repository. ADR-0057 plans a crate `crates/backup` with a `paseka-backup` binary for the
  encrypted external copy and rejects putting backup code into `paseka` or a daemon.

## Decision

### 1. Language and place

The backup is the Rust crate `crates/backup`, package `paseka-backup`, class 2 with
`contracts = []`, the crate ADR-0057 names, holding one binary `paseka-backup`. Its workspace
dependencies are `paseka-contracts` (the build identity of `--version`) and the library crate of
section 4.1; its other dependencies are workspace declarations already in `Cargo.lock`:
`rusqlite` with the `backup` feature (an empty feature of the same crate), `sha2`, `serde_json`
and `rustix` with `fs`. It is synchronous; restic, ssh and rclone are child processes.

- `deploy/backup.sh` cannot carry the schema: arrays of tables, restic's JSON stream, a
  fingerprint store, sha256, child timeouts and a free-space check have no sound form in POSIX sh,
  and `deploy/*.sh` are installers, not product code.
- Python is not allowed outside `hive-py/` and `ci/`.
- A subcommand of `paseka` would put SQLite's backup path and the restic driver into a binary held
  to 512 KiB, 40 syscalls and no file open at `--version`. A binary of `paseka-core` would compile
  the crypto crates of ADR-0057 into every build of that package.
- One more release file: `ci/release.sh` builds it static for musl with the other binaries,
  `deploy/install.sh` installs it with them into `~/.local/bin` and lists it in `--verify` and in
  its install record; `deploy/backup.sh` leaves the release and the repository. The command and
  the unit keep the name `paseka-backup`.

The commands of this record are `backup`, `plan`, `init`, `snapshots`, `restore`,
`restore-test`, `litestream-config`, `replicate` and `replica-restore`. ADR-0057's section 1 names `init` and `restore` for the encrypted copy; the card
that builds ADR-0057 names its commands apart from these in its own ADR.

### 2. Commands

| Command | What it does |
|---|---|
| `paseka-backup backup` | The nightly run of section 6. The unit's `ExecStart`. |
| `paseka-backup plan` | The plan of section 6 step 5 without running anything: every state with its kind, the path restic gets and its excludes, each optional state skipped and each required one missing, the preparation commands, the repositories, the retention and the `ReadWritePaths=` lines of section 12 the unit lacks. Reads metadata and, under `scan_sqlite`, the first 16 bytes of files; opens no database, runs no restic, writes nothing. Exit 1 when a required state is missing. |
| `paseka-backup init` | Writes the password file and the age key of section 16 when they are absent (section 8), then for each repository runs `restic cat config` and, unless it answers 0, `restic init`, with `--copy-chunker-params` from its `copy_from` repository. One line per repository. Run by hand, outside the unit, it also records an sftp host's key. |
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

- The config is `$XDG_CONFIG_HOME/paseka/backup.toml` (`%E/paseka/backup.toml`): where to back up
  to and how long to keep it. Absent, every key has its default and the one repository is the
  local repository of ADR-0115. It is not a C9 key: C9's subset has no arrays of tables.
- Module manifests say what to back up. The core's manifest is built into the binary (section
  4.4). A module outside this repository contributes one or more files
  `$XDG_CONFIG_HOME/paseka/backup.d/*.toml`, read in byte order of their names; a symbolic link to
  a file the module keeps elsewhere is read through. The owner's paths live only in those files on
  the host, never in this repository.
- `$XDG_CONFIG_HOME/paseka/backup.env` is refused, not read: while it exists every command exits
  1 with `paseka-backup: config: <file> is the format of ADR-0115; write its values into
  backup.toml (ADR-0118) and remove it`. Its one released producer is the owner's hand under a
  pre-release, its values are four paths and one retention, and a refusal shows the change on the
  first night instead of keeping a second reader of an old format.
- The manifest format is defined here and enforced by `paseka-backup` alone. It is not a contract
  under `contracts/`: those describe the wire between paseka's modules and `paseka.toml`, and the
  hand-written code of `paseka-contracts` is limited to the two decoders of C9.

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
`paseka-priv` uses it for its policy with the same results; a module cannot link another module,
and a second copy of the reader would drift.

Every error is one line `paseka-backup: config: <file> line <n>: <reason>`.

Amended 2026-11-30 by ADR-0136: the crate's second entry point `parse_lenient` reads every TOML
form, for the qb gateway config of `paseka doctor` only; these files are read with `parse` and keep
refusing floats.

#### 4.2 `backup.toml`

Top level: only the tables below. Another table is refused with `unknown table [<name>];
backup.toml holds [backup], [[repository]], [retention], [replication] and [budget]`; `[[state]]` or `[[pre]]` there with
`<name> belongs in a manifest under backup.d`. A key outside a table's list is refused with
`unknown keys in [<table>]: <keys>; the keys are <the table's keys>`, a value of another type with
`<key> must be <type>` (`a string`, `an integer`, `a bool`, `an array of strings`; a path is a
string), a missing required key with `<key> is required`.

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

Amended 2026-12-07 by ADR-0176: `[budget]`, optional, what a night may cost before the owner is
warned; a key that is absent is no limit:

| Key | Type | Default | Rule |
|---|---|---|---|
| `max_added_packed` | integer | none | at least 1: MiB one `restic backup` of the run may add, its `data_added_packed` (`data_added` with restic 0.16); while set, `restic backup` gets `--verbose=2` |
| `max_files_new` | integer | none | at least 1: the `files_new` of one `restic backup` |
| `max_duration` | string | none | the duration rule of `[replication]`, else `max_duration must be a whole number above 0 of s, m or h, such as 30m`: the run from its start to the end of its last repository |

While a limit is set, the run reads `inbox.root` and `inbox.socket` of `paseka.toml`, where a
night over budget is reported (section 6 step 11).

A `password_file`, the age key beside it (section 16), `spool`, replication `dir` while a database
is replicated or local repository under a backed-up `dir` state is refused at its line of
`backup.toml` (the age key at the line of `password_file`) with `<key> <path> lies under the dir state <dir> of
<manifest> line <n>`. A default value, which no line of `backup.toml` gives, is refused at the line
of that `dir` state with `the default <key> <path> lies under the dir state <dir>`, `<key>` being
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
directory that holds another state's directory is kept and the inner one dropped, as ADR-0115
does. These are the covered paths of ADR-0115 section 4, with its list of what is not covered.

Amended 2026-12-07: the hive. The core's manifest also holds module `hive`, the hive of
ADR-0158, from the root keys of `$XDG_CONFIG_HOME/paseka/hive.toml`; without that file it holds
none. `db` is a `sqlite` state with `copy = "rows"` (section 7.5) named by its basename; the
store is written all day by the cards' journal, and a pages copy of it changed most of its restic
chunks every night. `workspaces`, `results_dir` and `steward_dir` are `dir` states without
`scan_sqlite`, `workspaces` with the excludes `**/target`, `**/node_modules`, `**/venv`,
`**/.venv` and `**/__pycache__`: the build output the hive's rotation removes too, while `.git`
stays because a card's work may not be pushed. The directory of `rotation_log` is a `dir` state
without `scan_sqlite`. `inbox` and the texts the hive reads are under `$XDG_CONFIG_HOME/paseka`,
which the manifest already holds. Every hive state is optional.

`hive.toml` is the hive's file, wider TOML than section 4.1, so it is read as `gateway.toml` is:
the lines before the first table header, outside multi-line strings, the first line of each key.
A value is one absolute path in double quotes without `\` or in single quotes, followed by nothing
or a comment. Unlike `gateway.toml`, a value that is not, or a directory that holds the home, the
spool, the password file, the age key or a local repository, is not refused: its state is left
out with the failure line `paseka-backup: plan: <hive.toml> line <n>: <reason>` of `plan` and of
a run, which backs up the rest, so that a file the backup does not own cannot stop every backup.
A hive directory at one of the manifest's own directories gives that state its excludes; one
inside another hive directory gives it its excludes under its path; one inside or around a
directory of `paseka` or `qb` stays a state of its own, since restic takes nested paths once. A
walk under `scan_sqlite` does not enter a hive directory unless a scanned tree lies inside it, so
the databases in the card workspaces are not copied. A manifest under `backup.d` that names the
path or the spool name of a hive state keeps it, and the core's manifest leaves that state out: a
manifest written for the hive before this amendment goes on as it was.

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

The root command behind the last state is a command of the host's `paseka-priv` policy
(ADR-0073), written by the owner as root, whose stdout goes to the caller (section 12.1):

```toml
# /etc/paseka/priv.toml
[[command]]
id = "example-vault-export"
argv = ["/srv/example/bin/vault-export"]
timeout_s = 1800
stdout = "caller"
```

A key `excludes` in the first state gives `paseka-backup: config: <CONFIG>/paseka/backup.d/example.toml
line 10: unknown keys for kind=dir: excludes; the keys are module, path, kind, optional, exclude,
follow, scan_sqlite`.

### 6. A run

`paseka-backup backup`, in this order:

1. Read and check `backup.toml` and every manifest; any error stops the run before anything else.
2. Make the spool a directory of the account's own, mode 0700, not a symbolic link, and take a
   non-blocking `flock` on `<spool>/.lock`; held by another run, exit 1 with one line.
3. Find restic on `PATH` with `$HOME/.local/bin` first and require version 0.16.0 or newer
   (`--retry-lock`, `backup --group-by`); the password file must be readable, or section 8's
   first use applies. Each failure is one line before any restic call.
4. Run every `[[pre]]` with its timeout, stdin `/dev/null`, its output into the run's output; a
   non-zero exit, a timeout, an exec error or an output that cannot be read is a warning line, or
   a failure when `fatal`.
5. Plan from metadata: each `dir`, `file` and `sqlite` state present, skipped (optional) or
   missing (a failure); each `command` due or skipped by `requires`; the excludes: each state's
   patterns prefixed with its resolved path, and each database's path with `-wal`, `-shm` and
   `-journal`, escaped for restic. Under `scan_sqlite` the trees are walked for databases here;
   a file or directory the walk cannot read is a failure (7.3) and the walk goes on.
   A replicated database (section 16) is neither copied nor found by a walk; its path with `-wal`,
   `-shm` and `-journal` and its shadow directory `.<name>-litestream` are excluded, so restic
   gets none of them, while other databases of the same directory are copied as before.
6. Decide which databases need a new copy (section 7.2) and check the spool's free space (7.4).
7. Copy the databases (7.1, 7.3), then run the command states: stdout streamed into a temporary
   file in the spool, mode 0600, killed at `timeout_s`; kept only with exit 0, a non-empty output
   and at most `max_mb` MiB, then fsynced and renamed over the previous output. A failed state
   keeps its previous output, which still goes to restic, and is a failure of the run.
8. Delete spool files and fingerprints that no state of this run names, with one line giving their
   count, except the copies found earlier where step 5 cannot read (7.3); a spool entry that
   cannot be read is a failure. Then write `<spool>/manifest.json` (each spool file's source path,
   kind and module, those copies included; rewritten only when it changes).
9. Write the list of paths (present `dir` and `file` states at their resolved paths, every spool
   copy and output, `manifest.json`) to `<spool>/.files-from` and the excludes to
   `<spool>/.excludes`; neither is in the list.
10. For each repository in order (section 8): a `restic copy` of the new snapshot when it names
    `copy_from` and that repository got one this run, else
    `restic backup --json --files-from-verbatim <spool>/.files-from --exclude-file <spool>/.excludes
    --tag nightly --host <host> --group-by host,tags --compression auto`, without
    `--one-file-system`. Exit 3 (some files unread) is a failure of the run whose snapshot still
    counts for `copy` and retention; another exit is a failure and skips that repository's
    retention. Then `forget` and `check` (section 9); a failed `forget` skips `check`.
11. Remove the two lists and release the lock.

Amended 2026-12-07 by ADR-0176: after step 10, before the lists are removed, the night is checked
against `[budget]`. Each limit over prints one `warning: budget over: ...` line, and a C1
`backup_warning` event goes to the owner inbox, signed with `inbox.root/producer.key`. A night
over budget keeps the run's exit code; a warning the inbox does not take is a failure of the run.

Every restic call that takes the repository's lock passes `--retry-lock 10m`. Each failure in
steps 4 to 10 is recorded and the run goes on with the rest; the run exits 1 when any was
recorded.

### 7. SQLite snapshots

#### 7.1 Method

Each database is copied with SQLite's online backup API in one step of all pages
(`sqlite3_backup_step(-1)`, rusqlite's `Backup::step(-1)`), from a read-only connection with a
30 s busy timeout into `.<name>.tmp-<pid>` beside the spool copy. Both connections have
`cache_size` of 4 MiB and `mmap_size = 0`. One step holds one read transaction, so the copy is the
state of one commit while WAL writers go on; the objection of ADR-0115 section 5 applies to the
CLI's `.backup` in steps of 100 pages, which restart on another process's write, not to one step.
The copy is then set to `journal_mode = DELETE` so that it is one file, checked by `check`, set to
mode 0600, fsynced and renamed over the previous copy, and its directory fsynced. `auto` resolves
by the copy's size: `integrity_check(20)` up to 1 GiB, `quick_check(20)` up to 2 GiB, and above
2 GiB the light check, the schema read through `sqlite_schema` and `page_count * page_size` equal
to the copy's size. The line `copied <path> -> <copy> (check <name>, <n> ms)` names the check
used: `integrity`, `quick`, `light` or `none`. `integrity_check` and `quick_check` read b-tree
pages in random order, so each stops at a wall-clock budget of 1800 s through `sqlite3_interrupt`;
the copy then fails with the reason `<pragma> of the copy stopped at its budget of 1800 s`. Any
failure removes the temporary file and leaves the previous copy, which still goes to restic, and is
a failure of the run.

Before a database is copied, its stale temporary files `.<name>.tmp-*` of any pid, with their
`-journal`, `-wal` and `-shm`, are removed; the spool's lock (section 6 step 2) means no other run
writes them. A previous copy larger than 1 GiB is removed with its fingerprint entry at the same
time, so that the spool never holds two full copies of a large database. That is the one exception
to keeping the previous copy: a failure after the removal leaves no copy of that database in the
spool or in this run's snapshot, and the earlier snapshots keep it.

Amended 2026-12-04 (hotfix): `check = "none"` copies with the same backup API and runs no check.
It is for a database whose check cannot finish in a night under the background class: the owner's
5 GB archive took more than 4 hours of `quick_check` at the slice's 75 read IOPS, because the check
reads b-tree pages in random order. Such a copy is checked by `restore`, which runs
`integrity_check` on every database it moves (section 10). Only a manifest's own `sqlite` state can
ask for it; a database found by `scan_sqlite` keeps `auto`.

The backup API is chosen over `VACUUM INTO`: it copies pages as they are, an IO-bound pass without
rebuilding every b-tree, index and FTS5 shadow table of a store of several GiB; it keeps the page
layout of unchanged data between nights, so restic's chunks of those pages repeat; and it is the
method whose restores the reference implementation has verified. A copy keeps the source's free
pages; that size is accepted. The live database and its `-wal`, `-shm` and `-journal` never go to
restic. A database in rollback journal mode holds off its writers for the copy's duration under
either method; the stores of paseka use WAL (ADR-0108).

#### 7.2 Reuse by fingerprint

Before a copy the source's fingerprint is taken: inode, size and modification time in nanoseconds
of the resolved database file, the same of its `-wal` when that is not empty (a reader leaves an
empty one), and the state's `check`. `<spool>/.fingerprints.json`, outside every spool module
directory and never in the list, holds per spool name the fingerprint the copy was taken from and
the copy's own inode, size and modification time. A rows copy (section 7.5) records `rows` in
place of the check. When both match, the copy is not made or
checked again and goes to restic as it is, with one line `reused`. Any write to the database
changes the file or its `-wal`; a write during a copy changes the fingerprint taken before it, so
the next run copies again. A missing or changed copy, or a fingerprint entry that cannot be read,
means a new copy.

#### 7.3 Databases found and databases gone

A database found under a `scan_sqlite` tree has the spool name
`<module>/.found/<its absolute path without the leading />`, which no declared name can take. A
found or optional database that no longer exists when its copy opens it is skipped with one line
`skipped <path>: it no longer exists`, its old copy deleted in step 8, and the run goes on; any
other error of a copy fails the run. A required `sqlite` state that is gone at copy time is a
missing state.

A file or directory under a `scan_sqlite` tree that the walk cannot read is the failure
`paseka-backup: plan: <path> cannot be read: <reason>` of `plan` and of a run, which goes on with
the rest. The copies of databases found earlier at or under that path stay in the spool with their
fingerprint entries, are listed in `manifest.json` and go to restic: a subtree that cannot be read
for a night never removes its copies.

#### 7.4 Free space

Before the first copy, the spool's file system must have free blocks for the copies of this run:
the sum, over the databases to copy, of the database's size and its `-wal`'s, twice that for a rows
copy (section 7.5), whose text holds each blob in hex, plus `max_mb` MiB of each due command
state. The bytes of the files removed before the copies (section 7.1: stale
temporary files and previous copies above 1 GiB) count as free. When it has fewer, the run stops before any copy and any restic call with
one line `paseka-backup: spool: <spool> has <free> MiB free, the copies of this run need up to
<need> MiB`, exit 1, rather than leave a half-written copy.

#### 7.5 Rows copy

Added 2026-12-07. `copy = "rows"` writes the database as SQL text into `.<name>.sql.tmp-<pid>`
beside its spool copy `<name>.sql`, from a read-only connection with a 30 s busy timeout, in one
read transaction, so that the text is the state of one commit while writers go on. It then fsyncs
it, renames it over the previous copy and fsyncs the directory. The line is
`copied <path> -> <copy> (rows, <n> ms)`. A pages copy keeps the page layout, but a store whose
rows are written all day moves its index pages and the b-tree's interior pages through the whole
file. Every night restic's content-defined chunks of about 1 MiB then change nearly everywhere:
over 15 hours of the owner's hive, restic stored 37.2 MiB of new packed data for a pages copy, and
its `integrity_check` took 25 minutes. The text instead writes each table's rows in the order of
its b-tree, one statement per line, so a row written once keeps its bytes in every later copy and
only the chunks around rows that changed are new: 6.5 MiB over the same 15 hours, without a check.

The text is a script that `sqlite3 new.db < copy` also runs:

- the line `-- paseka-backup rows 1`, whose number changes with the format;
- `PRAGMA foreign_keys=OFF;`, `page_size` and `auto_vacuum`, then `BEGIN TRANSACTION;`;
- each table of `sqlite_schema` in `rowid` order, except `sqlite_sequence` and the statistics
  tables, then its `CREATE TABLE`;
- its rows read `NOT INDEXED`, one `INSERT` each. A rowid table without an `INTEGER PRIMARY KEY`
  keeps each row's rowid under the first of `rowid`, `_rowid_` and `oid` no column takes, as the
  sqlite3 shell's `--preserve-rowids` does. Generated columns are left to SQLite;
- `sqlite_sequence`'s rows, then the indexes, views and triggers in `rowid` order, so that indexes
  are built once and triggers do not fire on the rows;
- `user_version`, `application_id` and `COMMIT;`.

Values keep their storage class and bits:

- an INTEGER is written in decimal;
- a REAL is written as Rust's shortest text that reads back to the same bits, which always holds
  a `.` or an exponent, and infinities as `9.0e999`. SQLite stores no NaN;
- TEXT is written in single quotes with each line break as `'||char(10)||'`, so that a row stays
  on one line. TEXT that is not UTF-8 or holds NUL is written as `CAST(X'..' AS TEXT)`;
- a BLOB is written as `X'..'`.

A schema statement that spans lines follows the comment line `-- next statement bytes <n>`, so the
rebuild reads it without parsing SQL. A database whose encoding is not UTF-8, or that holds a
virtual table, is refused at copy time. Its shadow tables would not rebuild the virtual table.
The refusal names the reason and `copy = "pages"`, keeps the previous copy and fails the run. The
journal mode is not written: the rebuilt database is in rollback mode, as a pages copy is.

A rows copy gets no check at copy time. Corrupt table pages fail the read. Its indexes are built
again on restore, which runs `integrity_check` on the rebuilt database (section 10). Fingerprint
reuse (7.2), gone databases (7.3) and the removal of a previous copy above 1 GiB (7.1) apply as
to a pages copy. A database found by `scan_sqlite` is always copied as pages.

### 8. Repositories

- The password is one file, `password_file`, for every repository and both ends of `copy`
  (`--from-password-file`). Its contents are never read by `paseka-backup`, never in an argv, an
  environment value or an output line. Each child gets `RESTIC_PASSWORD_FILE` and loses
  `RESTIC_PASSWORD`, `RESTIC_PASSWORD_COMMAND`, `RESTIC_REPOSITORY` and `RESTIC_REPOSITORY_FILE`
  of its parent; restic's cache is `$XDG_CACHE_HOME/paseka-backup/restic`.
- First use, as in ADR-0115: when the password file is absent, every repository is local and none
  holds a `config`, `backup` writes 32 random bytes in hex with mode 0600 and initialises them
  (one that names `copy_from` with `--copy-chunker-params` from its source). Otherwise a missing
  password file stops the run with one line before any restic call. `backup` initialises a
  missing local repository whose `config` is absent; a remote one only `init` creates, so that a
  wrong url does not make a stray repository.
- `sftp:` repositories get `-o sftp.command=ssh <user@host or host> [-i <ssh_key> -o
  IdentitiesOnly=yes] -o BatchMode=yes -o ConnectTimeout=15 -o ServerAliveInterval=60 -o
  StrictHostKeyChecking=accept-new -s sftp`; with `copy`, the options of both ends, of which at most
  one is sftp.
- `rclone:` repositories use rclone from `PATH` with its own config file.
- With `copy_from`, the disk is read once: the source repository gets a `backup`, the one naming
  it a `restic copy --from-repo <source url> --from-password-file <file> <snapshot id>` of the
  snapshot the source got this run. A failed copy, or a source without a new snapshot, gives that
  repository a direct `backup` with one warning line, as does a failed init of a new local copy
  target with `--copy-chunker-params`, after which a plain `restic init` creates it; a failure of
  one repository never stops the next.

### 9. Retention and check

After a repository's snapshot: `restic forget --tag nightly --host <host> --group-by host,tags
--keep-daily <d> --keep-weekly <w> --keep-monthly <m>` with `--keep-tag <t>` for each of
`keep_tags`, and `--prune` on `prune_weekday`. Only snapshots tagged `nightly` of this host are
candidates, and among them one that also carries a listed tag is kept, so a snapshot marked by
hand with `restic tag --add final-2026` stays however old it gets. Then `restic check`, and on
`prune_weekday` `restic check --read-data-subset=<n>/28` with `n` the ISO week number modulo 28
plus 1, so 28 weeks read every pack once. The weekday and the week are those of the run's start
in UTC. A failed `forget` skips both checks, and a failed plain `check` skips the sampled data
check, so that week's part is next read 28 weeks later.

Amended 2026-12-14: before `forget`, `restic unlock` of the repository, without `--remove-all`,
removes its stale locks only: those of a process of this host that no longer runs and those not
refreshed within restic's stale timeout. A restic killed by a signal leaves its lock, and an
exclusive one would make `forget` wait its `--retry-lock` out and fail. A failed `unlock` is one
line `warning: unlock <repo>: <reason>; forget runs anyway` and fails nothing.

### 10. Restore

- `restore REPO TARGET [SNAPSHOT]` (default `latest` of the host and tag) restores into an absent
  or empty TARGET with `restic restore --verify`, moves each database copy listed in the
  snapshot's `manifest.json` to its source path under TARGET, checks each with
  `PRAGMA integrity_check` and leaves command outputs at their spool path. Moving files into the
  live paths stays the runbook's (`docs/runbooks/backup-restore.md`), with the units stopped.
- `restore-test REPO PATH DEST`: PATH is an absolute file path inside the snapshot, DEST absent or
  empty. It restores PATH alone from the latest snapshot of the host and tag, prints the sha256,
  and compares it with the live PATH: equal is `restore-test: ok`, exit 0; different is exit 1
  naming both files and the snapshot. When the live file is missing or was modified after the
  snapshot's time (restic's time with nanoseconds, compared in UTC), the comparison is skipped with
  one line and exit 0. An unknown REPO, a relative PATH, a non-empty DEST or a failed restore exit
  1 with one line. PATH goes to `--include` with each `*`, `?`, `[` and `\` escaped by `\`, which
  restic's filter (`filepath.Match` per path component) reads as that character, so the pattern
  matches PATH alone.
- `snapshots`, `restore`, `restore-test`, the snapshot listing of `restore-test` and `init`'s probe
  `restic cat config` take a non-exclusive lock and pass `--retry-lock 10m`, as the run's commands
  do, so they wait out the weekly prune's exclusive lock of the same repository.

Amended 2026-12-07: `manifest.json` gives a rows copy (section 7.5) `"copy": "rows"`; an entry
without `copy` is a pages copy, as every entry written before. `restore` rebuilds such a database:
it runs the text statement by statement into `.<name>.tmp-<pid>` beside the source path under
TARGET, checks it with `PRAGMA integrity_check`, renames it to the source path and removes the
text, with the line `rebuilt <copy> -> <path>: integrity_check ok`. A text that is not a rows copy,
ends before its `COMMIT` or holds a statement SQLite refuses is a failure naming its line; the text
stays and no database is put in place. Another `copy` value is the failure
`its copy <value> is unknown`.

Amended 2026-12-17: the `integrity_check` of a moved or rebuilt database stops at the copies'
budget of 1800 s through `sqlite3_interrupt`, as in section 7.1, with the failure
`integrity_check stopped at its budget of 1800 s`; a moved database stays at its path, a rebuilt
one is not put in place.

Amended 2026-12-04 (hotfix): with restic 0.17.0 or newer, `restore` and `restore-test` pass
`--exclude-xattr system.posix_acl_access --exclude-xattr system.posix_acl_default`. A POSIX ACL
names users of the host that took the snapshot; on the owner's host the ACL of the home directory
names a user the restore cannot set, and restic 0.18.1 restored every file, then failed with
`xattr.LSet <target>/home/<user> system.posix_acl_access: invalid argument` and exit 1, which
failed the restore. Ownership and mode are restored as before; ACLs are set by the host. restic
0.16 has no such option and runs as before.

### 11. Output and failures

Progress goes to stdout, one line per step: each `pre`, `copied`, `reused`, `skipped`, command
output and phase with its duration; per repository the summary fields of restic's JSON
(`files_new`, `files_changed`, `files_unmodified`, `dirs_new`, `dirs_changed`, `data_added`,
`data_added_packed`, `total_files_processed`, `total_bytes_processed`, `total_duration`,
`snapshot_id`), up to 20 of restic's error messages and the last 20 lines it printed that are not
JSON; a final line with the run's duration, the count of failures, the run's own read and write
bytes from `/proc/self/io`, its children's block IO and its own `VmHWM`. Each failure is one
stderr line `paseka-backup: <step>: <reason>` (ADR-0115 section 9); usage exits 2. Under the unit
all of it is the journal.

No failure is silent; besides those of sections 4 to 10:

- A write to stdout that fails is `paseka-backup: output: stdout cannot be written: <reason>`;
  nothing more goes to stdout, and the command exits 1 when it ends (`backup` runs its remaining
  steps).
- Every child runs in a process group of its own. At its timeout the group is killed and the
  reading of its stdout and stderr stops, also while a process that left the group (`setsid`)
  still holds a pipe; the state or `[[pre]]` fails with its `timed out after <n> s`.
- A read error on a child's pipe kills its group, reaps it and is a failure: restic's is
  `paseka-backup: <step>: <repository>: restic output cannot be read: <reason>`, a `[[pre]]`'s or
  command state's is its `its output cannot be read: <reason>`.
- An entry of the spool the stale removal cannot read is
  `paseka-backup: stale: <path> cannot be read: <reason>`; a file or directory a scan cannot read
  is section 7.3's failure.
- Amended 2026-12-07 by ADR-0176: a night over `[budget]` prints
  `warning: budget over: <limit> <value> <unit> above <budget> <unit> (<repository>); most added:
  <path> <n> MiB, ...` per limit and `budget warning sent to the owner inbox as <id>`; a warning
  that cannot be published is `paseka-backup: budget: the warning cannot reach the owner inbox:
  <reason>`.

### 12. Unit and sandbox

`paseka-backup.service` keeps ADR-0115's oneshot in `background.slice`, `ExecStartPre=` of the
default repository's directory, `ExecStart=%h/.local/bin/paseka-backup backup`, the XDG
environment and the timer, with these changes:

- `Nice=19`, `IOSchedulingClass=idle`, `CPUSchedulingPolicy=batch`, `MemoryHigh=2G`,
  `MemoryMax=3G`, `TasksMax=128`, `TimeoutStartSec=8h`: restic's index for a remote repository and
  a first upload need more than a local one.
- `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK`: sftp and rclone need the network,
  and the resolver's address check uses netlink. The user manager has no `network-online.target`;
  a run before the network is up fails that night's remote repositories and the next night tries
  again.
- `ProtectHome=read-only` with `ProtectSystem=strict` already lets the unit read module paths in
  the home and outside it, as far as the account may.
- Writable: `%h/.local/share/paseka-backup` (default repository and key), `-%S/paseka` (a
  read-only connection to a WAL database writes its `-shm`) and the `CacheDirectory=paseka-backup`
  (spool, fingerprints, lock, restic's cache). A database, a local repository or a spool
  elsewhere needs its directory in a drop-in
  `paseka-backup.service.d/20-paths.conf`; `plan` prints those `ReadWritePaths=-<dir>` lines, and
  a copy that fails on a read-only file system names the drop-in. `~/.ssh` stays read-only:
  `init`, run by hand, records an sftp host's key in `known_hosts` before the first timer run.
  An rclone remote that refreshes an OAuth token rewrites its config file, so its config
  directory goes into the same drop-in's `ReadWritePaths=`, which `plan` names for each
  `rclone:` repository.
- `NoNewPrivileges=yes` stays, and in a user unit every namespace option implies
  `PrivateUsers=`, in whose user namespace no set-uid program gains root (ADR-0117): `sudo` in a
  command state cannot work in this unit. A command state that needs root runs
  `paseka-priv run <id>` against a policy command with `stdout = "caller"` (section 12.1), which
  carries outputs of any size up to the state's `max_mb`. Running this unit without its sandbox so
  that `sudo` works, as ADR-0117 does for the engine, is not chosen. On a host of case (a) it would
  drop the read-only file system and the private `/tmp`; on a host of case (b) those are inert
  anyway (ADR-0069) and the drop-in below clears them, but `NoNewPrivileges` is also implied by
  the system-call filter, `RestrictAddressFamilies=`, `RestrictNamespaces=`,
  `MemoryDenyWriteExecute=` and the other seccomp options (ADR-0117), which apply on both hosts.
  `sudo` would need all of them gone from a unit that reads every module's secrets and talks to
  remote hosts, and every set-uid program given back to each of its children and restic's, while
  a backup's root output is a short fixed list of commands the owner's policy can name one by
  one.
- The socket of `paseka-priv` on both host states of ADR-0069. `paseka-priv.service` binds
  `/run/paseka-priv/priv.sock` in its own mount namespace; the client `paseka-priv run` runs
  inside this unit. This unit's sandbox is the one place that decides whether the client reaches
  it:
  - Case (a), unprivileged user namespaces unrestricted: the unit runs in its own user and mount
    namespace, sees the host's `/run` read-only and connects by path; `connect()` to a socket on
    a read-only mount is not refused (ADR-0073 section 9).
  - Case (b), `kernel.apparmor_restrict_unprivileged_userns=1`: the user manager still puts a unit
    with namespace options into an unprivileged user namespace, whose AppArmor profile
    `unprivileged_userns` refuses `connect` to a socket bound in another mount namespace (ADR-0069
    section 2). This unit then takes the treatment of the other clients of a system socket:
    `deploy/systemd/system/client-no-userns.conf` as
    `paseka-backup.service.d/90-system-engine.conf`, which clears `ProtectSystem`, `ProtectHome`,
    `PrivateTmp` and `ReadWritePaths`, inert on that host in any case. `deploy/bootstrap.sh`
    installs it by the same path and list as for the other clients: `paseka-backup` joins
    `client_units`, which it applies when the engine is the system unit, the way a host of case
    (b) runs (ADR-0069 section 2, ADR-0114 profile `system`). `docs/runbooks/backup-restore.md`
    gives the same `install` line the other services' runbooks give for a host set up by hand.
    The unit holds no namespace option beyond those four, so with the drop-in it runs without a
    user namespace and connects, its seccomp options and `NoNewPrivileges` still on.

#### 12.1 Root output through `paseka-priv`

ADR-0073's policy command gets one key, `stdout`, a string: `"capture"` (the default, ADR-0073 as
it is) or `"caller"`; any other value is refused at load with `stdout must be "capture" or
"caller"`.

- `paseka-priv run <id> [<arg>]` sends its own standard output with the request line as one
  `SCM_RIGHTS` file descriptor (`rustix`'s `net` feature, already in the workspace declaration).
  The request line itself is unchanged.
- For a `"caller"` command the daemon requires that descriptor to be a pipe or a regular file open
  for writing and gives it to the child as its stdout; it never reads or holds that output, so
  `paseka-priv serve` keeps its memory budget for an output of any size. A missing descriptor or
  one of another kind refuses the call with `bad_stdout` before the command runs. For a
  `"capture"` command the daemon closes a passed descriptor and works as before.
- `max_output_bytes` of a `"caller"` command caps its stderr only. The reply header carries
  `"stdout_bytes":0` and the audit line `"stdout":"caller"` in place of a stdout count; exit,
  signal, timeout and audit stay as ADR-0073 says.
- The size limit is the caller's: `paseka-backup` reads the pipe of the command state and closes it
  past `max_mb`, which ends the root child with `EPIPE` or `SIGPIPE` as under `| head -c`; the
  state fails and keeps its previous output (section 6 step 7). At the state's `timeout_s`
  `paseka-backup` ends the client; a `"caller"` command whose client went away runs until the
  policy's `timeout_s` (at most 3600 s), so that timeout bounds it; step 11 may end such a command
  when its client hangs up.
- The descriptor is one the caller already holds open for writing, so the root child writes
  nowhere the caller could not.
- The backup unit reaches `/run/paseka-priv/priv.sock` as section 12 decides for both host
  states, with `AF_UNIX` among its address families; `SO_PEERCRED` gives the daemon the account's
  own uid, from outside the unit's user namespace where it has one, so `allowed_uids` names that
  uid.

### 13. Budgets

| Binary | Static size | Peak RSS | IO |
|---|---|---|---|
| `paseka-backup` | at most 2 MiB (`ci/budgets.sh`, `PASEKA_BACKUP_MAX_BINARY_BYTES`) | its own `VmHWM` at most 14 MiB in a run that copies a 64 MiB WAL database, restic's processes not counted (its final line, checked by `ci/backup_run.py`) | a run whose databases are unchanged writes no byte to their spool copies (same inode and modification time) |

It is a oneshot: no wake-up or cold-start row.

### 14. Tools

Restic stays the Ubuntu 24.04 package `restic` (ADR-0115 section 2), version 0.16.0 or newer
required at run time; it brings its security fixes with the host's updates. `paseka-backup` links
SQLite and no longer needs the `sqlite3` package; an installer may still install it for the
runbook's manual inspection. ssh comes with the host; rclone is the owner's, only for `rclone:`
repositories.

Litestream is v0.3.14 or a later 0.3 (section 16), found as restic is; `paseka-backup` writes its
config and runs it, and does not install it: `deploy/bootstrap.sh` does (section 16).

### 15. What changes in ADR-0115

| Section | Now |
|---|---|
| 2 | Restic as there; `sqlite3` no longer needed (section 14). |
| 3 | The binary of section 1 instead of `deploy/backup.sh`; `backup.toml` and manifests instead of `backup.env`, which is refused (section 3); the defaults of its table are the defaults of section 4.2 and the core's manifest of 4.4. |
| 4 | The same paths as the core's manifest, plus whatever manifests under `backup.d` name. |
| 5 | The backup API in one step instead of `VACUUM INTO`; a persistent spool with fingerprints instead of a staging directory deleted after each run; declared databases, and found ones only under `scan_sqlite`; a database gone at copy time skipped. |
| 6 | Forget by tag `nightly`, `--group-by host,tags`, keep 7 daily, 4 weekly, 6 monthly and `keep_tags`; prune weekly. |
| 7 | Section 12. `bootstrap.record` no longer names `paseka-backup` beside the unit files: as a release binary it is in the install record, and `--uninstall` removes it with the other binaries. |
| 8 | `restore REPO TARGET [SNAPSHOT]` over `manifest.json` (section 10), and `restore-test`. |
| 9 | A failure of one state or repository is recorded and the run goes on; the run exits 1 when any was recorded. |
| 10 | `ci/backup_run.py` checks the binary (step 10 below). |

Snapshots made by ADR-0115's script carry no tag: forget never selects them, and the runbook names
`restic forget <id>` for them.

### 16. Continuous replication with Litestream

The live WAL databases that change every day are replicated by Litestream instead of going into the
spool. restic re-chunks a whole-file copy each night, so a 5 GB archive stored about nine times its
real daily change; Litestream ships only the WAL frames written since its last sync.

- Version: Litestream v0.3.14. Its 0.3 line encrypts each replica on the client with age (`age`:
  `identities` and `recipients` of a replica); the 0.5 line, rebuilt on its LTX format, has no age
  encryption, and a replica in R2 must not be readable by whoever holds the bucket's keys.
- Opt-in: `[replication] enabled` is `false` by default, and while it is false no database is
  replicated, the `replicate` key of a `sqlite` state is checked but ignored, so that state is
  copied into the spool like any other, `paseka.toml` is read only for the stash, every database is copied and given to
  restic, `plan` prints one line saying replication is off and how to turn it on, and
  `litestream-config` prints that line with exit 0. A host turns it on once Litestream runs there,
  so that no database is left without a backup in between.
- Which databases, while `enabled`: with `core = true`, the core's `memory.archive`, `engine.journal` and
  `garden.store` of `paseka.toml` when the key is set, each an absolute path without `$` (else one
  config line naming the `paseka.toml` line), with the replica name of its key in module `paseka`;
  then each manifest `sqlite` state with `replicate = true`, named `<module>/<name>`. One database
  twice is refused at the second with `the database <path> is replicated twice, also as
  <module>/<name> of <file> line <n>`. A `paseka.toml` that exists and cannot be decoded is its
  config line; with replication off it fails only the repository `r2` (ADR-0163).
- Replica: when the stash holds `CLOUDFLARE_R2_BACKUP` (ADR-0163), an `s3` replica in its bucket at
  path `litestream/<module>/<name>` with the entry's endpoint, `region: auto` and
  `force-path-style: true`; otherwise a `file` replica at `<dir>/<module>/<name>` of
  `[replication] dir`. `plan` prints `replicated <module> <path> -> s3 <endpoint>/<bucket>/<path>`
  or `-> file <path>` with its excludes, after a line with the three intervals.
- Without the R2 entry, the replica directory `[replication] dir` is one of restic's paths when it
  exists (`plan`: `replica dir <dir> -> restic`), so Litestream's age-encrypted segments leave the
  host with every restic repository, as the databases' copies did; until Litestream writes it,
  `plan` says it does not exist yet.
- The bucket's restic repository lies at its root and the replicas beside it under `litestream/`.
  restic's repository layout (restic's documentation, "References", "Repository Format") is the file
  `config` and the directories `data`, `index`, `keys`, `locks` and `snapshots`; its backends list
  and delete objects only under the prefix of one of these types, and `init`, `check`, `forget`
  and `prune` work through those lists. An object under `litestream/` is in none of them, so restic
  neither reads nor removes it, and `check` does not report it.
- Secrets: `litestream-config` writes no key. The S3 access key id and secret access key and the
  age identity and recipient appear only as `${LITESTREAM_ACCESS_KEY_ID}`,
  `${LITESTREAM_SECRET_ACCESS_KEY}`, `${LITESTREAM_AGE_IDENTITY}` and
  `${LITESTREAM_AGE_RECIPIENT}`, which Litestream 0.3 expands from its own environment when it
  reads the file. Every other value is a YAML double-quoted string, and a path or name holding `$`
  is refused, since the expansion knows no escape. Every replica, `file` included, is age
  encrypted, so a replica reads the same wherever it lies.
- Checkpoints: Litestream holds a read transaction to keep the WAL until it has shipped it and runs
  the checkpoints itself. The modules keep SQLite's autocheckpoint (PASSIVE, ADR-0108) and must not
  run `wal_checkpoint(TRUNCATE)` or `wal_checkpoint(RESTART)` on a replicated database, which would
  reset the WAL under Litestream and force a new generation, a full snapshot.
- Rollback-journal databases stay in the spool and restic: Litestream replicates only WAL
  databases, and `replicate = true` belongs on a WAL database only.
- Age key: the file `age-identity` beside `password_file`, mode 0600 in a 0700 directory, holding
  one X25519 identity `AGE-SECRET-KEY-1...` as age writes it. `init` writes it from 32 bytes of
  `/dev/urandom` when it is absent; the recipient `age1...` is computed from it at each run
  (RFC 7748 X25519 and BIP 173 Bech32 in the crate), so a host needs no age package. Its contents
  are never printed or put in an argv. A command that needs it while it is absent stops with
  `paseka-backup: age key: <file> does not exist; paseka-backup init writes it, run it first`.
- Running Litestream: `replicate` and `replica-restore` are each refused with
  `paseka-backup: <command>: <the off line>` while `enabled` is false and with
  `no database is replicated` without a database. Litestream is found in `$HOME/.local/bin`, then
  on `PATH`; `litestream version` must print v0.3.14 or a later 0.3, else
  `paseka-backup: litestream: <program> is version <x.y.z>, not 0.3.14 or a later 0.3`, exit 1.
  The config of `litestream-config` is written to a temporary file `litestream.yml.tmp-<pid>` of
  mode 0600 and renamed to `$XDG_CACHE_HOME/paseka-backup/litestream.yml`, so concurrent commands
  never write or remove each other's temporary file, and given as `-config`. Litestream's environment
  is the parent's without `PATH` and any `LITESTREAM_...` variable, plus `PATH` with
  `$HOME/.local/bin` first, `LITESTREAM_AGE_IDENTITY`, `LITESTREAM_AGE_RECIPIENT` and, with the R2
  entry, `LITESTREAM_ACCESS_KEY_ID` and `LITESTREAM_SECRET_ACCESS_KEY`; no key is in an argv, the
  config file or an output line. An R2 target not set up is the first comment of the config, the
  line `plan` prints for it.
- `replicate` refuses a replicated database whose header is not WAL (bytes 18 and 19 equal to 2)
  with `paseka-backup: replicate: the database <module>/<name> <path> is not in WAL mode;
  Litestream replicates only WAL databases`, before Litestream starts; an absent or empty file
  passes, as Litestream waits for it. It then replaces itself with `litestream replicate -config
  <file>`, so the unit's signals reach Litestream.
- Unit: `paseka-backup-replicate.service`, a user unit with `[Install]` `WantedBy=default.target`
  running `ExecStart=%h/.local/bin/paseka-backup replicate` as `Type=exec` in `background.slice`
  at `Nice=19` and `IOSchedulingClass=idle`, within `MemoryHigh=1G` (the page cache of a first
  snapshot of a large database) and `TasksMax=64`. `Restart=on-failure` with `RestartSec=5s` and
  `RestartMode=direct`, `StartLimitBurst=5` in `StartLimitIntervalSec=10min`: a restart within the
  limit passes no failed state, and after the fifth start in the interval the unit stays failed and
  its `OnFailure=paseka-alert@%N.service` reports it once (ADR-0097 section 6). Its
  sandbox is section 12's without `CPUSchedulingPolicy=` and `MemoryMax=`: the same address
  families for R2, `ProtectSystem=strict`, `ProtectHome=read-only`, writable
  `%h/.local/share/paseka-backup` (the default `dir`), `-%S/paseka` (the core's databases, beside
  each of which Litestream writes its shadow directory `.<name>-litestream` and checkpoints the WAL)
  and `CacheDirectory=paseka-backup` (`litestream.yml`). A replicated database or a `file` replica
  directory elsewhere needs its directory in the drop-in
  `paseka-backup-replicate.service.d/20-paths.conf`; `plan` prints each of its lines as
  `paseka-backup-replicate.service.d/20-paths.conf ReadWritePaths=-<dir>` after the backup's
  lines, and, while `enabled`, `age key <file>` or `age key <file>: it does not exist;
  paseka-backup init writes it`.
- Watch: `paseka-backup replica-watch` runs once. For each replicated database that exists, its
  lag is the newer modification time of the database and its `-wal` minus the latest `end` of
  `litestream generations`, 0 when that is later; the output must be the header `name generation
  lag start end` and one row of those five columns per generation with RFC 3339 times. It reads
  `ActiveState` and `NRestarts` of `paseka-backup-replicate.service` with `systemctl --user show`.
  A check is bad when a lag exceeds `lag_alert` (`<module>/<name> <path> lags its replica by <n> s,
  above lag_alert <value>`), a replica has no generation, the unit is not `active` (`<unit> is
  <state>, not active`) or its `NRestarts` is above the previous run's (`<unit> restarted <n> times
  since the last check, NRestarts <m>`); a lower `NRestarts`, after a start by hand, is the new
  base. The first bad check prints its causes and `replica-watch: one bad check; the next one in a
  row alerts`, exit 0. The second in a row starts an episode: one stderr line
  `paseka-backup: replica-watch: <cause>` per cause and exit 1, which the unit's `OnFailure=` turns
  into the one notice. Each later bad check prints `replica-watch: the episode goes on: <cause>`,
  exit 0. A good check prints one line, after an episode `replica-watch: the episode ended: every
  replica within lag_alert <value>, <unit> active`. The count of bad checks in a row and
  `NRestarts` are the file `$XDG_CACHE_HOME/paseka-backup/replica-watch.state` (`bad <n>`,
  `nrestarts <n>`), written through a temporary file of the process and a rename. A watch that
  cannot run (Litestream missing or of another version, a `generations` output it cannot read,
  `systemctl` failing, a state file it cannot read) exits 1 with one line, which alerts too, and
  leaves the state as it was. With `enabled` false it prints `replica-watch: <the off line>`,
  exit 0.
- Check: `paseka-backup replica-check` runs once. It takes the spool's lock of section 6, waiting
  with the line `replica-check: the spool <dir> is locked by another run; waiting for it` while the
  nightly run holds it, so the two heavy jobs never share background.slice's IO; a nightly run that
  starts while the check holds it stops with its line of section 6. It makes
  `$XDG_CACHE_HOME/paseka-backup/replica-check` afresh and for each replicated database restores
  the latest position with `litestream restore -config <file> -o <dir>/<n>.sqlite3 DB`, checks the
  copy as section 7.1 checks a copy by its size (`check = "auto"`, within the same budget) and
  removes it, one line each: `replica-check: <module>/<name> <path>: the latest position restored,
  <check> check ok`, or the failure's stderr line. A database larger than the free space of that
  directory is refused with one line and not restored; one not yet created is one line and passes.
  Any failure exits 1, which alerts through `OnFailure=`. With `enabled` false it prints
  `replica-check: <the off line>`, exit 0.
- Watch and check units: `paseka-backup-replica-watch.service`, started every 30 minutes by
  `paseka-backup-replica-watch.timer` (`OnCalendar=*:00/30`), and
  `paseka-backup-replica-check.service`, started weekly by `paseka-backup-replica-check.timer`
  (Wednesday 13:00 with up to 30 minutes of random delay, `Persistent=true`, away from the nightly
  run). Both are `Type=oneshot` in `background.slice` with section 12's `Nice=19`,
  `IOSchedulingClass=idle`, `CPUSchedulingPolicy=batch` and sandbox, without its writable paths:
  they write only `CacheDirectory=paseka-backup` (`litestream.yml`, the watch's state, the spool's
  lock and the restored copies) and read the databases and `file` replicas. The watch reaches the
  user manager over its Unix socket; `MemoryHigh=256M`, `TimeoutStartSec=10min`. The check has
  `MemoryHigh=1G` and `TimeoutStartSec=12h`, a nightly run's 8 hours of waiting and the restores and
  checks; a spool elsewhere needs its directory in
  `paseka-backup-replica-check.service.d/20-paths.conf`. Each has
  `OnFailure=paseka-alert@%N.service`.
- Install: `deploy/install.sh` installs the units with the others. `deploy/bootstrap.sh` lists
  `paseka-backup-replicate.service`, `paseka-backup-replica-watch.timer` and
  `paseka-backup-replica-check.timer` in profile full and enables and starts them together only
  while `backup.toml` has `enabled = true` in `[replication]`, the age key exists (the line of
  `plan`) and the `litestream` the unit runs, `$HOME/.local/bin/litestream` or else the first on
  the user manager's `PATH` of `systemctl --user show-environment`, prints v0.3.14 or a later 0.3
  to `litestream version`; otherwise one line per unit names what is missing (for the key:
  `paseka-backup init`; for the version `<program> is Litestream <version>, not 0.3.14 or a later
  0.3`), and units it enabled earlier are disabled and stopped. While replication
  is enabled and no `litestream` is there, it fetches the pinned release asset of
  `deploy/litestream.toml` (version, asset and sha256, the one place CI reads too) on x86_64 only,
  refuses an asset of another sha256 with one line before anything is installed, and installs its
  `litestream` into `$HOME/.local/bin` with mode 0755, recorded in `bootstrap.record` like the unit
  files, so `--uninstall` removes it. A host turns replication on by setting the key and rerunning
  the bootstrap in the same step (`docs/runbooks/backup-restore.md` part 9).
- `replica-restore DB OUTPUT [TIME]`: DB is one of the replicated paths, OUTPUT absent, TIME RFC
  3339, each refused with one line otherwise. It runs `litestream restore -config <file> -o OUTPUT
  [-timestamp TIME] DB`, then `PRAGMA integrity_check` and `PRAGMA wal_checkpoint(TRUNCATE)` on
  one connection to OUTPUT, closed with its error a failure. A `-wal` that still holds frames is a
  failure; an empty one and the `-shm` are removed, so OUTPUT alone holds the database and can be
  moved into place. It prints
  `replica-restore: DB -> OUTPUT (latest|at TIME): integrity_check ok`. Litestream 0.3 answers
  `no matching backups found` when no generation spans TIME; when TIME is at or after the latest
  `end` of `litestream generations`, the replica's last segment, the latest position is the state
  at TIME and is restored with the line `replica-restore: DB: the replica ends before TIME;
  restoring its latest position`. A TIME before that is Litestream's failure, exit 1.

## Behaviour of the reference implementation

Every behaviour of `backup_restic.py` and where it is, or why it is not carried over.

| Behaviour | Here |
|---|---|
| Commands `run` (default), `--dry-run`, `init`, `restore-test REPO PATH DEST` | Section 2: `backup`, `plan`, `init`, `restore-test` |
| `--config FILE` and its environment variable | Not carried: one location (section 3), so the unit and a run by hand read the same files |
| Success: empty stdout, exit 0; failure: exit 1 and a short text on stdout; the detailed log `restic-last-run.log` | Changed: lines to stdout and the journal, one stderr line per failure, exit 1 (section 11); no log file, as there is no cron caller to keep quiet |
| Password from `RESTIC_PASSWORD_FILE`, parent's `RESTIC_*` dropped, never in argv or log | Section 8 |
| `RCLONE_CONFIG` defaulting to `~/.config/rclone/rclone.conf` | Not carried: rclone's own default is that path |
| `PATH` with `~/.local/bin` first | Section 6 step 3 |
| A fixed list of four module names, one of them the core | Replaced by the module name rule and the core's reserved names (section 4.3) |
| `~` from the account's passwd entry or a variable | `$HOME` (section 4.3) |
| Validation of states, kinds, keys per kind, paths, excludes, names, `check`, command keys | Section 4.3 |
| Duplicate state path, duplicate spool name | Section 4.3 |
| Repository name, url, `ssh_key` only for sftp, sftp url form, `copy_from` rules | Section 4.2 |
| Any restic url accepted | Narrowed to local, `sftp:` and `rclone:` (section 4.2) |
| Retention keys, `prune_weekday`, at least one `keep_*` | Section 4.2 |
| Plan from metadata only; `follow`; optional and required states | Section 6 step 5, `plan` (section 2) |
| Live database files and their `-wal`, `-shm`, `-journal` excluded | Section 6 step 5 |
| `{repo}` placeholder in argv | Not carried: there is no checkout to name; a manifest on the host names its programs |
| Spool `/var/tmp/...` from a variable; own directory 0700, not a link | `[backup] spool` under the cache directory (section 4.2), same checks (section 6 step 2) |
| Fingerprint of database and non-empty `-wal`, reuse of an intact copy | Section 7.2 |
| Backup API with all pages, bounded cache, no mmap, `journal_mode = DELETE`, check `auto`/`integrity`/`quick` at 1 GiB, atomic replace with fsync, previous copy kept on failure | Section 7.1 |
| Command output: streamed, size limit, timeout, exit code, non-empty, atomic, previous kept | Section 6 step 7 |
| `manifest.json` in the spool, rewritten only on change | Section 6 step 8, used by `restore` (section 10) |
| `[[pre]]` with timeout and `fatal`, run going on | Section 6 step 4 |
| Lock on `<spool>/.lock`, a second run refused | Section 6 step 2 |
| Missing password file or restic fails before any restic call | Section 6 step 3, plus the version check |
| Missing required state a failure, the rest backed up | Section 6 step 5 |
| `--files-from-verbatim` list in the spool, removed after | Section 6 steps 9 and 11 |
| Backup flags `--json`, `--tag nightly`, `--host`, `--group-by host,tags`, `--compression auto`, no one-file-system; `--retry-lock 10m` | Section 6 step 10 |
| Excludes as `--exclude` arguments | Changed to `--exclude-file`, as found databases make the count unbounded |
| Summary fields, error messages and other lines in the log; phase durations; own and children's IO | Section 11 |
| `copy_from`: `restic copy` of the new snapshot, direct backup on copy failure or without a source snapshot | Section 8 |
| Exit 3 an incomplete snapshot that still counts | Section 6 step 10 |
| One repository's failure does not stop the next | Section 8 |
| `forget --tag nightly --host --group-by host,tags` with daily, weekly, monthly; prune on the weekday | Section 9, plus `keep_tags` |
| `check` each run, `--read-data-subset=n/28` on the prune day | Section 9 |
| A failed `forget` skips `check` | Section 6 step 10 |
| `init`: `cat config` probe, exit 10 as missing, `--copy-chunker-params` from the copy source | Section 2: `init` runs `restic init` on any probe other than 0 and lets restic refuse an existing repository, since restic 0.16 has no exit 10 |
| `restore-test`: latest snapshot of host and tag, time with nanoseconds, `--include`, sha256, comparison skipped for a changed or missing source, refusals | Section 10 |
| Any unexpected error a short failure, exit 1 | Section 11; errors are values |
| Host fixed as a constant | `[backup] host` (section 4.2) |
| Wrapper under `ionice -c3 nice -n19`; unit with `Nice=19`, idle IO, batch CPU, `MemoryHigh=2G`, 8 h | Section 12, in the unit itself |
| Unit ordered after `network-online.target` | Not carried: the user manager has none (section 12) |
| `sudo` in a command state, output up to its `max_mb` | Carried through `paseka-priv run <id>` with a policy command of `stdout = "caller"`, any size up to `max_mb` (section 12.1); `sudo` itself cannot gain root in the sandboxed unit (section 12) |
| Data and log directories from variables with a default under the owner's home | Not carried: no log file; nothing personal in the repository |

## Implementation steps

Each step merges on its own and leaves `main` green; until step 9 the release still installs
ADR-0115's script. Rust steps are proved in the Rust test lane (`python3 -m ci.broad_check`
locally, CI jobs `test` and `architecture`), against a fake `restic` that the test writes as a
POSIX sh script recording its argv and environment; the real restic runs only in job
`systemd-units`. Step 11 changes only `crates/priv` and merges at any point before a manifest
uses a `"caller"` command; step 12 follows steps 5, 10 and 11. The ADR gate counts only ADRs added in the same change, so steps 1 and 2 each
add a short ADR naming their new crate and dependencies and pointing at this record. The 55
reference tests are 27 test functions plus 28 parametrised cases of three of them; each is carried
over by meaning as listed, with synthetic fixtures.

| Step | Files | Criteria | Proof | Reference tests carried |
|---|---|---|---|---|
| 1. The TOML subset library | `crates/toml-subset/` (with `AGENTS.md`), `crates/priv/src/policy.rs`, `crates/priv/Cargo.toml`, `Cargo.toml`, `Cargo.lock`, `docs/dev/architecture/module-map.md`, AGENTS.md | (1) `paseka-priv`'s policy tests pass unchanged on the moved reader; (2) each value form of section 4.1 decodes; (3) arrays across lines with comments and a trailing comma; (4) each refused form, a repeated key and a repeated table give their line; (5) `cargo xtask arch` accepts the users | Rust test lane | none |
| 2. Crate, decoder, core manifest, `plan` | `crates/backup/` (with `AGENTS.md`), `Cargo.toml`, `Cargo.lock`, `docs/dev/architecture/module-map.md`, AGENTS.md | (1) the example of section 5 decodes with the defaults of section 4; (2) every refusal of sections 4.2 and 4.3 is its one line; (3) a `backup.env` makes every command exit 1 with its line; (4) the core's manifest from the XDG directories and a synthetic `gateway.toml`, a malformed value refused; (5) `plan` lists states, skipped and missing ones (exit 1), excludes, repositories, retention and drop-in lines, opens no database and runs no restic | Rust test lane | the 14 cases of `test_config_rejects_malformed_state`, the 11 of `test_config_rejects_malformed_document`, the 3 of `test_copy_from_validation`, `test_config_expands_tilde_defaults_and_keeps_exclude`, `test_bad_toml_is_a_config_error_with_short_stdout`, `test_dry_run_touches_neither_sqlite_nor_restic` |
| 3. Spool and database copies | `crates/backup/` | (1) a copy taken while another thread commits holds every row committed before it, is one file of mode 0600 and the live files are excluded; (2) `check` by kind and size, a failed check keeps the previous copy and fails the run; (3) an unchanged database is reused (same inode and modification time, line `reused`), a changed database or `-wal`, a missing or damaged copy is copied again; (4) `scan_sqlite` finds databases outside the excludes, a vanished one is skipped with its line and exit 0, another open error fails; (5) a database whose sparse size exceeds the spool's free space stops the run with the spool line before any copy | Rust test lane | `test_sqlite_snapshot_is_atomic_and_checked`, `test_sqlite_snapshot_auto_uses_quick_check_for_large`, `test_unchanged_sqlite_source_reuses_previous_snapshot`, `test_damaged_or_missing_snapshot_is_redone`, `test_integrity_failure_keeps_previous_spool_snapshot_and_fails` |
| 4. One repository | `crates/backup/` | (1) the backup argv, the path list and the exclude file of section 6, the summary line; (2) the password only as `RESTIC_PASSWORD_FILE`, parent `RESTIC_*` dropped, the value in no argv or output, first-use key and init of a local repository; (3) a missing password file or restic, or restic older than 0.16, fails before any restic call; (4) a missing required state fails the run while the rest is backed up, a held lock refuses the run; (5) `manifest.json` and the removal of stale spool files | Rust test lane | `test_run_success_contract_and_restic_argv`, `test_missing_required_source_fails_but_backs_up_the_rest`, `test_missing_password_file_fails_before_restic`, `test_concurrent_run_is_refused` |
| 5. Preparation and command states | `crates/backup/` | (1) `pre` warns or fails by `fatal` and the backup still runs; (2) a command output within `max_mb` lands in the spool, a longer one, a non-zero exit, an empty output or a timeout fails and keeps the previous output; (3) `requires` skips a command; (4) the free-space check counts `max_mb` | Rust test lane | `test_pre_commands_fatal_and_warn`, `test_command_source_goes_to_spool_with_size_limit` |
| 6. Several repositories | `crates/backup/` | (1) with `copy_from` one `backup` and one `copy` of its snapshot id; (2) a failed copy gives a direct backup; (3) a failed source gives the next a direct backup and no copy; (4) a failed repository leaves the next backed up and fails the run; (5) the sftp options of section 8 | Rust test lane | `test_copy_from_repo_reads_disk_once`, `test_copy_failure_falls_back_to_direct_backup`, `test_copy_skipped_when_source_backup_failed`, `test_one_repo_failure_does_not_stop_the_other`, `test_sftp_repository_uses_key_batchmode_and_identities_only` |
| 7. `init`, retention, check | `crates/backup/` | (1) `init` leaves an existing repository and creates a missing one, with `--copy-chunker-params` from its source; (2) `forget` flags with `--tag nightly` and one `--keep-tag` per listed tag, after each repository's snapshot, none after a failed backup, a failed `forget` skipping `check`; (3) `--prune` and `--read-data-subset=n/28` only on `prune_weekday`; (4) a failed init of a new local copy target with its source's chunker parameters gives a plain init and a direct backup | Rust test lane | `test_init_copies_chunker_params_from_source`, `test_init_creates_only_missing_repositories`, `test_prune_day_adds_prune_and_read_data_subset` |
| 8. `restore`, `restore-test`, `snapshots` | `crates/backup/` | (1) `restore-test` equal, different, source changed after the snapshot, source missing; (2) its refusals; (3) restic's time with nanoseconds and offsets; (4) `restore` moves the copies by `manifest.json` and checks them, refuses a non-empty target | Rust test lane | `test_restore_test_compares_sha256`, `test_parse_restic_time_handles_nanoseconds` |
| 9. Release and install | `ci/release.sh`, `deploy/install.sh`, `deploy/backup.sh` (removed), `deploy/bootstrap.sh`, `ci/install_run.py`, `ci/bootstrap_run.py`, `ci/budgets.sh`, `.github/workflows/ci.yml`, AGENTS.md, README.md | (1) the release holds `paseka-backup`, static, answering `--version`; (2) `install.sh` installs it with the binaries, lists it in `--verify` and the install record, and no longer installs a script; (3) `bootstrap.sh` keeps no backup-script line and `--uninstall` removes the binary through the install record; (4) the size budget of section 13 | jobs `release` and `budgets` | none |
| 10. Unit and round trip | `deploy/systemd/paseka-backup.service`, `deploy/systemd/paseka-backup.timer`, `ci/backup_run.py`, `.github/workflows/ci.yml`, `docs/runbooks/backup-restore.md`, AGENTS.md, README.md | (1) the installed unit backs up synthetic paseka and qb state and a synthetic module manifest into a local repository and a second local one by `copy_from` while a WAL database is written, and its properties show section 12's values; (2) after the directories are deleted, `restore` gives every file its bytes and every database its rows and `integrity_check`, and `restore-test` passes and fails as section 10 says; (3) a second run reuses the unchanged copies, a database removed during the run is skipped; (4) three runs leave what the retention keeps, a `final-2026` snapshot kept; (5) the run's `VmHWM` within section 13 | job `systemd-units` | `test_wrapper_execs_under_idle_io_and_nice` |
| 11. Root output through `paseka-priv` | `crates/priv/src/policy.rs`, `crates/priv/src/wire.rs`, `crates/priv/src/serve.rs`, `crates/priv/src/child.rs`, `crates/priv/src/client.rs`, `crates/priv/tests/serve.rs`, `crates/priv/AGENTS.md`, `ci/priv_run.py` | (1) the policy accepts `stdout = "capture"` and `"caller"` and refuses another value with its line; (2) `paseka-priv run` of a `"caller"` command writes a 64 MiB output into the client's stdout pipe byte for byte, with `stdout_bytes` 0 in the reply and `"stdout":"caller"` in the audit line; (3) a `"caller"` call without a descriptor, or with one that is not a writable pipe or file, is refused `bad_stdout` and the command does not run; (4) a reader that closes the pipe early ends the child by `EPIPE` or `SIGPIPE` within the timeout; (5) `paseka-priv serve`'s `VmHWM` after a 64 MiB `"caller"` call stays within its budget | Rust test lane; job `budgets` (`ci/priv_run.py`) | none: the reference ran `sudo`; the state's own behaviour is carried in step 5 |
| 12. Root output from inside the installed unit on both host states | `deploy/bootstrap.sh` (`paseka-backup` in `client_units`), `ci/bootstrap_run.py`, `ci/backup_run.py`, `.github/workflows/ci.yml`, `docs/runbooks/backup-restore.md`; `deploy/systemd/system/client-no-userns.conf` byte for byte as it is | (1) `deploy/bootstrap.sh --profile system` installs `client-no-userns.conf` as `paseka-backup.service.d/90-system-engine.conf` beside the other clients' and `--uninstall` removes it (`ci/bootstrap_run.py root`); (2) with `paseka-priv.service` installed as root on a synthetic policy holding one `"caller"` command of 20 MiB of synthetic output, the installed `paseka-backup.service` under `kernel.apparmor_restrict_unprivileged_userns=1` with that drop-in ends `Result=success` with the command state's spool file holding those bytes; (3) the same without the drop-in fails that state with the connect refusal in its line, the case the drop-in exists for; (4) under `kernel.apparmor_restrict_unprivileged_userns=0` without the drop-in the unit runs in its own mount namespace and ends `Result=success` with the same bytes | job `systemd-units`: the step sets each state with `sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=1` and `=0`, as its user namespace step already does for `=0` | none |
| 13. Litestream config | `crates/backup/` | (0) with `enabled` absent a run copies the core's databases into the spool and gives them to restic, and `plan` and `litestream-config` say replication is off; with it `true`: (1) the core's databases of `paseka.toml` and a `replicate = true` state are listed by `plan` with their `file` replica, whose directory restic reads, or their `s3` replica under `litestream/` with the R2 entry, and not among the spool copies; (2) `litestream-config` prints them with the `[replication]` settings and only `${LITESTREAM_...}` references for keys, one line and exit 0 with none; (3) a run neither copies a replicated database nor gives restic its file, `-wal`, `-shm` or shadow directory, while another database of its directory is copied; (4) one refusal per key of `[replication]` and for `replicate` | Rust test lane | none |
| 14. Rows copy and the hive (sections 4.4, 7.5 and 10, amended 2026-12-07) | `crates/backup/`, `ci/backup_run.py`, `docs/runbooks/backup-restore.md` | (1) a rows copy rebuilds every storage class at its edges, rowids with gaps, `AUTOINCREMENT`, `WITHOUT ROWID`, generated columns, a column named `rowid`, indexes, a view, a trigger and the pragmas, and the rebuilt database dumps to the same bytes; (2) rows written once keep their bytes in the next copy; (3) a virtual table or an encoding other than UTF-8 is refused and leaves no file; (4) `copy` goes through `plan`, a run, fingerprint reuse, `manifest.json` and `restore`, and a text that cannot be rebuilt fails the restore with its line; (5) the core's manifest takes the hive of `hive.toml`, its trees are not walked, a bad value is a failure line, a module manifest naming a hive path keeps it; (6) with the real restic, a second run after 0.5 % more rows stores a small fraction of the rows copy | Rust test lane; job `systemd-units` (`ci/backup_run.py`) | none |
| 15. The budget (sections 4.2, 6 and 11, amended 2026-12-07 by ADR-0176) | `crates/backup/`, `crates/core/src/prompt.rs`, `contracts/c1-event.schema.json`, `ci/backup_run.py`, `docs/runbooks/backup-restore.md` | (1) every refusal of `[budget]` is its one line; (2) `plan` names the limits and the inbox, or why the inbox cannot be reached; (3) a night within budget prints nothing and publishes nothing; (4) a night over budget prints one line per limit with the paths that added most, publishes one `backup_warning` whose MAC verifies under the producer key and keeps exit 0; (5) an inbox that is down, answers another status, or a key open to others fails the run with its line; (6) with the real restic, the hive's second run over a 1 MiB budget names the rows copy first from restic's own bytes and its warning's MAC verifies | Rust test lane; job `systemd-units` (`ci/backup_run.py`) | none |

Not carried: `test_profile_config_loads_with_expected_policy` and
`test_profile_config_covers_everything_backup_sh_takes`. They read the owner's manifest and the
secretary's older script, both outside this repository; the card that switches the secretary's
backup compares `paseka-backup plan` with the reference's dry run on that manifest on the host.

## Consequences

- One more crate, one library crate, one release binary of at most 2 MiB; `deploy/backup.sh`
  goes. No new external crate.
- `paseka-priv`'s module-internal wire carries a file descriptor beside its request line, and a
  policy command may hand its stdout to the caller; the owner's policy decides which commands do.
- The owner's secretary can drop its own backup unit once its manifest, without its repositories
  and without the states the core's manifest now holds, lies under `backup.d` and `backup.toml`
  names its repositories with `host` set to its series' host: the same tag, host and grouping
  continue that series, and only the spool paths in the snapshots change.
- `backup.env` stops a v0.1.0-alpha host's backup until the owner moves its values; with no
  `backup.env` such a host goes on into the same local repository, its earlier snapshots outside
  the retention.
- A repository on the same disk still does not survive the host; sftp and rclone repositories
  now can, encrypted with restic's key only. ADR-0057 stays the plan for copies encrypted with the
  owner's keys.
- Every module path the account can read can be backed up, and every directory holding a WAL
  database outside `%S/paseka` needs its drop-in line, which `plan` prints.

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
