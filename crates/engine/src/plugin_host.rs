//! One call to the plugin host's client socket `plugins.socket` (C12 `ClientRequest`): a JSON
//! line out, a JSON line back, shared by the goal nudges ([`crate::goals`]) and the plugin tools
//! ([`crate::tools::plugins`]), each with its own answer limit.

use std::fmt;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use paseka_contracts::plugin_client::ClientResponse;
use serde_json::Value;

/// Why a call to the host failed.
#[derive(Debug)]
pub enum Error {
    /// Connecting, writing or reading failed.
    Io(io::Error),
    /// The deadline passed before the answer's last byte.
    Timeout,
    /// The answer is not a `ClientResponse` with the expected result.
    Malformed(String),
    /// The host refused the call.
    Refused(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "plugins socket: {e}"),
            Self::Timeout => f.write_str("the plugin host timed out"),
            Self::Malformed(what) => write!(f, "malformed plugin host answer: {what}"),
            Self::Refused(why) => write!(f, "the plugin host refused: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// One request line, the bytes `line` without its newline, to the host listening at `socket` and
/// its one answer line of at most `max_answer` bytes, the whole exchange within `budget`.
///
/// # Errors
/// [`Error`] when the host is down, late, refuses or answers out of contract.
pub(crate) fn call(
    socket: &Path,
    mut line: Vec<u8>,
    budget: Duration,
    max_answer: usize,
) -> Result<Value, Error> {
    let deadline = Instant::now() + budget;
    let left = || {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(Error::Timeout)
    };
    let mut stream = UnixStream::connect(socket).map_err(Error::Io)?;
    line.push(b'\n');
    stream.set_write_timeout(Some(left()?)).map_err(Error::Io)?;
    stream.write_all(&line).map_err(timeout_or_io)?;
    let mut answer = Vec::new();
    let mut chunk = [0_u8; 4096];
    while !answer.ends_with(b"\n") {
        stream.set_read_timeout(Some(left()?)).map_err(Error::Io)?;
        let read = stream.read(&mut chunk).map_err(timeout_or_io)?;
        if read == 0 {
            break;
        }
        answer.extend_from_slice(&chunk[..read]);
        if answer.len() > max_answer {
            return Err(Error::Malformed("answer too long".into()));
        }
    }
    let response: ClientResponse =
        serde_json::from_slice(&answer).map_err(|e| Error::Malformed(e.to_string()))?;
    if !response.ok {
        return Err(Error::Refused(response.refusal.map_or_else(
            || "no reason".to_owned(),
            |r| format!("{}: {}", r.code.as_str(), r.message),
        )));
    }
    response
        .result
        .ok_or_else(|| Error::Malformed("no result".into()))
}

fn timeout_or_io(e: io::Error) -> Error {
    match e.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => Error::Timeout,
        _ => Error::Io(e),
    }
}
