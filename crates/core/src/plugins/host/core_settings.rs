//! The core's own settings (ADR-0139, ADR-0143 section 4, ADR-0167 section 4.1), kept in the
//! registry's `core_state` as `setting.<key>`: the evening and the morning summary's time, the
//! quiet window, the goal nudges', the core goals' reminders and the data layer's primary source.
//! A stored empty text, or none, is the default; a stored empty [`MORNING_TIME`] is off.

use paseka_contracts::generated::c12::{Refusal, RefusalCode, SettingType};
use paseka_contracts::plugin_client::SettingEntry;

use super::{Host, lock, parse_hhmm, refusal};
use crate::plugins::manifest::text_in;

/// The Russian labels, one `key = text` line per setting and `key.options = a | b` for the labels
/// of its values. A setting without a line has its Russian only in the web's locale (`i18n.js`);
/// the host then answers the English.
const RU: &str = include_str!("core_settings.ru.txt");

/// The Russian label of the setting `key`, when [`RU`] has one.
fn russian(key: &str) -> Option<&'static str> {
    RU.lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(" = "))
}

/// The labels of the values of `s`, in Russian when `ru` and [`RU`] has one for each.
fn option_labels(s: &Spec, ru: bool) -> Vec<String> {
    russian(&format!("{}.options", s.key))
        .filter(|_| ru)
        .map(|line| line.split(" | ").map(str::to_owned).collect::<Vec<_>>())
        .filter(|labels| labels.len() == s.options.len())
        .unwrap_or_else(|| s.options_en.iter().map(|o| (*o).to_owned()).collect())
}

/// One core setting: its key, type, default, English label and the labels of its values.
struct Spec {
    key: &'static str,
    ty: SettingType,
    default: &'static str,
    en: &'static str,
    options: &'static [&'static str],
    options_en: &'static [&'static str],
    /// The bounds of an `int`, or of each day of a day list.
    bounds: Option<(i64, i64)>,
}

/// The quiet window's start, `HH:MM` in `engine.timezone`.
pub const QUIET_START: &str = "quiet_start";
/// The quiet window's end.
pub const QUIET_END: &str = "quiet_end";
/// Goal nudges at all.
pub const GOAL_NUDGES: &str = "goal_nudges";
/// `rarely`, `normally`, `often`: N, M and the slack.
pub const INTENSITY: &str = "goal_nudges_intensity";
/// N, at most so many used nudges a logical day; empty takes the intensity's.
pub const MAX_PER_DAY: &str = "goal_nudges_max_per_day";
/// M, at least so many hours between two used nudges; empty takes the intensity's.
pub const MIN_GAP_HOURS: &str = "goal_nudges_min_gap_hours";
/// Plugins whose goals are never nudged about, separated by commas.
pub const EXCLUDE: &str = "goal_nudges_exclude";
/// The lone evening message of ADR-0143 section 8.
pub const LONE_MESSAGE: &str = "goal_nudges_lone_message";
/// Reminders of the core's goals (ADR-0189) in the goal nudges' channel.
pub const AIM_REMINDERS: &str = "aim_reminders";
/// Days after a step the user owns was set or last moved of its first reminders, a day list.
pub const AIM_STEP_DAYS: &str = "aim_reminders_step_days";
/// Days between the step reminders after the last of [`AIM_STEP_DAYS`].
pub const AIM_STEP_EVERY: &str = "aim_reminders_step_every_days";
/// Days before a due day that remind, a day list; 0 is the due day itself.
pub const AIM_DUE_DAYS: &str = "aim_reminders_due_days";
/// Days without news after which a step of the agent or someone else reminds.
pub const AIM_SILENCE_DAYS: &str = "aim_reminders_silence_days";
/// Days before each ask whether a draft goal is still needed, from its creation or its last ask, a
/// day list; the last repeats.
pub const AIM_STILL_NEEDED: &str = "aim_reminders_still_needed_days";
/// The morning summary's time, `HH:MM` in `engine.timezone`: one goal message of the day's due
/// goal lines (ADR-0143, "Core goals in the channel"); a stored empty text turns it off.
pub const MORNING_TIME: &str = "morning_summary_time";
/// The data layer's primary source of the stored types, a connector's name; unset by default and
/// not in the core Settings list.
pub const PRIMARY_SOURCE: &str = "primary_source";

const SPECS: &[Spec] = &[
    Spec {
        key: super::evening::SUMMARY_TIME,
        ty: SettingType::Time,
        default: super::evening::DEFAULT_SUMMARY_TIME,
        en: "Evening summary at (off when empty)",
        options: &[],
        options_en: &[],
        bounds: None,
    },
    Spec {
        key: MORNING_TIME,
        ty: SettingType::Time,
        default: "09:00",
        en: "Morning summary of my goals at (off when empty)",
        options: &[],
        options_en: &[],
        bounds: None,
    },
    Spec {
        key: QUIET_START,
        ty: SettingType::Time,
        default: "01:00",
        en: "Quiet hours from",
        options: &[],
        options_en: &[],
        bounds: None,
    },
    Spec {
        key: QUIET_END,
        ty: SettingType::Time,
        default: "08:00",
        en: "Quiet hours until",
        options: &[],
        options_en: &[],
        bounds: None,
    },
    Spec {
        key: GOAL_NUDGES,
        ty: SettingType::Bool,
        default: "true",
        en: "Blend into replies what is still missing for my goals",
        options: &[],
        options_en: &[],
        bounds: None,
    },
    Spec {
        key: INTENSITY,
        ty: SettingType::Enum,
        default: "normally",
        en: "Goal nudges: how often",
        options: &["rarely", "normally", "often"],
        options_en: &["Rarely", "Normally", "Often"],
        bounds: None,
    },
    Spec {
        key: EXCLUDE,
        ty: SettingType::Set,
        default: "",
        en: "Goal nudges: never about",
        options: &[],
        options_en: &[],
        bounds: None,
    },
    Spec {
        key: LONE_MESSAGE,
        ty: SettingType::Bool,
        default: "false",
        en: "Write separately if I was silent all day",
        options: &[],
        options_en: &[],
        bounds: None,
    },
    Spec {
        key: MAX_PER_DAY,
        ty: SettingType::Int,
        default: "",
        en: "Goal nudges: at most so many a day (empty: by how often)",
        options: &[],
        options_en: &[],
        bounds: Some((1, 6)),
    },
    Spec {
        key: MIN_GAP_HOURS,
        ty: SettingType::Int,
        default: "",
        en: "Goal nudges: at most once in so many hours (empty: by how often)",
        options: &[],
        options_en: &[],
        bounds: Some((1, 12)),
    },
    Spec {
        key: AIM_REMINDERS,
        ty: SettingType::Bool,
        default: "true",
        en: "Remind me of my goals' next steps and due days",
        options: &[],
        options_en: &[],
        bounds: None,
    },
    Spec {
        key: AIM_STEP_DAYS,
        ty: SettingType::Text,
        default: "1,2,4",
        en: "Goal reminders: days after my step was set or moved",
        options: &[],
        options_en: &[],
        bounds: Some((1, 365)),
    },
    Spec {
        key: AIM_STEP_EVERY,
        ty: SettingType::Int,
        default: "7",
        en: "Goal reminders: then every so many days",
        options: &[],
        options_en: &[],
        bounds: Some((1, 365)),
    },
    Spec {
        key: AIM_DUE_DAYS,
        ty: SettingType::Text,
        default: "0,1",
        en: "Goal reminders: days before a due day (0: on the day)",
        options: &[],
        options_en: &[],
        bounds: Some((0, 30)),
    },
    Spec {
        key: AIM_SILENCE_DAYS,
        ty: SettingType::Int,
        default: "14",
        en: "Goal reminders: a step of someone else after so many silent days",
        options: &[],
        options_en: &[],
        bounds: Some((1, 365)),
    },
    Spec {
        key: AIM_STILL_NEEDED,
        ty: SettingType::Text,
        default: "3,7,14,30",
        en: "Goal reminders: ask if a draft is still needed after so many days (the last repeats)",
        options: &[],
        options_en: &[],
        bounds: Some((1, 365)),
    },
];

/// The keys the agent's `goal_nudges` tool may set: the quiet window, the goal nudges' and the
/// core goals' reminders.
pub const GOAL_KEYS: [&str; 14] = [
    QUIET_START,
    QUIET_END,
    GOAL_NUDGES,
    INTENSITY,
    MAX_PER_DAY,
    MIN_GAP_HOURS,
    EXCLUDE,
    LONE_MESSAGE,
    AIM_REMINDERS,
    AIM_STEP_DAYS,
    AIM_STEP_EVERY,
    AIM_DUE_DAYS,
    AIM_SILENCE_DAYS,
    AIM_STILL_NEEDED,
];

fn spec(key: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.key == key)
}

fn state_key(key: &str) -> String {
    format!("setting.{key}")
}

/// The values of a `set` text: trimmed, without empties and repeats, in their order.
pub fn set_values(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        if !out.iter().any(|o| o == part) {
            out.push(part.to_owned());
        }
    }
    out
}

/// The days of a day list (whole numbers separated by commas, each within `lo..=hi`), without
/// repeats, in ascending order; none when a part is not such a day.
pub fn day_list(text: &str, (lo, hi): (i64, i64)) -> Option<Vec<i64>> {
    let mut days = Vec::new();
    for part in set_values(text) {
        let day: i64 = part.parse().ok()?;
        if !(lo..=hi).contains(&day) {
            return None;
        }
        days.push(day);
    }
    days.sort_unstable();
    days.dedup();
    Some(days)
}

impl Host {
    /// The value of the core setting `key` in force: what the owner stored, or its default when
    /// the stored text is missing, or empty for any key but [`MORNING_TIME`]; empty for an
    /// unknown key.
    pub fn core_value(&self, key: &str) -> String {
        let default = spec(key).map_or("", |s| s.default);
        lock(&self.registry)
            .state(&state_key(key))
            .ok()
            .flatten()
            .filter(|v| !v.is_empty() || key == MORNING_TIME)
            .unwrap_or_else(|| default.to_owned())
    }

    /// The core setting [`PRIMARY_SOURCE`], none when unset.
    ///
    /// # Errors
    /// The registry failed.
    pub(super) fn primary_source(&self) -> Result<Option<String>, String> {
        Ok(lock(&self.registry)
            .state(&state_key(PRIMARY_SOURCE))?
            .filter(|v| !v.is_empty()))
    }

    /// The installed plugins with a `[goals]`, as `(name, title in lang)`.
    fn goal_plugins(&self, lang: &str) -> Vec<(String, String)> {
        self.packages()
            .into_iter()
            .filter(|p| p.manifest.goals.is_some())
            .map(|p| (p.name().to_owned(), text_in(&p.manifest.title, lang)))
            .collect()
    }

    /// The core's own settings in `lang`: the evening and the morning summary's time, the quiet
    /// window and the goal nudges' (ADR-0143 section 4).
    pub fn core_settings(&self, lang: &str) -> Vec<SettingEntry> {
        let ru = lang == "ru";
        let mut out = Vec::new();
        for s in SPECS {
            let (options, labels) = if s.key == EXCLUDE {
                let plugins = self.goal_plugins(lang);
                (
                    Some(plugins.iter().map(|(n, _)| n.clone()).collect()),
                    Some(plugins.into_iter().map(|(_, t)| t).collect()),
                )
            } else if s.options.is_empty() {
                (None, None)
            } else {
                (
                    Some(s.options.iter().map(|o| (*o).to_owned()).collect()),
                    Some(option_labels(s, ru)),
                )
            };
            out.push(SettingEntry {
                key: s.key.to_owned(),
                r#type: s.ty,
                value: self.core_value(s.key),
                default: s.default.to_owned(),
                label: russian(s.key).filter(|_| ru).unwrap_or(s.en).to_owned(),
                dated: false,
                valid_from: None,
                options,
                option_labels: labels,
                unit: None,
            });
        }
        out
    }

    /// The text `value` of the core setting `key` checked and normalised, as it is stored.
    ///
    /// # Errors
    /// `not_found` for another key, `invalid` for a value outside its type or bounds.
    pub fn check_core_setting(&self, key: &str, value: &str) -> Result<String, Refusal> {
        let Some(s) = spec(key) else {
            return Err(refusal(
                RefusalCode::NotFound,
                format!("the core has no setting {key}"),
            ));
        };
        let value = value.trim();
        if value.is_empty() {
            return Ok(String::new());
        }
        let bad = |why: String| Err(refusal(RefusalCode::Invalid, why));
        match s.ty {
            SettingType::Time => {
                if parse_hhmm(value).is_none() {
                    return bad(format!("{key} must be HH:MM or empty"));
                }
                let other = match key {
                    QUIET_START => Some(QUIET_END),
                    QUIET_END => Some(QUIET_START),
                    _ => None,
                };
                if let Some(other) = other
                    && self.core_value(other) == value
                {
                    return bad("quiet_start and quiet_end must differ".to_owned());
                }
                Ok(value.to_owned())
            }
            SettingType::Bool if value == "true" || value == "false" => Ok(value.to_owned()),
            SettingType::Bool => bad(format!("{key} must be true or false")),
            SettingType::Enum if s.options.contains(&value) => Ok(value.to_owned()),
            SettingType::Enum => bad(format!("{key} must be one of {}", s.options.join(", "))),
            SettingType::Int => {
                let (lo, hi) = s.bounds.unwrap_or((i64::MIN, i64::MAX));
                match value.parse::<i64>() {
                    Ok(n) if (lo..=hi).contains(&n) => Ok(n.to_string()),
                    _ => bad(format!(
                        "{key} must be a whole number from {lo} to {hi} or empty"
                    )),
                }
            }
            SettingType::Set => {
                let known: Vec<String> = self
                    .goal_plugins("en")
                    .into_iter()
                    .map(|(n, _)| n)
                    .collect();
                let values = set_values(value);
                if let Some(unknown) = values.iter().find(|v| !known.contains(v)) {
                    return bad(format!("{unknown} is not an installed plugin with goals"));
                }
                Ok(values.join(","))
            }
            // The core's text settings are day lists.
            SettingType::Text => {
                let Some((lo, hi)) = s.bounds else {
                    return bad(format!("{key} has no such value"));
                };
                match day_list(value, (lo, hi)) {
                    Some(days) if !days.is_empty() => Ok(days
                        .iter()
                        .map(i64::to_string)
                        .collect::<Vec<_>>()
                        .join(",")),
                    _ => bad(format!(
                        "{key} must be whole days from {lo} to {hi} separated by commas, or empty"
                    )),
                }
            }
            SettingType::Decimal | SettingType::Range | SettingType::TextLong => {
                bad(format!("{key} has no such value"))
            }
        }
    }

    /// Sets the core setting `key` to `value` and answers it; the daemon's loop wakes to the
    /// new time.
    ///
    /// # Errors
    /// As [`Host::check_core_setting`], or `internal` when the registry fails.
    pub fn set_core_setting(
        &self,
        key: &str,
        value: &str,
        lang: &str,
    ) -> Result<SettingEntry, Refusal> {
        let value = self.check_core_setting(key, value)?;
        lock(&self.registry)
            .set_state(&state_key(key), &value)
            .map_err(|e| refusal(RefusalCode::Internal, e))?;
        self.audit("core", &format!("setting {key} = {value:?}"));
        self.notify();
        self.core_settings(lang)
            .into_iter()
            .find(|s| s.key == key)
            .ok_or_else(|| refusal(RefusalCode::Internal, "the setting vanished"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_russian_line_labels_a_setting_or_each_of_its_values() {
        for line in RU.lines() {
            let (key, text) = line.split_once(" = ").unwrap_or((line, ""));
            assert!(!text.is_empty(), "{line}");
            let setting = key.strip_suffix(".options").unwrap_or(key);
            let found = SPECS.iter().find(|s| s.key == setting);
            assert!(found.is_some(), "{line}");
            if let Some(s) = found.filter(|_| setting != key) {
                assert_eq!(text.split(" | ").count(), s.options.len(), "{line}");
                assert_ne!(option_labels(s, true), option_labels(s, false), "{line}");
            }
        }
    }
}
