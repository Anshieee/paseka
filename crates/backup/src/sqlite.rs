//! One database copy with SQLite's online backup API in one step (ADR-0118 section 7.1).

use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, ErrorCode, OpenFlags};

use crate::config::Check;
use crate::spool::{replace, temporary};

/// The sizes and the time that bound the copies of a run; [`LIMITS`] outside tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The copy size above which `check = "auto"` runs `quick_check`.
    pub quick_above: u64,
    /// The copy size above which `check = "auto"` runs the light check.
    pub light_above: u64,
    /// The wall-clock time an `integrity_check` or `quick_check` may run.
    pub budget: Duration,
    /// The size above which the previous copy is removed before its database is copied again.
    pub drop_previous_above: u64,
}

/// The limits of ADR-0118 sections 7.1 and 7.4.
pub const LIMITS: Limits = Limits {
    quick_above: 1 << 30,
    light_above: 2 << 30,
    budget: Duration::from_secs(1800),
    drop_previous_above: 1 << 30,
};

/// The check a copy passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Used {
    /// `integrity_check`.
    Integrity,
    /// `quick_check`.
    Quick,
    /// The schema read through `sqlite_schema`, and `page_count * page_size` equal to the size.
    Light,
    /// No check.
    None,
}

impl Used {
    /// As named in the run's `copied` line.
    pub fn name(self) -> &'static str {
        match self {
            Used::Integrity => "integrity",
            Used::Quick => "quick",
            Used::Light => "light",
            Used::None => "none",
        }
    }
}

/// Why a copy was not made; the previous copy is left as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyError {
    /// The database no longer exists.
    Gone,
    /// Any other failure, as one line's reason.
    Failed(String),
}

/// Copies the database `source` over `dest` through a temporary file beside it and returns the
/// check of [`verify`] that passed.
///
/// # Errors
/// [`CopyError::Gone`] when `source` does not exist when it is opened, else the failure of the
/// open, the copy, the check or the rename.
pub fn copy(source: &Path, dest: &Path, check: Check, limits: &Limits) -> Result<Used, CopyError> {
    let failed = |what: &str, e: &dyn std::fmt::Display| CopyError::Failed(format!("{what}: {e}"));
    let (Some(dir), Some(tmp)) = (dest.parent(), temporary(dest)) else {
        return Err(CopyError::Failed("the copy has no file name".into()));
    };
    fs::create_dir_all(dir).map_err(|e| failed("the spool directory cannot be made", &e))?;
    remove(&tmp);
    let result = copy_into(source, &tmp, check, limits).and_then(|used| {
        replace(&tmp, dest)
            .map(|()| used)
            .map_err(|e| failed("the copy cannot be put in place", &e))
    });
    if result.is_err() {
        remove(&tmp);
    }
    result
}

fn copy_into(source: &Path, tmp: &Path, check: Check, limits: &Limits) -> Result<Used, CopyError> {
    let failed = |what: &str, e: &dyn std::fmt::Display| CopyError::Failed(format!("{what}: {e}"));
    let src = match Connection::open_with_flags(
        source,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(src) => src,
        Err(_) if gone(source) => return Err(CopyError::Gone),
        Err(e) => return Err(failed("cannot be opened", &e)),
    };
    src.busy_timeout(Duration::from_secs(30))
        .and_then(|()| bounded(&src))
        .map_err(|e| failed("cannot be opened", &e))?;
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(tmp)
        .map_err(|e| failed("the copy cannot be created", &e))?;
    let mut dst = Connection::open_with_flags(
        tmp,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| failed("the copy cannot be opened", &e))?;
    bounded(&dst).map_err(|e| failed("the copy cannot be opened", &e))?;
    let step = Backup::new(&src, &mut dst)
        .and_then(|backup| backup.step(-1))
        .map_err(|e| failed("cannot be copied", &e))?;
    match step {
        StepResult::Done => {}
        StepResult::Busy | StepResult::Locked => {
            return Err(CopyError::Failed(
                "cannot be copied: it stayed locked for 30 s".into(),
            ));
        }
        _ => {
            return Err(CopyError::Failed(
                "cannot be copied: pages were left after one step of all pages".into(),
            ));
        }
    }
    drop(src);
    let mode: String = dst
        .query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))
        .map_err(|e| failed("the copy's journal mode cannot be set", &e))?;
    if !mode.eq_ignore_ascii_case("delete") {
        return Err(CopyError::Failed(format!(
            "the copy's journal mode stayed {mode}"
        )));
    }
    dst.close()
        .map_err(|(_, e)| failed("the copy cannot be closed", &e))?;
    verify(tmp, check, limits).map_err(CopyError::Failed)
}

/// Checks the database file `copy` and returns the check used: `Integrity`, `Quick` or `None` as
/// asked, or for `Auto` by the file's size, `Integrity` up to `quick_above`, `Quick` up to
/// `light_above` and `Light` above. `integrity_check` and `quick_check` stop at `budget`.
///
/// # Errors
/// One line's reason: `<check> of the copy <reason>`.
pub fn verify(copy: &Path, check: Check, limits: &Limits) -> Result<Used, String> {
    let size = fs::metadata(copy)
        .map_err(|e| format!("the copy cannot be read: {e}"))?
        .len();
    let used = match check {
        Check::Auto if size > limits.light_above => Used::Light,
        Check::Auto if size > limits.quick_above => Used::Quick,
        Check::Auto | Check::Integrity => Used::Integrity,
        Check::Quick => Used::Quick,
        Check::None => return Ok(Used::None),
    };
    let conn = Connection::open_with_flags(
        copy,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("the copy cannot be opened: {e}"))?;
    match used {
        Used::Integrity => within(&conn, "integrity_check", limits.budget),
        Used::Quick => within(&conn, "quick_check", limits.budget),
        Used::Light => {
            light(&conn, size).map_err(|reason| format!("light check of the copy {reason}"))
        }
        Used::None => Ok(()),
    }?;
    Ok(used)
}

/// The light check of a copy of `size` bytes.
///
/// # Errors
/// `failed: <reason>`.
fn light(conn: &Connection, size: u64) -> Result<(), String> {
    conn.query_row("SELECT count(*) FROM sqlite_schema", [], |row| {
        row.get::<_, i64>(0)
    })
    .map_err(|e| format!("failed: the schema cannot be read: {e}"))?;
    let pages: i64 = conn
        .query_row("PRAGMA page_count", [], |row| row.get(0))
        .map_err(|e| format!("failed: page_count cannot be read: {e}"))?;
    let page_size: i64 = conn
        .query_row("PRAGMA page_size", [], |row| row.get(0))
        .map_err(|e| format!("failed: page_size cannot be read: {e}"))?;
    let expected = i128::from(pages) * i128::from(page_size);
    if expected == i128::from(size) {
        Ok(())
    } else {
        Err(format!(
            "failed: {pages} pages of {page_size} bytes are {expected} bytes, the file is {size}"
        ))
    }
}

/// [`checked_within`] of a copy.
///
/// # Errors
/// `<pragma> of the copy <reason>`, the reason of [`checked_within`].
fn within(conn: &Connection, pragma: &str, budget: Duration) -> Result<(), String> {
    checked_within(conn, pragma, budget).map_err(|reason| format!("{pragma} of the copy {reason}"))
}

/// Runs `PRAGMA <pragma>(20)` on `conn` with the page cache [`bounded`], interrupted through
/// SQLite at `budget`.
///
/// # Errors
/// `cannot run: <reason>`, `failed: <its first 20 rows>` or, when interrupted, `stopped at its
/// budget of <n> s`.
pub(crate) fn checked_within(
    conn: &Connection,
    pragma: &str,
    budget: Duration,
) -> Result<(), String> {
    let cannot = |e: rusqlite::Error| format!("cannot run: {e}");
    bounded(conn).map_err(cannot)?;
    // SQLite clears an interrupt when a statement starts while none is active; this one stays
    // active so that an interrupt landing before the check starts still stops it.
    let mut guard = conn.prepare("SELECT 1").map_err(cannot)?;
    let mut active = guard.query([]).map_err(cannot)?;
    active.next().map_err(cannot)?;
    let handle = conn.get_interrupt_handle();
    let (done, finished) = mpsc::channel::<()>();
    let (armed, ready) = mpsc::sync_channel::<()>(1);
    let result = thread::scope(|scope| {
        scope.spawn(move || {
            // A spent budget interrupts before the check starts, so its result never races it.
            if budget.is_zero() {
                handle.interrupt();
            }
            let _ = armed.send(());
            if !budget.is_zero() && finished.recv_timeout(budget) == Err(RecvTimeoutError::Timeout)
            {
                handle.interrupt();
            }
        });
        let _ = ready.recv();
        let result = rows(conn, pragma);
        drop(done);
        result
    });
    drop(active);
    match result {
        Ok(rows) => verdict(&rows),
        Err(e) if e.sqlite_error_code() == Some(ErrorCode::OperationInterrupted) => {
            Err(format!("stopped at its budget of {} s", budget.as_secs()))
        }
        Err(e) => Err(cannot(e)),
    }
}

/// Runs `PRAGMA <pragma>(20)`, `integrity_check` or `quick_check`, on `conn`.
///
/// # Errors
/// `cannot run: <reason>` or `failed: <its first 20 rows>`.
pub(crate) fn checked(conn: &Connection, pragma: &str) -> Result<(), String> {
    verdict(&rows(conn, pragma).map_err(|e| format!("cannot run: {e}"))?)
}

/// The rows of `PRAGMA <pragma>(20)`.
fn rows(conn: &Connection, pragma: &str) -> rusqlite::Result<Vec<String>> {
    conn.prepare(&format!("PRAGMA {pragma}(20)"))
        .and_then(|mut stmt| {
            stmt.query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()
        })
}

/// `failed: <the rows>` unless the only row is `ok`.
fn verdict(rows: &[String]) -> Result<(), String> {
    if rows == ["ok"] {
        Ok(())
    } else {
        Err(format!("failed: {}", rows.join("; ")))
    }
}

/// A 4 MiB page cache and no memory map.
pub(crate) fn bounded(conn: &Connection) -> rusqlite::Result<()> {
    conn.pragma_update(None, "cache_size", -4096)?;
    conn.pragma_update(None, "mmap_size", 0)
}

/// Whether `path` no longer exists.
pub(crate) fn gone(path: &Path) -> bool {
    matches!(fs::metadata(path), Err(e) if e.kind() == ErrorKind::NotFound)
}

/// Removes a temporary copy and the files SQLite keeps beside it.
pub(crate) fn remove(tmp: &Path) {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let mut path = tmp.as_os_str().to_owned();
        path.push(suffix);
        let _ = fs::remove_file(PathBuf::from(path));
    }
}
