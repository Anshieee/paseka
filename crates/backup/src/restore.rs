//! `paseka-backup snapshots`, `restore` and `restore-test` (ADR-0118 sections 2 and 10): the
//! snapshots of one repository, a whole snapshot into an empty directory with its database copies
//! moved to their source paths and checked, and one file compared with its live copy by sha256.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::config::{Config, NIGHTLY_TAG, Repository};
use crate::day::Day;
use crate::init::hex;
use crate::restic::{RETRY_LOCK, Restic, ended};
use crate::run::{MANIFEST, Report};
use crate::spool::{replace, temporary};
use crate::{Dirs, escape_controls, rows, shown, sqlite};

/// An instant in UTC: seconds since 1970-01-01 and the nanoseconds within that second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Utc {
    /// Whole seconds since 1970-01-01T00:00:00Z.
    pub seconds: i64,
    /// 0 to 999,999,999.
    pub nanos: u32,
}

/// restic's snapshot time, `YYYY-MM-DDTHH:MM:SS`, an optional fraction of 1 to 9 digits and `Z`
/// or `+HH:MM` / `-HH:MM`, in UTC; none for any other text.
pub fn parse_restic_time(text: &str) -> Option<Utc> {
    let (date, rest) = text.split_once('T')?;
    let mut ymd = date.split('-');
    let (year, month, day) = (
        digits(ymd.next()?, 4)?,
        digits(ymd.next()?, 2)?,
        digits(ymd.next()?, 2)?,
    );
    if ymd.next().is_some() {
        return None;
    }
    let day = Day::civil(year, month, day)?;
    let clock = rest.get(..8)?;
    let mut hms = clock.split(':');
    let (hour, minute, second) = (
        digits(hms.next()?, 2)?,
        digits(hms.next()?, 2)?,
        digits(hms.next()?, 2)?,
    );
    if hms.next().is_some() || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let mut rest = &rest[8..];
    let mut nanos = 0u32;
    if let Some(fraction) = rest.strip_prefix('.') {
        let len = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=9).contains(&len) {
            return None;
        }
        let value = u32::try_from(digits(&fraction[..len], len)?).ok()?;
        nanos = value * 10u32.pow(u32::try_from(9 - len).ok()?);
        rest = &fraction[len..];
    }
    let offset = match rest.as_bytes().first()? {
        b'Z' if rest.len() == 1 => 0,
        sign @ (b'+' | b'-') if rest.len() == 6 && rest.as_bytes()[3] == b':' => {
            let (hours, minutes) = (digits(&rest[1..3], 2)?, digits(&rest[4..6], 2)?);
            if hours > 23 || minutes > 59 {
                return None;
            }
            let east = hours * 3600 + minutes * 60;
            if *sign == b'+' { east } else { -east }
        }
        _ => return None,
    };
    Some(Utc {
        seconds: day.since_epoch() * 86_400 + hour * 3600 + minute * 60 + second - offset,
        nanos,
    })
}

/// `text` as a number when it is exactly `len` ASCII digits.
fn digits(text: &str, len: usize) -> Option<i64> {
    (text.len() == len && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// `restic snapshots` of repository `name`, by default the first, its output passed through; it
/// waits for a held lock as `restore` does. Returns the exit code.
pub fn snapshots(
    config: &Config,
    dirs: &Dirs,
    env: &[(OsString, OsString)],
    name: Option<&str>,
    out: impl Write,
) -> u8 {
    let mut report = Report::new(out);
    let ready = match name {
        Some(name) => repository(config, name),
        None => config
            .repositories
            .first()
            .ok_or_else(|| "no repository".to_owned()),
    }
    .map_err(|reason| format!("paseka-backup: snapshots: {reason}"))
    .and_then(|repository| Ok((repository, restic(config, dirs, env)?.0)));
    let (repository, restic) = match ready {
        Ok(ready) => ready,
        Err(line) => {
            report.fail(line);
            return 1;
        }
    };
    report.flush();
    let mut command = restic.command(Some(repository));
    command.arg("snapshots").args(RETRY_LOCK);
    match command.status() {
        Ok(status) if status.success() => 0,
        Ok(status) => {
            report.fail(format_args!(
                "paseka-backup: snapshots: {}: restic {}",
                repository.name,
                ended(status)
            ));
            1
        }
        Err(e) => {
            report.fail(format_args!(
                "paseka-backup: snapshots: {}: restic cannot be run: {e}",
                repository.name
            ));
            1
        }
    }
}

/// `restore REPO TARGET [SNAPSHOT]`: `restic restore --verify` of `snapshot`, by default the
/// latest of the host and tag, into the absent or empty `target`, then each database copy of the
/// restored `manifest.json` moved to its source path under `target` and checked with
/// `integrity_check`, stopped at the copies' budget [`sqlite::LIMITS`]; command outputs stay at
/// their spool path. Returns the exit code.
pub fn restore(
    config: &Config,
    dirs: &Dirs,
    env: &[(OsString, OsString)],
    name: &str,
    target: &Path,
    snapshot: Option<&str>,
    out: impl Write,
) -> u8 {
    let mut report = Report::new(out);
    let ready = repository(config, name)
        .map_err(|reason| format!("paseka-backup: restore: {reason}"))
        .and_then(|repository| {
            empty_or_absent(target).map_err(|reason| {
                format!("paseka-backup: restore: target {} {reason}", shown(target))
            })?;
            Ok((repository, restic(config, dirs, env)?))
        });
    let (repository, (restic, extra)) = match ready {
        Ok(ready) => ready,
        Err(line) => {
            report.fail(line);
            return 1;
        }
    };
    let snapshot = snapshot.unwrap_or("latest");
    let started = Instant::now();
    let mut command = restic.command(Some(repository));
    command
        .args(["restore", snapshot, "--target"])
        .arg(target)
        .args(["--host", &config.host, "--tag", NIGHTLY_TAG, "--verify"])
        .args(RETRY_LOCK)
        .args(&extra);
    let label = format!("restore {name}");
    match restic.run(command) {
        Ok(out) => {
            report.restic(&label, &out);
            report.line(format_args!(
                "phase {label} {} ms",
                started.elapsed().as_millis()
            ));
            if !out.status.success() {
                report.fail(format_args!(
                    "paseka-backup: restore: {name}: restic {}",
                    ended(out.status)
                ));
                return 1;
            }
        }
        Err(problem) => {
            report.fail(format_args!("paseka-backup: restore: {name}: {problem}"));
            return 1;
        }
    }
    let Some(spool) = under(target, &config.spool) else {
        report.fail(format_args!(
            "paseka-backup: restore: the spool {} is not an absolute path",
            shown(&config.spool)
        ));
        return 1;
    };
    match listed(&spool.join(MANIFEST)) {
        Ok(files) => place(target, &spool, &files, sqlite::LIMITS.budget, &mut report),
        Err(line) => report.fail(line),
    }
    report.line(format_args!(
        "{label}: snapshot {} into {}, {} failures",
        escape_controls(snapshot),
        shown(target),
        report.failures()
    ));
    report.flush();
    u8::from(report.failures() > 0)
}

/// One file of `manifest.json`.
struct Listed {
    spool: PathBuf,
    source: PathBuf,
    kind: String,
    /// `copy`: absent for a pages copy and before rows copies existed; `rows` for a rows copy.
    copy: Option<String>,
}

/// The files of a restored `manifest.json`.
///
/// # Errors
/// The one line of a manifest that cannot be read or is not
/// `{"files":[{spool, source, kind, copy?}]}`.
fn listed(manifest: &Path) -> Result<Vec<Listed>, String> {
    let fail = |reason: &dyn std::fmt::Display| {
        format!("paseka-backup: restore: {}: {reason}", shown(manifest))
    };
    let bytes = fs::read(manifest).map_err(|e| fail(&format!("cannot be read: {e}")))?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|e| fail(&e))?;
    let files = value
        .get("files")
        .and_then(Value::as_array)
        .ok_or_else(|| fail(&"has no array files"))?;
    files
        .iter()
        .enumerate()
        .map(|(i, file)| {
            let field = |key: &str| {
                file.get(key)
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| fail(&format!("file {} has no string {key}", i + 1)))
            };
            Ok(Listed {
                spool: PathBuf::from(field("spool")?),
                source: PathBuf::from(field("source")?),
                kind: field("kind")?,
                copy: match file.get("copy") {
                    None => None,
                    Some(_) => Some(field("copy")?),
                },
            })
        })
        .collect()
}

/// Moves each database copy of `files` from `spool` to its source path under `target` and checks
/// it within `budget`; names each command output left in `spool`.
fn place(
    target: &Path,
    spool: &Path,
    files: &[Listed],
    budget: Duration,
    report: &mut Report<impl Write>,
) {
    let mut moved = 0;
    for file in files {
        let (Some(copy), Some(dest)) = (inside(spool, &file.spool), under(target, &file.source))
        else {
            report.fail(format_args!(
                "paseka-backup: restore: {MANIFEST} lists {} for {}, which leaves the target",
                shown(&file.spool),
                shown(&file.source)
            ));
            continue;
        };
        if file.kind != "sqlite" {
            report.line(format_args!(
                "kept {}: {} output of {}",
                shown(&copy),
                escape_controls(&file.kind),
                shown(&file.source)
            ));
            continue;
        }
        let (done, verb) = match file.copy.as_deref() {
            None | Some("pages") => (move_checked(&copy, &dest, budget), "moved"),
            Some("rows") => (rebuild(&copy, &dest, budget), "rebuilt"),
            Some(other) => (
                Err(format!("its copy {} is unknown", escape_controls(other))),
                "",
            ),
        };
        match done {
            Ok(()) => {
                moved += 1;
                report.line(format_args!(
                    "{verb} {} -> {}: integrity_check ok",
                    shown(&copy),
                    shown(&dest)
                ));
            }
            Err(reason) => report.fail(format_args!(
                "paseka-backup: restore: {} -> {}: {reason}",
                shown(&copy),
                shown(&dest)
            )),
        }
    }
    report.line(format_args!(
        "restore: {moved} of {} databases moved and checked",
        files.iter().filter(|f| f.kind == "sqlite").count()
    ));
}

/// Renames the copy `from` to `to`, making its directories, then runs `integrity_check` on it,
/// stopped at `budget`.
///
/// # Errors
/// What failed, for the line.
fn move_checked(from: &Path, to: &Path, budget: Duration) -> Result<(), String> {
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("its directory cannot be made: {e}"))?;
    }
    fs::rename(from, to).map_err(|e| format!("cannot be moved: {e}"))?;
    let conn = Connection::open_with_flags(
        to,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("cannot be opened: {e}"))?;
    sqlite::checked_within(&conn, "integrity_check", budget)
        .map_err(|reason| format!("integrity_check {reason}"))
}

/// Builds the database `to` from the rows copy `from` (ADR-0118 section 10) through a temporary
/// file beside it, making its directories, runs `integrity_check` on it, stopped at `budget`,
/// puts it in place and removes the copy.
///
/// # Errors
/// What failed, for the line.
fn rebuild(from: &Path, to: &Path, budget: Duration) -> Result<(), String> {
    let (Some(dir), Some(tmp)) = (to.parent(), temporary(to)) else {
        return Err("has no file name".into());
    };
    fs::create_dir_all(dir).map_err(|e| format!("its directory cannot be made: {e}"))?;
    sqlite::remove(&tmp);
    let built = rows::load(from, &tmp).and_then(|()| {
        let conn = Connection::open_with_flags(
            &tmp,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| format!("cannot be opened: {e}"))?;
        sqlite::checked_within(&conn, "integrity_check", budget)
            .map_err(|reason| format!("integrity_check {reason}"))
    });
    if let Err(reason) =
        built.and_then(|()| replace(&tmp, to).map_err(|e| format!("cannot be put in place: {e}")))
    {
        sqlite::remove(&tmp);
        return Err(reason);
    }
    fs::remove_file(from).map_err(|e| format!("the rows copy cannot be removed: {e}"))
}

/// `restore-test REPO PATH DEST`: the file `path` alone restored from the latest snapshot of the
/// host and tag into the absent or empty `dest`, its sha256 printed and compared with the live
/// `path`, unless that is missing or was modified after the snapshot. Returns the exit code.
pub fn restore_test(
    config: &Config,
    dirs: &Dirs,
    env: &[(OsString, OsString)],
    name: &str,
    path: &Path,
    dest: &Path,
    out: impl Write,
) -> u8 {
    let mut report = Report::new(out);
    match test(config, dirs, env, name, path, dest, &mut report) {
        Ok(()) => 0,
        Err(line) => {
            report.fail(line);
            1
        }
    }
}

/// The failure line of `restore-test` for `reason`.
fn refused(reason: impl std::fmt::Display) -> String {
    format!("paseka-backup: restore-test: {reason}")
}

fn test(
    config: &Config,
    dirs: &Dirs,
    env: &[(OsString, OsString)],
    name: &str,
    path: &Path,
    dest: &Path,
    report: &mut Report<impl Write>,
) -> Result<(), String> {
    let repository = repository(config, name).map_err(refused)?;
    let Some(restored) = under(dest, path) else {
        return Err(refused(format_args!(
            "{} must be an absolute path without . or ..",
            shown(path)
        )));
    };
    empty_or_absent(dest).map_err(|reason| refused(format_args!("{} {reason}", shown(dest))))?;
    let (restic, extra) = restic(config, dirs, env)?;
    let (id, time, taken) = latest(&restic, config, repository).map_err(refused)?;
    let at = format!("snapshot {id} of {name}");
    let mut command = restic.command(Some(repository));
    command
        .args(["restore", &id, "--target"])
        .arg(dest)
        .arg("--include")
        .arg(literal_pattern(path))
        .args(RETRY_LOCK)
        .args(&extra);
    let out = restic
        .run(command)
        .map_err(|problem| refused(format_args!("{} from {at}: {problem}", shown(path))))?;
    report.restic(&format!("restore-test {name}"), &out);
    if !out.status.success() {
        return Err(refused(format_args!(
            "{} from {at}: restic {}",
            shown(path),
            ended(out.status)
        )));
    }
    if !restored.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(refused(format_args!(
            "{} from {at}: restic restored no file {}",
            shown(path),
            shown(&restored)
        )));
    }
    let digest = sha256(&restored).map_err(refused)?;
    report.line(format_args!(
        "restore-test: {} from {at} at {}: sha256 {digest}",
        shown(&restored),
        escape_controls(&time)
    ));
    let live = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            report.line(format_args!(
                "restore-test: {} does not exist; the comparison is skipped",
                shown(path)
            ));
            return Ok(());
        }
        Err(e) => return Err(refused(format_args!("{} cannot be read: {e}", shown(path)))),
    };
    let modified = Utc {
        seconds: live.mtime(),
        nanos: u32::try_from(live.mtime_nsec()).map_err(|_| {
            refused(format_args!(
                "{} has a modification time out of range",
                shown(path)
            ))
        })?,
    };
    if modified > taken {
        report.line(format_args!(
            "restore-test: {} was modified after {at} at {}; the comparison is skipped",
            shown(path),
            escape_controls(&time)
        ));
        return Ok(());
    }
    if sha256(path).map_err(refused)? != digest {
        return Err(refused(format_args!(
            "{} and {} differ ({at})",
            shown(&restored),
            shown(path)
        )));
    }
    report.line(format_args!(
        "restore-test: ok, {} has the same sha256",
        shown(path)
    ));
    Ok(())
}

/// `path` as a restic filter pattern that matches that path alone: `*`, `?`, `[` and `\` each
/// escaped with `\`, which Go's `filepath.Match` behind restic's `--include` reads as a literal.
fn literal_pattern(path: &Path) -> OsString {
    let mut pattern = Vec::with_capacity(path.as_os_str().len());
    for &byte in path.as_os_str().as_bytes() {
        if matches!(byte, b'*' | b'?' | b'[' | b'\\') {
            pattern.push(b'\\');
        }
        pattern.push(byte);
    }
    OsString::from_vec(pattern)
}

/// The id, time as restic wrote it and time in UTC of the latest snapshot of the host and tag.
///
/// # Errors
/// The line of a failed listing, no such snapshot or one whose id or time cannot be read.
fn latest(
    restic: &Restic,
    config: &Config,
    repository: &Repository,
) -> Result<(String, String, Utc), String> {
    let name = &repository.name;
    let mut command = restic.command(Some(repository));
    command
        .args([
            "snapshots",
            "latest",
            "--host",
            &config.host,
            "--tag",
            NIGHTLY_TAG,
            "--json",
        ])
        .args(RETRY_LOCK)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let out = command
        .output()
        .map_err(|e| format!("snapshots of {name}: restic cannot be run: {e}"))?;
    if !out.status.success() {
        return Err(format!("snapshots of {name}: restic {}", ended(out.status)));
    }
    let none = || {
        format!(
            "{name} has no snapshot of host {} tagged {NIGHTLY_TAG}",
            config.host
        )
    };
    let listing: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("snapshots of {name}: restic's output is not JSON: {e}"))?;
    let snapshot = listing
        .as_array()
        .and_then(|all| all.last())
        .ok_or_else(none)?;
    let id = snapshot
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| format!("snapshots of {name}: the latest snapshot has no hex id"))?;
    let time = snapshot
        .get("time")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("snapshots of {name}: snapshot {id} has no time"))?;
    let taken = parse_restic_time(time).ok_or_else(|| {
        format!(
            "snapshots of {name}: snapshot {id} has the time {}, which cannot be read",
            escape_controls(time)
        )
    })?;
    Ok((id.to_owned(), time.to_owned(), taken))
}

/// The repository called `name`.
///
/// # Errors
/// The reason `no repository <name> in <file>; there are ...`.
fn repository<'a>(config: &'a Config, name: &str) -> Result<&'a Repository, String> {
    config
        .repositories
        .iter()
        .find(|r| r.name == name)
        .ok_or_else(|| {
            let names: Vec<&str> = config
                .repositories
                .iter()
                .map(|r| r.name.as_str())
                .collect();
            format!(
                "no repository {} in {}; there are {}",
                escape_controls(name),
                shown(&config.file),
                names.join(", ")
            )
        })
}

/// The restic version that has `restore --exclude-xattr`.
const EXCLUDE_XATTR_SINCE: (u64, u64, u64) = (0, 17, 0);

/// Extended attributes a restore leaves out: POSIX ACLs name the users of the host that took the
/// snapshot, and an ACL entry of a user the restoring host cannot set fails restic's restore
/// with `xattr.LSet ... system.posix_acl_access: invalid argument` and exit 1 (amended
/// 2026-12-04, ADR-0118 section 10).
pub const HOST_XATTRS: [&str; 2] = ["system.posix_acl_access", "system.posix_acl_default"];

/// restic found and 0.16.0 or newer, with the arguments every `restic restore` adds.
fn restic(
    config: &Config,
    dirs: &Dirs,
    env: &[(OsString, OsString)],
) -> Result<(Restic, Vec<&'static str>), String> {
    let restic = Restic::find(dirs, env, &config.password_file)?;
    let version = restic.check_version()?;
    let extra = if version >= EXCLUDE_XATTR_SINCE {
        HOST_XATTRS
            .iter()
            .flat_map(|name| ["--exclude-xattr", name])
            .collect()
    } else {
        Vec::new()
    };
    Ok((restic, extra))
}

/// Nothing at `path`, or an empty directory.
///
/// # Errors
/// Why not: `is not empty`, `is not a directory` or `cannot be read: <reason>`.
fn empty_or_absent(path: &Path) -> Result<(), String> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot be read: {e}")),
        Ok(meta) if !meta.is_dir() => Err("is not a directory".into()),
        Ok(_) => match fs::read_dir(path).map(|mut entries| entries.next().is_none()) {
            Ok(true) => Ok(()),
            Ok(false) => Err("is not empty".into()),
            Err(e) => Err(format!("cannot be read: {e}")),
        },
    }
}

/// The absolute `path` under `base`; none when it is relative or holds `.` or `..`.
fn under(base: &Path, path: &Path) -> Option<PathBuf> {
    inside(base, path.strip_prefix("/").ok()?)
}

/// The relative `path` under `base`; none when it is empty, absolute or holds `.` or `..`.
fn inside(base: &Path, path: &Path) -> Option<PathBuf> {
    let bytes = path.as_os_str().as_bytes();
    let mut segments = bytes.split(|b| *b == b'/');
    let named = !bytes.starts_with(b"/")
        && segments.all(|s| s != b"." && s != b"..")
        && bytes.iter().any(|b| *b != b'/');
    named.then(|| base.join(path))
}

/// The sha256 of the file at `path` in hex.
///
/// # Errors
/// The line's reason when it cannot be read.
fn sha256(path: &Path) -> Result<String, String> {
    let fail = |e: std::io::Error| format!("{} cannot be read: {e}", shown(path));
    let mut file = File::open(path).map_err(fail)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(fail)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restored_database_is_checked_within_its_budget() {
        let dir =
            std::env::temp_dir().join(format!("paseka-backup-restore-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        let copy = |name: &str| {
            let path = dir.join(name);
            Connection::open(&path)
                .and_then(|db| db.execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES (1);"))
                .expect("copy");
            path
        };

        assert_eq!(
            move_checked(&copy("spent.db"), &dir.join("srv/spent.db"), Duration::ZERO),
            Err("integrity_check stopped at its budget of 0 s".to_owned())
        );
        assert_eq!(
            move_checked(
                &copy("app.db"),
                &dir.join("srv/app.db"),
                sqlite::LIMITS.budget
            ),
            Ok(())
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
