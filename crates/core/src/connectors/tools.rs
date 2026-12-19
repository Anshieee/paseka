//! The assistant's mail and calendar tools (ADR-0194 section 3), run by the runner for one C11
//! `AssistantCall` of the engine: each tool makes its Google calls as C11 `BrokerCall` lines to a
//! broker of caller `assistant`, whose holder alone has the owner's grant. Reads and the owner's
//! own writes go through; mail to people, trash and deletion come back `gated` with a one-time
//! token that only a later owner turn may pass back (section 4). The engine only forwards the
//! call and its answer, so it holds no credential and no Google code. An owner-designed
//! addition, not a port.

use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use paseka_civil::{civil_from_days, days_from_civil, month_len};
use paseka_contracts::generated::c11::{
    AssistantCall, AssistantReply, BrokerCall, BrokerCallError, BrokerCallReply,
};
use serde_json::{Map, Value, json};

/// How long one tool call may take, all its broker calls together; within the engine's own
/// deadline of a call, so that the engine reads this answer rather than its own timeout.
const DEADLINE: Duration = Duration::from_secs(50);
/// Bytes of the broker's answer line, newline included.
const MAX_ANSWER: u64 = 8 * 1024;
/// Most bytes of a response body the broker passes, C11 `BrokerCallReply.length`.
const MAX_BODY: u64 = 16 * 1024 * 1024;
/// Gmail's API host.
const GMAIL: &str = "gmail.googleapis.com";
/// Calendar's API host.
const CALENDAR: &str = "www.googleapis.com";
/// Gmail's messages of the owner.
const MESSAGES: &str = "/gmail/v1/users/me/messages";
/// Gmail's drafts of the owner.
const DRAFTS: &str = "/gmail/v1/users/me/drafts";
/// Gmail's labels of the owner.
const LABELS: &str = "/gmail/v1/users/me/labels";
/// The events of the owner's primary calendar.
const EVENTS: &str = "/calendar/v3/calendars/primary/events";
/// Most messages of one search.
const MAX_SEARCH: i64 = 20;
/// Messages of a search without `limit`.
const DEFAULT_SEARCH: i64 = 10;
/// Most events of one listing.
const MAX_EVENTS: i64 = 100;
/// Events of a listing without `limit`.
const DEFAULT_EVENTS: i64 = 25;
/// Most characters of a message's text in `mail_read`.
const MAX_TEXT_CHARS: usize = 30_000;
/// Most characters of an event's description in `calendar_events`.
const MAX_DESCRIPTION_CHARS: usize = 2_000;
/// Most characters of Google's own error message kept in an error.
const MAX_GOOGLE_MESSAGE_CHARS: usize = 300;
/// Bytes of UTF-8 in one RFC 2047 encoded word, so that it stays within 75 characters.
const ENCODED_WORD_BYTES: usize = 45;

/// What the gated tools tell the model about the token.
const GATE_NOTE: &str = "Nothing was sent or changed: this needs the owner's confirmation. \
    Show the owner exactly what would happen (the preview below: for mail the recipients, the \
    subject and the whole text) and ask whether to go ahead. Only after the owner's next message \
    confirms it, call this tool again with the same arguments and `confirm` set to this token. \
    The token works once, for exactly these arguments, within 15 minutes, and only on the \
    owner's own message; never say it was done before the tool answers that it was.";

/// Which tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    MailSearch,
    MailRead,
    MailDraft,
    MailLabel,
    MailSend,
    MailTrash,
    CalendarEvents,
    CalendarAdd,
    CalendarDelete,
}

impl Kind {
    /// The tool of the C11 name `name`.
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "mail_search" => Self::MailSearch,
            "mail_read" => Self::MailRead,
            "mail_draft" => Self::MailDraft,
            "mail_label" => Self::MailLabel,
            "mail_send" => Self::MailSend,
            "mail_trash" => Self::MailTrash,
            "calendar_events" => Self::CalendarEvents,
            "calendar_add" => Self::CalendarAdd,
            "calendar_delete" => Self::CalendarDelete,
            _ => return None,
        })
    }

    /// Whether the broker answers it `gated` until the owner confirms.
    fn gated(self) -> bool {
        matches!(
            self,
            Self::MailSend | Self::MailTrash | Self::CalendarDelete
        )
    }

    /// Whether its answer holds content of the owner's mail or calendar, which the engine frames
    /// as untrusted data.
    fn untrusted(self) -> bool {
        matches!(
            self,
            Self::MailSearch | Self::MailRead | Self::CalendarEvents
        )
    }
}

/// The answer to `call`: its tool runs against a broker that `serve` serves on one end of a
/// socket pair, on its own thread, for as long as the tool runs. `serve` returns once the tool
/// closed its end.
pub(super) fn run(call: &AssistantCall, serve: impl FnOnce(&UnixStream) + Send) -> AssistantReply {
    let Some(kind) = Kind::of(&call.tool) else {
        return failure(format!("the runner has no tool {:?}", call.tool));
    };
    let (runner, engine) = match UnixStream::pair() {
        Ok(pair) => pair,
        Err(e) => return failure(format!("the broker's socket: {e}")),
    };
    thread::scope(|scope| {
        let served = scope.spawn(move || serve(&runner));
        let answer = Session::over(&engine, &call.turn).and_then(|session| {
            Tool { kind, session }.call(&Args(&call.args), call.confirm.as_deref())
        });
        let _ = engine.shutdown(Shutdown::Both);
        let _ = served.join();
        match answer {
            Ok(value) => AssistantReply {
                result: Some(object(value)),
                untrusted: kind.untrusted().then_some(true),
                error: None,
            },
            Err(why) => failure(why),
        }
    })
}

/// The `AssistantReply` of a call that failed with `why`.
pub(super) fn failure(why: impl Into<String>) -> AssistantReply {
    AssistantReply {
        result: None,
        untrusted: None,
        error: Some(why.into()),
    }
}

/// The arguments of a call.
struct Args<'a>(&'a Map<String, Value>);

impl<'a> Args<'a> {
    fn present(&self, name: &str) -> Option<&'a Value> {
        self.0.get(name).filter(|v| !v.is_null())
    }

    fn str(&self, name: &str) -> Result<&'a str, String> {
        self.present(name)
            .ok_or_else(|| format!("missing field `{name}`"))?
            .as_str()
            .ok_or_else(|| format!("field `{name}` must be a string"))
    }

    fn opt_str(&self, name: &str) -> Result<Option<&'a str>, String> {
        self.present(name)
            .map(|v| {
                v.as_str()
                    .ok_or_else(|| format!("field `{name}` must be a string"))
            })
            .transpose()
    }

    fn opt_i64(&self, name: &str) -> Result<Option<i64>, String> {
        self.present(name)
            .map(|v| {
                v.as_i64()
                    .ok_or_else(|| format!("field `{name}` must be an integer"))
            })
            .transpose()
    }

    /// The UTC time of field `name`, a date standing for its last second with `end_of_day`.
    fn opt_utc(&self, name: &str, end_of_day: bool) -> Result<Option<i64>, String> {
        self.opt_str(name)?
            .map(|text| {
                parse_utc(text, end_of_day).ok_or_else(|| {
                    format!("{name} must be an RFC 3339 time or YYYY-MM-DD, not {text}")
                })
            })
            .transpose()
    }
}

/// What one broker call answered.
enum Answer {
    /// A response of Google, any status.
    Response { status: u64, body: Vec<u8> },
    /// The owner's confirmation is needed; the token that passes this call once.
    Gated {
        token: Option<String>,
        message: String,
    },
}

/// The tool's end of the socket to the broker.
struct Session<'s> {
    reader: BufReader<UnixStream>,
    writer: &'s UnixStream,
    deadline: Instant,
    turn: String,
}

impl<'s> Session<'s> {
    /// The session over `stream` for the calls of `turn`.
    fn over(stream: &'s UnixStream, turn: &str) -> Result<Self, String> {
        let reader = stream
            .try_clone()
            .map_err(|e| format!("the broker's socket: {e}"))?;
        Ok(Self {
            reader: BufReader::new(reader),
            writer: stream,
            deadline: Instant::now() + DEADLINE,
            turn: turn.to_owned(),
        })
    }

    /// The time left of the tool call.
    fn left(&self) -> Result<Duration, String> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "Google did not answer in time".to_owned())
    }

    /// `method` `path` on `host` with `body` and `confirm`, and its answer; a refusal other than
    /// `gated` is an error the model reads.
    fn call(
        &mut self,
        (method, host, path): (&str, &str, &str),
        body: Option<Map<String, Value>>,
        confirm: Option<&str>,
    ) -> Result<Answer, String> {
        let call = BrokerCall {
            method: method.to_owned(),
            host: host.to_owned(),
            path: path.to_owned(),
            body,
            turn: Some(self.turn.clone()),
            confirm: confirm.map(str::to_owned),
        };
        let failed = |e: io::Error| format!("the broker's socket: {e}");
        let mut line = serde_json::to_vec(&call).map_err(|e| e.to_string())?;
        line.push(b'\n');
        let mut writer = self.writer;
        writer
            .set_write_timeout(Some(self.left()?))
            .map_err(failed)?;
        writer.write_all(&line).map_err(failed)?;
        writer.flush().map_err(failed)?;
        self.reader
            .get_ref()
            .set_read_timeout(Some(self.left()?))
            .map_err(failed)?;
        let mut answer = Vec::new();
        (&mut self.reader)
            .take(MAX_ANSWER)
            .read_until(b'\n', &mut answer)
            .map_err(failed)?;
        let answer = answer
            .strip_suffix(b"\n")
            .ok_or("the broker closed the call without an answer")?;
        let reply: BrokerCallReply = serde_json::from_slice(answer)
            .map_err(|e| format!("the broker answered out of contract: {e}"))?;
        match (reply.status, reply.length, reply.error) {
            (Some(status), Some(length), None) if length <= MAX_BODY => {
                let mut body = Vec::new();
                self.reader
                    .get_ref()
                    .set_read_timeout(Some(self.left()?))
                    .map_err(failed)?;
                (&mut self.reader)
                    .take(length)
                    .read_to_end(&mut body)
                    .map_err(failed)?;
                if u64::try_from(body.len()).is_ok_and(|n| n == length) {
                    Ok(Answer::Response { status, body })
                } else {
                    Err("the broker's answer ended early".to_owned())
                }
            }
            (None, None, Some(BrokerCallError::Gated)) => Ok(Answer::Gated {
                token: reply.confirm,
                message: reply.message.unwrap_or_default(),
            }),
            (None, None, Some(error)) => Err(refusal(error, &reply)),
            _ => Err("the broker answered out of contract".to_owned()),
        }
    }

    /// The JSON of a 2xx response to the call, which is not gated; else an error naming the
    /// call.
    fn json(
        &mut self,
        call: (&str, &str, &str),
        body: Option<Map<String, Value>>,
    ) -> Result<Value, String> {
        match self.call(call, body, None)? {
            Answer::Gated { message, .. } => Err(format!(
                "the call needs the owner's confirmation, which this tool cannot take: {message}"
            )),
            Answer::Response { status, body } => success(call, status, &body),
        }
    }
}

/// The JSON body of a 2xx `status` of `call`, `null` for an empty one; an error naming the call,
/// the status and Google's status word and message otherwise.
fn success(
    (method, host, path): (&str, &str, &str),
    status: u64,
    body: &[u8],
) -> Result<Value, String> {
    let parsed: Option<Value> = serde_json::from_slice(body).ok();
    if (200..300).contains(&status) {
        return match parsed {
            Some(value) => Ok(value),
            None if body.iter().all(u8::is_ascii_whitespace) => Ok(Value::Null),
            None => Err(format!(
                "{method} {host}{} answered a body that is not JSON",
                route(path)
            )),
        };
    }
    let error = parsed.as_ref().and_then(|v| v.get("error"));
    let word = error
        .and_then(|e| e.get("status"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let message = error
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
        .map_or_else(String::new, |m| cut(m, MAX_GOOGLE_MESSAGE_CHARS));
    let hint = match status {
        401 | 403 => {
            "; the owner's Google grant may lack this service: the owner grants it on the dashboard (Settings, Connectors)"
        }
        404 => "; no such item: check its id",
        429 => "; Google limits the calls now: try again later",
        _ => "",
    };
    Err(format!(
        "{method} {host}{} answered HTTP {status} {word}: {message}{hint}",
        route(path)
    ))
}

/// The error the model reads for a broker refusal other than `gated`.
fn refusal(error: BrokerCallError, reply: &BrokerCallReply) -> String {
    let message = reply.message.clone().unwrap_or_default();
    match error {
        BrokerCallError::Refused => format!("the broker refused the call: {message}"),
        BrokerCallError::NotDeclared => {
            format!("no operation the broker knows matches the call: {message}")
        }
        BrokerCallError::KeyUnreadable | BrokerCallError::AuthFailed => format!(
            "the owner's Google grant cannot be used: {message}; the owner grants Google on the \
             dashboard (Settings, Connectors)"
        ),
        BrokerCallError::SourceUnavailable => format!("Google could not be reached: {message}"),
        BrokerCallError::TooLarge => format!("Google's answer is over 16 MiB: {message}"),
        BrokerCallError::Gated | BrokerCallError::Internal => {
            format!("the connectors runner failed: {message}")
        }
    }
}

/// `path` without its query.
fn route(path: &str) -> &str {
    path.split_once('?').map_or(path, |(route, _)| route)
}

/// `text` cut to `max` characters followed by `…` when longer.
fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// `text` percent-encoded for a query value.
fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// The standard base64 alphabet.
const STANDARD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
/// The URL-safe base64 alphabet.
const URL_SAFE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// `bytes` in base64 of `alphabet`, padded with `=` when `pad`.
fn encode(bytes: &[u8], alphabet: &[u8; 64], pad: bool) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0usize, |n, (i, &b)| n | (usize::from(b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(char::from(alphabet[(n >> (18 - 6 * i)) & 63]));
        }
        if pad {
            for _ in chunk.len()..3 {
                out.push('=');
            }
        }
    }
    out
}

/// Standard base64 with padding, of a MIME body and an encoded word.
fn base64(bytes: &[u8]) -> String {
    encode(bytes, STANDARD, true)
}

/// URL-safe base64 without padding, Gmail's `raw`.
fn base64url(bytes: &[u8]) -> String {
    encode(bytes, URL_SAFE, false)
}

/// The bytes of base64 in either alphabet, with or without padding, Gmail's `data`; none for
/// another text.
fn decode_base64url(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=');
    let mut out = Vec::with_capacity(text.len() / 4 * 3 + 2);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in text.bytes() {
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        acc = ((acc << 6) | u32::from(value)) & 0xffff;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((acc >> bits) & 0xff).ok()?);
        }
    }
    (bits < 6).then_some(out)
}

/// Whether `id` is one path segment of the ids Google gives.
fn is_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 1024
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The field `name` of `args` as an id, or an error naming the field.
fn id<'a>(args: &Args<'a>, name: &str) -> Result<&'a str, String> {
    let id = args.str(name)?;
    if is_id(id) {
        Ok(id)
    } else {
        Err(format!(
            "{name} must be an id from an earlier answer: ASCII letters, digits, `-` and `_`"
        ))
    }
}

/// The strings of the array `name` of `args`; none when it is absent.
fn strings(args: &Args<'_>, name: &str) -> Result<Vec<String>, String> {
    match args.present(name) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("{name} must be a list of strings"))
            })
            .collect(),
        Some(_) => Err(format!("{name} must be a list of strings")),
    }
}

/// `limit` of `args` clamped to `1..=max`, `default` when absent.
fn limit(args: &Args<'_>, default: i64, max: i64) -> Result<usize, String> {
    let n = args.opt_i64("limit")?.unwrap_or(default).clamp(1, max);
    usize::try_from(n).map_err(|e| e.to_string())
}

/// The RFC 3339 UTC text of the Unix second `unix`.
fn rfc3339(unix: i64) -> String {
    let (days, seconds) = (unix.div_euclid(86_400), unix.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        seconds / 3_600,
        seconds % 3_600 / 60,
        seconds % 60
    )
}

/// Unix seconds of `text`, an RFC 3339 date-time or a `YYYY-MM-DD` date in UTC; a date stands
/// for its first second, or its last one with `end_of_day`. `None` for anything else.
fn parse_utc(text: &str, end_of_day: bool) -> Option<i64> {
    let b = text.as_bytes();
    let num = |from: usize, len: usize| -> Option<i64> {
        let digits = b.get(from..from + len)?;
        digits.iter().try_fold(0i64, |acc, &d| {
            d.is_ascii_digit().then(|| acc * 10 + i64::from(d - b'0'))
        })
    };
    if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') {
        return None;
    }
    let (y, m, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    if !(1..=12).contains(&m) || !(1..=month_len(y, m)).contains(&d) {
        return None;
    }
    let day = days_from_civil(y, m, d) * 86_400;
    if b.len() == 10 {
        return Some(if end_of_day { day + 86_399 } else { day });
    }
    if !matches!(b.get(10), Some(&(b'T' | b't' | b' ')))
        || b.get(13) != Some(&b':')
        || b.get(16) != Some(&b':')
    {
        return None;
    }
    let (hh, mm, ss) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    if hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let mut at = 19;
    if b.get(at) == Some(&b'.') {
        at += 1;
        let digits = b
            .get(at..)?
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count();
        if digits == 0 {
            return None;
        }
        at += digits;
    }
    let offset = match b.get(at..)? {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let (oh, om) = (num(at + 1, 2)?, num(at + 4, 2)?);
            if oh > 23 || om > 59 {
                return None;
            }
            let offset = oh * 3_600 + om * 60;
            if *sign == b'-' { -offset } else { offset }
        }
        _ => return None,
    };
    Some(day + hh * 3_600 + mm * 60 + ss - offset)
}

/// `text` as a header value: as it is when ASCII, else RFC 2047 encoded words of at most
/// [`ENCODED_WORD_BYTES`] bytes each, folded.
fn header_text(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    let mut words = Vec::new();
    let mut start = 0;
    let mut end = 0;
    for (at, c) in text.char_indices() {
        let next = at + c.len_utf8();
        if next - start > ENCODED_WORD_BYTES && end > start {
            words.push(&text[start..end]);
            start = end;
        }
        end = next;
    }
    words.push(&text[start..end]);
    words
        .iter()
        .map(|word| format!("=?UTF-8?B?{}?=", base64(word.as_bytes())))
        .collect::<Vec<_>>()
        .join("\r\n ")
}

/// One recipient as a header gives it: `addr@domain` or `Name <addr@domain>`, a name outside
/// ASCII encoded.
fn recipient(text: &str) -> Result<String, String> {
    let text = text.trim();
    let bad = || {
        format!(
            "recipient {text:?} is not an address: give `name@domain` or `Name <name@domain>`, \
             one per list item"
        )
    };
    if text.chars().any(|c| c.is_control() || c == ',' || c == ';') {
        return Err(bad());
    }
    let (name, address) = match text.strip_suffix('>').and_then(|t| t.rsplit_once('<')) {
        Some((name, address)) => (name.trim().trim_matches('"').trim(), address.trim()),
        None => ("", text),
    };
    let valid = address.is_ascii()
        && !address.contains(char::is_whitespace)
        && !address.contains(['<', '>', '"'])
        && address
            .split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && domain.contains('.'));
    if !valid {
        return Err(bad());
    }
    Ok(if name.is_empty() {
        address.to_owned()
    } else if name.is_ascii() {
        format!("\"{}\" <{address}>", name.replace(['"', '\\'], ""))
    } else {
        format!("{} <{address}>", header_text(name))
    })
}

/// A plain-text message to `to` and `cc` with `subject` and `text`, the same bytes for the same
/// arguments: no `Date` or `Message-ID`, which Gmail adds.
fn message(to: &[String], cc: &[String], subject: &str, text: &str) -> Result<Vec<u8>, String> {
    if to.is_empty() {
        return Err("to must list at least one recipient".to_owned());
    }
    if subject.contains(['\r', '\n']) {
        return Err("subject must be one line".to_owned());
    }
    let list = |names: &[String]| -> Result<String, String> {
        Ok(names
            .iter()
            .map(String::as_str)
            .map(recipient)
            .collect::<Result<Vec<_>, _>>()?
            .join(", "))
    };
    let mut out = format!("To: {}\r\n", list(to)?);
    if !cc.is_empty() {
        let _ = write!(out, "Cc: {}\r\n", list(cc)?);
    }
    let _ = write!(
        out,
        "Subject: {}\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=UTF-8\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n",
        header_text(subject)
    );
    let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let encoded = base64(text.as_bytes());
    for line in encoded.as_bytes().chunks(76) {
        out.push_str(&String::from_utf8_lossy(line));
        out.push_str("\r\n");
    }
    Ok(out.into_bytes())
}

/// One call of one tool over its session to the broker.
struct Tool<'s> {
    kind: Kind,
    session: Session<'s>,
}

impl Tool<'_> {
    fn call(mut self, args: &Args<'_>, confirm: Option<&str>) -> Result<Value, String> {
        let confirm = if self.kind.gated() { confirm } else { None };
        if let Some(token) = confirm
            && (token.len() != 32
                || !token
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        {
            return Err(
                "confirm must be the token of this tool's awaiting_confirmation answer".to_owned(),
            );
        }
        match self.kind {
            Kind::MailSearch => self.mail_search(args),
            Kind::MailRead => self.mail_read(args),
            Kind::MailDraft => self.mail_draft(args),
            Kind::MailLabel => self.mail_label(args),
            Kind::MailSend => self.mail_send(args, confirm),
            Kind::MailTrash => {
                let id = id(args, "id")?;
                let path = format!("{MESSAGES}/{id}/trash");
                let preview = json!({"trash": id});
                self.gated(("POST", GMAIL, path.as_str()), None, confirm, &preview)
                    .map(|done| done.unwrap_or_else(|_| json!({"success": true, "trashed": id})))
            }
            Kind::CalendarEvents => self.calendar_events(args),
            Kind::CalendarAdd => self.calendar_add(args),
            Kind::CalendarDelete => {
                let id = id(args, "id")?;
                let path = format!("{EVENTS}/{id}");
                let preview = json!({"delete": id});
                self.gated(("DELETE", CALENDAR, path.as_str()), None, confirm, &preview)
                    .map(|done| done.unwrap_or_else(|_| json!({"success": true, "deleted": id})))
            }
        }
    }

    /// A gated call: its awaiting-confirmation answer with `preview` as `Ok(Ok(answer))`, or the
    /// 2xx response's JSON as `Ok(Err(json))` once it went through.
    fn gated(
        &mut self,
        call: (&str, &str, &str),
        body: Option<Map<String, Value>>,
        confirm: Option<&str>,
        preview: &Value,
    ) -> Result<Result<Value, Value>, String> {
        match self.session.call(call, body, confirm)? {
            Answer::Gated { token, message } => {
                let Some(token) = token else {
                    return Err(format!(
                        "the call needs the owner's confirmation, but the broker gave no token: \
                         {message}"
                    ));
                };
                let mut answer = json!({
                    "success": false,
                    "status": "awaiting_confirmation",
                    "sent": false,
                    "confirm": token,
                    "preview": preview,
                    "note": GATE_NOTE,
                });
                if confirm.is_some() {
                    answer["why_again"] = json!(
                        "the token was not taken: it was used, expired, given in the same turn, \
                         or the arguments differ from the confirmed ones; ask the owner again \
                         with this new token"
                    );
                }
                Ok(Ok(answer))
            }
            Answer::Response { status, body } => success(call, status, &body).map(Err),
        }
    }

    fn mail_search(&mut self, args: &Args<'_>) -> Result<Value, String> {
        let query = args.str("query")?.trim();
        if query.is_empty() {
            return Err("query must not be empty".to_owned());
        }
        let n = limit(args, DEFAULT_SEARCH, MAX_SEARCH)?;
        let path = format!("{MESSAGES}?maxResults={n}&q={}", quote(query));
        let listed = self.session.json(("GET", GMAIL, path.as_str()), None)?;
        let ids: Vec<String> =
            (listed.get("messages").and_then(Value::as_array)).map_or_else(Vec::new, |m| {
                m.iter()
                    .filter_map(|m| m.get("id")?.as_str())
                    .filter(|id| is_id(id))
                    .take(n)
                    .map(str::to_owned)
                    .collect()
            });
        let mut messages = Vec::new();
        for id in ids {
            let path = format!(
                "{MESSAGES}/{id}?format=metadata&metadataHeaders=From&metadataHeaders=To\
                 &metadataHeaders=Subject&metadataHeaders=Date"
            );
            let message = self.session.json(("GET", GMAIL, path.as_str()), None)?;
            messages.push(summary(&message));
        }
        Ok(json!({
            "query": query,
            "count": messages.len(),
            "messages": messages,
        }))
    }

    fn mail_read(&mut self, args: &Args<'_>) -> Result<Value, String> {
        let id = id(args, "id")?;
        let path = format!("{MESSAGES}/{id}?format=full");
        let message = self.session.json(("GET", GMAIL, path.as_str()), None)?;
        let payload = message.get("payload").unwrap_or(&Value::Null);
        let field = |name: &str| header(payload, name);
        let text = plain_text(payload)
            .or_else(|| html_text(payload))
            .or_else(|| {
                message
                    .get("snippet")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        let mut attachments = Vec::new();
        attachments_of(payload, &mut attachments);
        Ok(json!({
            "id": id,
            "thread_id": message.get("threadId"),
            "from": field("From"),
            "to": field("To"),
            "cc": field("Cc"),
            "subject": field("Subject"),
            "date": field("Date"),
            "labels": message.get("labelIds"),
            "text": cut(&text, MAX_TEXT_CHARS),
            "attachments": attachments,
        }))
    }

    /// The raw message of a letter tool's arguments, with the letter itself for a preview.
    fn letter(args: &Args<'_>) -> Result<(String, Value), String> {
        let to = strings(args, "to")?;
        let cc = strings(args, "cc")?;
        let subject = args.str("subject")?;
        let text = args.str("text")?;
        let raw = base64url(&message(&to, &cc, subject, text)?);
        let preview = json!({"to": to, "cc": cc, "subject": subject, "text": text});
        Ok((raw, preview))
    }

    fn mail_draft(&mut self, args: &Args<'_>) -> Result<Value, String> {
        let (raw, preview) = Self::letter(args)?;
        let body = object(json!({"message": {"raw": raw}}));
        let draft = self.session.json(("POST", GMAIL, DRAFTS), Some(body))?;
        Ok(json!({
            "success": true,
            "sent": false,
            "draft_id": draft.get("id"),
            "message_id": draft.pointer("/message/id"),
            "draft": preview,
            "note": "saved among the owner's Gmail drafts; nothing was sent",
        }))
    }

    fn mail_send(&mut self, args: &Args<'_>, confirm: Option<&str>) -> Result<Value, String> {
        let (raw, preview) = Self::letter(args)?;
        let body = object(json!({"raw": raw}));
        let path = format!("{MESSAGES}/send");
        Ok(
            match self.gated(
                ("POST", GMAIL, path.as_str()),
                Some(body),
                confirm,
                &preview,
            )? {
                Ok(awaiting) => awaiting,
                Err(sent) => json!({
                    "success": true,
                    "sent": true,
                    "message_id": sent.get("id"),
                    "thread_id": sent.get("threadId"),
                    "letter": preview,
                }),
            },
        )
    }

    fn mail_label(&mut self, args: &Args<'_>) -> Result<Value, String> {
        let id = id(args, "id")?;
        let add = strings(args, "add")?;
        let remove = strings(args, "remove")?;
        if add.is_empty() && remove.is_empty() {
            return Err("give at least one label to add or remove".to_owned());
        }
        if let Some(label) = add
            .iter()
            .find(|l| l.eq_ignore_ascii_case("TRASH") || l.eq_ignore_ascii_case("SPAM"))
        {
            return Err(format!(
                "{label} is not a label to add here: move a message to the trash with mail_trash"
            ));
        }
        let listed = self.session.json(("GET", GMAIL, LABELS), None)?;
        let mut known: Vec<(String, String)> = (listed.get("labels").and_then(Value::as_array))
            .map_or_else(Vec::new, |labels| {
                labels
                    .iter()
                    .filter_map(|l| {
                        let id = l.get("id")?.as_str()?.to_owned();
                        Some((id, l.get("name")?.as_str()?.to_owned()))
                    })
                    .collect()
            });
        let find = |known: &[(String, String)], label: &str| {
            known
                .iter()
                .find(|(id, name)| id == label || name.eq_ignore_ascii_case(label))
                .map(|(id, _)| id.clone())
        };
        let mut add_ids = Vec::new();
        let mut created = Vec::new();
        for label in &add {
            let label = label.trim();
            if label.is_empty() {
                return Err("a label name must not be empty".to_owned());
            }
            let id = if let Some(id) = find(&known, label) {
                id
            } else {
                let body = object(json!({"name": label}));
                let made = self.session.json(("POST", GMAIL, LABELS), Some(body))?;
                let id = made
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("Gmail created the label without an id")?
                    .to_owned();
                known.push((id.clone(), label.to_owned()));
                created.push(label.to_owned());
                id
            };
            add_ids.push(id);
        }
        let mut remove_ids = Vec::new();
        for label in &remove {
            let id = find(&known, label.trim())
                .ok_or_else(|| format!("the owner's Gmail has no label {label:?}"))?;
            remove_ids.push(id);
        }
        let body = object(json!({"addLabelIds": add_ids, "removeLabelIds": remove_ids}));
        let path = format!("{MESSAGES}/{id}/modify");
        let modified = self
            .session
            .json(("POST", GMAIL, path.as_str()), Some(body))?;
        Ok(json!({
            "success": true,
            "id": id,
            "added": add,
            "removed": remove,
            "created": created,
            "labels": modified.get("labelIds"),
        }))
    }

    fn calendar_events(&mut self, args: &Args<'_>) -> Result<Value, String> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        let from = args.opt_utc("from", false)?.unwrap_or(now);
        let to = args.opt_utc("to", true)?.unwrap_or(from + 7 * 86_400);
        if to <= from {
            return Err("to must be after from".to_owned());
        }
        let n = limit(args, DEFAULT_EVENTS, MAX_EVENTS)?;
        let mut path = format!(
            "{EVENTS}?timeMin={}&timeMax={}&singleEvents=true&orderBy=startTime&maxResults={n}",
            quote(&rfc3339(from)),
            quote(&rfc3339(to))
        );
        if let Some(query) = args
            .opt_str("query")?
            .map(str::trim)
            .filter(|q| !q.is_empty())
        {
            let _ = write!(path, "&q={}", quote(query));
        }
        let listed = self.session.json(("GET", CALENDAR, path.as_str()), None)?;
        let events: Vec<Value> = (listed.get("items").and_then(Value::as_array))
            .map_or_else(Vec::new, |items| items.iter().map(event).collect());
        Ok(json!({
            "from": rfc3339(from),
            "to": rfc3339(to),
            "count": events.len(),
            "events": events,
        }))
    }

    fn calendar_add(&mut self, args: &Args<'_>) -> Result<Value, String> {
        let summary = args.str("summary")?.trim();
        if summary.is_empty() {
            return Err("summary must not be empty".to_owned());
        }
        let (start, end) = (args.str("start")?.trim(), args.str("end")?.trim());
        let when = |text: &str, name: &str| -> Result<(Value, i64), String> {
            let at = parse_utc(text, false).ok_or_else(|| {
                format!("{name} must be an RFC 3339 time with its offset or YYYY-MM-DD, not {text}")
            })?;
            let key = if text.len() == 10 { "date" } else { "dateTime" };
            let mut when = Map::new();
            when.insert(key.to_owned(), json!(text));
            Ok((Value::Object(when), at))
        };
        let ((start_at, from), (end_at, to)) = (when(start, "start")?, when(end, "end")?);
        if (start.len() == 10) != (end.len() == 10) {
            return Err("start and end must both be dates or both be times".to_owned());
        }
        if to <= from {
            return Err("end must be after start".to_owned());
        }
        let mut body = json!({"summary": summary, "start": start_at, "end": end_at});
        for field in ["location", "description"] {
            if let Some(text) = args.opt_str(field)?.filter(|t| !t.trim().is_empty()) {
                body[field] = json!(text);
            }
        }
        let path = format!("{EVENTS}?sendUpdates=none");
        let made = self
            .session
            .json(("POST", CALENDAR, path.as_str()), Some(object(body)))?;
        Ok(json!({
            "success": true,
            "id": made.get("id"),
            "summary": summary,
            "start": start,
            "end": end,
            "note": "on the owner's calendar only; nobody was invited or notified",
        }))
    }
}

/// The object `value`, empty for any other JSON.
fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// The value of the header `name` of a Gmail `payload`.
fn header(payload: &Value, name: &str) -> Option<String> {
    payload
        .get("headers")?
        .as_array()?
        .iter()
        .find(|h| {
            h.get("name")
                .and_then(Value::as_str)
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })?
        .get("value")?
        .as_str()
        .map(str::to_owned)
}

/// What `mail_search` shows of a message of `format=metadata`.
fn summary(message: &Value) -> Value {
    let payload = message.get("payload").unwrap_or(&Value::Null);
    json!({
        "id": message.get("id"),
        "thread_id": message.get("threadId"),
        "from": header(payload, "From"),
        "to": header(payload, "To"),
        "subject": header(payload, "Subject"),
        "date": header(payload, "Date"),
        "labels": message.get("labelIds"),
        "snippet": message.get("snippet"),
    })
}

/// The decoded `body.data` of the first part of `mime` that is not an attachment.
fn first_part(part: &Value, mime: &str) -> Option<String> {
    let is_attachment = part
        .get("filename")
        .and_then(Value::as_str)
        .is_some_and(|f| !f.is_empty());
    let ty = part.get("mimeType").and_then(Value::as_str).unwrap_or("");
    if ty.eq_ignore_ascii_case(mime) && !is_attachment {
        let data = part.pointer("/body/data").and_then(Value::as_str)?;
        let bytes = decode_base64url(data)?;
        return Some(String::from_utf8_lossy(&bytes).into_owned());
    }
    part.get("parts")?
        .as_array()?
        .iter()
        .find_map(|p| first_part(p, mime))
}

/// The plain text of a Gmail `payload`.
fn plain_text(payload: &Value) -> Option<String> {
    first_part(payload, "text/plain").map(|t| t.replace("\r\n", "\n"))
}

/// The text of the first HTML part of a Gmail `payload`: its scripts and styles dropped, a line
/// break for each break, paragraph, division, row and item end, the other tags dropped.
fn html_text(payload: &Value) -> Option<String> {
    let html = first_part(payload, "text/html")?;
    let mut text = String::with_capacity(html.len());
    let mut rest = html.as_str();
    while let Some(open) = rest.find('<') {
        text.push_str(&rest[..open]);
        let tag = &rest[open + 1..];
        let Some(close) = tag.find('>') else {
            rest = "";
            break;
        };
        let closing = tag.starts_with('/');
        let word: String = tag[usize::from(closing)..]
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        let name = if closing { format!("/{word}") } else { word };
        rest = &tag[close + 1..];
        match name.as_str() {
            "script" | "style" => {
                // ASCII lowercase keeps every byte offset.
                let (after, end) = (rest, format!("</{name}"));
                rest = after
                    .to_ascii_lowercase()
                    .find(&end)
                    .and_then(|at| after[at..].find('>').map(|gt| &after[at + gt + 1..]))
                    .unwrap_or("");
            }
            "br" | "/p" | "/div" | "/tr" | "/li" => text.push('\n'),
            _ => {}
        }
    }
    text.push_str(rest);
    let text = text
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    let mut out = String::with_capacity(text.len());
    let mut blank = 0;
    for line in text.lines().map(str::trim) {
        blank = if line.is_empty() { blank + 1 } else { 0 };
        if blank < 2 {
            out.push_str(line);
            out.push('\n');
        }
    }
    Some(out.trim().to_owned())
}

/// The attachments of a Gmail `payload`: name, type and size each.
fn attachments_of(part: &Value, out: &mut Vec<Value>) {
    if let Some(name) = part
        .get("filename")
        .and_then(Value::as_str)
        .filter(|f| !f.is_empty())
    {
        out.push(json!({
            "name": name,
            "type": part.get("mimeType"),
            "size": part.pointer("/body/size"),
        }));
    }
    if let Some(parts) = part.get("parts").and_then(Value::as_array) {
        for p in parts {
            attachments_of(p, out);
        }
    }
}

/// What `calendar_events` shows of an event.
fn event(item: &Value) -> Value {
    let when = |key: &str| {
        item.get(key)
            .and_then(|w| w.get("dateTime").or_else(|| w.get("date")))
            .cloned()
    };
    let attendees: Vec<Value> =
        (item.get("attendees").and_then(Value::as_array)).map_or_else(Vec::new, |a| {
            a.iter()
                .map(|p| json!({"email": p.get("email"), "response": p.get("responseStatus")}))
                .collect()
        });
    json!({
        "id": item.get("id"),
        "summary": item.get("summary"),
        "start": when("start"),
        "end": when("end"),
        "location": item.get("location"),
        "status": item.get("status"),
        "organizer": item.pointer("/organizer/email"),
        "attendees": attendees,
        "description": item
            .get("description")
            .and_then(Value::as_str)
            .map(|d| cut(d, MAX_DESCRIPTION_CHARS)),
    })
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::path::PathBuf;

    use super::*;
    use crate::connectors::assistant;
    use crate::connectors::broker::{self, Entry, Gate, Grant, Holder};
    use crate::connectors::fake_google::{
        self, CALENDAR_SCOPE, FakeGoogle, GMAIL_SCOPE, MESSAGE, Seen,
    };
    use crate::connectors::holder;
    use crate::connectors::policy::Caller;

    /// The assistant's grant of the synthetic Gmail and Calendar scopes.
    fn grant() -> Grant {
        let scope = format!("{GMAIL_SCOPE} {CALENDAR_SCOPE}");
        Grant {
            entry: Entry::Registry(paseka_stash::connectors::find("google").expect("google")),
            caller: Caller::Assistant,
            secrets: fake_google::secrets(Some(scope.as_str())),
            holder: PathBuf::from("/nonexistent/holder"),
        }
    }

    /// Starts an in-process holder that sends to `google`.
    fn in_process(google: SocketAddr) -> impl FnMut(&Grant) -> io::Result<Holder> {
        move |grant: &Grant| {
            let (ours, theirs) = UnixStream::pair()?;
            let mut writer = theirs.try_clone()?;
            thread::spawn(move || {
                let mut https = holder::loopback_client(google);
                let _ = holder::serve(&mut BufReader::new(theirs), &mut writer, &mut https);
            });
            Holder::open(grant, Box::new(ours.try_clone()?), Box::new(ours))
        }
    }

    /// The reply to `tool` with `args` from `turn` with `confirm`, through `gate` against
    /// `google`.
    fn ask(
        google: &FakeGoogle,
        gate: &Gate,
        (tool, args, turn): (&str, &Value, &str),
        confirm: Option<&str>,
    ) -> AssistantReply {
        let call = AssistantCall {
            tool: tool.to_owned(),
            args: object(args.clone()),
            turn: turn.to_owned(),
            confirm: confirm.map(str::to_owned),
        };
        let addr = google.addr;
        run(&call, |runner| {
            broker::serve_gated(runner, grant(), gate, in_process(addr));
        })
    }

    /// The result of `reply`, which must have one.
    fn result(reply: &AssistantReply) -> Value {
        assert_eq!(reply.error, None);
        Value::Object(reply.result.clone().expect("a result"))
    }

    /// The JSON body of `seen`.
    fn body(seen: &Seen) -> Value {
        serde_json::from_str(&seen.body).expect("a JSON body")
    }

    #[test]
    fn the_assistant_searches_and_reads_a_message_as_untrusted_text() {
        let google = FakeGoogle::start();
        let text = base64url(b"Your statement is ready.\r\nTotal: 10");
        let full = json!({
            "id": "18c0000000000001",
            "threadId": "t1",
            "labelIds": ["INBOX"],
            "payload": {
                "mimeType": "multipart/mixed",
                "headers": [
                    {"name": "From", "value": "Bank <no-reply@bank.example.invalid>"},
                    {"name": "Subject", "value": "Statement"}
                ],
                "parts": [
                    {"mimeType": "text/plain", "filename": "", "body": {"data": text}},
                    {"mimeType": "application/pdf", "filename": "statement.pdf",
                     "body": {"size": 1234}}
                ]
            }
        });
        google.route("GET", &format!("{MESSAGE}/18c0000000000001"), 200, &full);
        let gate = Gate::default();
        let query = json!({"query": "from:bank"});
        let search = ask(&google, &gate, ("mail_search", &query, "3:1"), None);
        assert_eq!(search.untrusted, Some(true));
        let found = result(&search);
        assert_eq!(found["count"], 2);
        let bank = &found["messages"][1];
        assert_eq!(bank["from"], "Bank <no-reply@bank.example.invalid>");
        assert_eq!(bank["subject"], "Statement");
        let seen = google.take_seen();
        let list = format!("GET {MESSAGE}?maxResults=10&q=from%3Abank");
        assert_eq!(seen[1].line(), list);

        let id = json!({"id": "18c0000000000001"});
        let read = ask(&google, &gate, ("mail_read", &id, "3:1"), None);
        assert_eq!(read.untrusted, Some(true));
        let message = result(&read);
        assert_eq!(message["text"], "Your statement is ready.\nTotal: 10");
        assert_eq!(message["attachments"][0]["name"], "statement.pdf");
        let full = format!("GET {MESSAGE}/18c0000000000001?format=full");
        assert_eq!(google.take_lines().last(), Some(&full));
    }

    #[test]
    fn a_draft_is_saved_and_a_send_goes_out_once_only_with_a_token_of_a_later_turn() {
        let google = FakeGoogle::start();
        let gate = Gate::default();
        let ann = "Ann <ann@example.invalid>";
        let letter = json!({"to": [ann], "subject": "Hi", "text": "Hello"});
        let raw = base64url(&message(&[ann.to_owned()], &[], "Hi", "Hello").expect("a letter"));
        let draft = result(&ask(&google, &gate, ("mail_draft", &letter, "5:1"), None));
        assert_eq!(draft["success"], true);
        assert_eq!(draft["sent"], false);
        let seen = google.take_seen();
        assert_eq!(seen[1].line(), "POST /gmail/v1/users/me/drafts");
        assert_eq!(body(&seen[1]), json!({"message": {"raw": raw}}));

        let send = ("mail_send", &letter, "5:1");
        let gated = result(&ask(&google, &gate, send, None));
        assert_eq!(gated["status"], "awaiting_confirmation");
        assert_eq!(gated["sent"], false);
        assert_eq!(gated["preview"]["to"], json!([ann]));
        let token = gated["confirm"].as_str().expect("a token").to_owned();
        let same_turn = result(&ask(&google, &gate, send, Some(&token)));
        assert_eq!(same_turn["status"], "awaiting_confirmation");
        assert!(same_turn.get("why_again").is_some());
        assert_eq!(google.take_lines(), [] as [String; 0]);

        let later = ("mail_send", &letter, "5:2");
        let went = result(&ask(&google, &gate, later, Some(&token)));
        assert_eq!(went["sent"], true);
        assert_eq!(went["message_id"], "18c0000000000003");
        let seen = google.take_seen();
        let lines: Vec<String> = seen.iter().map(Seen::line).collect();
        assert_eq!(
            lines,
            ["POST /token".to_owned(), format!("POST {MESSAGE}/send")]
        );
        assert_eq!(body(&seen[1]), json!({"raw": raw}));

        let used = ("mail_send", &letter, "5:3");
        let again = result(&ask(&google, &gate, used, Some(&token)));
        assert_eq!(again["status"], "awaiting_confirmation");
        assert_eq!(google.take_lines(), [] as [String; 0]);
    }

    #[test]
    fn an_own_event_is_added_quietly_and_a_delete_waits_for_the_owner() {
        let google = FakeGoogle::start();
        google.route("POST", EVENTS, 200, &json!({"id": "evt0001"}));
        let gate = Gate::default();
        let event = json!({
            "summary": "Dentist",
            "start": "2026-12-21T10:00:00+03:00",
            "end": "2026-12-21T11:00:00+03:00"
        });
        let added = result(&ask(&google, &gate, ("calendar_add", &event, "6:1"), None));
        assert_eq!(added["id"], "evt0001");
        let seen = google.take_seen();
        assert_eq!(seen[1].line(), format!("POST {EVENTS}?sendUpdates=none"));
        let sent = body(&seen[1]);
        assert!(sent.get("attendees").is_none(), "{sent}");
        let start = json!({"dateTime": "2026-12-21T10:00:00+03:00"});
        assert_eq!(sent["start"], start);

        let delete = json!({"id": "evt0001"});
        let gated = result(&ask(
            &google,
            &gate,
            ("calendar_delete", &delete, "6:1"),
            None,
        ));
        assert_eq!(gated["status"], "awaiting_confirmation");
        assert_eq!(gated["preview"], json!({"delete": "evt0001"}));
        assert_eq!(google.take_lines(), [] as [String; 0]);
    }

    #[test]
    fn a_label_is_found_or_created_and_set_on_the_message() {
        let google = FakeGoogle::start();
        let modify = format!("{MESSAGE}/18c0000000000001/modify");
        let known = json!({"labels": [
            {"id": "INBOX", "name": "INBOX"},
            {"id": "Label_1", "name": "Bills"}
        ]});
        google.route("GET", LABELS, 200, &known);
        let made = json!({"id": "Label_2", "name": "Bank"});
        google.route("POST", LABELS, 200, &made);
        let labelled = json!({"labelIds": ["Label_1", "Label_2"]});
        google.route("POST", &modify, 200, &labelled);
        let args = json!({"id": "18c0000000000001", "add": ["bills", "Bank"], "remove": ["INBOX"]});
        let gate = Gate::default();
        let answer = result(&ask(&google, &gate, ("mail_label", &args, "8:1"), None));
        assert_eq!(answer["created"], json!(["Bank"]));
        let seen = google.take_seen();
        let last = seen.last().expect("the modify");
        assert_eq!(last.line(), format!("POST {modify}"));
        let ids = json!({"addLabelIds": ["Label_1", "Label_2"], "removeLabelIds": ["INBOX"]});
        assert_eq!(body(last), ids);
    }

    #[test]
    fn an_unknown_tool_or_a_line_out_of_contract_is_an_error() {
        for (line, want) in [
            (
                r#"{"tool":"mail_forward","args":{},"turn":"1:1"}"#,
                "the runner has no tool \"mail_forward\"",
            ),
            ("not json", "the call is out of contract"),
        ] {
            let (engine, runner) = UnixStream::pair().expect("pair");
            let mut writer = &engine;
            writeln!(writer, "{line}").expect("call");
            assistant::answer(&runner, |_: &UnixStream| {});
            let mut reply = String::new();
            BufReader::new(&engine)
                .read_line(&mut reply)
                .expect("reply");
            let reply: AssistantReply = serde_json::from_str(&reply).expect("a reply line");
            assert_eq!(reply.result, None);
            let error = reply.error.unwrap_or_default();
            assert!(error.starts_with(want), "{error}");
        }
    }

    #[test]
    fn a_message_is_the_same_bytes_for_the_same_arguments_and_encodes_what_is_not_ascii() {
        // A name, a subject and a text outside ASCII.
        let to = vec!["\u{0418}\u{0432}\u{0430}\u{043d} <ivan@example.invalid>".to_owned()];
        let (subject, text) = ("\u{041f}\u{0440}\u{0438}", "\u{0421}\u{0442}\nsecond");
        let one = message(&to, &[], subject, text).unwrap();
        let two = message(&to, &[], subject, text).unwrap();
        assert_eq!(one, two);
        let text = String::from_utf8(one).unwrap();
        assert!(text.starts_with("To: =?UTF-8?B?"), "{text}");
        assert!(
            text.contains(" <ivan@example.invalid>\r\nSubject: =?UTF-8?B?"),
            "{text}"
        );
        assert!(
            !text.contains("Date:") && !text.contains("Message-ID:"),
            "{text}"
        );
    }

    #[test]
    fn a_header_break_or_a_bad_address_is_refused() {
        let to = vec!["a@example.invalid".to_owned()];
        assert!(message(&to, &[], "a\r\nBcc: x@y.z", "t").is_err());
        for bad in [
            "nobody",
            "a@b",
            "a@example.invalid\r\nBcc: x@y.z",
            "a@x.y, b@x.y",
        ] {
            assert!(message(&[bad.to_owned()], &[], "s", "t").is_err(), "{bad}");
        }
        assert!(message(&[], &[], "s", "t").is_err());
    }

    #[test]
    fn a_long_subject_is_folded_into_encoded_words_within_their_length() {
        let subject = "\u{0416}".repeat(100);
        let encoded = header_text(&subject);
        for word in encoded.split("\r\n ") {
            assert!(word.len() <= 75, "{word}");
        }
        assert_eq!(encoded.split("\r\n ").count(), 5);
    }

    #[test]
    fn base64_round_trips_in_both_alphabets_and_html_reads_as_text() {
        for bytes in [&b""[..], b"a", b"ab", b"abc", b"\xff\xfe\xfd>?"] {
            assert_eq!(decode_base64url(&base64url(bytes)).unwrap(), bytes);
            assert_eq!(decode_base64url(&base64(bytes)).unwrap(), bytes);
        }
        assert_eq!(base64url(b"\xfb\xff"), "-_8");
        assert_eq!(base64(b"\xfb\xff"), "+/8=");
        assert_eq!(decode_base64url("a"), None);
        let html = "<html><style>p{}</style><p>Dear owner,</p><p>Total:&nbsp;10 &amp; more<br/>\
                    Bye</p><script>x()</script></html>";
        let payload =
            json!({"mimeType": "text/html", "body": {"data": base64url(html.as_bytes())}});
        assert_eq!(
            html_text(&payload).as_deref(),
            Some("Dear owner,\nTotal: 10 & more\nBye")
        );
    }

    #[test]
    fn a_time_parses_with_its_offset_and_formats_in_utc() {
        assert_eq!(parse_utc("1970-01-02", false), Some(86_400));
        assert_eq!(parse_utc("1970-01-01", true), Some(86_399));
        assert_eq!(parse_utc("1970-01-01T03:00:00+03:00", false), Some(0));
        assert_eq!(parse_utc("1970-02-30", false), None);
        assert_eq!(rfc3339(86_400 + 61), "1970-01-02T00:01:01Z");
    }
}
