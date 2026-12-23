//! The runner's C10 client: one `put` or `sync` per connection to the archive socket.

use std::io;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use paseka_contracts::generated::c10::{
    Error as WireError, ErrorCode, PutRequest, PutResponse, PutStatus, SyncResponse,
};

use crate::c6::{self, exchange, exchange_json};

/// C10 `x-transport.max_body_bytes`.
pub(super) const MAX_BODY: usize = 1_048_576;
/// Bound of the connect to the archive.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// Bound of one `put` from connect to the last answer byte: above C10's 5 s per read and write.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// How long after its first try a `put` the archive does not answer is sent again: an install
/// restarts the archive while the first runs go, and its start pulls the engine's dialogue before
/// it accepts (about 14 s seen, issue #1034; ADR-0056 section 3, amendment of 2026-12-24).
const ARCHIVE_WAIT: Duration = Duration::from_secs(30);
/// Pause before a `put` the archive did not answer is sent again.
const RETRY_PAUSE: Duration = Duration::from_secs(1);

/// Bound of one `sync` from connect to the last answer byte: the archive pulls the dialogue
/// before it answers.
const SYNC_TIMEOUT: Duration = Duration::from_secs(120);

/// The archive's answer to a `put` the run goes on after.
pub(super) enum Answer {
    Stored,
    Duplicate,
    Conflict,
}

/// Bytes of `request` as a `put` body.
///
/// # Errors
/// It does not serialize; the text says why.
pub(super) fn body_len(request: &PutRequest) -> Result<usize, String> {
    let mut count = Count(0);
    serde_json::to_writer(&mut count, request).map_err(|e| e.to_string())?;
    Ok(count.0)
}

/// A writer that only counts.
struct Count(usize);

impl io::Write for Count {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Sends `request`, whose body has `len` bytes, to the archive at `socket`, which must run as
/// `uid`; sends it again [`RETRY_PAUSE`] after each try the archive did not answer, while a try
/// starts within [`ARCHIVE_WAIT`] of the first.
///
/// # Errors
/// Every failure but `409 conflict`, or no answer within the wait; the text names it.
pub(super) fn put(
    socket: &Path,
    uid: u32,
    request: &PutRequest,
    len: usize,
) -> Result<Answer, String> {
    let until = Instant::now() + ARCHIVE_WAIT;
    let mut tries = 1;
    let (status, answer) = loop {
        match exchange_json(
            socket,
            "POST /v1/put",
            (request, len),
            (CONNECT_TIMEOUT, CALL_TIMEOUT),
            Some(uid),
        ) {
            Ok(answered) => break answered,
            Err(e) if unanswered(&e) && Instant::now() + RETRY_PAUSE < until => {
                thread::sleep(RETRY_PAUSE);
                tries += 1;
            }
            Err(e) if tries > 1 => {
                return Err(format!(
                    "{}, {tries} tries within {} s",
                    reason(&e, CALL_TIMEOUT),
                    ARCHIVE_WAIT.as_secs()
                ));
            }
            Err(e) => return Err(reason(&e, CALL_TIMEOUT)),
        }
    };
    match status {
        200 => {
            let answer: PutResponse = serde_json::from_value(answer)
                .map_err(|_| "the answer is not a C10 PutResponse".to_owned())?;
            if answer.id.len() != 64
                || !answer
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("the answer's id is not a C10 ItemId".to_owned());
            }
            Ok(match answer.status {
                PutStatus::Stored => Answer::Stored,
                PutStatus::Duplicate => Answer::Duplicate,
            })
        }
        _ => match serde_json::from_value::<WireError>(answer) {
            Ok(error) if status == 409 && error.code == ErrorCode::Conflict => Ok(Answer::Conflict),
            Ok(error) => Err(format!("{status} {}", error.code.as_str())),
            Err(_) => Err(format!("{status} without a C10 Error")),
        },
    }
}

/// Calls `sync` on the archive at `socket`, which must run as `uid`.
///
/// # Errors
/// Any answer but `200` with a C10 `SyncResponse`, or none; the text names it.
pub(super) fn sync(socket: &Path, uid: u32) -> Result<SyncResponse, String> {
    let (status, answer) = exchange(
        socket,
        "POST /v1/sync",
        Some(b"{}"),
        (CONNECT_TIMEOUT, SYNC_TIMEOUT),
        Some(uid),
    )
    .map_err(|e| reason(&e, SYNC_TIMEOUT))?;
    if status != 200 {
        return Err(match serde_json::from_value::<WireError>(answer) {
            Ok(error) => format!("{status} {}", error.code.as_str()),
            Err(_) => format!("{status} without a C10 Error"),
        });
    }
    serde_json::from_value(answer).map_err(|_| "the answer is not a C10 SyncResponse".to_owned())
}

/// Whether `e` is the archive not answering, as while it restarts: the connect failed, the
/// connection failed or ended before the whole answer, or the bound passed.
fn unanswered(e: &c6::Error) -> bool {
    match e {
        c6::Error::Io { .. } | c6::Error::Timeout => true,
        c6::Error::Malformed(what) => *what == c6::END_OF_STREAM,
        c6::Error::PeerUid { .. }
        | c6::Error::RequestTooLarge(_)
        | c6::Error::Remote { .. }
        | c6::Error::Invalid(_) => false,
    }
}

/// The text of a failed exchange bounded by `limit`.
fn reason(e: &c6::Error, limit: Duration) -> String {
    match e {
        c6::Error::Io {
            connected: false,
            error,
        } => format!("connect: {error}"),
        c6::Error::Io {
            connected: true,
            error,
        } => format!("socket: {error}"),
        c6::Error::Timeout => format!("no answer within {} s", limit.as_secs()),
        c6::Error::PeerUid { expected, actual } => {
            format!("the archive runs as uid {actual}, expected {expected}")
        }
        c6::Error::Malformed(what) | c6::Error::Invalid(what) => {
            format!("malformed answer: {what}")
        }
        c6::Error::RequestTooLarge(_) | c6::Error::Remote { .. } => e.to_string(),
    }
}
