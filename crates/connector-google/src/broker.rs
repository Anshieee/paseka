//! The run's calls (ADR-0191): the connector holds no credential and opens no connection. It
//! writes each request as a C11 `BrokerCall` line on the runner's broker, fd 3 named `broker`,
//! and reads the `BrokerCallReply` line and the body it announces; the broker adds the owner's
//! credential to the calls its caller's policy allows.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;

use listenfd::ListenFd;
use paseka_contracts::generated::c11::{
    BrokerCall, BrokerCallError, BrokerCallReply, Error, ErrorCode,
};
use rustix::net::{AddressFamily, SocketType};

use crate::stdio::fail;

/// The longest answer line the broker sends, newline included.
const MAX_ANSWER: u64 = 4096;
/// The most bytes of a response body, C11 `BrokerCallReply.length`.
const MAX_BODY: u64 = 16 * 1024 * 1024;

/// A response the broker relayed.
#[derive(Debug)]
pub struct Response {
    /// Its HTTP status.
    pub status: u16,
    /// Its body.
    pub body: Vec<u8>,
}

/// Why a call got no response: the broker's `BrokerCallError` with its message, or `internal`
/// when the broker itself failed.
#[derive(Debug)]
pub struct Refused {
    /// The broker's code.
    pub code: BrokerCallError,
    /// What failed, naming the call.
    pub message: String,
}

/// The run's broker.
pub struct Broker {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Broker {
    /// The broker systemd passed to this process as the fd named `broker`.
    ///
    /// # Errors
    /// `internal` when no broker fd was passed.
    pub fn take() -> Result<Self, Error> {
        let stream = broker().map_err(|e| fail(ErrorCode::Internal, format!("no broker: {e}")))?;
        let writer = stream
            .try_clone()
            .map_err(|e| fail(ErrorCode::Internal, format!("broker: {e}")))?;
        Ok(Self {
            reader: BufReader::new(stream),
            writer,
        })
    }

    /// The response to `method` of `path`, its query included, on `host`, which the broker sends
    /// with the owner's credential.
    ///
    /// # Errors
    /// The broker's refusal, or `internal` when the broker cannot be asked or its answer is not
    /// C11.
    pub fn call(&mut self, method: &str, host: &str, path: &str) -> Result<Response, Refused> {
        let broken = |e: &dyn std::fmt::Display| Refused {
            code: BrokerCallError::Internal,
            message: format!("broker: {e}"),
        };
        let call = BrokerCall {
            method: method.to_owned(),
            host: host.to_owned(),
            path: path.to_owned(),
        };
        let mut line = serde_json::to_vec(&call).map_err(|e| broken(&e))?;
        line.push(b'\n');
        self.writer.write_all(&line).map_err(|e| broken(&e))?;
        let mut answer = Vec::new();
        (self.reader.by_ref())
            .take(MAX_ANSWER)
            .read_until(b'\n', &mut answer)
            .map_err(|e| broken(&e))?;
        let answer = answer
            .strip_suffix(b"\n")
            .ok_or_else(|| broken(&"no answer line"))?;
        let answer: BrokerCallReply = serde_json::from_slice(answer).map_err(|e| broken(&e))?;
        match (answer.status, answer.length, answer.error, answer.message) {
            (None, None, Some(code), Some(message)) => Err(Refused { code, message }),
            (Some(status), Some(length), None, None) if length <= MAX_BODY => {
                let status = u16::try_from(status).map_err(|e| broken(&e))?;
                let mut body = vec![0; usize::try_from(length).map_err(|e| broken(&e))?];
                self.reader.read_exact(&mut body).map_err(|e| broken(&e))?;
                Ok(Response { status, body })
            }
            _ => Err(broken(&"an answer that is neither a response nor an error")),
        }
    }
}

/// The broker socket systemd passed to this pid as the fd named `broker` (`sd_listen_fds(3)`),
/// taken once.
fn broker() -> Result<UnixStream, String> {
    let var = |name: &str| std::env::var(name).map_err(|e| format!("{name}: {e}"));
    // listenfd accepts a missing LISTEN_PID; a connector run always has one.
    if var("LISTEN_PID")?.parse::<u32>().ok() != Some(std::process::id()) {
        return Err("LISTEN_PID is not this process".to_owned());
    }
    let names = var("LISTEN_FDNAMES")?;
    let index = names
        .split(':')
        .position(|name| name == "broker")
        .ok_or_else(|| format!("no fd named broker in LISTEN_FDNAMES {names}"))?;
    let family = i32::from(AddressFamily::UNIX.as_raw());
    let stream = i32::try_from(SocketType::STREAM.as_raw()).map_err(|e| e.to_string())?;
    ListenFd::from_env()
        .take_custom::<UnixStream>(index, family, stream, "unix stream socket")
        .map_err(|e| format!("fd {index} of LISTEN_FDS: {e}"))?
        .ok_or_else(|| format!("LISTEN_FDS passes no fd {index}"))
}

/// The C11 `Error` of `refused` for `what`: the broker's `auth_failed`, `key_unreadable` and
/// `source_unavailable` keep their code, an answer over the cap is `source_unavailable`, and a
/// call the broker does not send for this caller is `internal`.
pub fn error(what: &str, refused: &Refused) -> Error {
    let code = match refused.code {
        BrokerCallError::AuthFailed => ErrorCode::AuthFailed,
        BrokerCallError::KeyUnreadable => ErrorCode::KeyUnreadable,
        BrokerCallError::SourceUnavailable | BrokerCallError::TooLarge => {
            ErrorCode::SourceUnavailable
        }
        BrokerCallError::NotDeclared
        | BrokerCallError::Refused
        | BrokerCallError::Gated
        | BrokerCallError::Internal => ErrorCode::Internal,
    };
    fail(code, format!("{what}: {}", refused.message))
}
