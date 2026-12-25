//! The time of each cancellation Google sends without one, kept in the run's `data_dir`: a replay
//! of the same cancellation gets the same time, so the runner stores it once.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use paseka_contracts::generated::c11::{Error, ErrorCode};

use crate::stdio::fail;

/// The file in `data_dir`: one line `<seconds since 1970> <event JSON>` per cancellation.
const FILE: &str = "cancelled-at";

/// The times given so far, by the event's JSON as listed.
pub struct Times {
    path: PathBuf,
    known: BTreeMap<String, f64>,
}

impl Times {
    /// The times kept in `data_dir`, none when it holds no file of them.
    ///
    /// # Errors
    /// `internal` when the file cannot be read or holds another line.
    pub fn open(data_dir: &str) -> Result<Self, Error> {
        let path = Path::new(data_dir).join(FILE);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(fail(ErrorCode::Internal, format!("{FILE}: {e}"))),
        };
        let known = text
            .lines()
            .map(|line| {
                let (at, event) = line.split_once(' ')?;
                Some((event.to_owned(), at.parse::<f64>().ok()?))
            })
            .collect::<Option<BTreeMap<_, _>>>()
            .ok_or_else(|| {
                fail(
                    ErrorCode::Internal,
                    format!("{FILE}: a line is not <seconds> <event>"),
                )
            })?;
        Ok(Self { path, known })
    }

    /// The time of the cancellation `event`: the one given before, else `updated`, else now, kept
    /// before it is answered.
    ///
    /// # Errors
    /// `internal` when the clock is before 1970 or the file cannot be replaced.
    pub fn settle(&mut self, event: &str, updated: Option<f64>) -> Result<f64, Error> {
        if let Some(&at) = self.known.get(event) {
            return Ok(at);
        }
        let at = match updated {
            Some(at) => at,
            None => now()?.as_secs_f64().floor(),
        };
        self.known.insert(event.to_owned(), at);
        self.write()
            .map_err(|e| fail(ErrorCode::Internal, format!("{FILE}: {e}")))?;
        Ok(at)
    }

    /// Replaces the file through a synced temporary one, so a crash leaves the old or the new.
    fn write(&self) -> io::Result<()> {
        let mut text = String::new();
        for (event, at) in &self.known {
            // Writing to a `String` cannot fail.
            let _ = writeln!(text, "{at} {event}");
        }
        let temp = self.path.with_extension("tmp");
        let mut file = File::create(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, &self.path)
    }
}

/// The time since 1970.
///
/// # Errors
/// `internal` when the clock is before 1970.
pub fn now() -> Result<Duration, Error> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| fail(ErrorCode::Internal, "the clock is before 1970"))
}
