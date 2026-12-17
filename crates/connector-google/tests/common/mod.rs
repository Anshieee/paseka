//! Every builder of the connector's tests: the synthetic messages, keys and requests, a fake
//! Google REST server (the token endpoint and Gmail) on loopback, a fake broker on fd 3, a run of
//! `paseka-connector-gmail` over its stdio seam, and a dial that records what reaches it.

// Each test crate compiles this module and uses only a subset of it.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, IoSlice, Read, Write};
use std::mem::MaybeUninit;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use paseka_contracts::generated::c11::{ErrorCode, Line, LineType};
use paseka_https::Dial;
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags};
use serde_json::{Value, json};

/// The synthetic OAuth client's id.
pub(crate) const CLIENT_ID: &str = "gmail-id-0000.apps.googleusercontent.com";
/// The synthetic OAuth client's secret.
pub(crate) const CLIENT_SECRET: &str = "gmail-secret-0000";
/// The synthetic grant's refresh token.
pub(crate) const REFRESH_TOKEN: &str = "gmail-refresh-0000";
/// The synthetic access token the fake token endpoint answers.
pub(crate) const ACCESS_TOKEN: &str = "gmail-access-0000";
/// The scope of Gmail.
pub(crate) const GMAIL_SCOPE: &str = "https://www.googleapis.com/auth/gmail.modify";
/// The scope of Calendar.
pub(crate) const CALENDAR_SCOPE: &str = "https://www.googleapis.com/auth/calendar";
/// Every synthetic secret no line or stderr may hold.
pub(crate) const SECRETS: [&str; 3] = [CLIENT_SECRET, REFRESH_TOKEN, ACCESS_TOKEN];
/// The start of every message list request, as [`calls`] shows it.
pub(crate) const LIST: &str = "GET /gmail/v1/users/me/messages?maxResults=500";
/// The internal date of message 0, in milliseconds and in seconds.
const BASE_MS: u64 = 1_765_000_000_000;
const BASE_AT: f64 = 1_765_000_000.0;
/// The shell that moves the broker from its stdin to fd 3, the request file to stdin, and keeps
/// its pid across exec.
const SHELL: &str =
    r#"LISTEN_PID=$$ LISTEN_FDS=1 LISTEN_FDNAMES=broker exec "$0" "$@" 3<&0 0<"$REQUEST""#;

/// One synthetic message of the fake Gmail.
#[derive(Debug, Clone)]
pub(crate) struct Mail {
    /// Its message id, 16 hex digits.
    pub(crate) id: String,
    /// Its internal date in milliseconds.
    pub(crate) ms: u64,
    /// The same date in seconds, as the item's `at`.
    pub(crate) at: f64,
    /// Its subject, which no error may hold.
    pub(crate) subject: String,
    /// The original message.
    pub(crate) raw: Vec<u8>,
}

impl Mail {
    /// The cursor of a run whose last put message is this one.
    pub(crate) fn cursor(&self) -> String {
        format!("{}:{}", self.ms, self.id)
    }
}

/// The message `n` with `head` lines before the subject and `body` after the empty line.
fn mail_of(n: u32, head: &str, subject: &str, body: &str) -> Mail {
    let raw = format!(
        "From: Sender {n} <sender-{n}@example.test>\r\nTo: owner@example.test\r\n{head}\
         Subject: {subject}\r\n\r\n{body}"
    );
    Mail {
        id: format!("18c0{n:012x}"),
        ms: BASE_MS + u64::from(n) * 60_000,
        at: BASE_AT + f64::from(n) * 60.0,
        subject: subject.to_owned(),
        raw: raw.into_bytes(),
    }
}

/// The plain-text message `n`, a minute after message `n - 1`: subject `Plan n`, body
/// `Body of plan n`.
pub(crate) fn mail(n: u32) -> Mail {
    mail_of(
        n,
        "Content-Type: text/plain; charset=utf-8\r\n",
        &format!("Plan {n}"),
        &format!("Body of plan {n}\r\n"),
    )
}

/// The message `n` with an encoded-word subject (`Caf\u{e9} n`) and a multipart body whose plain
/// part is quoted-printable (`Plain caf\u{e9} n`) beside an HTML part.
pub(crate) fn multipart_mail(n: u32) -> Mail {
    let body = format!(
        "--b{n}\r\nContent-Type: text/html\r\n\r\n<p>HTML {n}</p>\r\n\
         --b{n}\r\nContent-Type: text/plain; charset=UTF-8\r\n\
         Content-Transfer-Encoding: quoted-printable\r\n\r\nPlain caf=C3=A9 {n}\r\n--b{n}--\r\n"
    );
    let mut mail = mail_of(
        n,
        &format!("MIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=\"b{n}\"\r\n"),
        &format!("=?UTF-8?Q?Caf=C3=A9_{n}?="),
        &body,
    );
    mail.subject = format!("Caf\u{e9} {n}");
    mail
}

/// The messages `1..=n`, oldest first.
pub(crate) fn mails(n: u32) -> Vec<Mail> {
    (1..=n).map(mail).collect()
}

/// `bytes` in base64, URL-safe without padding when `url`, else standard with padding.
pub(crate) fn base64(bytes: &[u8], url: bool) -> String {
    let alphabet: &[u8; 64] = if url {
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
    } else {
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
    };
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let byte = |i: usize| usize::from(chunk.get(i).copied().unwrap_or(0));
        let n = (byte(0) << 16) | (byte(1) << 8) | byte(2);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(alphabet[(n >> (18 - 6 * i)) & 63]));
            } else if !url {
                out.push('=');
            }
        }
    }
    out
}

/// The synthetic Web application client as the stash holds it.
pub(crate) fn client_json() -> String {
    json!({"web": {"client_id": CLIENT_ID, "client_secret": CLIENT_SECRET, "redirect_uris": []}})
        .to_string()
}

/// The synthetic grant of `scope` as the stash holds it.
pub(crate) fn grant_json(scope: &str) -> String {
    json!({"refresh_token": REFRESH_TOKEN, "scope": scope}).to_string()
}

/// The text of a key file the runner writes: one `NAME=<JSON string>` line per given secret.
pub(crate) fn key_text(client: Option<&str>, grant: Option<&str>) -> String {
    let mut text = String::new();
    for (name, value) in [
        ("GOOGLE_OAUTH_CLIENT", client),
        ("GOOGLE_OAUTH_TOKEN", grant),
    ] {
        if let Some(value) = value {
            text.push_str(name);
            text.push('=');
            text.push_str(&Value::from(value).to_string());
            text.push('\n');
        }
    }
    text
}

/// The key file of the synthetic client and its grant of Gmail.
pub(crate) fn gmail_key() -> String {
    key_file(&key_text(
        Some(&client_json()),
        Some(&grant_json(&format!("{CALENDAR_SCOPE} {GMAIL_SCOPE}"))),
    ))
}

/// A fresh key file holding `text`; its path.
pub(crate) fn key_file(text: &str) -> String {
    let path = scratch().join("google.key");
    std::fs::write(&path, text).expect("key file");
    path.to_str().expect("UTF-8 path").to_owned()
}

/// The C11 `Request` of a run.
pub(crate) fn request(cursor: Option<&str>, limit: u64, key_file: Option<&str>) -> Value {
    json!({
        "contract": "0.3.1",
        "cursor": cursor,
        "limit": limit,
        "key_file": key_file,
        "data_dir": "/nonexistent/data",
    })
}

/// A fresh directory under the temp dir.
pub(crate) fn scratch() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "paseka-connector-google-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// One request the fake Google server read.
#[derive(Debug, Clone)]
pub(crate) struct Seen {
    /// Its method.
    pub(crate) method: String,
    /// Its path with the query.
    pub(crate) path: String,
    /// Its `Authorization` header.
    pub(crate) authorization: Option<String>,
    /// Its body.
    pub(crate) body: String,
}

/// Each request of `seen` as `METHOD path`.
pub(crate) fn calls(seen: &[Seen]) -> Vec<String> {
    seen.iter()
        .map(|s| format!("{} {}", s.method, s.path))
        .collect()
}

/// What the fake answers.
struct State {
    mails: Vec<Mail>,
    page: usize,
    token: (u16, String),
    list: Option<(u16, String)>,
    failing: Option<String>,
    seen: Vec<Seen>,
}

/// A fake Google REST server on loopback: the token endpoint at `POST /token`, Gmail's message
/// list newest first in pages of two, and each message by its id in the `raw` format.
pub(crate) struct Google {
    /// Its loopback address, the connector's `--loopback`.
    pub(crate) addr: SocketAddr,
    state: Arc<Mutex<State>>,
}

impl Google {
    /// The fake serving `mails`, oldest first, whose token endpoint grants Gmail.
    pub(crate) fn start(mails: Vec<Mail>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let addr = listener.local_addr().expect("address");
        let token = json!({
            "access_token": ACCESS_TOKEN,
            "expires_in": 3599,
            "scope": format!("{GMAIL_SCOPE} {CALENDAR_SCOPE}"),
            "token_type": "Bearer",
        });
        let state = Arc::new(Mutex::new(State {
            mails,
            page: 2,
            token: (200, token.to_string()),
            list: None,
            failing: None,
            seen: Vec::new(),
        }));
        let shared = Arc::clone(&state);
        thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let state = Arc::clone(&shared);
                thread::spawn(move || serve(conn, &state));
            }
        });
        Self { addr, state }
    }

    /// The token endpoint answers `status` with `body`.
    pub(crate) fn token_answer(&self, status: u16, body: &Value) {
        self.state.lock().expect("state").token = (status, body.to_string());
    }

    /// The message list answers `status` with `body`.
    pub(crate) fn list_answer(&self, status: u16, body: &Value) {
        self.state.lock().expect("state").list = Some((status, body.to_string()));
    }

    /// The message `id` answers HTTP 500.
    pub(crate) fn fail_message(&self, id: &str) {
        self.state.lock().expect("state").failing = Some(id.to_owned());
    }

    /// The requests read so far, and forgets them.
    pub(crate) fn take_seen(&self) -> Vec<Seen> {
        std::mem::take(&mut self.state.lock().expect("state").seen)
    }
}

/// Answers the requests of one kept-alive connection until it closes.
fn serve(conn: TcpStream, state: &Mutex<State>) {
    let Ok(mut writer) = conn.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(conn);
    while let Some(seen) = read_request(&mut reader) {
        let (status, body) = answer(state, seen);
        let head = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let sent = writer
            .write_all(head.as_bytes())
            .and_then(|()| writer.write_all(body.as_bytes()));
        if sent.is_err() {
            return;
        }
    }
}

/// The next request on `reader`; none once the connection closed.
fn read_request(reader: &mut BufReader<TcpStream>) -> Option<Seen> {
    let mut first = String::new();
    if reader.read_line(&mut first).ok()? == 0 {
        return None;
    }
    let mut words = first.split_whitespace();
    let (method, path) = (words.next()?.to_owned(), words.next()?.to_owned());
    let (mut length, mut authorization) = (0, None);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let Some((key, value)) = line.trim_end().split_once(':') else {
            break;
        };
        if key.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().ok()?;
        } else if key.eq_ignore_ascii_case("authorization") {
            authorization = Some(value.trim().to_owned());
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some(Seen {
        method,
        path,
        authorization,
        body: String::from_utf8(body).expect("UTF-8 body"),
    })
}

/// The status and body the fake answers `seen` with.
fn answer(state: &Mutex<State>, seen: Seen) -> (u16, String) {
    let mut state = state.lock().expect("state");
    let (route, query) = seen
        .path
        .split_once('?')
        .unwrap_or((seen.path.as_str(), ""));
    let answered = match (seen.method.as_str(), route) {
        ("POST", "/token") => state.token.clone(),
        ("GET", "/gmail/v1/users/me/messages") => {
            state.list.clone().unwrap_or_else(|| state.page_of(query))
        }
        ("GET", route) => match route.strip_prefix("/gmail/v1/users/me/messages/") {
            Some(id) => state.message(id),
            None => (404, "{}".to_owned()),
        },
        _ => (404, "{}".to_owned()),
    };
    state.seen.push(seen);
    answered
}

impl State {
    /// The list page of `query`'s `pageToken`, newest first.
    fn page_of(&self, query: &str) -> (u16, String) {
        let offset = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("pageToken=page-"))
            .map_or(0, |n| n.parse::<usize>().expect("page token"));
        let newest: Vec<&Mail> = self.mails.iter().rev().collect();
        let page: Vec<Value> = newest
            .iter()
            .skip(offset)
            .take(self.page)
            .map(|m| json!({"id": m.id, "threadId": m.id}))
            .collect();
        let mut answer = json!({"resultSizeEstimate": newest.len()});
        if !page.is_empty() {
            answer["messages"] = Value::Array(page);
        }
        if offset + self.page < newest.len() {
            answer["nextPageToken"] = json!(format!("page-{}", offset + self.page));
        }
        (200, answer.to_string())
    }

    /// The message `id` in the `raw` format.
    fn message(&self, id: &str) -> (u16, String) {
        if self.failing.as_deref() == Some(id) {
            let error =
                json!({"error": {"code": 500, "message": "synthetic", "status": "INTERNAL"}});
            return (500, error.to_string());
        }
        match self.mails.iter().find(|m| m.id == id) {
            Some(m) => {
                let answer = json!({
                    "id": m.id,
                    "threadId": m.id,
                    "internalDate": m.ms.to_string(),
                    "raw": base64(&m.raw, true),
                });
                (200, answer.to_string())
            }
            None => (404, "{}".to_owned()),
        }
    }
}

/// A fake broker on `runner` that connects every request for `google`'s address to it and
/// passes the socket, and refuses any other entry `not_allowed`; it answers the entries asked
/// once the connector closed its end.
fn fake_broker(runner: UnixStream, google: SocketAddr) -> JoinHandle<Vec<String>> {
    thread::spawn(move || {
        let entry = google.to_string();
        let mut seen = Vec::new();
        for line in BufReader::new(&runner).lines() {
            let line = line.expect("request line");
            let request: Value = serde_json::from_str(&line).expect("broker request");
            let asked = request["connect"].as_str().expect("connect").to_owned();
            let socket = (asked == entry).then(|| TcpStream::connect(google).expect("fake"));
            let reply = if socket.is_some() {
                format!("{{\"ok\":\"{entry}\"}}\n")
            } else {
                "{\"error\":\"not_allowed\"}\n".to_owned()
            };
            seen.push(asked);
            let fds: Vec<_> = socket.iter().map(AsFd::as_fd).collect();
            let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
            let mut control = SendAncillaryBuffer::new(&mut space);
            if !fds.is_empty() {
                assert!(control.push(SendAncillaryMessage::ScmRights(&fds)));
            }
            let sent = rustix::net::sendmsg(
                &runner,
                &[IoSlice::new(reply.as_bytes())],
                &mut control,
                SendFlags::NOSIGNAL,
            )
            .expect("sendmsg");
            assert_eq!(sent, reply.len());
        }
        seen
    })
}

/// One run of the binary.
pub(crate) struct Run {
    /// Whether it exited 0.
    pub(crate) success: bool,
    /// Its stdout lines.
    pub(crate) lines: Vec<Line>,
    /// Its stderr.
    pub(crate) stderr: String,
    /// The entries it asked the broker for.
    pub(crate) broker: Vec<String>,
}

impl Run {
    /// The external ids of its items, in order, after checking that each item is followed by
    /// its checkpoint at the item's cursor and that `done` ends the run at the last one.
    pub(crate) fn ids(&self, mails: &[Mail]) -> Vec<String> {
        assert!(self.success, "stderr: {}", self.stderr);
        let (done, pages) = self.lines.split_last().expect("a done line");
        assert_eq!(done.r#type, LineType::Done, "{done:?}");
        let mut ids = Vec::new();
        for pair in pages.chunks(2) {
            let [item, checkpoint] = pair else {
                panic!("an item without its checkpoint")
            };
            assert_eq!(item.r#type, LineType::Item);
            assert_eq!(checkpoint.r#type, LineType::Checkpoint);
            let id = item.external_id.clone().expect("external_id");
            let known = mails.iter().find(|m| m.id == id).expect("a known message");
            assert_eq!(checkpoint.cursor.as_deref(), Some(known.cursor().as_str()));
            ids.push(id);
        }
        let last = pages
            .last()
            .and_then(|checkpoint| checkpoint.cursor.as_ref());
        assert_eq!(done.cursor.as_ref(), last);
        ids
    }

    /// The `error` line that ends the run, after checking that it failed.
    pub(crate) fn error(&self) -> &Line {
        assert!(!self.success, "the run succeeded: {:?}", self.lines);
        let last = self.lines.last().expect("a last line");
        assert_eq!(last.r#type, LineType::Error, "{last:?}");
        last
    }

    /// The code and message of the run's `error` line, after checking that it is the run's only
    /// line and that no secret reached any output.
    pub(crate) fn only_error(&self) -> (ErrorCode, String) {
        let error = self.error();
        assert_eq!(self.lines.len(), 1, "{:?}", self.lines);
        self.assert_holds_no_secret(&[]);
        (
            error.code.expect("code"),
            error.message.clone().expect("message"),
        )
    }

    /// Asserts that no line and no stderr holds a synthetic secret or a word of `mails`'
    /// subjects but in an item.
    pub(crate) fn assert_holds_no_secret(&self, mails: &[Mail]) {
        let mut texts = vec![self.stderr.clone()];
        for line in self.lines.iter().filter(|l| l.r#type != LineType::Item) {
            texts.push(serde_json::to_string(line).expect("line"));
        }
        for text in texts {
            for secret in SECRETS {
                assert!(!text.contains(secret), "{secret} in {text}");
            }
            for sent in mails {
                assert!(!text.contains(&sent.subject), "a subject in {text}");
            }
        }
    }
}

/// Runs `paseka-connector-gmail --loopback` against `google` with `request` on stdin and the
/// fake broker on fd 3.
pub(crate) fn run(google: &Google, request: &Value) -> Run {
    let request_file = scratch().join("request.json");
    std::fs::write(&request_file, format!("{request}\n")).expect("request");
    let (runner, connector) = UnixStream::pair().expect("pair");
    let broker = fake_broker(runner, google.addr);
    let out = Command::new("/bin/sh")
        .args([
            "-c",
            SHELL,
            env!("CARGO_BIN_EXE_paseka-connector-gmail"),
            "--loopback",
            &google.addr.to_string(),
        ])
        .env("REQUEST", &request_file)
        .stdin(Stdio::from(OwnedFd::from(connector)))
        .output()
        .expect("connector runs");
    let stdout = String::from_utf8(out.stdout).expect("stdout is UTF-8");
    let lines = stdout
        .lines()
        .map(|text| serde_json::from_str(text).unwrap_or_else(|e| panic!("{text}: {e}")))
        .collect();
    Run {
        success: out.status.success(),
        lines,
        stderr: String::from_utf8(out.stderr).expect("stderr is UTF-8"),
        broker: broker.join().expect("broker"),
    }
}

/// What reached a [`Recorder`]: the hosts it dialed and the bytes written to its connections.
#[derive(Debug, Default)]
pub(crate) struct Recorded {
    /// The hosts, in order.
    pub(crate) hosts: Vec<String>,
    /// Every byte written.
    pub(crate) written: Vec<u8>,
}

/// A dial that records what reaches it; each connection answers one `HTTP/1.1 200` with `{}`
/// and closes.
#[derive(Debug, Clone, Default)]
pub(crate) struct Recorder(pub(crate) Rc<RefCell<Recorded>>);

/// A connection of a [`Recorder`].
pub(crate) struct RecordedConn {
    record: Rc<RefCell<Recorded>>,
    out: VecDeque<u8>,
}

impl Dial for Recorder {
    type Conn = RecordedConn;

    fn dial(&mut self, host: &str) -> Result<RecordedConn, String> {
        self.0.borrow_mut().hosts.push(host.to_owned());
        Ok(RecordedConn {
            record: Rc::clone(&self.0),
            out: b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{}"
                .iter()
                .copied()
                .collect(),
        })
    }
}

impl Write for RecordedConn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.record.borrow_mut().written.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for RecordedConn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(self.out.len());
        for (slot, byte) in buf.iter_mut().zip(self.out.drain(..n)) {
            *slot = byte;
        }
        Ok(n)
    }
}
