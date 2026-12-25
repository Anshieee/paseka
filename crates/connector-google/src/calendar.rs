//! `paseka-connector-calendar` (ADR-0191 section 13): the events of the owner's primary calendar
//! that changed since the cursor, cancelled ones included, each put as one C11 item, at most the
//! request's `limit` a run. It reads with the registry's operation `calendar.events.list` through
//! the broker: a full listing of the last 30 days, then Calendar's incremental sync from the sync
//! token the listing ends with. An expired token starts one full listing again. A cancellation
//! listed without its time or start is completed with `calendar.events.get`.

use std::borrow::Cow;
use std::io::{BufRead, Write};
use std::process::ExitCode;

use paseka_civil::{civil_from_days, days_from_civil, month_len};
use paseka_contracts::generated::c11::{Error, ErrorCode, Item, Request};
use paseka_stash::oauth::form;
use serde_json::{Map, Value};

use crate::b64;
use crate::broker::{Broker, Response, json, unusable};
use crate::stdio::{self, Out, fail};
use crate::times::{Times, now};

/// The Calendar API's host.
pub const HOST: &str = "www.googleapis.com";
/// The path of the events of the owner's primary calendar.
pub const EVENTS: &str = "/calendar/v3/calendars/primary/events";
/// Events a list page asks for, Calendar's default.
const PAGE: &str = "250";
/// The seconds before now a full listing starts at.
const WINDOW: i64 = 30 * 86_400;
/// Most bytes of a sync or page token, so that a cursor stays within C11's 4,096.
const MAX_TOKEN: usize = 1024;
/// Most bytes of an event id, C11's `ExternalId`.
const MAX_ID: usize = 512;
/// The media type of an item's bytes.
const KIND: &str = "application/json";
/// The call every page answers.
const LIST: &str = "the event list";

/// One run on `input` and `output` with `args`, the arguments after the program: the run's last
/// line is `done`, exit 0, or `error`, exit 1.
pub fn main(args: &[String], input: &mut impl BufRead, output: impl Write) -> ExitCode {
    stdio::main("paseka-connector-calendar", args, input, output, run)
}

/// The run of `request`: the cursor it ends at when that moved.
fn run(request: &Request, out: &mut Out<impl Write>) -> Result<Option<String>, Error> {
    let mut at = match request.cursor.as_deref() {
        Some(text) => Cursor::parse(text)?,
        None => Cursor::full()?,
    };
    let mut times = Times::open(&request.data_dir)?;
    let mut broker = Broker::take()?;
    let limit = usize::try_from(request.limit).unwrap_or(usize::MAX);
    let (mut put, mut relisted) = (0, false);
    while put < limit {
        let page = match page(&mut broker, &at)? {
            Some(page) => page,
            None if relisted => {
                return Err(fail(
                    ErrorCode::SourceUnavailable,
                    format!("{LIST} answered HTTP 410 to a full listing"),
                ));
            }
            None => {
                eprintln!(
                    "paseka-connector-calendar: {LIST} answered HTTP 410: a full listing of the \
                     last 30 days follows"
                );
                relisted = true;
                at = Cursor::full()?;
                continue;
            }
        };
        for event in page.events.iter().skip(at.done).take(limit - put) {
            at.done += 1;
            out.item(item(&mut broker, &mut times, event)?, at.text())?;
            put += 1;
        }
        if at.done < page.events.len() {
            break;
        }
        match page.next {
            Next::Page(token) => {
                at.page = Some(token);
                at.done = 0;
            }
            Next::Sync(token) => {
                at = Cursor {
                    list: List::Sync(token),
                    page: None,
                    done: 0,
                };
                break;
            }
        }
    }
    eprintln!("paseka-connector-calendar: {put} events put");
    let text = at.text();
    Ok((request.cursor.as_ref() != Some(&text)).then_some(text))
}

/// The listing a cursor walks.
enum List {
    /// The full listing of the events that end after this RFC 3339 time.
    Full(String),
    /// The incremental sync of the changes since this sync token.
    Sync(String),
}

/// A run's position, `<full|sync> <time|sync token> <page token|-> <events put of the page>`:
/// the listing, the token of its page (`-` for the first) and the events of that page put.
struct Cursor {
    list: List,
    page: Option<String>,
    done: usize,
}

impl Cursor {
    /// The start of a full listing of the last 30 days.
    fn full() -> Result<Self, Error> {
        let now = i64::try_from(now()?.as_secs())
            .map_err(|e| fail(ErrorCode::Internal, format!("the clock: {e}")))?;
        Ok(Self {
            list: List::Full(rfc3339(now - WINDOW)),
            page: None,
            done: 0,
        })
    }

    /// The cursor of the stored `text`.
    fn parse(text: &str) -> Result<Self, Error> {
        let bad = || {
            fail(
                ErrorCode::BadCursor,
                "the cursor is not <full|sync> <time|sync token> <page token|-> <count>",
            )
        };
        let [kind, from, page, done] = text.split(' ').collect::<Vec<_>>()[..] else {
            return Err(bad());
        };
        let list = match kind {
            "full" if seconds(from).is_some() => List::Full(from.to_owned()),
            "sync" if is_token(from) => List::Sync(from.to_owned()),
            _ => return Err(bad()),
        };
        let page = match page {
            "-" => None,
            token if is_token(token) => Some(token.to_owned()),
            _ => return Err(bad()),
        };
        Ok(Self {
            list,
            page,
            done: done.parse().map_err(|_| bad())?,
        })
    }

    fn text(&self) -> String {
        let (kind, from) = match &self.list {
            List::Full(from) => ("full", from),
            List::Sync(token) => ("sync", token),
        };
        let page = self.page.as_deref().unwrap_or("-");
        format!("{kind} {from} {page} {}", self.done)
    }
}

/// Whether `token` is a sync or page token a cursor can hold: printable ASCII without a space,
/// at most 1,024 bytes.
fn is_token(token: &str) -> bool {
    !token.is_empty() && token.len() <= MAX_TOKEN && token.bytes().all(|b| b.is_ascii_graphic())
}

/// One page of a listing.
struct Page {
    events: Vec<Value>,
    next: Next,
}

/// What follows a page.
enum Next {
    /// The page of this token.
    Page(String),
    /// Nothing: the listing ended with this sync token.
    Sync(String),
}

/// The page of the listing at `at`; none when Calendar answers HTTP 410, its token expired.
fn page(broker: &mut Broker, at: &Cursor) -> Result<Option<Page>, Error> {
    let mut query = vec![("maxResults", PAGE), ("showDeleted", "true")];
    match &at.list {
        List::Full(from) => query.push(("timeMin", from.as_str())),
        List::Sync(token) => query.push(("syncToken", token.as_str())),
    }
    if let Some(token) = &at.page {
        query.push(("pageToken", token.as_str()));
    }
    let path = format!("{EVENTS}?{}", String::from_utf8_lossy(&form(&query)));
    let response = broker.call("GET", HOST, &path);
    if matches!(response, Ok(Response { status: 410, .. })) {
        return Ok(None);
    }
    let mut answer = json(response, LIST)?;
    let events = match answer.get_mut("items").map(Value::take) {
        None => Vec::new(),
        Some(Value::Array(events)) => events,
        Some(_) => return Err(unusable(LIST, "items is not a list")),
    };
    let next = match (
        token(&answer, "nextPageToken")?,
        token(&answer, "nextSyncToken")?,
    ) {
        (Some(page), _) => Next::Page(page),
        (None, Some(sync)) => Next::Sync(sync),
        (None, None) => return Err(unusable(LIST, "a page has no next page and no sync token")),
    };
    Ok(Some(Page { events, next }))
}

/// The token `key` of a page's `answer`, when it has one.
fn token(answer: &Value, key: &str) -> Result<Option<String>, Error> {
    match answer.get(key) {
        None => Ok(None),
        Some(Value::String(token)) if is_token(token) => Ok(Some(token.clone())),
        Some(_) => Err(unusable(LIST, &format!("{key} is not a token"))),
    }
}

/// The item of `event`: its id, update time, organizer, text and JSON as listed. A cancellation
/// without its time or start takes what it lacks from [`completed`], and its time from `times`
/// when it was listed without one.
fn item(broker: &mut Broker, times: &mut Times, event: &Value) -> Result<Item, Error> {
    let id = event["id"]
        .as_str()
        .filter(|id| is_event_id(id))
        .ok_or_else(|| unusable(LIST, "an event has no usable id"))?;
    let listed = serde_json::to_string(event)
        .map_err(|e| fail(ErrorCode::Internal, format!("event {id}: {e}")))?;
    let at = updated(event, id)?;
    let cancelled = event["status"] == "cancelled";
    let full = if cancelled && (at.is_none() || event.get("start").is_none()) {
        Cow::Owned(completed(broker, id, event))
    } else {
        Cow::Borrowed(event)
    };
    let at = match at {
        None if cancelled => Some(times.settle(&listed, updated(&full, id)?)?),
        at => at,
    };
    Ok(Item {
        external_id: id.to_owned(),
        who: organizer(&full),
        at,
        kind: KIND.to_owned(),
        text: text(&full),
        bytes_b64: b64::encode(listed.as_bytes()),
    })
}

/// The time the event `id` was updated at, when `event` has one.
fn updated(event: &Value, id: &str) -> Result<Option<f64>, Error> {
    let Some(updated) = event.get("updated") else {
        return Ok(None);
    };
    (updated.as_str().and_then(seconds))
        .map(Some)
        .ok_or_else(|| unusable(&format!("event {id}"), "updated is not a time"))
}

/// The cancellation `event` with the fields it lacks from `calendar.events.get`; as it is, with a
/// line on stderr, when that lookup fails.
fn completed(broker: &mut Broker, id: &str, event: &Value) -> Value {
    let mut full = event.clone();
    match looked_up(broker, id) {
        Ok(found) => {
            if let Some(fields) = full.as_object_mut() {
                for (key, value) in found {
                    fields.entry(key).or_insert(value);
                }
            }
        }
        Err(error) => eprintln!(
            "paseka-connector-calendar: {}: the cancellation is put as listed",
            error.message
        ),
    }
    full
}

/// The fields of the cancelled event `id` that `calendar.events.get` answers. An event no longer
/// cancelled is an error: its time is that of a later version, which the sync lists itself.
fn looked_up(broker: &mut Broker, id: &str) -> Result<Map<String, Value>, Error> {
    let what = format!("the lookup of event {id}");
    let found = json(broker.call("GET", HOST, &format!("{EVENTS}/{id}")), &what)?;
    updated(&found, id)?;
    match found {
        Value::Object(fields) if fields.get("status").is_some_and(|s| s == "cancelled") => {
            Ok(fields)
        }
        _ => Err(unusable(&what, "the answer is not a cancelled event")),
    }
}

/// Whether `id` is an event id: ASCII letters, digits, `_` and `-`, at most 512 bytes.
fn is_event_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The organizer of `event` as `Name <email>`, or whichever of the two it has.
fn organizer(event: &Value) -> Option<String> {
    let field = |key: &str| event["organizer"][key].as_str().filter(|v| !v.is_empty());
    match (field("displayName"), field("email")) {
        (Some(name), Some(email)) => Some(format!("{name} <{email}>")),
        (name, email) => name.or(email).map(str::to_owned),
    }
}

/// The text of `event`: its title, `Cancelled: ` before it when it is cancelled, its start, or the
/// original start of an occurrence listed without one, and end, its location, then an empty line
/// and its description.
fn text(event: &Value) -> String {
    let field = |key: &str| event[key].as_str().map(str::trim).filter(|v| !v.is_empty());
    let when = |key: &str| {
        event[key]["dateTime"]
            .as_str()
            .or(event[key]["date"].as_str())
    };
    let mut lines = Vec::new();
    match (event["status"] == "cancelled", field("summary")) {
        (true, Some(title)) => lines.push(format!("Cancelled: {title}")),
        (true, None) => lines.push("Cancelled".to_owned()),
        (false, Some(title)) => lines.push(title.to_owned()),
        (false, None) => {}
    }
    let start = when("start").or_else(|| when("originalStartTime"));
    match (start, when("end")) {
        (Some(start), Some(end)) => lines.push(format!("{start} to {end}")),
        (Some(start), None) => lines.push(start.to_owned()),
        (None, _) => {}
    }
    lines.extend(field("location").map(str::to_owned));
    let mut text = lines.join("\n");
    if let Some(description) = field("description") {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(description);
    }
    text
}

/// The seconds since 1970 of the RFC 3339 time `text`, such as `2026-12-01T09:30:00.000Z`.
fn seconds(text: &str) -> Option<f64> {
    let digits = |from: usize, len: usize| -> Option<i64> {
        let part = text.get(from..from + len)?;
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let separators = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
    if !separators
        .iter()
        .all(|&(at, want)| text.as_bytes().get(at) == Some(&want))
    {
        return None;
    }
    let (year, month, day) = (digits(0, 4)?, digits(5, 2)?, digits(8, 2)?);
    let (hour, minute, second) = (digits(11, 2)?, digits(14, 2)?, digits(17, 2)?);
    if !(1..=12).contains(&month)
        || !(1..=month_len(year, month)).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let rest = text.get(19..)?;
    let (fraction, zone) = match rest.strip_prefix('.') {
        Some(after) => {
            let n = after.bytes().take_while(u8::is_ascii_digit).count();
            if n == 0 {
                return None;
            }
            (&rest[..=n], &after[n..])
        }
        None => ("", rest),
    };
    let offset = match zone.as_bytes() {
        b"Z" => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let east = digits(text.len() - 5, 2)? * 3600 + digits(text.len() - 2, 2)? * 60;
            if *sign == b'+' { east } else { -east }
        }
        _ => return None,
    };
    let total =
        days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset;
    format!("{total}{fraction}").parse().ok()
}

/// The RFC 3339 UTC time of `epoch`, in seconds since 1970.
fn rfc3339(epoch: i64) -> String {
    let (year, month, day) = civil_from_days(epoch.div_euclid(86_400));
    let time = epoch.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time / 3600,
        time % 3600 / 60,
        time % 60
    )
}
