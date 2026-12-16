//! The lone evening goal nudge (ADR-0143 section 8): with the core setting
//! `goal_nudges_lone_message` on, once per logical day, three hours before the quiet window
//! starts, one C1 `goal_nudge` event in the owner inbox when the owner wrote nothing since the
//! window ended, no nudge was used and none is paused, a gap passes the filters of section 3 and
//! the evening summary is not within 90 minutes. Signed and sent as the evening summary is.
//!
//! The decision is the pure [`lone`] over a [`Moment`], so it is tested with a fake clock.

use std::path::Path;

use paseka_contracts::generated::c1::Kind;
use paseka_contracts::generated::c12::GoalState;
use paseka_contracts::plugin_client::GoalOfferItem;
use serde_json::json;

use super::core_settings::LONE_MESSAGE;
use super::goals::{LAST_CALL_MINUTES, LAST_TURN, Moment, Nudging, gaps};
use super::{Host, lock};
use crate::plugins::registry::OfferLedger;

/// Minutes before the quiet window's start of the lone message's check.
pub const LONE_BEFORE_QUIET: i64 = 180;
/// Seconds on either side of the check within which an evening summary holds the message back.
pub const SUMMARY_NEAR: i64 = 90 * 60;
/// The prefix of the event's id, before the logical day.
pub const EVENT_PREFIX: &str = "core:goals:";
/// The `core_state` key of the last logical day the lone message was decided for.
const LAST_LONE: &str = "goal_nudges.last_lone_day";
/// Seconds before a failed publish is tried again.
const RETRY: i64 = 60;

/// Why no lone message is sent on a day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoneSkip {
    /// Goal nudges are off.
    Off,
    /// The owner paused the nudges for the day.
    Paused,
    /// The check came in the quiet window or after the last call (the host was down).
    Missed,
    /// The owner wrote since the quiet window ended.
    Spoke,
    /// No owner turn was ever recorded: the engine does not ask `goals_context`, so whether the
    /// owner wrote today is unknown.
    Unknown,
    /// A nudge was used that day.
    Nudged,
    /// The evening summary is within 90 minutes of the check.
    Summary,
    /// No item passes the filters.
    NoGaps,
}

impl LoneSkip {
    /// The reason as one word, for the audit line.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Paused => "paused",
            Self::Missed => "missed",
            Self::Spoke => "spoke",
            Self::Unknown => "unknown_turns",
            Self::Nudged => "nudged",
            Self::Summary => "summary",
            Self::NoGaps => "no_gaps",
        }
    }
}

/// The decision of ADR-0143 section 8 at `at`: the gaps of the lone message, or why there is
/// none. `last_turn` is the time of the owner's last turn (the last `goals_context`), `summary`
/// the time of the evening summary of the day when it is on.
///
/// # Errors
/// The reason of no message.
pub fn lone(
    n: &Nudging,
    at: &Moment,
    last_turn: Option<i64>,
    ledger: &OfferLedger,
    paused: bool,
    summary: Option<i64>,
    states: &[(String, GoalState)],
) -> Result<Vec<GoalOfferItem>, LoneSkip> {
    if !n.on {
        return Err(LoneSkip::Off);
    }
    if paused {
        return Err(LoneSkip::Paused);
    }
    let elapsed = n.elapsed(at.minute);
    if elapsed >= n.waking() - LAST_CALL_MINUTES {
        return Err(LoneSkip::Missed);
    }
    // The quiet window ended `elapsed` minutes ago, at the start of the current minute.
    let woke = at.now - at.now.rem_euclid(60) - elapsed * 60;
    match last_turn {
        None => return Err(LoneSkip::Unknown),
        Some(t) if t >= woke => return Err(LoneSkip::Spoke),
        Some(_) => {}
    }
    if ledger.used_today > 0 {
        return Err(LoneSkip::Nudged);
    }
    if summary.is_some_and(|s| (s - at.now).abs() < SUMMARY_NEAR) {
        return Err(LoneSkip::Summary);
    }
    let items = gaps(n, at, states);
    if items.is_empty() {
        return Err(LoneSkip::NoGaps);
    }
    Ok(items)
}

impl Host {
    /// Whether the owner turned the lone evening message on.
    pub fn lone_message_on(&self) -> bool {
        self.core_value(LONE_MESSAGE) == "true"
    }

    /// The Unix time of the lone message's check in the logical day of `now`: three hours
    /// before the quiet window starts.
    pub fn lone_at(&self, now: i64) -> i64 {
        let n = self.nudging();
        let minutes = (i64::from(n.quiet_start) - LONE_BEFORE_QUIET).rem_euclid(1_440);
        let begin = self.next_boundary(now) - 86_400;
        let start = i64::from(self.settings.day_start);
        begin + (minutes - start).rem_euclid(1_440) * 60
    }

    /// Decides and sends the lone evening goal nudge of the logical day of `now` when its check
    /// time has come and the day was not decided yet, and answers when to look again: none while
    /// the option is off or no inbox is configured. Each day's decision is one audit line; a
    /// failed publish is tried again a minute later.
    pub fn lone_message(&self, now: i64) -> Option<i64> {
        let (root, socket) = self.settings.inbox.clone()?;
        if !self.lone_message_on() {
            return None;
        }
        let at = self.lone_at(now);
        let day = self.day_of(now);
        let tomorrow = self.lone_at(self.next_boundary(now) + 60);
        let last = lock(&self.registry).state(LAST_LONE).ok().flatten();
        if last.as_deref().is_some_and(|l| l >= day.as_str()) {
            return Some(tomorrow);
        }
        if now < at {
            return Some(at);
        }
        let (last_turn, ledger) = {
            let registry = lock(&self.registry);
            let turn = registry
                .state(LAST_TURN)
                .ok()
                .flatten()
                .and_then(|t| t.parse().ok());
            (turn, registry.offer_ledger(&day).unwrap_or_default())
        };
        let decided = lone(
            &self.nudging(),
            &self.moment(now),
            last_turn,
            &ledger,
            self.paused(&day),
            self.summary_at(now),
            &self.nudgeable_states(&day),
        );
        let items = match decided {
            Ok(items) => items,
            Err(skip) => {
                self.audit(
                    "core",
                    &format!("goal nudge of {day}: none ({})", skip.as_str()),
                );
                self.lone_done(&day);
                return Some(tomorrow);
            }
        };
        match self.publish_lone(&root, &socket, &day, &items) {
            Ok(id) => {
                self.audit("core", &format!("goal nudge of {day} published as {id}"));
                // It counts toward N and M as a used nudge, so a reply before the last call
                // gets no second one.
                {
                    let registry = lock(&self.registry);
                    let counted = registry
                        .add_offer(&id, &day, now)
                        .and_then(|()| registry.report_offer(&id, true, now));
                    if let Err(e) = counted {
                        eprintln!("paseka-plugins: {e}");
                    }
                }
                self.lone_done(&day);
                Some(tomorrow)
            }
            Err(e) => {
                eprintln!("paseka-plugins: goal nudge of {day}: {e}");
                Some(now + RETRY)
            }
        }
    }

    fn lone_done(&self, day: &str) {
        if let Err(e) = lock(&self.registry).set_state(LAST_LONE, day) {
            eprintln!("paseka-plugins: {e}");
        }
    }

    /// The payload of the lone message of `day` with `items`.
    pub fn lone_payload(&self, day: &str, items: &[GoalOfferItem]) -> String {
        json!({
            "source": "core",
            "day": day,
            "lang": self.lang(),
            "items": items,
        })
        .to_string()
    }

    /// Publishes the lone message of `day` to the inbox at `socket`, signed with the key of
    /// `root`, and answers its event id. An id the inbox already holds (a retry after a lost
    /// answer) counts as published.
    fn publish_lone(
        &self,
        root: &Path,
        socket: &Path,
        day: &str,
        items: &[GoalOfferItem],
    ) -> Result<String, String> {
        let id = format!("{EVENT_PREFIX}{day}");
        crate::inbox::publish_event(
            root,
            socket,
            Kind::GoalNudge,
            &id,
            &self.lone_payload(day, items),
        )?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use paseka_contracts::generated::c12::{GoalItem, GoalItemState, GoalPeriod};

    use super::*;

    /// A fake clock: 2026-01-14 (a Wednesday) at local `hh:mm` in UTC.
    fn at(hh: u32, mm: u32) -> Moment {
        let day = 20_467_i64 * 86_400;
        Moment {
            now: day + i64::from(hh * 3_600 + mm * 60),
            minute: hh * 60 + mm,
            weekday: 2,
        }
    }

    fn protein(value: f64) -> Vec<(String, GoalState)> {
        vec![(
            "food".to_owned(),
            GoalState {
                day: "2026-01-14".to_owned(),
                items: vec![GoalItem {
                    id: "protein".to_owned(),
                    label: "protein".to_owned(),
                    period: GoalPeriod::Day,
                    unit: "g".to_owned(),
                    value,
                    min: Some(120.0),
                    max: None,
                    state: if value < 120.0 {
                        GoalItemState::Under
                    } else {
                        GoalItemState::Met
                    },
                    remaining: Some((120.0 - value).max(0.0)),
                    due: None,
                    pace: None,
                }],
            },
        )]
    }

    fn last_night(t: &Moment) -> i64 {
        t.now - 22 * 3_600 - 30 * 60
    }

    #[test]
    fn lone_nudge_goes_when_the_owner_was_silent_all_day_with_a_gap() {
        let n = Nudging::default();
        let t = at(22, 0);
        let items = lone(
            &n,
            &t,
            Some(last_night(&t)),
            &OfferLedger::default(),
            false,
            None,
            &protein(30.0),
        )
        .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!((items[0].value, items[0].remaining), (30.0, 90.0));
        assert_eq!(items[0].plugin, "food");
    }

    #[test]
    fn lone_nudge_needs_no_owner_turn_since_the_quiet_window_ended() {
        let n = Nudging::default();
        let t = at(22, 0);
        let quiet_end = t.now - 14 * 3_600;
        let with = |turn| {
            lone(
                &n,
                &t,
                turn,
                &OfferLedger::default(),
                false,
                None,
                &protein(30.0),
            )
        };
        // A turn at 08:00 or later today: the owner wrote, so no message.
        assert_eq!(with(Some(quiet_end)), Err(LoneSkip::Spoke));
        assert_eq!(with(Some(t.now - 60)), Err(LoneSkip::Spoke));
        // A turn inside the quiet window (07:59) or last night does not count.
        assert!(with(Some(quiet_end - 60)).is_ok());
        assert!(with(Some(last_night(&t))).is_ok());
        // No turn ever recorded: the engine does not ask, so nothing is known.
        assert_eq!(with(None), Err(LoneSkip::Unknown));
    }

    #[test]
    fn lone_nudge_is_not_sent_after_a_used_nudge_a_pause_or_with_nudges_off() {
        let n = Nudging::default();
        let t = at(22, 0);
        let used = OfferLedger {
            used_today: 1,
            last_used: Some(t.now - 6 * 3_600),
            ..OfferLedger::default()
        };
        let none = OfferLedger::default();
        let turn = Some(last_night(&t));
        assert_eq!(
            lone(&n, &t, turn, &used, false, None, &protein(30.0)),
            Err(LoneSkip::Nudged)
        );
        assert_eq!(
            lone(&n, &t, turn, &none, true, None, &protein(30.0)),
            Err(LoneSkip::Paused)
        );
        let off = Nudging {
            on: false,
            ..Nudging::default()
        };
        assert_eq!(
            lone(&off, &t, turn, &none, false, None, &protein(30.0)),
            Err(LoneSkip::Off)
        );
        // A skipped offer is not a used nudge.
        let skipped = OfferLedger {
            last_skipped: Some(t.now - 3_600),
            ..OfferLedger::default()
        };
        assert!(lone(&n, &t, turn, &skipped, false, None, &protein(30.0)).is_ok());
    }

    #[test]
    fn lone_nudge_gives_way_to_an_evening_summary_within_90_minutes() {
        let n = Nudging::default();
        let t = at(22, 0);
        let with = |summary| {
            lone(
                &n,
                &t,
                Some(last_night(&t)),
                &OfferLedger::default(),
                false,
                summary,
                &protein(30.0),
            )
        };
        // Due within the next 90 minutes, or sent less than 90 minutes ago: one message only.
        for minutes in [0, 60, 89, -30, -89] {
            assert_eq!(
                with(Some(t.now + minutes * 60)),
                Err(LoneSkip::Summary),
                "{minutes}"
            );
        }
        for minutes in [90, -90, -180] {
            assert!(with(Some(t.now + minutes * 60)).is_ok(), "{minutes}");
        }
    }

    #[test]
    fn lone_nudge_needs_a_gap_that_passes_the_filters() {
        let n = Nudging::default();
        let t = at(22, 0);
        let turn = Some(last_night(&t));
        let none = OfferLedger::default();
        // Met, or ahead of pace at 22:00 (f = 14/17, less the slack: 0.62 of 120 g = 75 g).
        assert_eq!(
            lone(&n, &t, turn, &none, false, None, &protein(120.0)),
            Err(LoneSkip::NoGaps)
        );
        assert_eq!(
            lone(&n, &t, turn, &none, false, None, &protein(80.0)),
            Err(LoneSkip::NoGaps)
        );
        assert_eq!(
            lone(&n, &t, turn, &none, false, None, &[]),
            Err(LoneSkip::NoGaps)
        );
        let excluded = Nudging {
            exclude: vec!["food".to_owned()],
            ..Nudging::default()
        };
        assert_eq!(
            lone(&excluded, &t, turn, &none, false, None, &protein(30.0)),
            Err(LoneSkip::NoGaps)
        );
    }

    #[test]
    fn lone_nudge_is_missed_in_the_quiet_window_and_after_the_last_call() {
        let n = Nudging::default();
        let none = OfferLedger::default();
        // The host was down at 22:00: up to the last call (23:00) it still goes.
        let late = at(22, 59);
        assert!(
            lone(
                &n,
                &late,
                Some(last_night(&late)),
                &none,
                false,
                None,
                &protein(30.0)
            )
            .is_ok()
        );
        for (hh, mm) in [(23, 0), (0, 30), (3, 0)] {
            let t = at(hh, mm);
            assert_eq!(
                lone(
                    &n,
                    &t,
                    Some(t.now - 86_400),
                    &none,
                    false,
                    None,
                    &protein(30.0)
                ),
                Err(LoneSkip::Missed),
                "{hh}:{mm}"
            );
        }
    }
}
