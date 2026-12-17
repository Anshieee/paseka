//! The HTTP/1.1 of one connection: one request read within its limits and deadline, one answer
//! with `Server: paseka-intake`, `Content-Length` and `Connection: close` (the hand-rolled
//! approach of `paseka-api`, ADR-0130, ADR-0137 section 4).

use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::Instant;

/// The most bytes of a request head.
pub const MAX_HEAD: usize = 16 * 1024;
/// The most bytes of a request body: the cap of a C13 batch and of a C14 report.
pub const MAX_BODY: usize = 64 * 1024;

/// One request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The method, as sent.
    pub method: String,
    /// The request target without query.
    pub path: String,
    /// The header fields, names lowercase, in order.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

impl Request {
    /// The value of the first header `name` (lowercase).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// An answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// The status code.
    pub status: u16,
    /// Extra header fields.
    pub headers: Vec<(&'static str, String)>,
    /// The `Content-Type` of a body.
    pub content_type: Option<&'static str>,
    /// The body.
    pub body: Vec<u8>,
}

impl Response {
    /// An `application/json` answer of `status`.
    pub fn json(status: u16, body: &serde_json::Value) -> Self {
        Self {
            status,
            headers: Vec::new(),
            content_type: Some("application/json"),
            body: body.to_string().into_bytes(),
        }
    }

    /// A refusal: `{"error": reason}` with `status`.
    pub fn error(status: u16, reason: &str) -> Self {
        Self::json(status, &serde_json::json!({ "error": reason }))
    }

    /// A `text/plain` answer of `status`.
    pub fn text(status: u16, body: &str) -> Self {
        Self {
            status,
            headers: Vec::new(),
            content_type: Some("text/plain; charset=utf-8"),
            body: body.as_bytes().to_vec(),
        }
    }

    /// The same answer with header `name: value`.
    #[must_use]
    pub fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    /// Writes the answer to `out`.
    ///
    /// # Errors
    /// The write error.
    pub fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let mut text = format!(
            "HTTP/1.1 {} {}\r\nServer: paseka-intake\r\n",
            self.status,
            reason(self.status)
        );
        for (name, value) in &self.headers {
            let _ = write!(text, "{name}: {value}\r\n");
        }
        if let Some(ct) = self.content_type {
            let _ = write!(text, "Content-Type: {ct}\r\n");
        }
        let _ = write!(
            text,
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            self.body.len()
        );
        let mut bytes = text.into_bytes();
        bytes.extend_from_slice(&self.body);
        out.write_all(&bytes)?;
        out.flush()
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Content Too Large",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        507 => "Insufficient Storage",
        _ => "Status",
    }
}

/// A stream whose every read ends by one deadline: a slow sender cannot hold a connection longer.
pub struct Deadline<'a> {
    stream: &'a TcpStream,
    until: Instant,
}

impl<'a> Deadline<'a> {
    /// Reads of `stream` until `until`.
    pub fn new(stream: &'a TcpStream, until: Instant) -> Self {
        Self { stream, until }
    }
}

impl Read for Deadline<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        let mut stream = self.stream;
        stream.read(buf)
    }
}

/// Why no request was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Answer with this status.
    Status(u16),
    /// The peer sent nothing usable (closed): no answer.
    Gone,
}

/// Reads one request from `input`. A `POST` needs a `Content-Length` of at most [`MAX_BODY`],
/// checked before any byte of the body is read.
///
/// # Errors
/// The status that answers a request outside the limits (408 when the deadline passed), or
/// [`Refused::Gone`].
pub fn read_request(input: &mut impl Read) -> Result<Request, Refused> {
    let failed = |e: &io::Error| match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Refused::Status(408),
        _ => Refused::Gone,
    };
    let mut buf = Vec::new();
    let mut piece = [0u8; 4096];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HEAD {
            return Err(Refused::Status(431));
        }
        match input.read(&mut piece) {
            Ok(0) => return Err(Refused::Gone),
            Ok(n) => buf.extend_from_slice(&piece[..n]),
            Err(e) => return Err(failed(&e)),
        }
    };
    if end > MAX_HEAD {
        return Err(Refused::Status(431));
    }
    let bad = Refused::Status(400);
    let head = std::str::from_utf8(&buf[..end - 4]).map_err(|_| bad)?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (first.next(), first.next(), first.next(), first.next())
    else {
        return Err(bad);
    };
    if !version.starts_with("HTTP/1.") || method.is_empty() {
        return Err(bad);
    }
    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(bad)?;
        if name.is_empty() || name.contains([' ', '\t']) {
            return Err(bad);
        }
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
    let request = Request {
        method: method.to_owned(),
        path: target.split('?').next().unwrap_or_default().to_owned(),
        headers,
        body: Vec::new(),
    };
    if request.header("transfer-encoding").is_some() {
        return Err(Refused::Status(501));
    }
    // Two `Content-Length` fields are a smuggling shape (RFC 9112 section 6.3): refused.
    if request
        .headers
        .iter()
        .filter(|(n, _)| n == "content-length")
        .count()
        > 1
    {
        return Err(Refused::Status(400));
    }
    let length = match request.header("content-length") {
        None if request.method == "POST" => return Err(Refused::Status(411)),
        None => 0,
        Some(v) => v.parse::<usize>().map_err(|_| bad)?,
    };
    if length > MAX_BODY {
        return Err(Refused::Status(413));
    }
    let mut body = buf.split_off(end);
    while body.len() < length {
        match input.read(&mut piece) {
            Ok(0) => return Err(Refused::Gone),
            Ok(n) => body.extend_from_slice(&piece[..n]),
            Err(e) => return Err(failed(&e)),
        }
    }
    if body.len() > length {
        return Err(bad);
    }
    Ok(Request { body, ..request })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn two_content_lengths_are_refused() {
        let raw = b"POST /v1/report HTTP/1.1\r\nContent-Length: 2\r\nContent-Length: 3\r\n\r\n{}";
        assert_eq!(read_request(&mut &raw[..]), Err(Refused::Status(400)));
    }

    #[test]
    fn reads_a_request_and_refuses_what_is_outside_the_limits() {
        let raw = b"POST /x/v1/report HTTP/1.1\r\nHost: h\r\nContent-Length: 2\r\n\r\n{}";
        let r = read_request(&mut &raw[..]).unwrap();
        assert_eq!(
            (r.method.as_str(), r.path.as_str()),
            ("POST", "/x/v1/report")
        );
        assert_eq!(r.body, b"{}");
        let big = format!(
            "POST /v1/report HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY + 1
        );
        assert_eq!(read_request(&mut big.as_bytes()), Err(Refused::Status(413)));
        let none = b"POST /v1/report HTTP/1.1\r\n\r\n";
        assert_eq!(read_request(&mut &none[..]), Err(Refused::Status(411)));
        let long = format!("GET / HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(MAX_HEAD));
        assert_eq!(
            read_request(&mut long.as_bytes()),
            Err(Refused::Status(431))
        );
        let chunked = b"POST /v1/report HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n";
        assert_eq!(read_request(&mut &chunked[..]), Err(Refused::Status(501)));
        assert_eq!(
            read_request(&mut &b"nonsense\r\n\r\n"[..]),
            Err(Refused::Status(400))
        );
        assert_eq!(
            read_request(&mut &b"POST /v1/report HTTP/1.1\r\nContent-Length: 9\r\n\r\n{}"[..]),
            Err(Refused::Gone)
        );
    }
}
