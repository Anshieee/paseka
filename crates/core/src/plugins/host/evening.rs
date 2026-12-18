//! The core's settings and its one evening summary (ADR-0139, ADR-0177 section 1): the owner's
//! `summary_time`, kept in the registry's `core_state`, and once per logical day at that time one
//! `evening_summary` event in the owner inbox with the block of every enabled plugin whose
//! `evening = true` schedule's run gave a `notify`.

use std::path::Path;
use std::time::Instant;

use paseka_contracts::generated::c1::Kind;
use paseka_contracts::generated::c12::{Op, RequestFace};
use serde_json::{Map, Value, json};

use super::notify::{MAX_REF, MAX_TEXT};
use super::{DEADLINE, Host, NOTIFY, answer, lock, parse_hhmm};
use crate::inbox::publish_event;
use crate::plugins::manifest::text_in;

/// The core setting of the evening summary's time; empty turns the summary off.
pub const SUMMARY_TIME: &str = "summary_time";
/// Its default: off, so turning a plugin on sends nothing unasked (as the plugins' own times,
/// ADR-0129 amendment of 2026-11-30).
pub const DEFAULT_SUMMARY_TIME: &str = "";
/// The `core_state` key of the last logical day the summary was handled for.
const LAST_SUMMARY: &str = "last_summary_day";
/// A summary later than this many seconds after its time (the host was down) is skipped.
const LATE: i64 = 3 * 3_600;
/// Seconds before a failed publish is tried again.
const RETRY: i64 = 60;
/// The most bytes of the event's payload: C1's 65536 with room to spare.
pub(super) const MAX_PAYLOAD: usize = 60_000;
/// The prefix of the event's id, before the logical day.
pub const EVENT_PREFIX: &str = "core:evening:";

impl Host {
    /// The owner's `summary_time`: what they set, else [`DEFAULT_SUMMARY_TIME`]; empty is off.
    pub fn summary_time(&self) -> String {
        self.core_value(SUMMARY_TIME)
    }

    /// The Unix time of `summary_time` in the logical day of `now`; none when it is off.
    pub fn summary_at(&self, now: i64) -> Option<i64> {
        self.time_at(&self.summary_time(), now)
    }

    /// The Unix time of the local time `hhmm` in the logical day of `now`; none when `hhmm` is
    /// not `HH:MM`.
    pub(super) fn time_at(&self, hhmm: &str, now: i64) -> Option<i64> {
        let minutes = i64::from(parse_hhmm(hhmm)?);
        let begin = self.next_boundary(now) - 86_400;
        let start = i64::from(self.settings.day_start);
        Some(begin + (minutes - start).rem_euclid(1_440) * 60)
    }

    /// Sends the evening summary of the logical day of `now` when its time has come and it was
    /// not handled yet, and answers when to look again: none while the summary is off or no
    /// inbox is configured. Missed by more than three hours (the host was down), the day is
    /// skipped; a failed publish is tried again a minute later.
    pub fn evening(&self, now: i64) -> Option<i64> {
        let (root, socket) = self.settings.inbox.clone()?;
        let at = self.summary_at(now)?;
        let day = self.day_of(now);
        let tomorrow = self.summary_at(self.next_boundary(now) + 60)?;
        let last = lock(&self.registry).state(LAST_SUMMARY).ok().flatten();
        if last.as_deref().is_some_and(|l| l >= day.as_str()) {
            return Some(tomorrow);
        }
        if now < at {
            return Some(at);
        }
        if now - at > LATE {
            self.audit(
                "core",
                &format!("evening summary of {day} skipped: missed its time"),
            );
            self.summary_done(&day);
            return Some(tomorrow);
        }
        match self.publish_evening(&root, &socket, &day) {
            Ok(Some(id)) => {
                self.audit(
                    "core",
                    &format!("evening summary of {day} published as {id}"),
                );
                self.summary_done(&day);
                Some(tomorrow)
            }
            Ok(None) => {
                self.summary_done(&day);
                Some(tomorrow)
            }
            Err(e) => {
                eprintln!("paseka-plugins: evening summary of {day}: {e}");
                Some(now + RETRY)
            }
        }
    }

    fn summary_done(&self, day: &str) {
        if let Err(e) = lock(&self.registry).set_state(LAST_SUMMARY, day) {
            eprintln!("paseka-plugins: {e}");
        }
    }

    /// The blocks of the evening summary of `day`: one per enabled plugin with an `evening = true`
    /// schedule whose run of its tool for `day` gave a `notify`, in name order, each the plugin,
    /// its title and the first notify's `text` and `ref`. A failed run, with an audit line, or a
    /// run with no notify gives no block, and a second notify is ignored.
    pub fn evening_blocks(&self, day: &str) -> Vec<Value> {
        let lang = self.lang().to_owned();
        let mut blocks = Vec::new();
        for package in self.packages() {
            let Some(tool) = package.evening_tool().map(str::to_owned) else {
                continue;
            };
            if !self.enabled(package.name()) {
                continue;
            }
            let mut args = Map::new();
            args.insert("day".into(), json!(day));
            let run = self.invoke(
                &package,
                Op::Call,
                Some(tool.as_str()),
                args,
                RequestFace::Host,
                None,
                None,
                &lang,
                Instant::now() + DEADLINE,
                true,
            );
            let response = match run {
                Ok(response) if response.ok => response,
                failed => {
                    let why = failed.and_then(answer).err().map(|r| r.message);
                    self.audit(
                        package.name(),
                        &format!("evening run of {tool} failed: {}", why.unwrap_or_default()),
                    );
                    continue;
                }
            };
            let notify = response
                .events
                .as_deref()
                .unwrap_or_default()
                .iter()
                .find(|e| e.name == NOTIFY);
            let field = |key: &str| {
                notify
                    .and_then(|n| n.payload.get(key))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            };
            let Some(text) = field("text") else {
                continue;
            };
            let mut block = Map::new();
            block.insert("plugin".into(), json!(package.name()));
            block.insert(
                "title".into(),
                json!(text_in(&package.manifest.title, &lang)),
            );
            block.insert(
                "text".into(),
                json!(text.chars().take(MAX_TEXT).collect::<String>()),
            );
            if let Some(reference) = field("ref") {
                block.insert(
                    "ref".into(),
                    json!(reference.chars().take(MAX_REF).collect::<String>()),
                );
            }
            blocks.push(Value::Object(block));
        }
        blocks
    }

    /// The payload of the evening summary of `day` with `blocks`, the largest block's text and
    /// ref dropped while the payload is over `MAX_PAYLOAD`.
    pub fn evening_payload(&self, day: &str, mut blocks: Vec<Value>) -> String {
        loop {
            let payload = json!({
                "source": "core",
                "summary": "evening",
                "day": day,
                "lang": self.lang(),
                "blocks": blocks,
            })
            .to_string();
            if payload.len() <= MAX_PAYLOAD {
                return payload;
            }
            let largest = blocks
                .iter_mut()
                .filter(|b| b.get("text").is_some())
                .max_by_key(|b| b.to_string().len());
            let Some(Value::Object(block)) = largest else {
                return payload.chars().take(MAX_PAYLOAD / 4).collect();
            };
            block.remove("text");
            block.remove("ref");
            block.insert("unavailable".into(), json!("too long for the summary"));
        }
    }

    /// Publishes the summary of `day` to the inbox at `socket`, signed with the key of `root`,
    /// and answers its event id; none when no enabled plugin has a block. An id the inbox
    /// already holds (a retry after a lost answer) counts as published.
    fn publish_evening(
        &self,
        root: &Path,
        socket: &Path,
        day: &str,
    ) -> Result<Option<String>, String> {
        let blocks = self.evening_blocks(day);
        if blocks.is_empty() {
            return Ok(None);
        }
        let id = format!("{EVENT_PREFIX}{day}");
        publish_event(
            root,
            socket,
            Kind::EveningSummary,
            &id,
            &self.evening_payload(day, blocks),
        )?;
        Ok(Some(id))
    }
}
