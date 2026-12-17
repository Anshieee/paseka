//! Every builder of the connector's tests: the synthetic messages and requests, a fake Gmail
//! behind a fake broker on fd 3 that answers each C11 `BrokerCall`, and a run of
//! `paseka-connector-gmail` over its stdio seam.

// Each test crate compiles this module and uses only a subset of it.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};

use paseka_contracts::generated::c11::{
    BrokerCall, BrokerCallError, BrokerCallReply, ErrorCode, Line, LineType,
};
use serde_json::{Value, json};

/// The start of every message list call, as the calls show it.
pub(crate) const LIST: &str = "GET /gmail/v1/users/me/messages?maxResults=500";
/// The path of the owner's messages.
const MESSAGES: &str = "/gmail/v1/users/me/messages";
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

/// The C11 `Request` of a run, which names no key file.
pub(crate) fn request(cursor: Option<&str>, limit: u64) -> Value {
    json!({
        "contract": "0.4.0",
        "cursor": cursor,
        "limit": limit,
        "key_file": null,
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

/// The fake Gmail the fake broker answers from.
#[derive(Debug, Clone)]
pub(crate) struct Gmail {
    mails: Vec<Mail>,
    page: usize,
    list: Option<(u16, String)>,
    failing: Option<String>,
    oversize: Option<String>,
    refusal: Option<(BrokerCallError, String)>,
}

impl Gmail {
    /// The fake holding `mails`, oldest first, listed newest first in pages of two.
    pub(crate) fn new(mails: Vec<Mail>) -> Self {
        Self {
            mails,
            page: 2,
            list: None,
            failing: None,
            oversize: None,
            refusal: None,
        }
    }

    /// The message list answers `status` with `body`.
    pub(crate) fn list_answer(mut self, status: u16, body: &Value) -> Self {
        self.list = Some((status, body.to_string()));
        self
    }

    /// The message `id` answers HTTP 500.
    pub(crate) fn fail_message(mut self, id: &str) -> Self {
        self.failing = Some(id.to_owned());
        self
    }

    /// The raw message `id` is over the broker's cap: the broker answers `too_large`.
    pub(crate) fn oversize(mut self, id: &str) -> Self {
        self.oversize = Some(id.to_owned());
        self
    }

    /// The broker refuses every call with `code` and `message`.
    pub(crate) fn refuse(mut self, code: BrokerCallError, message: &str) -> Self {
        self.refusal = Some((code, message.to_owned()));
        self
    }

    /// The broker's answer to `call` and the body that follows it.
    fn answer(&self, call: &BrokerCall) -> (BrokerCallReply, Vec<u8>) {
        if let Some((code, message)) = &self.refusal {
            return (refusal(*code, message), Vec::new());
        }
        let (route, query) = call
            .path
            .split_once('?')
            .unwrap_or((call.path.as_str(), ""));
        let id = route
            .strip_prefix(MESSAGES)
            .and_then(|rest| rest.strip_prefix('/'));
        let (status, body) = match (call.method.as_str(), id) {
            ("GET", _) if route == MESSAGES => {
                self.list.clone().unwrap_or_else(|| self.page_of(query))
            }
            ("GET", Some(id)) if self.oversize.as_deref() == Some(id) && query == "format=raw" => {
                let over = format!("GET {}{route}: the response is over 16 MiB", call.host);
                return (refusal(BrokerCallError::TooLarge, &over), Vec::new());
            }
            ("GET", Some(id)) => self.message(id, query),
            _ => (404, "{}".to_owned()),
        };
        let length = u64::try_from(body.len()).expect("length");
        let answer = BrokerCallReply {
            status: Some(u64::from(status)),
            length: Some(length),
            error: None,
            message: None,
            operation: None,
            tag: None,
        };
        (answer, body.into_bytes())
    }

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

    /// The message `id` in the format of `query`: `format=raw`, or `format=minimal` without the
    /// message.
    fn message(&self, id: &str, query: &str) -> (u16, String) {
        if self.failing.as_deref() == Some(id) {
            let error =
                json!({"error": {"code": 500, "message": "synthetic", "status": "INTERNAL"}});
            return (500, error.to_string());
        }
        let Some(m) = self.mails.iter().find(|m| m.id == id) else {
            return (404, "{}".to_owned());
        };
        let mut answer = json!({
            "id": m.id,
            "threadId": m.id,
            "internalDate": m.ms.to_string(),
            "sizeEstimate": m.raw.len(),
        });
        if query == "format=raw" {
            answer["raw"] = json!(base64(&m.raw, true));
        }
        (200, answer.to_string())
    }
}

/// The broker's refusal with `code` and `message`.
fn refusal(code: BrokerCallError, message: &str) -> BrokerCallReply {
    BrokerCallReply {
        status: None,
        length: None,
        error: Some(code),
        message: Some(message.to_owned()),
        operation: None,
        tag: None,
    }
}

/// A fake broker on `runner` answering each call from `gmail`; once the connector closed its
/// end it answers the calls as `METHOD path`.
fn fake_broker(runner: UnixStream, gmail: Gmail) -> JoinHandle<Vec<String>> {
    thread::spawn(move || {
        let mut writer = runner.try_clone().expect("broker writer");
        let mut calls = Vec::new();
        for line in BufReader::new(runner).lines() {
            let line = line.expect("call line");
            let call: BrokerCall = serde_json::from_str(&line).expect("a C11 BrokerCall");
            calls.push(format!("{} {}", call.method, call.path));
            assert_eq!(call.host, "gmail.googleapis.com", "{line}");
            let (answer, body) = gmail.answer(&call);
            let mut out = serde_json::to_vec(&answer).expect("answer");
            out.push(b'\n');
            out.extend_from_slice(&body);
            if writer.write_all(&out).is_err() {
                break;
            }
        }
        calls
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
    /// The calls it sent the broker, as `METHOD path`.
    pub(crate) calls: Vec<String>,
}

impl Run {
    /// The external ids of its items in order, `too_large <id>` for a `too_large` line, after
    /// checking that each is followed by its checkpoint at the message's cursor and that `done`
    /// ends the run at the last one.
    pub(crate) fn ids(&self, mails: &[Mail]) -> Vec<String> {
        assert!(self.success, "stderr: {}", self.stderr);
        let (done, pages) = self.lines.split_last().expect("a done line");
        assert_eq!(done.r#type, LineType::Done, "{done:?}");
        let mut ids = Vec::new();
        for pair in pages.chunks(2) {
            let [item, checkpoint] = pair else {
                panic!("a line without its checkpoint")
            };
            assert_eq!(checkpoint.r#type, LineType::Checkpoint);
            let id = item.external_id.clone().expect("external_id");
            let known = mails.iter().find(|m| m.id == id).expect("a known message");
            assert_eq!(checkpoint.cursor.as_deref(), Some(known.cursor().as_str()));
            ids.push(match item.r#type {
                LineType::Item => id,
                LineType::TooLarge => format!("too_large {id}"),
                other => panic!("a {other:?} line before a checkpoint"),
            });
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
    /// line.
    pub(crate) fn only_error(&self) -> (ErrorCode, String) {
        let error = self.error();
        assert_eq!(self.lines.len(), 1, "{:?}", self.lines);
        (
            error.code.expect("code"),
            error.message.clone().expect("message"),
        )
    }

    /// Asserts that no line but an item and no stderr holds a subject of `mails`.
    pub(crate) fn assert_holds_no_subject(&self, mails: &[Mail]) {
        let mut texts = vec![self.stderr.clone()];
        for line in self.lines.iter().filter(|l| l.r#type != LineType::Item) {
            texts.push(serde_json::to_string(line).expect("line"));
        }
        for text in texts {
            for sent in mails {
                assert!(!text.contains(&sent.subject), "a subject in {text}");
            }
        }
    }
}

/// Runs `paseka-connector-gmail` with `request` on stdin, `args` after the program and the fake
/// broker of `gmail` on fd 3.
pub(crate) fn run_with(gmail: &Gmail, request: &Value, args: &[&str]) -> Run {
    let request_file = scratch().join("request.json");
    std::fs::write(&request_file, format!("{request}\n")).expect("request");
    let (runner, connector) = UnixStream::pair().expect("pair");
    let broker = fake_broker(runner, gmail.clone());
    let out = Command::new("/bin/sh")
        .args(["-c", SHELL, env!("CARGO_BIN_EXE_paseka-connector-gmail")])
        .args(args)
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
        calls: broker.join().expect("broker"),
    }
}

/// Runs `paseka-connector-gmail` with `request` on stdin and the fake broker of `gmail` on fd 3.
pub(crate) fn run(gmail: &Gmail, request: &Value) -> Run {
    run_with(gmail, request, &[])
}
