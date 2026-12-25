//! Every builder of the connectors' tests: the synthetic messages, events and requests, a fake
//! Gmail and a fake Calendar behind a fake broker on fd 3 that answers each C11 `BrokerCall`, and
//! a run of `paseka-connector-gmail` or `paseka-connector-calendar` over its stdio seam.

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
/// The start of every event list call, as the calls show it.
pub(crate) const EVENT_LIST: &str =
    "GET /calendar/v3/calendars/primary/events?maxResults=250&showDeleted=true";
/// The path of the owner's events.
const EVENTS: &str = "/calendar/v3/calendars/primary/events";
/// The update time of event 0, 2026-12-01T09:00:00Z, in seconds.
const EVENT_BASE: u32 = 1_796_115_600;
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

/// The C11 `Request` of a run, which names no key file, with a `data_dir` of its own.
pub(crate) fn request(cursor: Option<&str>, limit: u64) -> Value {
    json!({
        "contract": "0.4.0",
        "cursor": cursor,
        "limit": limit,
        "key_file": null,
        "data_dir": scratch(),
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

impl Api for Gmail {
    const HOST: &'static str = "gmail.googleapis.com";
    const PROGRAM: &'static str = env!("CARGO_BIN_EXE_paseka-connector-gmail");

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
        reply(status, body)
    }
}

/// A fake Google API behind the fake broker.
pub(crate) trait Api: Clone + Send + 'static {
    /// The host of its calls.
    const HOST: &'static str;
    /// The connector that reads it.
    const PROGRAM: &'static str;

    /// The broker's answer to `call` and the body that follows it.
    fn answer(&self, call: &BrokerCall) -> (BrokerCallReply, Vec<u8>);
}

/// The broker's relay of a response of `status` with `body`.
fn reply(status: u16, body: String) -> (BrokerCallReply, Vec<u8>) {
    let answer = BrokerCallReply {
        status: Some(u64::from(status)),
        length: Some(u64::try_from(body.len()).expect("length")),
        error: None,
        message: None,
        operation: None,
        tag: None,
        confirm: None,
    };
    (answer, body.into_bytes())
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
        confirm: None,
    }
}

/// A fake broker on `runner` answering each call from `api`; once the connector closed its end
/// it answers the calls as `METHOD path`.
fn fake_broker<A: Api>(runner: UnixStream, api: A) -> JoinHandle<Vec<String>> {
    thread::spawn(move || {
        let mut writer = runner.try_clone().expect("broker writer");
        let mut calls = Vec::new();
        for line in BufReader::new(runner).lines() {
            let line = line.expect("call line");
            let call: BrokerCall = serde_json::from_str(&line).expect("a C11 BrokerCall");
            calls.push(format!("{} {}", call.method, call.path));
            assert_eq!(call.host, A::HOST, "{line}");
            let (answer, body) = api.answer(&call);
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

/// One synthetic event of the fake Calendar.
#[derive(Debug, Clone)]
pub(crate) struct Event {
    /// Its event id.
    pub(crate) id: String,
    /// Its title, which no error may hold.
    pub(crate) title: String,
    /// Its update time in seconds, as the item's `at`.
    pub(crate) at: f64,
    /// The event as Calendar answers it.
    pub(crate) json: Value,
}

/// The confirmed event `n`, `Meeting n` in `Room n` organized by `Organizer n`, updated `n`
/// minutes after 2026-12-01T09:00:00Z, from 09:00 to 10:00 on day `n` of December 2026.
pub(crate) fn event(n: u32) -> Event {
    let title = format!("Meeting {n}");
    let id = format!("evt{n:04}");
    let json = json!({
        "kind": "calendar#event",
        "id": id,
        "status": "confirmed",
        "summary": title,
        "description": format!("Agenda of meeting {n}"),
        "location": format!("Room {n}"),
        "updated": format!("2026-12-01T09:{n:02}:00.000Z"),
        "organizer": {
            "email": format!("organizer-{n}@example.test"),
            "displayName": format!("Organizer {n}"),
        },
        "start": {"dateTime": format!("2026-12-{n:02}T09:00:00Z")},
        "end": {"dateTime": format!("2026-12-{n:02}T10:00:00Z")},
    });
    Event {
        id,
        title,
        at: f64::from(EVENT_BASE + n * 60),
        json,
    }
}

/// The events `1..=n`, in the order they changed.
pub(crate) fn events(n: u32) -> Vec<Event> {
    (1..=n).map(event).collect()
}

/// The event `n` cancelled an hour after its update, every other field kept.
pub(crate) fn cancelled(n: u32) -> Event {
    let mut cancelled = event(n);
    cancelled.json["status"] = json!("cancelled");
    cancelled.json["updated"] = json!(format!("2026-12-01T10:{n:02}:00.000Z"));
    cancelled.at += 3600.0;
    cancelled
}

/// The event `n` deleted, as an incremental sync answers it: its id and status only.
pub(crate) fn deleted(n: u32) -> Event {
    let mut deleted = event(n);
    deleted.json = json!({"kind": "calendar#event", "id": deleted.id, "status": "cancelled"});
    deleted
}

/// The occurrence on 15 December 2026 of the repeated event `n`, cancelled, as a listing answers
/// it: its id, status and original start only.
pub(crate) fn cancelled_occurrence(n: u32) -> Event {
    let mut occurrence = deleted(n);
    let series = std::mem::take(&mut occurrence.id);
    occurrence.id = format!("{series}_20261215T090000Z");
    occurrence.json["id"] = json!(occurrence.id);
    occurrence.json["recurringEventId"] = json!(series);
    occurrence.json["originalStartTime"] = json!({"dateTime": "2026-12-15T09:00:00Z"});
    occurrence
}

/// The event `n` with a description of 800,000 bytes, whose item is over C11's line cap.
pub(crate) fn big_event(n: u32) -> Event {
    let mut big = event(n);
    big.json["description"] = json!("x".repeat(800_000));
    big
}

/// The fake Calendar the fake broker answers from: its events in the order they changed, the
/// sync token `sync-<k>` having seen the first `k` changes.
#[derive(Debug, Clone)]
pub(crate) struct Calendar {
    changes: Vec<Event>,
    page: usize,
    expired: Vec<String>,
    gone: bool,
    list: Option<(u16, String)>,
    lookup: Option<(u16, String)>,
    lookup_refusal: Option<(BrokerCallError, String)>,
    refusal: Option<(BrokerCallError, String)>,
}

impl Calendar {
    /// The fake holding `changes`, listed in pages of two.
    pub(crate) fn new(changes: Vec<Event>) -> Self {
        Self {
            changes,
            page: 2,
            expired: Vec::new(),
            gone: false,
            list: None,
            lookup: None,
            lookup_refusal: None,
            refusal: None,
        }
    }

    /// The calendar after one more change, `event`.
    pub(crate) fn change(mut self, event: Event) -> Self {
        self.changes.push(event);
        self
    }

    /// The sync token `token` has expired: its listing answers HTTP 410.
    pub(crate) fn expire(mut self, token: &str) -> Self {
        self.expired.push(token.to_owned());
        self
    }

    /// Every listing answers HTTP 410, a full one included.
    pub(crate) fn gone(mut self) -> Self {
        self.gone = true;
        self
    }

    /// The event list answers `status` with `body`.
    pub(crate) fn list_answer(mut self, status: u16, body: &Value) -> Self {
        self.list = Some((status, body.to_string()));
        self
    }

    /// The broker refuses every call with `code` and `message`.
    pub(crate) fn refuse(mut self, code: BrokerCallError, message: &str) -> Self {
        self.refusal = Some((code, message.to_owned()));
        self
    }

    /// The lookup of any one event answers `status` with `body`; HTTP 404 without this.
    pub(crate) fn lookup_answer(mut self, status: u16, body: &Value) -> Self {
        self.lookup = Some((status, body.to_string()));
        self
    }

    /// The broker refuses the lookup of an event with `code` and `message`.
    pub(crate) fn refuse_lookup(mut self, code: BrokerCallError, message: &str) -> Self {
        self.lookup_refusal = Some((code, message.to_owned()));
        self
    }

    /// The page of the listing of `query`: the latest version of each event changed after its
    /// `syncToken`, or of every event for a `timeMin`, from its `pageToken`'s offset; the last
    /// page carries the sync token of every change.
    fn listing(&self, query: &str) -> (u16, String) {
        let value = |key: &str| {
            (query.split('&')).find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='))
        };
        assert_eq!(value("maxResults"), Some("250"), "{query}");
        assert_eq!(value("showDeleted"), Some("true"), "{query}");
        let seen = match (value("syncToken"), value("timeMin")) {
            (Some(token), None) if self.gone || self.expired.iter().any(|t| t == token) => {
                return (410, sync_required());
            }
            (Some(token), None) => token
                .strip_prefix("sync-")
                .and_then(|k| k.parse::<usize>().ok())
                .expect("a sync token of the fake"),
            (None, Some(_)) if self.gone => return (410, sync_required()),
            (None, Some(_)) => 0,
            _ => panic!("a listing with a sync token or a time: {query}"),
        };
        let mut latest: Vec<&Event> = Vec::new();
        for changed in &self.changes[seen..] {
            latest.retain(|e| e.id != changed.id);
            latest.push(changed);
        }
        let offset = value("pageToken")
            .and_then(|token| token.strip_prefix("page-"))
            .map_or(0, |n| n.parse::<usize>().expect("page token"));
        let page: Vec<Value> = (latest.iter().skip(offset).take(self.page))
            .map(|e| e.json.clone())
            .collect();
        let mut answer = json!({"kind": "calendar#events", "items": page});
        if offset + self.page < latest.len() {
            answer["nextPageToken"] = json!(format!("page-{}", offset + self.page));
        } else {
            answer["nextSyncToken"] = json!(format!("sync-{}", self.changes.len()));
        }
        (200, answer.to_string())
    }
}

/// Calendar's answer to an expired sync token.
fn sync_required() -> String {
    let message = "Sync token is no longer valid, a full sync is required.";
    json!({"error": {
        "code": 410,
        "message": message,
        "errors": [{"domain": "calendar", "reason": "fullSyncRequired", "message": message}],
    }})
    .to_string()
}

impl Api for Calendar {
    const HOST: &'static str = "www.googleapis.com";
    const PROGRAM: &'static str = env!("CARGO_BIN_EXE_paseka-connector-calendar");

    fn answer(&self, call: &BrokerCall) -> (BrokerCallReply, Vec<u8>) {
        if let Some((code, message)) = &self.refusal {
            return (refusal(*code, message), Vec::new());
        }
        let (route, query) = call
            .path
            .split_once('?')
            .unwrap_or((call.path.as_str(), ""));
        let one = route
            .strip_prefix(EVENTS)
            .is_some_and(|rest| rest.starts_with('/'));
        if let Some((code, message)) = self.lookup_refusal.as_ref().filter(|_| one) {
            return (refusal(*code, message), Vec::new());
        }
        let missing = || (404, "{}".to_owned());
        let (status, body) = match (call.method.as_str(), route) {
            ("GET", EVENTS) => self.list.clone().unwrap_or_else(|| self.listing(query)),
            ("GET", _) if one => self.lookup.clone().unwrap_or_else(missing),
            _ => missing(),
        };
        reply(status, body)
    }
}

/// The RFC 3339 UTC time of `epoch`, in seconds since 1970, as the connector writes it.
pub(crate) fn rfc3339(epoch: i64) -> String {
    let (year, month, day) = paseka_civil::civil_from_days(epoch.div_euclid(86_400));
    let time = epoch.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time / 3600,
        time % 3600 / 60,
        time % 60
    )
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
    /// Each item's external id, `too_large <id>` for a `too_large` line, with the cursor of the
    /// checkpoint that follows it, after checking that the run succeeded and ended with `done`.
    pub(crate) fn put(&self) -> Vec<(String, String)> {
        assert!(self.success, "stderr: {}", self.stderr);
        let (done, pages) = self.lines.split_last().expect("a done line");
        assert_eq!(done.r#type, LineType::Done, "{done:?}");
        let mut put = Vec::new();
        for pair in pages.chunks(2) {
            let [item, checkpoint] = pair else {
                panic!("a line without its checkpoint")
            };
            assert_eq!(checkpoint.r#type, LineType::Checkpoint);
            let id = item.external_id.clone().expect("external_id");
            let id = match item.r#type {
                LineType::Item => id,
                LineType::TooLarge => format!("too_large {id}"),
                other => panic!("a {other:?} line before a checkpoint"),
            };
            put.push((id, checkpoint.cursor.clone().expect("cursor")));
        }
        put
    }

    /// The cursor of the `done` line that ends the run.
    pub(crate) fn done(&self) -> Option<&str> {
        let done = self.lines.last().expect("a last line");
        assert_eq!(done.r#type, LineType::Done, "{done:?}");
        done.cursor.as_deref()
    }

    /// The external ids of its items in order, `too_large <id>` for a `too_large` line, after
    /// checking that each is followed by its checkpoint at the message's cursor and that `done`
    /// ends the run at the last one.
    pub(crate) fn ids(&self, mails: &[Mail]) -> Vec<String> {
        let put = self.put();
        for (id, cursor) in &put {
            let id = id.strip_prefix("too_large ").unwrap_or(id);
            let known = mails.iter().find(|m| m.id == id).expect("a known message");
            assert_eq!(cursor, &known.cursor());
        }
        assert_eq!(self.done(), put.last().map(|(_, cursor)| cursor.as_str()));
        put.into_iter().map(|(id, _)| id).collect()
    }

    /// The `item` lines of the run as JSON.
    pub(crate) fn items(&self) -> Vec<Value> {
        (self.lines.iter())
            .filter(|l| l.r#type == LineType::Item)
            .map(|l| serde_json::to_value(l).expect("line"))
            .collect()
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

    /// Asserts that no line but an item and no stderr holds one of `words`.
    pub(crate) fn assert_holds_none_of<'a>(&self, words: impl IntoIterator<Item = &'a str>) {
        let mut texts = vec![self.stderr.clone()];
        for line in self.lines.iter().filter(|l| l.r#type != LineType::Item) {
            texts.push(serde_json::to_string(line).expect("line"));
        }
        for word in words {
            for text in &texts {
                assert!(!text.contains(word), "{word} in {text}");
            }
        }
    }
}

/// Runs the connector of `api` with `request` on stdin, `args` after the program and the fake
/// broker of `api` on fd 3.
pub(crate) fn run_with<A: Api>(api: &A, request: &Value, args: &[&str]) -> Run {
    let request_file = scratch().join("request.json");
    std::fs::write(&request_file, format!("{request}\n")).expect("request");
    let (runner, connector) = UnixStream::pair().expect("pair");
    let broker = fake_broker(runner, api.clone());
    let out = Command::new("/bin/sh")
        .args(["-c", SHELL, A::PROGRAM])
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

/// Runs the connector of `api` with `request` on stdin and the fake broker of `api` on fd 3.
pub(crate) fn run<A: Api>(api: &A, request: &Value) -> Run {
    run_with(api, request, &[])
}
