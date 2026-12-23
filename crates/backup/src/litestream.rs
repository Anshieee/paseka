//! Litestream as a child process (ADR-0118 section 16): `replicate` and `replica-restore`. It is
//! found as restic is, v0.3.14 or a later 0.3, reads the config of `litestream-config` from a
//! private file under the cache directory, and gets the R2 keys and the age identity and recipient
//! only in its environment.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{self, DirBuilder, File};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use rusqlite::{Connection, OpenFlags};

use crate::child::{self, KEEP, Lines, Stderr, printable};
use crate::config::{Config, R2, Replicated};
use crate::replicate::{
    self, ENV_ACCESS_KEY_ID, ENV_AGE_IDENTITY, ENV_AGE_RECIPIENT, ENV_SECRET_ACCESS_KEY, OFF,
};
use crate::restic::{ended, find_program, parse_dotted};
use crate::restore::{Utc, parse_restic_time};
use crate::run::Report;
use crate::spool::write_atomic;
use crate::{Dirs, age, shown, sqlite, unwritable};

/// The oldest Litestream accepted; a later one must keep its major and minor version.
pub const MIN_VERSION: (u64, u64, u64) = (0, 3, 14);
/// Litestream's answer when no generation of the replica holds the requested time.
pub const NO_MATCH: &str = "no matching backups found";
/// The SQLite header's write and read versions of a WAL database, at bytes 18 and 19.
const WAL_VERSIONS: [u8; 2] = [2, 2];

/// Litestream with its environment and the config file it reads.
pub(crate) struct Litestream {
    pub(crate) program: PathBuf,
    env: Vec<(OsString, OsString)>,
    config: PathBuf,
}

/// `paseka-backup replicate`: checks that every replicated database is in WAL mode, then runs
/// `litestream replicate` and waits for it. Returns the exit code of a refusal, 0 when Litestream
/// exits 0 and 1 when it fails.
///
/// It stays Litestream's parent with the default action of SIGTERM and SIGINT, so a stop of the
/// unit, which signals every process of its control group, ends this process by the signal, a
/// clean stop to systemd, while Litestream gets the same signal and ships its last WAL segments.
/// Litestream 0.3.14 exits 1 when its closing checkpoint is cancelled at a stop (issue #943); as
/// the unit's main process that exit would fail the unit and start its `OnFailure=` alert.
pub fn replicate(
    config: &Config,
    dirs: &Dirs,
    parent: &[(OsString, OsString)],
    mut out: impl Write,
) -> u8 {
    let step = "replicate";
    let prepared = refuse_off(config, step).and_then(|()| {
        for db in &config.replication.databases {
            wal_mode(db)?;
        }
        prepare(config, dirs, parent, step)
    });
    let litestream = match prepared {
        Ok(litestream) => litestream,
        Err(line) => {
            eprintln!("{line}");
            return 1;
        }
    };
    let mut report = Report::new(&mut out);
    report.line(format_args!(
        "replicate: {} databases by {}, config {}",
        config.replication.databases.len(),
        shown(&litestream.program),
        shown(&litestream.config)
    ));
    report.flush();
    if report.failures() > 0 {
        return 1;
    }
    let status = litestream
        .command()
        .arg("replicate")
        .arg("-config")
        .arg(&litestream.config)
        .status();
    match status {
        Ok(status) if status.success() => 0,
        Ok(status) => {
            eprintln!(
                "paseka-backup: replicate: {} {}",
                shown(&litestream.program),
                ended(status)
            );
            1
        }
        Err(e) => {
            eprintln!(
                "paseka-backup: replicate: {} cannot be run: {e}",
                shown(&litestream.program)
            );
            1
        }
    }
}

/// `paseka-backup replica-restore DB OUTPUT [TIME]`: `litestream restore` of the replicated `db`
/// into the absent `output`, at `time` or the latest position, then `integrity_check` of it and its
/// WAL checkpointed into it, leaving no `-wal` or `-shm` file.
/// A time after the replica's last segment restores the latest position with one line.
/// Returns the exit code.
pub fn replica_restore(
    config: &Config,
    dirs: &Dirs,
    parent: &[(OsString, OsString)],
    db: &Path,
    output: &Path,
    time: Option<&str>,
    out: impl Write,
) -> u8 {
    let mut report = Report::new(out);
    match restore_checked(config, dirs, parent, db, output, time, &mut report) {
        Ok(()) => {}
        Err(line) => report.fail(line),
    }
    report.flush();
    u8::from(report.failures() > 0)
}

fn restore_checked(
    config: &Config,
    dirs: &Dirs,
    parent: &[(OsString, OsString)],
    db: &Path,
    output: &Path,
    time: Option<&str>,
    report: &mut Report<impl Write>,
) -> Result<(), String> {
    let step = "replica-restore";
    refuse_off(config, step)?;
    let fail = |reason: String| format!("paseka-backup: {step}: {reason}");
    let at = time
        .map(|text| {
            parse_restic_time(text)
                .map(|utc| (text, utc))
                .ok_or_else(|| fail(format!("{text} is not an RFC 3339 time")))
        })
        .transpose()?;
    if !config.replication.databases.iter().any(|d| d.path == db) {
        return Err(fail(format!(
            "{} is not a replicated database; plan lists them",
            shown(db)
        )));
    }
    match output.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Ok(_) => return Err(fail(format!("{} exists", shown(output)))),
        Err(e) => return Err(fail(format!("{} cannot be read: {e}", shown(output)))),
    }
    let litestream = prepare(config, dirs, parent, step)?;
    let mut position = match at {
        Some((text, _)) => format!("at {text}"),
        None => "latest".to_owned(),
    };
    let first = litestream.restore(db, output, at.map(|(text, _)| text))?;
    if !first.success {
        let (Some((text, utc)), true) = (at, first.no_match()) else {
            return Err(first.failure(report, step));
        };
        match litestream.last_end(db, step)? {
            Some(end) if utc >= end => {}
            _ => return Err(first.failure(report, step)),
        }
        report.line(format_args!(
            "replica-restore: {}: the replica ends before {text}; restoring its latest position",
            shown(db)
        ));
        let latest = litestream.restore(db, output, None)?;
        if !latest.success {
            return Err(latest.failure(report, step));
        }
        "latest".clone_into(&mut position);
    }
    self_contained(output).map_err(|reason| fail(format!("{} {reason}", shown(output))))?;
    report.line(format_args!(
        "replica-restore: {} -> {} ({position}): integrity_check ok",
        shown(db),
        shown(output)
    ));
    Ok(())
}

/// `integrity_check` of the restored `output`, then its WAL checkpointed into it and the connection
/// closed. A `-wal` that still holds frames afterwards is an error; an empty one and the `-shm` are
/// removed, so that `output` alone holds the database.
fn self_contained(output: &Path) -> Result<(), String> {
    let conn = Connection::open_with_flags(
        output,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("cannot be opened: {e}"))?;
    sqlite::checked(&conn, "integrity_check")
        .map_err(|reason| format!("integrity_check {reason}"))?;
    let busy: i64 = conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
        .map_err(|e| format!("wal_checkpoint cannot run: {e}"))?;
    if busy != 0 {
        return Err("wal_checkpoint was blocked by another connection".to_owned());
    }
    conn.close()
        .map_err(|(_, e)| format!("cannot be closed: {e}"))?;
    let side = |suffix: &str| {
        let mut path = output.as_os_str().to_owned();
        path.push(suffix);
        PathBuf::from(path)
    };
    let wal = side("-wal");
    match wal.metadata() {
        Ok(meta) if meta.len() > 0 => {
            return Err(format!(
                "leaves {} with {} bytes after its checkpoint",
                shown(&wal),
                meta.len()
            ));
        }
        Err(e) if e.kind() != ErrorKind::NotFound => {
            return Err(format!("leaves {} that cannot be read: {e}", shown(&wal)));
        }
        _ => {}
    }
    for path in [wal, side("-shm")] {
        match fs::remove_file(&path) {
            Err(e) if e.kind() != ErrorKind::NotFound => {
                return Err(format!(
                    "leaves {} that cannot be removed: {e}",
                    shown(&path)
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// The one line of a command refused while `[replication] enabled` is false.
pub(crate) fn refuse_off(config: &Config, step: &str) -> Result<(), String> {
    if config.replication.enabled {
        Ok(())
    } else {
        Err(format!("paseka-backup: {step}: {OFF}"))
    }
}

/// Litestream ready to run: replication on with a database, the age key read, the program found
/// and its version checked, and the config written.
pub(crate) fn prepare(
    config: &Config,
    dirs: &Dirs,
    parent: &[(OsString, OsString)],
    step: &str,
) -> Result<Litestream, String> {
    refuse_off(config, step)?;
    let yaml = replicate::litestream_config(config)?;
    if config.replication.databases.is_empty() {
        return Err(format!("paseka-backup: {step}: no database is replicated"));
    }
    let key = age::read_key(&config.age_key())?;
    let (program, path) = find_program(dirs, parent, "litestream")?;
    let mut env: Vec<(OsString, OsString)> = parent
        .iter()
        .filter(|(k, _)| k != "PATH" && !k.as_encoded_bytes().starts_with(b"LITESTREAM_"))
        .cloned()
        .collect();
    env.push(("PATH".into(), path));
    env.push((ENV_AGE_IDENTITY.into(), key.identity.into()));
    env.push((ENV_AGE_RECIPIENT.into(), key.recipient.into()));
    if let R2::Added { keys, .. } = &config.r2 {
        env.push((ENV_ACCESS_KEY_ID.into(), keys.access_key_id.clone().into()));
        env.push((
            ENV_SECRET_ACCESS_KEY.into(),
            keys.secret_access_key.clone().into(),
        ));
    }
    let litestream = Litestream {
        program,
        env,
        config: dirs.cache.join("paseka-backup/litestream.yml"),
    };
    litestream.check_version()?;
    write_config(&litestream.config, &yaml)?;
    Ok(litestream)
}

/// What one Litestream call printed and how it ended.
pub(crate) struct Called {
    pub(crate) success: bool,
    status: String,
    last: VecDeque<String>,
}

impl Called {
    fn no_match(&self) -> bool {
        self.last.iter().any(|line| line.contains(NO_MATCH))
    }

    /// Litestream's last lines to `report` and the failure line.
    pub(crate) fn failure(&self, report: &mut Report<impl Write>, step: &str) -> String {
        for line in &self.last {
            report.line(format_args!("{step} litestream: {line}"));
        }
        format!("paseka-backup: {step}: litestream {}", self.status)
    }
}

impl Litestream {
    /// The program with its environment only, and stdin `/dev/null`.
    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command
            .env_clear()
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null());
        command
    }

    /// Requires [`MIN_VERSION`] or a later patch of its minor version by `litestream version`.
    fn check_version(&self) -> Result<(), String> {
        let fail = |reason: String| {
            format!(
                "paseka-backup: litestream: {} {reason}",
                shown(&self.program)
            )
        };
        let out = self
            .command()
            .arg("version")
            .stderr(Stdio::null())
            .output()
            .map_err(|e| fail(format!("cannot be run: {e}")))?;
        if !out.status.success() {
            return Err(fail(format!("version {}", ended(out.status))));
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let first = text.lines().next().unwrap_or_default().trim();
        let version = first
            .strip_prefix('v')
            .and_then(parse_dotted)
            .ok_or_else(|| {
                fail(format!(
                    "version cannot be read from \"{}\"",
                    printable(first.as_bytes())
                ))
            })?;
        let (major, minor, patch) = version;
        if (major, minor) != (MIN_VERSION.0, MIN_VERSION.1) || patch < MIN_VERSION.2 {
            return Err(fail(format!(
                "is version {major}.{minor}.{patch}, not {}.{}.{} or a later {}.{}",
                MIN_VERSION.0, MIN_VERSION.1, MIN_VERSION.2, MIN_VERSION.0, MIN_VERSION.1
            )));
        }
        Ok(())
    }

    /// `litestream restore` of `db` into `output`, at `time` when given.
    pub(crate) fn restore(
        &self,
        db: &Path,
        output: &Path,
        time: Option<&str>,
    ) -> Result<Called, String> {
        let mut command = self.command();
        command
            .arg("restore")
            .arg("-config")
            .arg(&self.config)
            .arg("-o")
            .arg(output);
        if let Some(time) = time {
            command.arg("-timestamp").arg(time);
        }
        command.arg(db);
        self.call(command, |_| {})
    }

    /// The latest `end` of `litestream generations` of `db`, none without a generation. The output
    /// must be its header `name generation lag start end`, then one row of those five columns per
    /// generation with RFC 3339 times; `step` names the command in a failure.
    pub(crate) fn last_end(&self, db: &Path, step: &str) -> Result<Option<Utc>, String> {
        let mut command = self.command();
        command
            .arg("generations")
            .arg("-config")
            .arg(&self.config)
            .arg(db);
        let mut header = false;
        let mut unread: Option<String> = None;
        let mut end: Option<Utc> = None;
        let called = self.call(command, |line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            match (header, words.as_slice()) {
                (false, ["name", "generation", "lag", "start", "end"]) => header = true,
                (true, [_, _, _, start, last]) => {
                    match (parse_restic_time(start), parse_restic_time(last)) {
                        (Some(_), Some(utc)) => end = end.max(Some(utc)),
                        _ => {
                            unread.get_or_insert_with(|| printable(line.as_bytes()));
                        }
                    }
                }
                _ => {
                    unread.get_or_insert_with(|| printable(line.as_bytes()));
                }
            }
        })?;
        let fail =
            |reason: String| format!("paseka-backup: {step}: litestream generations {reason}");
        if !called.success {
            return Err(fail(format!(
                "{}: {}",
                called.status,
                called.last.back().map_or("", String::as_str)
            )));
        }
        match (unread, header) {
            (Some(line), _) => Err(fail(format!("printed a line it cannot read: \"{line}\""))),
            (None, false) => Err(fail("printed no header".to_owned())),
            (None, true) => Ok(end),
        }
    }

    /// Runs `command` with stdout and stderr in one pipe, each line to `each`, the last ones kept.
    fn call(&self, command: Command, mut each: impl FnMut(&str)) -> Result<Called, String> {
        let program = shown(&self.program);
        let mut lines = Lines::default();
        let mut last = VecDeque::new();
        let mut take = |line: &[u8]| {
            let text = String::from_utf8_lossy(line);
            let text = text.trim_end_matches(['\n', '\r']);
            if text.is_empty() {
                return;
            }
            each(text);
            if last.len() == KEEP {
                last.pop_front();
            }
            last.push_back(printable(text.as_bytes()));
        };
        let ended_as = child::run(command, &Stderr::Merged, None, |block| {
            lines.feed(block, &mut take);
            true
        })
        .map_err(|e| format!("paseka-backup: litestream: {program} cannot be run: {e}"))?;
        if let Some(e) = ended_as.unread {
            return Err(format!(
                "paseka-backup: litestream: {program} output cannot be read: {e}"
            ));
        }
        lines.finish(&mut take);
        Ok(Called {
            success: ended_as.status.success(),
            status: ended(ended_as.status),
            last,
        })
    }
}

/// Refuses `db` unless its header says WAL mode. An absent or still empty file passes: Litestream
/// waits until the module creates it.
fn wal_mode(db: &Replicated) -> Result<(), String> {
    let fail = |reason: String| {
        format!(
            "paseka-backup: replicate: the database {}/{} {} {reason}",
            db.module,
            db.name,
            shown(&db.path)
        )
    };
    let mut header = Vec::with_capacity(20);
    match File::open(&db.path) {
        Ok(file) => file
            .take(20)
            .read_to_end(&mut header)
            .map_err(|e| fail(format!("cannot be read: {e}")))?,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(fail(format!("cannot be read: {e}"))),
    };
    if header.is_empty() {
        return Ok(());
    }
    if !header.starts_with(b"SQLite format 3\0") || header.len() < 20 {
        return Err(fail("is not a SQLite database".to_owned()));
    }
    if header[18..20] != WAL_VERSIONS {
        return Err(fail(
            "is not in WAL mode; Litestream replicates only WAL databases".to_owned(),
        ));
    }
    Ok(())
}

/// Writes `text` into `file` through a temporary file of this process, mode 0600, its directory
/// made 0700.
fn write_config(file: &Path, text: &str) -> Result<(), String> {
    let fail = |e: std::io::Error| unwritable("litestream", file, &e);
    if let Some(dir) = file.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(fail)?;
    }
    write_atomic(file, text.as_bytes()).map_err(fail)
}
