//! `paseka-connector-gmail` (ADR-0191): the owner's Gmail messages newer than the cursor, each
//! put as one C11 item, oldest first and at most the request's `limit` a run, read with Gmail's
//! message list and raw message `GET`s only.

use std::io::{BufRead, Write};
use std::process::ExitCode;

use paseka_contracts::generated::c11::{Error, ErrorCode, Item};
use paseka_https::{Https, Reply};
use paseka_stash::oauth::form;
use serde_json::Value;

use crate::broker::{self, BrokerDial};
use crate::google::{self, Access, Key};
use crate::guard::ReadOnly;
use crate::stdio::{self, Out, fail};
use crate::{b64, mime};

/// The Gmail API's host.
pub const HOST: &str = "gmail.googleapis.com";
/// The path of the owner's messages: their list, and one message below it by its id.
pub const MESSAGES: &str = "/gmail/v1/users/me/messages";
/// The registry's service of the grant this connector reads.
const SERVICE: &str = "gmail";
/// The search of a first run: the messages of the last 30 days.
const FIRST_RUN: &str = "newer_than:30d";
/// Ids a list page asks for, Gmail's most.
const LIST_PAGE: &str = "500";
/// Most bytes of a message id.
const MAX_ID: usize = 64;
/// The media type of an item's bytes.
const KIND: &str = "message/rfc822";

/// Whether `id` is a Gmail message id: lowercase hex, at most 64 characters.
pub fn is_message_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// One run on `input` and `output` with `args`, the arguments after the program: the run's last
/// line is `done`, exit 0, or `error`, exit 1.
pub fn main(args: &[String], input: &mut impl BufRead, output: impl Write) -> ExitCode {
    let mut out = Out::new(output);
    let written = match run(args, input, &mut out) {
        Ok(cursor) => out.done(cursor).map(|()| ExitCode::SUCCESS),
        Err(error) => {
            eprintln!(
                "paseka-connector-gmail: {}: {}",
                error.code.as_str(),
                error.message
            );
            out.error(error).map(|()| ExitCode::FAILURE)
        }
    };
    written.unwrap_or_else(|e| {
        eprintln!("paseka-connector-gmail: stdout: {e}");
        ExitCode::FAILURE
    })
}

/// The run of the request on `input`: the cursor it ends at when it put an item.
fn run(
    args: &[String],
    input: &mut impl BufRead,
    out: &mut Out<impl Write>,
) -> Result<Option<String>, Error> {
    let request = stdio::request(input)?;
    let loopback = broker::loopback(args)?;
    let cursor = request.cursor.as_deref().map(Cursor::parse).transpose()?;
    let key = Key::read(request.key_file.as_deref())?;
    let service = google::service(SERVICE)?;
    key.grants(service)?;
    let mut https = ReadOnly::new(BrokerDial::take(loopback)?);
    let access = google::refresh(&mut https, &key, service)?;
    let limit = usize::try_from(request.limit).unwrap_or(usize::MAX);
    let ids = newer(&mut https, &access, cursor.as_ref())?;
    let mut last = None;
    for id in ids.iter().take(limit) {
        let (item, at) = message(&mut https, &access, id)?;
        let cursor = Cursor {
            ms: at,
            id: id.clone(),
        }
        .text();
        out.item(item, cursor.clone())?;
        last = Some(cursor);
    }
    eprintln!(
        "paseka-connector-gmail: {} messages newer than the cursor, {} put",
        ids.len(),
        ids.len().min(limit)
    );
    Ok(last)
}

/// A run's position: the internal date in milliseconds and the id of the last message put, as
/// `<ms>:<id>`.
struct Cursor {
    ms: u64,
    id: String,
}

impl Cursor {
    /// The cursor of the stored `text`.
    fn parse(text: &str) -> Result<Self, Error> {
        let bad = || fail(ErrorCode::BadCursor, "the cursor is not <ms>:<message id>");
        let (ms, id) = text.split_once(':').ok_or_else(bad)?;
        if !is_message_id(id) {
            return Err(bad());
        }
        Ok(Self {
            ms: ms.parse().map_err(|_| bad())?,
            id: id.to_owned(),
        })
    }

    fn text(&self) -> String {
        format!("{}:{}", self.ms, self.id)
    }
}

/// The ids of the messages newer than `cursor`, oldest first: the list pages of the search
/// `after:` one second before the cursor's message (the last 30 days on a first run), newest
/// first, up to the cursor's message.
fn newer(
    https: &mut dyn Https,
    access: &Access,
    cursor: Option<&Cursor>,
) -> Result<Vec<String>, Error> {
    let search = cursor.map_or_else(
        || FIRST_RUN.to_owned(),
        |c| format!("after:{}", (c.ms / 1000).saturating_sub(1)),
    );
    let mut ids = Vec::new();
    let mut page: Option<String> = None;
    loop {
        let mut query = vec![("maxResults", LIST_PAGE), ("q", search.as_str())];
        if let Some(token) = &page {
            query.push(("pageToken", token.as_str()));
        }
        let path = format!("{MESSAGES}?{}", String::from_utf8_lossy(&form(&query)));
        let answer = get(https, access, &path, "the message list")?;
        let listed = match answer.get("messages") {
            None => &[][..],
            Some(Value::Array(listed)) => listed.as_slice(),
            Some(_) => return Err(unusable("the message list", "messages is not a list")),
        };
        for entry in listed {
            let id = entry["id"]
                .as_str()
                .filter(|id| is_message_id(id))
                .ok_or_else(|| unusable("the message list", "an entry has no message id"))?;
            if cursor.is_some_and(|c| c.id == id) {
                ids.reverse();
                return Ok(ids);
            }
            ids.push(id.to_owned());
        }
        match answer["nextPageToken"].as_str() {
            Some(token) if !token.is_empty() => page = Some(token.to_owned()),
            _ => break,
        }
    }
    ids.reverse();
    Ok(ids)
}

/// The item of the message `id` and its internal date in milliseconds: its id, the date, the
/// sender, the subject and the plain text, and the original message.
fn message(https: &mut dyn Https, access: &Access, id: &str) -> Result<(Item, u64), Error> {
    let what = format!("message {id}");
    let answer = get(https, access, &format!("{MESSAGES}/{id}?format=raw"), &what)?;
    let raw = answer["raw"]
        .as_str()
        .and_then(|raw| b64::decode(raw.as_bytes()))
        .ok_or_else(|| unusable(&what, "no raw message"))?;
    let date = answer["internalDate"]
        .as_str()
        .ok_or_else(|| unusable(&what, "no internal date"))?;
    let (Ok(ms), Ok(at)) = (date.parse::<u64>(), date.parse::<f64>()) else {
        return Err(unusable(&what, "the internal date is not a number"));
    };
    let subject = mime::header(&raw, "Subject").unwrap_or_default();
    let body = mime::plain_text(&raw)
        .or_else(|| answer["snippet"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let body = body.trim_end();
    let text = match (subject.is_empty(), body.trim_start().is_empty()) {
        (true, _) => body.to_owned(),
        (false, true) => subject,
        (false, false) => format!("{subject}\n\n{body}"),
    };
    let item = Item {
        external_id: id.to_owned(),
        who: mime::header(&raw, "From"),
        at: Some(at / 1000.0),
        kind: KIND.to_owned(),
        text,
        bytes_b64: b64::encode(&raw),
    };
    Ok((item, ms))
}

/// The JSON answer of a `GET` of `path`, `what` naming it in an error.
fn get(https: &mut dyn Https, access: &Access, path: &str, what: &str) -> Result<Value, Error> {
    let bearer = access.bearer();
    let headers = [
        ("Accept", "application/json"),
        ("Authorization", bearer.as_str()),
    ];
    let reply = https
        .request("GET", HOST, path, &headers, b"")
        .map_err(|e| fail(ErrorCode::SourceUnavailable, format!("{what} failed: {e}")))?;
    if !(200..300).contains(&reply.status) {
        return Err(refused(what, &reply));
    }
    serde_json::from_slice(&reply.body).map_err(|_| unusable(what, "the answer is not JSON"))
}

/// The error of a non-2xx `reply` to `what`: `rate_limited` for HTTP 429 or Google's
/// `RESOURCE_EXHAUSTED`, `auth_failed` for 401 and 403, `source_unavailable` otherwise; with
/// Google's status word, never its message.
fn refused(what: &str, reply: &Reply) -> Error {
    let status: Option<Value> = serde_json::from_slice(&reply.body).ok();
    let word = status
        .as_ref()
        .and_then(|answer| answer["error"]["status"].as_str())
        .filter(|w| w.len() <= 64 && w.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'));
    let code = match (reply.status, word) {
        (429, _) | (_, Some("RESOURCE_EXHAUSTED")) => ErrorCode::RateLimited,
        (401 | 403, _) => ErrorCode::AuthFailed,
        _ => ErrorCode::SourceUnavailable,
    };
    let word = word.map_or_else(String::new, |w| format!(" {w}"));
    fail(code, format!("{what} answered HTTP {}{word}", reply.status))
}

/// The `source_unavailable` of an answer to `what` the connector cannot use, for `why`.
fn unusable(what: &str, why: &str) -> Error {
    fail(ErrorCode::SourceUnavailable, format!("{what}: {why}"))
}
