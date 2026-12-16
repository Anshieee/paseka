//! The C1 `unit_failed` event of a failed paseka unit (ADR-0097 section 6, ADR-0176): its id,
//! its payload with the bounded tail of the unit's journal, and its publish to the owner inbox.

use std::fs;
use std::path::Path;

use paseka_contracts::generated::c1::Kind;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::doctor::{COMMAND_TIMEOUT, command, success};
use crate::inbox::{lower_hex, publish_event};
use crate::plugins::host::{date_of_days, now};

/// The most lines of the unit's journal the event carries: its last ones.
pub const JOURNAL_LINES: usize = 50;
/// The most bytes of the unit's journal the event carries: its last ones.
pub const JOURNAL_BYTES: usize = 8 * 1024;
const ID_PREFIX: &str = "core:unit:";
/// The characters of the unit's name the id keeps readable; a hash of the whole name follows.
const ID_NAME_CHARS: usize = 30;
const ID_HASH_CHARS: usize = 8;
const SERVICE: &str = ".service";
/// systemd's longest unit name.
const MAX_UNIT: usize = 255;
const MAX_RESULT: usize = 32;
const HOSTNAME_FILE: &str = "/proc/sys/kernel/hostname";
const JOURNALCTL: &str = "journalctl";
/// The start of the event's journal when the unit's journal could not be read; the reason follows.
const UNREAD: &str = "the journal could not be read: ";
const DAY_SECONDS: i64 = 86_400;

/// The service manager of a failed unit, whose journal holds the unit's lines.
#[derive(Clone, Copy)]
pub enum Manager {
    /// The account's user manager: `journalctl --user`.
    User,
    /// The system manager: `journalctl` without `--user`.
    System,
}

/// A failed unit and the manager's result for it, both checked.
pub struct Failed<'a> {
    unit: &'a str,
    result: &'a str,
    manager: Manager,
}

impl<'a> Failed<'a> {
    /// `unit` of `manager` failing with `result`.
    ///
    /// # Errors
    /// The line refusing `unit` that is not `<name>.service` or `result` that is not a service
    /// result.
    pub fn new(unit: &'a str, result: &'a str, manager: Manager) -> Result<Self, String> {
        check_unit(unit)?;
        check_result(result)?;
        Ok(Self {
            unit,
            result,
            manager,
        })
    }

    /// Publishes its event to the inbox at `socket`, signed with the producer key of `root`, and
    /// answers the event's id.
    ///
    /// # Errors
    /// One line: the host name cannot be read, or the inbox cannot be reached or refuses.
    pub fn publish(&self, root: &Path, socket: &Path) -> Result<String, String> {
        let journal = journal(self.unit, self.manager);
        let host = fs::read_to_string(HOSTNAME_FILE)
            .map_err(|e| format!("{HOSTNAME_FILE}: {e}"))?
            .trim()
            .to_owned();
        let id = event_id(self.unit, self.result, now());
        publish_event(
            root,
            socket,
            Kind::UnitFailed,
            &id,
            &payload(self.unit, &host, self.result, &journal),
        )?;
        Ok(id)
    }
}

/// Refuses `unit` unless it is `<name>.service` of systemd's unit-name characters.
fn check_unit(unit: &str) -> Result<(), String> {
    let name = unit.strip_suffix(SERVICE).unwrap_or_default();
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b":-_.@\\".contains(&b);
    if name.is_empty() || unit.len() > MAX_UNIT || !name.bytes().all(allowed) {
        return Err(format!("{unit:?} is not a <name>.service unit"));
    }
    Ok(())
}

/// Refuses `result` unless it has the shape of a manager's service result: lowercase words
/// joined by `-`, at most [`MAX_RESULT`] bytes.
fn check_result(result: &str) -> Result<(), String> {
    let shaped = result.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
        && result.starts_with(|c: char| c.is_ascii_lowercase());
    if !shaped || result.len() > MAX_RESULT {
        return Err(format!(
            "MONITOR_SERVICE_RESULT {result:?} is not a service result"
        ));
    }
    Ok(())
}

/// The id of the event of `unit` failing with `result` on the UTC day of Unix time `now`: the
/// same for each failure of that unit with that result on that day.
#[must_use]
pub fn event_id(unit: &str, result: &str, now: i64) -> String {
    let name: String = unit
        .strip_suffix(SERVICE)
        .unwrap_or(unit)
        .chars()
        .take(ID_NAME_CHARS)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let hash = lower_hex(&Sha256::digest(unit.as_bytes()));
    let day = date_of_days(now.div_euclid(DAY_SECONDS));
    format!(
        "{ID_PREFIX}{name}-{}:{result}:{day}",
        &hash[..ID_HASH_CHARS]
    )
}

/// The last [`JOURNAL_LINES`] lines of `journal` without its final newlines, cut further to
/// their last [`JOURNAL_BYTES`] bytes from a character boundary.
#[must_use]
pub fn tail(journal: &str) -> &str {
    let text = journal.trim_end_matches('\n');
    let lines = text
        .rmatch_indices('\n')
        .nth(JOURNAL_LINES - 1)
        .map_or(0, |(at, _)| at + 1);
    let mut start = lines.max(text.len().saturating_sub(JOURNAL_BYTES));
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// The [`tail`] of the journal of `unit` of `manager`, read through `journalctl` on `PATH`, or,
/// when that fails, the [`tail`] of one line saying why.
fn journal(unit: &str, manager: Manager) -> String {
    let mut args = match manager {
        Manager::User => vec!["--user".to_owned()],
        Manager::System => Vec::new(),
    };
    args.extend([
        format!("--unit={unit}"),
        format!("--lines={JOURNAL_LINES}"),
        "--no-pager".to_owned(),
        "--output=short-iso".to_owned(),
    ]);
    match command(Path::new(JOURNALCTL), &args, None, None, COMMAND_TIMEOUT).and_then(success) {
        Ok(out) => tail(&out).to_owned(),
        Err(reason) => tail(&format!("{UNREAD}{reason}")).to_owned(),
    }
}

/// The payload: a JSON object with `unit`, `host`, `result` and `journal`.
fn payload(unit: &str, host: &str, result: &str, journal: &str) -> String {
    let mut payload = Map::new();
    payload.insert("unit".into(), Value::from(unit));
    payload.insert("host".into(), Value::from(host));
    payload.insert("result".into(), Value::from(result));
    payload.insert("journal".into(), Value::from(journal));
    Value::Object(payload).to_string()
}
