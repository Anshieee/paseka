//! A scratch account for the tests: a home, XDG directories apart from it, a module tree `srv`
//! and a `bin` directory first on `PATH` holding a fake `restic`, all under cargo's target tmp
//! directory.
#![allow(dead_code)]

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use paseka_backup::Dirs;
use rusqlite::Connection;

pub(crate) const BIN: &str = env!("CARGO_BIN_EXE_paseka-backup");
/// The synthetic key of [`Root::initialised`].
pub(crate) const KEY: &str = "synthetic-key-value-7f3a";
/// The snapshot id of the fake restic's backup summary.
pub(crate) const SNAPSHOT: &str = "0123456789abcdef0123456789abcdef";
/// The time of the fake restic's snapshot listing, with nanoseconds and an offset.
pub(crate) const SNAPSHOT_TIME: &str = "2026-01-02T03:04:05.123456789+02:00";
/// [`SNAPSHOT_TIME`] in seconds and nanoseconds since 1970-01-01T00:00:00Z.
pub(crate) const SNAPSHOT_UTC: (u64, u32) = (1_767_315_845, 123_456_789);
/// The run's line of that summary.
pub(crate) const SUMMARY: &str = "files_new=3 files_changed=1 files_unmodified=2 dirs_new=4 dirs_changed=0 data_added=1234 data_added_packed=567 total_files_processed=6 total_bytes_processed=4321 total_duration=0.5 snapshot_id=0123456789abcdef0123456789abcdef";

pub(crate) struct Root {
    pub(crate) path: PathBuf,
    pub(crate) dirs: Dirs,
    /// Module state outside the home.
    pub(crate) srv: PathBuf,
    /// First on `PATH` of [`Root::run`].
    pub(crate) bin: PathBuf,
    /// Where the fake restic records each call `n` as `argv-<n>` and `env-<n>`.
    pub(crate) calls: PathBuf,
    /// The tree of the fake restic's snapshot, its absolute paths below this directory.
    pub(crate) store: PathBuf,
    /// Where the fake litestream records each call `n` as `argv-<n>`, `env-<n>` and, given a
    /// `-config`, `config-<n>` and its mode `mode-<n>`.
    pub(crate) litestream_calls: PathBuf,
}

impl Root {
    pub(crate) fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "paseka-backup-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        let dirs = Dirs {
            home: path.join("home"),
            config: path.join("xdg-config"),
            state: path.join("xdg-state"),
            cache: path.join("xdg-cache"),
            paseka_toml: path.join("xdg-config/paseka/paseka.toml"),
        };
        for dir in [&dirs.home, &dirs.config, &dirs.state, &dirs.cache] {
            fs::create_dir_all(dir).expect("mkdir");
        }
        let root = Self {
            srv: path.join("srv"),
            bin: path.join("bin"),
            calls: path.join("restic-calls"),
            store: path.join("snapshot"),
            litestream_calls: path.join("litestream-calls"),
            path,
            dirs,
        };
        fs::create_dir_all(&root.srv).expect("mkdir srv");
        fs::create_dir_all(&root.calls).expect("mkdir calls");
        fs::create_dir_all(&root.litestream_calls).expect("mkdir litestream calls");
        root.fake_restic(&root.bin, "0.16.4");
        root.fake_litestream(&root.bin, "v0.3.14");
        root
    }

    /// Writes the fake restic of `version` into `dir`.
    pub(crate) fn fake_restic(&self, dir: &Path, version: &str) {
        let script = FAKE_RESTIC
            .replace("@CALLS@", &s(&self.calls))
            .replace("@STORE@", &s(&self.store))
            .replace("@VERSION@", version);
        let path = dir.join("restic");
        write(&path, script);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    /// Writes the fake litestream answering `version` with `version` into `dir`.
    pub(crate) fn fake_litestream(&self, dir: &Path, version: &str) {
        let script = FAKE_LITESTREAM
            .replace("@CALLS@", &s(&self.litestream_calls))
            .replace("@VERSION@", version);
        let path = dir.join("litestream");
        write(&path, script);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    /// Writes into `bin` a `systemctl` whose `show` prints `NRestarts=<restarts>` and
    /// `ActiveState=<active>`, as `systemctl --user show UNIT --property=ActiveState,NRestarts`
    /// does.
    pub(crate) fn fake_systemctl(&self, active: &str, restarts: u64) {
        let path = self.bin.join("systemctl");
        write(
            &path,
            format!(
                "#!/bin/sh\ncase \" $* \" in *\" show \"*) ;; *) echo \"fake systemctl: $*\" >&2; exit 2 ;; esac\n\
                 printf 'NRestarts=%s\\nActiveState=%s\\n' '{restarts}' '{active}'\n"
            ),
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    /// The argv of each call of the fake litestream, in order.
    pub(crate) fn litestream_calls(&self) -> Vec<Vec<String>> {
        let mut calls = Vec::new();
        while let Ok(argv) = fs::read_to_string(
            self.litestream_calls
                .join(format!("argv-{}", calls.len() + 1)),
        ) {
            calls.push(argv.lines().map(str::to_owned).collect());
        }
        calls
    }

    /// A file the fake litestream recorded for its call `n`, from 1.
    pub(crate) fn litestream_recorded(&self, name: &str, n: usize) -> String {
        fs::read_to_string(self.litestream_calls.join(format!("{name}-{n}"))).expect("recorded")
    }

    /// The argv of each call of the fake restic, in order.
    pub(crate) fn restic_calls(&self) -> Vec<Vec<String>> {
        let mut calls = Vec::new();
        while let Ok(argv) =
            fs::read_to_string(self.calls.join(format!("argv-{}", calls.len() + 1)))
        {
            calls.push(argv.lines().map(str::to_owned).collect());
        }
        calls
    }

    /// A file the fake restic recorded for its call `n`, from 1.
    pub(crate) fn recorded(&self, name: &str, n: usize) -> String {
        fs::read_to_string(self.calls.join(format!("{name}-{n}"))).expect("recorded")
    }

    /// The lines of a file the fake restic recorded for its call `n`, from 1.
    pub(crate) fn recorded_lines(&self, name: &str, n: usize) -> Vec<String> {
        self.recorded(name, n).lines().map(str::to_owned).collect()
    }

    /// The paths the last `restic backup` call got in its list.
    pub(crate) fn last_files_from(&self) -> Vec<String> {
        let n = (1..=self.restic_calls().len())
            .rev()
            .find(|n| self.calls.join(format!("files-from-{n}")).exists())
            .expect("a backup call");
        self.recorded_lines("files-from", n)
    }

    /// Where the absolute `path` lies in the fake restic's snapshot.
    pub(crate) fn stored(&self, path: &Path) -> PathBuf {
        self.store.join(path.strip_prefix("/").expect("absolute"))
    }

    /// The default spool.
    pub(crate) fn spool(&self) -> PathBuf {
        self.dirs.cache.join("paseka-backup/spool")
    }

    /// The default repository.
    pub(crate) fn repo(&self) -> PathBuf {
        self.dirs.data().join("repo")
    }

    /// The default password file.
    pub(crate) fn password(&self) -> PathBuf {
        self.dirs.data().join("password")
    }

    /// An existing repository and its key, so that a run is not the first use.
    pub(crate) fn initialised(&self) {
        write(&self.repo().join("config"), "");
        write(&self.password(), KEY);
    }

    /// `backup.toml` without the core's manifest, `backup` added to its `[backup]`, and the one
    /// manifest `m.toml` holding `states`.
    pub(crate) fn without_core(&self, backup: &str, states: &str) {
        self.backup_toml(&format!("[backup]\ncore = false\n{backup}"));
        self.manifest("m.toml", states);
    }

    /// The stash of this account, at its default directory under the state home.
    pub(crate) fn stash(&self) -> paseka_stash::Store {
        paseka_stash::Store::new(self.dirs.state.join(paseka_stash::STATE_SUBDIR))
    }

    /// Saves the secret `name` with `value` into [`Root::stash`].
    pub(crate) fn put_secret(&self, name: &str, value: &str) {
        let secret = paseka_stash::Secret {
            name: name.to_owned(),
            comment: String::new(),
            value: value.to_owned(),
        };
        self.stash().put(&secret, 1).expect("stash put");
    }

    pub(crate) fn backup_toml(&self, text: &str) -> PathBuf {
        let path = self.dirs.backup_toml();
        write(&path, text);
        path
    }

    pub(crate) fn manifest(&self, name: &str, text: &str) -> PathBuf {
        let path = self.dirs.manifest_dir().join(name);
        write(&path, text);
        path
    }

    /// `paseka-backup ARGS` in this account's environment and nothing else.
    pub(crate) fn run(&self, args: &[&str]) -> Output {
        self.run_with(args, &[])
    }

    /// [`Root::run`] with the variables `env` added or replaced.
    pub(crate) fn run_with(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut command = self.command(args);
        command
            .envs(env.iter().copied())
            .output()
            .expect("run paseka-backup")
    }

    /// `paseka-backup ARGS` in this account's environment and nothing else, not yet run.
    pub(crate) fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(BIN);
        command.args(args).env_clear().envs(self.env());
        command
    }

    /// This account's environment: `HOME`, the XDG directories and `PATH` with `bin` first.
    pub(crate) fn env(&self) -> Vec<(OsString, OsString)> {
        let mut path = self.bin.clone().into_os_string();
        path.push(":/usr/bin:/bin");
        [
            ("HOME", self.dirs.home.clone().into_os_string()),
            ("XDG_CONFIG_HOME", self.dirs.config.clone().into_os_string()),
            ("XDG_STATE_HOME", self.dirs.state.clone().into_os_string()),
            ("XDG_CACHE_HOME", self.dirs.cache.clone().into_os_string()),
            ("PATH", path),
        ]
        .map(|(name, value)| (OsString::from(name), value))
        .to_vec()
    }

    /// [`Root::restic_calls`] as on a day that is not the prune day: without `--prune` and the
    /// sampled data check, which only the prune day adds.
    pub(crate) fn restic_calls_any_day(&self) -> Vec<Vec<String>> {
        self.restic_calls()
            .into_iter()
            .filter(|call| !call.iter().any(|a| a.starts_with("--read-data-subset=")))
            .map(|call| call.into_iter().filter(|a| a != "--prune").collect())
            .collect()
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// The run's `restic backup` arguments after its repository options.
pub(crate) fn backup_args(root: &Root, host: &str) -> Vec<String> {
    let spool = root.spool();
    [
        "backup",
        "--json",
        "--files-from-verbatim",
        &s(&spool.join(".files-from")),
        "--exclude-file",
        &s(&spool.join(".excludes")),
        "--tag",
        "nightly",
        "--host",
        host,
        "--group-by",
        "host,tags",
        "--compression",
        "auto",
        "--retry-lock",
        "10m",
    ]
    .map(str::to_owned)
    .to_vec()
}

/// A restic call on the default repository with `args`.
pub(crate) fn on_repo(root: &Root, args: &[String]) -> Vec<String> {
    let mut call = vec!["--repo".to_owned(), s(&root.repo())];
    call.extend_from_slice(args);
    call
}

/// The arguments of `forget` with the default retention of `host` and `keep_tags`, without the
/// prune day's `--prune`.
pub(crate) fn forget_args(host: &str, keep_tags: &[&str]) -> Vec<String> {
    let mut args = [
        "forget",
        "--tag",
        "nightly",
        "--host",
        host,
        "--group-by",
        "host,tags",
        "--keep-daily",
        "7",
        "--keep-weekly",
        "4",
        "--keep-monthly",
        "6",
    ]
    .map(str::to_owned)
    .to_vec();
    for tag in keep_tags {
        args.extend(["--keep-tag".to_owned(), (*tag).to_owned()]);
    }
    args.extend(["--retry-lock".to_owned(), "10m".to_owned()]);
    args
}

/// The arguments of the `unlock` before a repository's `forget`.
pub(crate) fn unlock_args() -> Vec<String> {
    vec!["unlock".to_owned()]
}

/// The arguments of the plain `check`.
pub(crate) fn check_args() -> Vec<String> {
    ["check", "--retry-lock", "10m"].map(str::to_owned).to_vec()
}

/// `path` as the binary prints it.
pub(crate) fn s(path: &Path) -> String {
    path.display().to_string()
}

/// The stdout lines of a run.
pub(crate) fn stdout(out: &Output) -> Vec<String> {
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The stderr of a run as text.
pub(crate) fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// `path` with `suffix` appended to its file name.
pub(crate) fn side(path: &Path, suffix: &str) -> PathBuf {
    let mut side = path.as_os_str().to_owned();
    side.push(suffix);
    PathBuf::from(side)
}

/// Writes `text` to `path`, making its parents.
pub(crate) fn write(path: &Path, text: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, text).expect("write");
}

/// A `[[state]]` of module `example` at `path` of `kind`, then the keys `extra`.
pub(crate) fn state(path: &Path, kind: &str, extra: &str) -> String {
    format!(
        "[[state]]\nmodule = \"example\"\npath = \"{}\"\nkind = \"{kind}\"\n{extra}",
        s(path)
    )
}

/// A database of `journal` mode with a table `items`, an index on `body` and `rows` rows.
pub(crate) fn make_db(path: &Path, journal: &str, rows: i64) {
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    let conn = Connection::open(path).expect("open");
    conn.query_row(&format!("PRAGMA journal_mode = {journal}"), [], |_| Ok(()))
        .expect("journal mode");
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS items (id INTEGER PRIMARY KEY, body TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS items_body ON items (body);",
    )
    .expect("schema");
    add_rows(&conn, rows);
}

/// Adds `rows` rows to `items` in one transaction.
pub(crate) fn add_rows(conn: &Connection, rows: i64) {
    let start: i64 = conn
        .query_row("SELECT count(*) FROM items", [], |r| r.get(0))
        .expect("count");
    conn.execute_batch("BEGIN").expect("begin");
    for i in start + 1..=start + rows {
        conn.execute(
            "INSERT INTO items (id, body) VALUES (?1, ?2)",
            (i, format!("body-{i:04}")),
        )
        .expect("insert");
    }
    conn.execute_batch("COMMIT").expect("commit");
}

pub(crate) const ENDPOINT: &str =
    "https://0123456789abcdef0123456789abcdef.r2.cloudflarestorage.com";
pub(crate) const KEY_ID: &str = "synthid0000";
pub(crate) const S3_SECRET: &str = "r2-secret-0000";

/// The core's archive and journal under the state home, named by `paseka.toml`, and a third
/// database beside the archive that nothing replicates.
pub(crate) struct Core {
    pub(crate) archive: PathBuf,
    pub(crate) journal: PathBuf,
    pub(crate) inbox: PathBuf,
}

pub(crate) fn core(root: &Root) -> Core {
    let state = root.dirs.state.join("paseka");
    let core = Core {
        archive: state.join("memory/memory.archive"),
        journal: state.join("engine/journal.sqlite3"),
        inbox: state.join("memory/inbox.sqlite3"),
    };
    for db in [&core.archive, &core.journal, &core.inbox] {
        make_db(db, "WAL", 2);
    }
    write(
        &state.join("memory/.memory.archive-litestream/generations/0a/wal/00000000.wal"),
        "wal frames",
    );
    write(
        &root.dirs.paseka_toml,
        format!(
            "[engine]\njournal = \"{}\"\n\n[memory]\narchive = \"{}\"\n",
            s(&core.journal),
            s(&core.archive)
        ),
    );
    core
}

/// `backup.toml` turning replication on.
pub(crate) fn enable(root: &Root) {
    root.backup_toml("[replication]\nenabled = true\n");
}

/// The stash entry of the R2 target as `paseka-tg` writes it.
pub(crate) fn put_r2_entry(root: &Root) {
    let entry = serde_json::json!({
        "endpoint": ENDPOINT,
        "bucket": "paseka-example",
        "access_key_id": KEY_ID,
        "secret_access_key": S3_SECRET,
    });
    root.put_secret("CLOUDFLARE_R2_BACKUP", &entry.to_string());
}

/// A litestream that records its argv, its environment and the config file of `-config` with its
/// mode, and answers `version`, `replicate`, `restore` and `generations` as Litestream 0.3 does.
/// `replicate` prints one line and exits `FAKE_LITESTREAM_EXIT`; with `FAKE_LITESTREAM_UNTIL_STOPPED`
/// set it writes `replicating` beside its calls and runs until a SIGTERM, which it answers as
/// Litestream 0.3.14 does when its closing checkpoint is cancelled: it writes `stopped` and exits
/// 1. `restore` copies the database of its last argument with its `-wal` file, when it has one, to
/// `-o`, making its directory; with
/// `-timestamp` before `FAKE_LITESTREAM_START` or after `FAKE_LITESTREAM_END`, compared as text, it
/// answers that no backup matches, and it fails when `FAKE_LITESTREAM_FAIL_RESTORE` is set.
/// `generations` lists one generation from `FAKE_LITESTREAM_START` to `FAKE_LITESTREAM_END`, or
/// prints `FAKE_LITESTREAM_GENERATIONS` when that is set.
const FAKE_LITESTREAM: &str = r#"#!/bin/sh
calls='@CALLS@'
n=1
while [ -e "$calls/argv-$n" ]; do n=$((n + 1)); done
for arg in "$@"; do printf '%s\n' "$arg"; done > "$calls/argv-$n"
env > "$calls/env-$n"
cmd=$1
shift
config= out= ts= prev= db=
for arg in "$@"; do
  [ "$prev" = -config ] && config=$arg
  [ "$prev" = -o ] && out=$arg
  [ "$prev" = -timestamp ] && ts=$arg
  prev=$arg
  db=$arg
done
if [ -n "$config" ]; then
  cp "$config" "$calls/config-$n" || exit 1
  stat -c %a "$config" > "$calls/mode-$n"
fi
start=${FAKE_LITESTREAM_START:-2026-01-02T00:00:00Z}
end=${FAKE_LITESTREAM_END:-2026-01-02T01:00:00Z}
case $cmd in
version)
  echo "@VERSION@" ;;
replicate)
  echo "fake litestream: replicating"
  if [ -n "${FAKE_LITESTREAM_UNTIL_STOPPED:-}" ]; then
    trap 'echo "level=ERROR msg=\"failed to run\" error=\"checkpoint: mode=PASSIVE err=release read lock: context canceled\"" >&2; echo TERM > "$calls/stopped"; exit 1' TERM
    : > "$calls/replicating"
    while :; do sleep 0.05; done
  fi
  exit "${FAKE_LITESTREAM_EXIT:-0}" ;;
restore)
  if [ -n "${FAKE_LITESTREAM_FAIL_RESTORE:-}" ]; then
    echo 'time=2026-01-02T03:04:05Z level=ERROR msg="failed to run" error="cannot read the replica"' >&2
    exit 1
  fi
  if [ -n "$ts" ] && { expr "$ts" \< "$start" >/dev/null || expr "$ts" \> "$end" >/dev/null; }; then
    echo 'time=2026-01-02T03:04:05Z level=ERROR msg="failed to run" error="no matching backups found"' >&2
    exit 1
  fi
  echo "time=2026-01-02T03:04:05Z level=INFO msg=\"restoring snapshot\""
  mkdir -p "$(dirname "$out")" && cp "$db" "$out" || exit 1
  if [ -e "$db-wal" ]; then cp "$db-wal" "$out-wal" || exit 1; fi ;;
generations)
  if [ -n "${FAKE_LITESTREAM_GENERATIONS+set}" ]; then
    printf '%s\n' "$FAKE_LITESTREAM_GENERATIONS"
    exit 0
  fi
  echo "name  generation        lag  start  end"
  echo "file  0123456789abcdef  1s   $start  $end" ;;
*)
  echo "fake litestream: unknown command $cmd" >&2
  exit 2 ;;
esac
"#;

/// A restic that records its argv and environment and answers `version`, `cat config`, `init`,
/// `backup`, `copy`, `unlock`, `forget` and `check` as restic 0.16 does. Every call but `version`
/// needs a readable password file. `cat config` exits 0 for a local url holding a `config` and a
/// remote one, unless the remote one is in the blank-separated `FAKE_RESTIC_NEW_REPOS` and no
/// `init` of it ran; `init` makes a local one's `config` and fails with `--copy-chunker-params`
/// when `FAKE_RESTIC_FAIL_CHUNKER` is set. `backup` keeps copies of its two lists and needs a local
/// repository's `config`; `FAKE_RESTIC_EXIT` is its exit code. `cat config`, `init` and `backup`
/// fail for a url in the blank-separated `FAKE_RESTIC_FAIL_REPOS`. `copy` fails when
/// `FAKE_RESTIC_FAIL_COPY` is set; `FAKE_RESTIC_UNLOCK_EXIT`, `FAKE_RESTIC_FORGET_EXIT` and
/// `FAKE_RESTIC_CHECK_EXIT` are the exit codes of `unlock`, `forget` and `check`. While the file
/// `FAKE_RESTIC_STALE_LOCK` names exists, the repository holds a stale exclusive lock: `backup`,
/// `copy`, `forget` and `check` fail as restic does on it, and `unlock` removes the file.
/// `snapshots --json` lists one snapshot of the `--host` at [`SNAPSHOT_TIME`], none when
/// `FAKE_RESTIC_NO_SNAPSHOT` is set; `FAKE_RESTIC_SNAPSHOTS_EXIT` is its exit code. `restore`
/// copies the snapshot's tree, `@STORE@`, into `--target`, or only each `--include` pattern's
/// path, restic's `\` escapes removed, and fails when `FAKE_RESTIC_FAIL_RESTORE` is set.
const FAKE_RESTIC: &str = r#"#!/bin/sh
calls='@CALLS@'
n=1
while [ -e "$calls/argv-$n" ]; do n=$((n + 1)); done
for arg in "$@"; do printf '%s\n' "$arg"; done > "$calls/argv-$n"
env > "$calls/env-$n"
repo=
while :; do
  case $1 in
  --repo) repo=$2; shift 2 ;;
  -o) shift 2 ;;
  *) break ;;
  esac
done
cmd=$1
shift
if [ "$cmd" != version ]; then
  [ -r "$RESTIC_PASSWORD_FILE" ] || { echo "Fatal: no password file" >&2; exit 1; }
fi
case $cmd in cat|init|backup)
  case " ${FAKE_RESTIC_FAIL_REPOS:-} " in
  *" $repo "*) echo "Fatal: unable to open repository at $repo" >&2; exit 1 ;;
  esac ;;
esac
case $cmd in backup|copy|forget|check)
  if [ -n "${FAKE_RESTIC_STALE_LOCK:-}" ] && [ -e "$FAKE_RESTIC_STALE_LOCK" ]; then
    echo "repo already locked, waiting up to 10m0s for the lock" >&2
    echo "unable to create lock in backend: repository is already locked exclusively by PID 4242 on example-host by example (UID 1000, GID 1000)" >&2
    echo "lock was created at 2026-01-01 03:00:00 (10h0m0s ago)" >&2
    echo "storage ID 0123abcd" >&2
    echo "the \`unlock\` command can be used to remove stale locks" >&2
    exit 1
  fi ;;
esac
case $cmd in
version)
  echo "restic @VERSION@ compiled with go1.22.2 on linux/amd64" ;;
cat)
  case $repo in /*) [ -e "$repo/config" ] || { echo "Fatal: unable to open config file: no such file or directory" >&2; exit 1; } ;; esac
  case " ${FAKE_RESTIC_NEW_REPOS:-} " in *" $repo "*)
    grep -qxF "$repo" "$calls/initialised" 2>/dev/null || { echo "Fatal: repository does not exist" >&2; exit 10; } ;;
  esac
  echo '{"version":2,"id":"0123abcd","chunker_polynomial":"3dea92648f6e83"}' ;;
init)
  case " $* " in *" --copy-chunker-params "*)
    if [ -n "${FAKE_RESTIC_FAIL_CHUNKER:-}" ]; then
      echo "Fatal: unable to open source repository" >&2
      exit 1
    fi ;;
  esac
  case $repo in /*) mkdir -p "$repo" && : > "$repo/config" || exit 1 ;; *) printf '%s\n' "$repo" >> "$calls/initialised" ;; esac
  echo "created restic repository 0123abcd at $repo" ;;
backup)
  case $repo in /*) [ -e "$repo/config" ] || { echo "Fatal: unable to open config file" >&2; exit 1; } ;; esac
  verbose=
  while [ $# -gt 0 ]; do
    case $1 in
    --files-from-verbatim) cp "$2" "$calls/files-from-$n"; shift ;;
    --exclude-file) cp "$2" "$calls/excludes-$n"; shift ;;
    --verbose=2) verbose=1 ;;
    esac
    shift
  done
  echo '{"message_type":"status","percent_done":0.5}'
  echo 'using parent snapshot 89abcdef'
  if [ -n "$verbose" ] && [ -n "${FAKE_RESTIC_VERBOSE:-}" ]; then
    cat "$FAKE_RESTIC_VERBOSE"
  fi
  if [ "${FAKE_RESTIC_EXIT:-0}" = 3 ]; then
    echo '{"message_type":"error","error":{"message":"permission denied"},"during":"archival","item":"/srv/example/locked"}' >&2
  fi
  if [ -n "${FAKE_RESTIC_SUMMARY:-}" ]; then
    printf '%s\n' "$FAKE_RESTIC_SUMMARY"
  else
    echo '{"message_type":"summary","files_new":3,"files_changed":1,"files_unmodified":2,"dirs_new":4,"dirs_changed":0,"data_added":1234,"data_added_packed":567,"total_files_processed":6,"total_bytes_processed":4321,"total_duration":0.5,"snapshot_id":"0123456789abcdef0123456789abcdef"}'
  fi
  exit "${FAKE_RESTIC_EXIT:-0}" ;;
copy)
  if [ -n "${FAKE_RESTIC_FAIL_COPY:-}" ]; then
    echo "Fatal: unable to open source repository" >&2
    exit 1
  fi
  echo "snapshot 01234567 of [/srv/example] at 2026-01-01 00:00:00 +0000 UTC)"
  echo "  copy started, this may take a while..."
  echo "snapshot fedcba98 saved" ;;
unlock)
  if [ -n "${FAKE_RESTIC_UNLOCK_EXIT:-}" ]; then
    echo "Fatal: unable to open repository at $repo" >&2
    exit "$FAKE_RESTIC_UNLOCK_EXIT"
  fi
  if [ -n "${FAKE_RESTIC_STALE_LOCK:-}" ]; then rm -f "$FAKE_RESTIC_STALE_LOCK"; fi
  echo "successfully removed 1 locks" ;;
forget)
  echo "Applying Policy: keep daily, weekly and monthly snapshots"
  echo "keep 1 snapshots:"
  exit "${FAKE_RESTIC_FORGET_EXIT:-0}" ;;
check)
  echo "no errors were found"
  exit "${FAKE_RESTIC_CHECK_EXIT:-0}" ;;
snapshots)
  host= json= prev=
  for arg in "$@"; do
    [ "$prev" = --host ] && host=$arg
    [ "$arg" = --json ] && json=1
    prev=$arg
  done
  if [ -n "$json" ]; then
    if [ -n "${FAKE_RESTIC_NO_SNAPSHOT:-}" ]; then
      echo '[]'
    else
      printf '[{"time":"2026-01-02T03:04:05.123456789+02:00","tree":"fedcba98","paths":["/srv/example"],"hostname":"%s","tags":["nightly"],"id":"0123456789abcdef0123456789abcdef","short_id":"01234567"}]\n' "$host"
    fi
  else
    echo "ID        Time                 Host          Tags"
    echo "01234567  2026-01-02 03:04:05  example-host  nightly"
  fi
  exit "${FAKE_RESTIC_SNAPSHOTS_EXIT:-0}" ;;
restore)
  if [ -n "${FAKE_RESTIC_FAIL_RESTORE:-}" ]; then
    echo "Fatal: unable to open repository" >&2
    exit 1
  fi
  store='@STORE@' target= include= prev=
  for arg in "$@"; do
    [ "$prev" = --target ] && target=$arg
    [ "$arg" = --include ] && include=1
    prev=$arg
  done
  echo "restoring snapshot $1 to $target"
  mkdir -p "$target" || exit 1
  if [ -z "$include" ]; then
    cp -R "$store/." "$target/" || exit 1
  else
    prev=
    for arg in "$@"; do
      if [ "$prev" = --include ]; then
        path=$(printf '%s\n' "$arg" | sed 's/\\\(.\)/\1/g')
        if [ -e "$store$path" ]; then
          mkdir -p "$target$(dirname "$path")" && cp "$store$path" "$target$path" || exit 1
        fi
      fi
      prev=$arg
    done
  fi ;;
*)
  echo "fake restic: unknown command $cmd" >&2
  exit 2 ;;
esac
"#;
