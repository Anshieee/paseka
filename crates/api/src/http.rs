//! The HTTP/1.1 of one connection: requests read within their limits one after another, each
//! answer with `Server: paseka-api <build identity>`, `Content-Length` and `Connection:
//! keep-alive` or `close` (ADR-0146).

use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::Instant;

use paseka_contracts::BUILD_VERSION;

/// The most bytes of a request head.
pub const MAX_HEAD: usize = 16 * 1024;
/// The most bytes of a request body.
pub const MAX_BODY: usize = 1024 * 1024;

/// A stream whose every read ends by one deadline: a client that sends its request a byte at a
/// time cannot hold a connection past the deadline (a timeout per read alone would let it).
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

/// One request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The method, as sent.
    pub method: String,
    /// The request target without query.
    pub path: String,
    /// The query after `?`, empty without one.
    pub query: String,
    /// The header fields, names lowercase, in order.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

impl Request {
    /// The value of the query parameter `name`, as sent (the API's values need no decoding).
    pub fn param(&self, name: &str) -> Option<&str> {
        self.query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v)
    }

    /// The value of the query parameter `name` percent-decoded, `+` as a space; none when it is
    /// absent or does not decode to UTF-8.
    pub fn param_decoded(&self, name: &str) -> Option<String> {
        let raw = self.param(name)?.as_bytes();
        let mut bytes = Vec::with_capacity(raw.len());
        let mut at = 0;
        while at < raw.len() {
            match raw[at] {
                b'%' => {
                    let hex = std::str::from_utf8(raw.get(at + 1..at + 3)?).ok()?;
                    bytes.push(u8::from_str_radix(hex, 16).ok()?);
                    at += 3;
                }
                b'+' => {
                    bytes.push(b' ');
                    at += 1;
                }
                byte => {
                    bytes.push(byte);
                    at += 1;
                }
            }
        }
        String::from_utf8(bytes).ok()
    }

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
    /// An answer of `status` without body.
    pub fn empty(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            content_type: None,
            body: Vec::new(),
        }
    }

    /// An `application/json` answer of `status`.
    pub fn json(status: u16, body: &serde_json::Value) -> Self {
        Self {
            status,
            headers: Vec::new(),
            content_type: Some("application/json"),
            body: body.to_string().into_bytes(),
        }
    }

    /// The same answer with header `name: value`.
    #[must_use]
    pub fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    /// Writes the answer to `out` with `Connection: close`; a `HEAD` request gets no body.
    ///
    /// # Errors
    /// The write error.
    pub fn write(&self, out: &mut impl Write, head_only: bool) -> io::Result<()> {
        self.write_on(out, head_only, false)
    }

    /// Writes the answer to `out`, saying whether the connection stays open for the next
    /// request; a `HEAD` request gets no body.
    ///
    /// # Errors
    /// The write error.
    pub fn write_on(&self, out: &mut impl Write, head_only: bool, keep: bool) -> io::Result<()> {
        let mut text = format!(
            "HTTP/1.1 {} {}\r\nServer: paseka-api {BUILD_VERSION}\r\n",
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
            "Content-Length: {}\r\nConnection: {}\r\n\r\n",
            self.body.len(),
            if keep { "keep-alive" } else { "close" }
        );
        let mut bytes = text.into_bytes();
        if !head_only {
            bytes.extend_from_slice(&self.body);
        }
        out.write_all(&bytes)?;
        out.flush()
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        303 => "See Other",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        411 => "Length Required",
        413 => "Content Too Large",
        409 => "Conflict",
        415 => "Unsupported Media Type",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

/// Reads one request from `input`.
///
/// # Errors
/// The status that answers a request outside the limits, or `None` when the peer sent
/// nothing usable (closed, timed out).
pub fn read_request(input: &mut impl Read) -> Result<Request, Option<u16>> {
    let mut carry = Vec::new();
    let (request, _) = read_next(input, &mut carry)?;
    // One request per read: bytes after its body are not another one here.
    if carry.is_empty() {
        Ok(request)
    } else {
        Err(Some(400))
    }
}

/// Reads the next request of a connection from `carry` (the bytes read after the last one) and
/// `input`, leaving in `carry` what follows it; whether the client keeps the connection open
/// (HTTP/1.1 without `Connection: close`).
///
/// # Errors
/// The status that answers a request outside the limits, or `None` when the peer sent
/// nothing usable (closed, timed out).
pub fn read_next(
    input: &mut impl Read,
    carry: &mut Vec<u8>,
) -> Result<(Request, bool), Option<u16>> {
    let mut buf = std::mem::take(carry);
    let mut piece = [0u8; 4096];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HEAD {
            return Err(Some(431));
        }
        match input.read(&mut piece) {
            Ok(0) | Err(_) => return Err(None),
            Ok(n) => buf.extend_from_slice(&piece[..n]),
        }
    };
    if end > MAX_HEAD {
        return Err(Some(431));
    }
    let head = std::str::from_utf8(&buf[..end - 4]).map_err(|_| Some(400))?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (first.next(), first.next(), first.next(), first.next())
    else {
        return Err(Some(400));
    };
    if !version.starts_with("HTTP/1.") || method.is_empty() {
        return Err(Some(400));
    }
    let http11 = version == "HTTP/1.1";
    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(Some(400))?;
        if name.is_empty() || name.contains([' ', '\t']) {
            return Err(Some(400));
        }
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
    let request = Request {
        method: method.to_owned(),
        path: target.split('?').next().unwrap_or_default().to_owned(),
        query: target
            .split_once('?')
            .map_or_else(String::new, |(_, q)| q.to_owned()),
        headers,
        body: Vec::new(),
    };
    if request.header("transfer-encoding").is_some() {
        return Err(Some(501));
    }
    // Two `Content-Length` fields are a smuggling shape (RFC 9112 section 6.3): refused.
    if request
        .headers
        .iter()
        .filter(|(n, _)| n == "content-length")
        .count()
        > 1
    {
        return Err(Some(400));
    }
    let length = match request.header("content-length") {
        None => 0,
        Some(v) => v.parse::<usize>().map_err(|_| Some(400))?,
    };
    if length > MAX_BODY {
        return Err(Some(413));
    }
    let mut body = buf.split_off(end);
    while body.len() < length {
        match input.read(&mut piece) {
            Ok(0) | Err(_) => return Err(None),
            Ok(n) => body.extend_from_slice(&piece[..n]),
        }
    }
    *carry = body.split_off(length);
    let keep = http11
        && !request
            .header("connection")
            .is_some_and(|c| c.split(',').any(|t| t.trim().eq_ignore_ascii_case("close")));
    Ok((Request { body, ..request }, keep))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn two_content_lengths_are_refused() {
        let raw = b"POST /mcp HTTP/1.1\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(read_request(&mut &raw[..]), Err(Some(400)));
    }

    #[test]
    fn a_request_sent_a_byte_at_a_time_ends_at_the_deadline() {
        use std::io::Write as _;
        use std::net::TcpListener;
        use std::time::Duration;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        // A byte every 20 ms for 3 s: no single read waits long, the whole request never ends.
        let trickle = std::thread::spawn(move || {
            for _ in 0..150 {
                if client.write_all(b"a").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let started = Instant::now();
        let mut input = Deadline::new(&server, started + Duration::from_millis(200));
        assert_eq!(read_request(&mut input), Err(None));
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "{:?}",
            started.elapsed()
        );
        drop(server);
        trickle.join().unwrap();
    }

    #[test]
    fn reads_a_request_and_refuses_what_is_outside_the_limits() {
        let raw =
            b"POST /mcp?x=1&lang=ru HTTP/1.1\r\nHost: 127.0.0.1:1\r\nContent-Length: 2\r\n\r\n{}";
        let r = read_request(&mut &raw[..]).unwrap();
        assert_eq!((r.method.as_str(), r.path.as_str()), ("POST", "/mcp"));
        assert_eq!(r.header("host"), Some("127.0.0.1:1"));
        assert_eq!((r.param("lang"), r.param("y")), (Some("ru"), None));
        assert_eq!(r.body, b"{}");
        let big = format!(
            "POST /mcp HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY + 1
        );
        assert_eq!(read_request(&mut big.as_bytes()), Err(Some(413)));
        let long = format!("GET / HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(MAX_HEAD));
        assert_eq!(read_request(&mut long.as_bytes()), Err(Some(431)));
        let chunked = b"POST /mcp HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n";
        assert_eq!(read_request(&mut &chunked[..]), Err(Some(501)));
        assert_eq!(read_request(&mut &b"nonsense\r\n\r\n"[..]), Err(Some(400)));
        assert_eq!(
            read_request(&mut &b"POST /mcp HTTP/1.1\r\nContent-Length: 9\r\n\r\n{}"[..]),
            Err(None)
        );
    }

    #[test]
    fn reads_the_requests_of_one_connection_one_after_another() {
        let raw = b"POST /a HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}GET /b HTTP/1.1\r\nConnection: close\r\n\r\nGET /c HTTP/1.0\r\n\r\n";
        let mut input = &raw[..];
        let mut carry = Vec::new();
        let (a, keep) = read_next(&mut input, &mut carry).unwrap();
        assert_eq!(
            (a.path.as_str(), a.body.as_slice(), keep),
            ("/a", &b"{}"[..], true)
        );
        let (b, keep) = read_next(&mut input, &mut carry).unwrap();
        assert_eq!((b.path.as_str(), keep), ("/b", false));
        let (c, keep) = read_next(&mut input, &mut carry).unwrap();
        assert_eq!((c.path.as_str(), keep), ("/c", false));
        assert_eq!(read_next(&mut input, &mut carry), Err(None));
        let mut out = Vec::new();
        Response::empty(204)
            .write_on(&mut out, false, true)
            .unwrap();
        assert!(
            String::from_utf8(out)
                .unwrap()
                .contains("Connection: keep-alive\r\n")
        );
    }
}
