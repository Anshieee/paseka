//! The night's state directory (ADR-0078 section 5): one report of JSON lines per run in `runs/`,
//! and the walk's cursor `cursor.json`, which the queue reads as its floor (ADR-0186 section 6).

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// The cursor's file in the state directory.
pub const CURSOR: &str = "cursor.json";
/// The directory of the run reports in the state directory.
pub const RUNS: &str = "runs";
/// The version of the cursor's format.
const VERSION: u64 = 1;

/// How far the walk got in one archive source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Source {
    /// The walk sent every entry with a `seq` up to this one, but for [`Self::retry`].
    pub after: u64,
    /// The windows some sessions or parts of which failed.
    pub retry: Vec<Retry>,
}

/// A window of a source with the sessions and parts that failed in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Retry {
    /// The window holds the entries after this `seq`.
    pub after: u64,
    /// The last `seq` of the window.
    pub end: u64,
    /// Each failed session or part.
    pub failed: Vec<String>,
}

/// The cursor of every source, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cursor {
    /// Each source by name.
    pub sources: Vec<(String, Source)>,
}

/// A cursor file that is not the night's format.
fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{CURSOR}: {what}"))
}

/// The `seq` under `key` of `value`.
fn seq(value: &Value, key: &str) -> io::Result<u64> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid("a source or a retry lacks a seq"))
}

/// The retry `value`, its failed sessions and parts `[key, count]` pairs.
fn retry(value: &Value) -> io::Result<Retry> {
    let failed = value
        .get("failed")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("a retry lacks failed"))?
        .iter()
        .map(|pair| {
            pair.get(0)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| invalid("a failed entry is not [key, count]"))
        })
        .collect::<io::Result<_>>()?;
    Ok(Retry {
        after: seq(value, "after")?,
        end: seq(value, "end")?,
        failed,
    })
}

impl Cursor {
    /// The state of `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Source> {
        self.sources.iter().find(|(n, _)| n == name).map(|(_, s)| s)
    }

    /// The cursor of `value`.
    ///
    /// # Errors
    /// [`io::ErrorKind::InvalidData`] when it is not the night's format.
    pub fn from_json(value: &Value) -> io::Result<Self> {
        if value.get("version").and_then(Value::as_u64) != Some(VERSION) {
            return Err(invalid("unknown version"));
        }
        let sources = value
            .get("sources")
            .and_then(Value::as_object)
            .ok_or_else(|| invalid("no sources"))?;
        let mut cursor = Self::default();
        for (name, source) in sources {
            // A cursor written before retries were kept has none.
            let windows = match source.get("retry") {
                None => Vec::new(),
                Some(list) => list
                    .as_array()
                    .ok_or_else(|| invalid("retry is no list"))?
                    .iter()
                    .map(retry)
                    .collect::<io::Result<_>>()?,
            };
            cursor.sources.push((
                name.clone(),
                Source {
                    after: seq(source, "after")?,
                    retry: windows,
                },
            ));
        }
        Ok(cursor)
    }

    /// The cursor stored in the state directory `dir`; a fresh one when there is none.
    ///
    /// # Errors
    /// Reading fails, or the file is not the night's format.
    pub fn load(dir: &Path) -> io::Result<Self> {
        match fs::read(dir.join(CURSOR)) {
            Ok(bytes) => {
                let value: Value =
                    serde_json::from_slice(&bytes).map_err(|_| invalid("not JSON"))?;
                Self::from_json(&value)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }
}

/// Creates `dir` and its `runs` directory owner-only when missing.
///
/// # Errors
/// Any I/O failure.
pub fn prepare(dir: &Path) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir.join(RUNS))
}

/// The report of one run: JSON lines appended as the run goes.
#[derive(Debug)]
pub struct Report {
    file: File,
    path: PathBuf,
}

impl Report {
    /// A new report `runs/<start>-<pid>.jsonl` in `dir`, mode 0600; `<start>-<pid>-<n>.jsonl`
    /// for the `n`th run of one process in one second.
    ///
    /// # Errors
    /// Any I/O failure.
    pub fn create(dir: &Path, start: i64, pid: u32) -> io::Result<Self> {
        let mut n = 1;
        loop {
            let name = if n == 1 {
                format!("{start}-{pid}.jsonl")
            } else {
                format!("{start}-{pid}-{n}.jsonl")
            };
            match Self::open(&dir.join(RUNS).join(name)) {
                Ok(report) => return Ok(report),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 100 => n += 1,
                Err(e) => return Err(e),
            }
        }
    }

    /// A new report at `path`, mode 0600.
    ///
    /// # Errors
    /// `AlreadyExists` when `path` exists, and any other I/O failure.
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .append(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        Ok(Self {
            file,
            path: path.to_owned(),
        })
    }

    /// The report's file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends `value` as one line.
    ///
    /// # Errors
    /// Any I/O failure.
    pub fn line(&mut self, value: &Value) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(value).map_err(io::Error::from)?;
        bytes.push(b'\n');
        self.file.write_all(&bytes)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("night-state-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        prepare(&dir).unwrap();
        dir
    }

    #[test]
    fn the_cursor_reads_how_far_the_walk_got() {
        let dir = scratch("cursor");
        assert_eq!(Cursor::load(&dir).unwrap(), Cursor::default());
        let stored = r#"{"version":1,"sources":{
            "a":{"after":5,"window_end":null,"done":[],"failed":[]},
            "b":{"after":12,"window_end":40,"done":["s-1"],"failed":[["s-2",2]],
                "retry":[{"after":0,"end":12,"failed":[["s-0",2],["s-3#2",1]]}]}}}"#;
        fs::write(dir.join(CURSOR), stored).unwrap();
        let cursor = Cursor::load(&dir).unwrap();
        let source = |after, retry| Source { after, retry };
        assert_eq!(cursor.get("a"), Some(&source(5, Vec::new())));
        let window = Retry {
            after: 0,
            end: 12,
            failed: vec!["s-0".to_owned(), "s-3#2".to_owned()],
        };
        assert_eq!(cursor.get("b"), Some(&source(12, vec![window])));
        assert_eq!(cursor.get("c"), None);
        for broken in [
            r#"{"version":9}"#,
            r#"{"version":1,"sources":{"a":{"retry":[]}}}"#,
            r#"{"version":1,"sources":{"a":{"after":5,"retry":[{"after":0,"end":5}]}}}"#,
        ] {
            fs::write(dir.join(CURSOR), broken).unwrap();
            let error = Cursor::load(&dir).unwrap_err().to_string();
            assert!(error.starts_with("cursor.json: "), "{error}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_report_appends_lines() {
        let dir = scratch("report");
        let mut report = Report::create(&dir, 1_700_000_000, 7).unwrap();
        report.line(&json!({"type": "a"})).unwrap();
        report.line(&json!({"type": "total"})).unwrap();
        let text = fs::read_to_string(report.path()).unwrap();
        assert_eq!(text, "{\"type\":\"a\"}\n{\"type\":\"total\"}\n");
        let second = Report::create(&dir, 1_700_000_000, 7).unwrap();
        assert!(second.path().ends_with("1700000000-7-2.jsonl"));
        fs::remove_dir_all(&dir).unwrap();
    }
}
