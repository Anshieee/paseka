//! One call of a daemon's HTTP/1.1 with JSON bodies over its Unix socket, as the engine (C6) and
//! the garden (C7) serve it: one request per connection, the daemon's `SO_PEERCRED` uid checked
//! against this process's own before a byte is sent, at most 1 MiB back within 30 s.

use std::io::{self, Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::host::Refusal;

/// The most bytes of one answer, head included.
pub const MAX_ANSWER: u64 = 1024 * 1024;
/// The longest one request may take.
pub const DEADLINE: Duration = Duration::from_secs(30);

/// The raw answer of the `daemon` at `socket` to `POST /v1/<method>` with `body`; `daemon` is its
/// name in a refusal's words.
///
/// # Errors
/// `unavailable` when the daemon does not answer or runs as another uid, `internal` for an answer
/// over [`MAX_ANSWER`].
pub fn post(socket: &Path, daemon: &str, method: &str, body: &Value) -> Result<Vec<u8>, Refusal> {
    let unavailable =
        |e: io::Error| Refusal::new("unavailable", format!("the {daemon} does not answer: {e}"));
    let mut stream = UnixStream::connect(socket).map_err(unavailable)?;
    let peer = rustix::net::sockopt::socket_peercred(&stream)
        .map_err(|e| unavailable(e.into()))?
        .uid
        .as_raw();
    let own = own_uid().map_err(unavailable)?;
    if peer != own {
        return Err(Refusal::new(
            "unavailable",
            format!("the {daemon} runs as uid {peer}, not as this uid {own}"),
        ));
    }
    stream
        .set_read_timeout(Some(DEADLINE))
        .map_err(unavailable)?;
    stream
        .set_write_timeout(Some(DEADLINE))
        .map_err(unavailable)?;
    let body = serde_json::to_vec(body)
        .map_err(|e| Refusal::new("internal", format!("the request: {e}")))?;
    let mut raw = format!(
        "POST /v1/{method} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    raw.extend_from_slice(&body);
    stream.write_all(&raw).map_err(unavailable)?;
    let mut answer = Vec::new();
    (&mut stream)
        .take(MAX_ANSWER + 1)
        .read_to_end(&mut answer)
        .map_err(unavailable)?;
    if u64::try_from(answer.len()).unwrap_or(u64::MAX) > MAX_ANSWER {
        return Err(Refusal::new(
            "internal",
            format!("the {daemon}'s answer is over 1 MiB"),
        ));
    }
    Ok(answer)
}

/// The status and JSON body of a raw answer; none when it is not HTTP/1.1 with a JSON body.
pub fn parse(answer: &[u8]) -> Option<(u16, Value)> {
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n")?;
    let status: u16 = std::str::from_utf8(&answer[..end])
        .ok()?
        .strip_prefix("HTTP/1.1 ")?
        .get(..3)?
        .parse()
        .ok()?;
    let body = serde_json::from_slice(&answer[end + 4..]).ok()?;
    Some((status, body))
}

/// This process's effective uid, from the credentials of a socket pair.
fn own_uid() -> io::Result<u32> {
    let (ours, _peer) = UnixStream::pair()?;
    let cred = rustix::net::sockopt::socket_peercred(&ours).map_err(io::Error::from)?;
    Ok(cred.uid.as_raw())
}
