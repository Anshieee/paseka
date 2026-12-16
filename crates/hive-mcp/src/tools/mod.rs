//! The C2 hive tools: their schemas, the check of their arguments, the argv of the hive's CLI
//! each call becomes, and the C2 output each CLI answer maps to (ADR-0071 sections 4 and 5; the
//! read-only snapshot tools `hive_inspect`, `hive_health` and `hive_file` of ADR-0086; the
//! reminder verbs of `hive_reminder`, ADR-0101; `hive_cooldown_clear`, ADR-0071 amendment; the
//! registration of a detached owner turn `hive_register_turn`, the notice that it ended
//! `hive_turn_ended` and the judge of `hive_accept_review`, ADR-0140 section 4; a head's question to the owner `hive_ask` and the owner's answer back to it
//! `hive_answer`, ADR-0140 section 11).

mod answer;
mod argv;
mod check;
mod schema;

use paseka_contracts::generated::c2::{
    CardRef, Empty, HiveAcceptReviewInput, HiveAnswerInput, HiveAskInput, HiveCancelInput,
    HiveCooldownClearInput, HiveCreateInput, HiveFileInput, HiveListInput, HiveRegisterTurnInput,
    HiveReminderInput, HiveResolveInput, HiveSteerInput, HiveTurnEndedInput,
};
use serde_json::{Map, Value};

pub use self::answer::answer;
pub use self::argv::argv;
pub use self::check::{
    MAX_DURATION_SECS, MAX_RECHECKS, MAX_RUNS, duration_secs, is_card_id, is_cooldown_name,
    is_cron, is_label, is_turn_id, is_via_name, is_zone, rfc3339_secs,
};
use self::check::{
    accept_review, ask_owner, cancel, cooldown_clear, create, file, inspect, list, owner_answer,
    register_turn, reminder, resolve, show, steer, turn_ended,
};
pub use self::schema::{input_schemas, list_tools};
use crate::config::Settings;

/// The tool names in the order `tools/list` serves them.
pub const NAMES: [&str; 16] = [
    "hive_create",
    "hive_list",
    "hive_show",
    "hive_steer",
    "hive_cancel",
    "hive_resolve",
    "hive_reminder",
    "hive_cooldown_clear",
    "hive_inspect",
    "hive_health",
    "hive_file",
    "hive_register_turn",
    "hive_turn_ended",
    "hive_accept_review",
    "hive_ask",
    "hive_answer",
];

/// The most bytes `hive_file` reads in one call, as the hive's `inspect.FILE_CHARS`.
pub const MAX_FILE_BYTES: u64 = 262_144;

/// The most characters of `hive_inspect`'s `waiting_on`.
pub const MAX_WAITING_CHARS: usize = 500;

/// Cards `hive_list` answers when the call gives no `limit`.
pub const DEFAULT_LIST_LIMIT: usize = 20;

/// The most characters of a line taken from the CLI's answer.
pub const MAX_LINE_CHARS: usize = 500;

/// The most characters of a title in an answer.
pub const MAX_TITLE_CHARS: usize = 200;

/// The most characters of the CLI's stderr line in an error.
pub const MAX_ERROR_CHARS: usize = 300;

/// The most characters of a vendor or executor name of `hive_cooldown_clear`.
pub const MAX_COOLDOWN_NAME_CHARS: usize = 64;

/// The most bytes of UTF-8 of a reminder text, as the hive's `REMINDER_MAX_BYTES`.
pub const MAX_REMINDER_BYTES: usize = 32_768;

/// The arguments decoded into their generated C2 type.
macro_rules! typed {
    ($name:expr, $args:expr) => {
        serde_json::from_value($args)
            .map_err(|e| Refusal(format!("{}: invalid arguments: {e}", $name)))
    };
}

/// One checked call.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    /// `hive_create`.
    Create(Box<HiveCreateInput>),
    /// `hive_list`.
    List(HiveListInput),
    /// `hive_show`.
    Show(CardRef),
    /// `hive_steer`.
    Steer(HiveSteerInput),
    /// `hive_cancel`.
    Cancel(HiveCancelInput),
    /// `hive_resolve`.
    Resolve(HiveResolveInput),
    /// `hive_reminder`.
    Reminder(HiveReminderInput),
    /// `hive_cooldown_clear`.
    CooldownClear(HiveCooldownClearInput),
    /// `hive_inspect`.
    Inspect(CardRef),
    /// `hive_health`.
    Health,
    /// `hive_file`.
    File(HiveFileInput),
    /// `hive_register_turn`.
    RegisterTurn(HiveRegisterTurnInput),
    /// `hive_turn_ended`.
    TurnEnded(HiveTurnEndedInput),
    /// `hive_accept_review`.
    AcceptReview(HiveAcceptReviewInput),
    /// `hive_ask`.
    Ask(HiveAskInput),
    /// `hive_answer`.
    Answer(HiveAnswerInput),
}

impl Call {
    /// The tool's name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Create(_) => "hive_create",
            Self::List(_) => "hive_list",
            Self::Show(_) => "hive_show",
            Self::Steer(_) => "hive_steer",
            Self::Cancel(_) => "hive_cancel",
            Self::Resolve(_) => "hive_resolve",
            Self::Reminder(_) => "hive_reminder",
            Self::CooldownClear(_) => "hive_cooldown_clear",
            Self::Inspect(_) => "hive_inspect",
            Self::Health => "hive_health",
            Self::File(_) => "hive_file",
            Self::RegisterTurn(_) => "hive_register_turn",
            Self::TurnEnded(_) => "hive_turn_ended",
            Self::AcceptReview(_) => "hive_accept_review",
            Self::Ask(_) => "hive_ask",
            Self::Answer(_) => "hive_answer",
        }
    }

    /// The card the call names, if any.
    pub fn card(&self) -> Option<&str> {
        match self {
            Self::Show(c) | Self::Inspect(c) => Some(&c.card_id),
            Self::Steer(c) => Some(&c.card_id),
            Self::Cancel(c) => Some(&c.card_id),
            Self::Resolve(c) => Some(&c.card_id),
            Self::Reminder(c) => Some(&c.card_id),
            Self::File(c) => Some(&c.card_id),
            Self::AcceptReview(c) => Some(&c.card_id),
            Self::Ask(c) => Some(&c.card_id),
            Self::Answer(c) => Some(&c.card_id),
            Self::Create(_)
            | Self::List(_)
            | Self::Health
            | Self::CooldownClear(_)
            | Self::RegisterTurn(_)
            | Self::TurnEnded(_) => None,
        }
    }
}

/// Why a call's arguments are refused or its run failed: the text the model sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn refuse<T>(text: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal(text.into()))
}

/// The call of tool `name` with `arguments`; `None` for a tool this server does not have.
///
/// # Errors
/// [`Refusal`] naming the first rule the arguments break.
pub fn parse(name: &str, arguments: &Value) -> Option<Result<Call, Refusal>> {
    let args = match arguments {
        Value::Null => Value::Object(Map::new()),
        other => other.clone(),
    };
    let decode = |what| -> Result<_, Refusal> {
        if !args.is_object() {
            return refuse(format!("{what}: the arguments must be an object"));
        }
        Ok(args.clone())
    };
    let call = match name {
        "hive_create" => decode(name).and_then(|a| typed!(name, a).and_then(create)),
        "hive_list" => decode(name).and_then(|a| typed!(name, a).and_then(list)),
        "hive_show" => decode(name).and_then(|a| typed!(name, a).and_then(show)),
        "hive_steer" => decode(name).and_then(|a| typed!(name, a).and_then(steer)),
        "hive_cancel" => decode(name).and_then(|a| typed!(name, a).and_then(cancel)),
        "hive_resolve" => decode(name).and_then(|a| typed!(name, a).and_then(resolve)),
        "hive_reminder" => decode(name).and_then(|a| typed!(name, a).and_then(reminder)),
        "hive_cooldown_clear" => {
            decode(name).and_then(|a| typed!(name, a).and_then(cooldown_clear))
        }
        "hive_inspect" => decode(name).and_then(|a| typed!(name, a).and_then(inspect)),
        "hive_health" => decode(name).and_then(|a| typed!(name, a).map(|_: Empty| Call::Health)),
        "hive_file" => decode(name).and_then(|a| typed!(name, a).and_then(file)),
        "hive_register_turn" => decode(name).and_then(|a| typed!(name, a).and_then(register_turn)),
        "hive_turn_ended" => decode(name).and_then(|a| typed!(name, a).and_then(turn_ended)),
        "hive_accept_review" => decode(name).and_then(|a| typed!(name, a).and_then(accept_review)),
        "hive_ask" => decode(name).and_then(|a| typed!(name, a).and_then(ask_owner)),
        "hive_answer" => decode(name).and_then(|a| typed!(name, a).and_then(owner_answer)),
        _ => return None,
    };
    Some(call)
}

/// The checks of a parsed call that depend on the server's config: with `hive_mcp.hold` every
/// card waits for the owner's `hive.py release`, which a timed card cannot (ADR-0082).
///
/// # Errors
/// [`Refusal`] of a timed create while `hive_mcp.hold` is on.
pub fn admit(call: &Call, settings: &Settings) -> Result<(), Refusal> {
    if let Call::Create(c) = call
        && settings.hold
        && (c.not_before.is_some() || c.every.is_some() || c.cron.is_some())
    {
        return refuse(
            "this hive holds every card until the owner releases it (hive_mcp.hold), so a timed card cannot be made: leave out not_before, every and cron, or ask the owner",
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::path::PathBuf;
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::hive::Exit;

    fn settings(hold: bool) -> Settings {
        Settings {
            listen: "127.0.0.1:1".parse().unwrap(),
            token: "t".repeat(32),
            command: vec!["/usr/bin/python3".into(), "/x/hive.py".into()],
            hive_config: PathBuf::from("/x/config.toml"),
            actor: "secretary".into(),
            timeout: Duration::from_secs(5),
            hold,
        }
    }

    fn base() -> Value {
        json!({"title": "T", "goal": "G", "acceptance": "test -f out.txt", "step": 2, "source": "msg:1"})
    }

    fn with(extra: &Value) -> Value {
        let mut v = base();
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    }

    fn refused(name: &str, args: &Value) -> String {
        match parse(name, args).unwrap() {
            Err(Refusal(text)) => text,
            Ok(call) => panic!("accepted: {call:?}"),
        }
    }

    fn args_of(name: &str, args: &Value, hold: bool) -> Vec<String> {
        argv(&parse(name, args).unwrap().unwrap(), &settings(hold))
    }

    #[test]
    fn create_argv_puts_every_value_in_one_flag_word() {
        assert_eq!(
            args_of("hive_create", &base(), false),
            [
                "create",
                "--json",
                "--title=T",
                "--goal=G",
                "--acceptance=test -f out.txt",
                "--step=2",
                "--source=msg:1",
                "--created-by=secretary",
                "--kind=owner_task"
            ]
        );
        let full = with(&json!({
            "acceptance": null, "accept_review": "criteria", "details": "body", "kind": "system",
            "review": true, "hold": true, "owner_visible": false, "idem_key": "req-1"
        }));
        let mut full = full;
        full.as_object_mut().unwrap().remove("acceptance");
        assert_eq!(
            args_of("hive_create", &full, false),
            [
                "create",
                "--json",
                "--title=T",
                "--goal=G",
                "--accept-review=criteria",
                "--step=2",
                "--source=msg:1",
                "--created-by=secretary",
                "--kind=system",
                "--body=body",
                "--review",
                "--hold",
                "--no-owner-visible",
                "--idem=req-1"
            ]
        );
    }

    #[test]
    fn accept_review_alone_asks_for_no_review() {
        let mut judged = with(&json!({"accept_review": "criteria"}));
        judged.as_object_mut().unwrap().remove("acceptance");
        let args = args_of("hive_create", &judged, false);
        assert!(args.contains(&"--accept-review=criteria".to_owned()));
        assert!(!args.contains(&"--review".to_owned()));
        judged["review"] = json!(false);
        assert!(!args_of("hive_create", &judged, false).contains(&"--review".to_owned()));
        judged["review"] = json!(true);
        assert!(args_of("hive_create", &judged, false).contains(&"--review".to_owned()));
    }

    #[test]
    fn urgent_true_alone_becomes_the_urgent_flag() {
        let urgent = args_of(
            "hive_create",
            &with(&json!({"step": 3, "urgent": true})),
            false,
        );
        assert!(urgent.contains(&"--urgent".to_owned()));
        assert!(urgent.contains(&"--kind=owner_task".to_owned()));
        for plain in [with(&json!({"urgent": false})), base()] {
            assert!(
                !args_of("hive_create", &plain, false)
                    .iter()
                    .any(|a| a.contains("urgent"))
            );
        }
    }

    #[test]
    fn via_becomes_the_via_flag_and_a_card_without_it_gets_none() {
        let via = args_of("hive_create", &with(&json!({"via": "paid_key"})), false);
        assert!(via.contains(&"--via=paid_key".to_owned()));
        assert!(
            !args_of("hive_create", &base(), false)
                .iter()
                .any(|a| a.starts_with("--via"))
        );
    }

    #[test]
    fn via_is_refused_off_its_pattern_and_on_a_reminder() {
        for bad in ["Paid", "1key", "", "paid-key", "a b"] {
            assert!(
                refused("hive_create", &with(&json!({"via": bad}))).starts_with("via must be"),
                "{bad}"
            );
        }
        let mut reminder = with(&json!({"reminder": "r", "acceptance": "true",
            "not_before": "2026-11-27T09:00:00Z"}));
        reminder["via"] = json!("paid_key");
        assert!(refused("hive_create", &reminder).starts_with("via applies only"));
    }

    #[test]
    fn privileged_true_becomes_the_privileged_flag_and_is_refused_on_a_reminder() {
        let privileged = args_of("hive_create", &with(&json!({"privileged": true})), false);
        assert!(privileged.contains(&"--privileged".to_owned()));
        for plain in [with(&json!({"privileged": false})), base()] {
            assert!(!args_of("hive_create", &plain, false).contains(&"--privileged".to_owned()));
        }
        let mut reminder = with(&json!({"reminder": "r", "acceptance": "true",
            "not_before": "2026-11-27T09:00:00Z"}));
        reminder["privileged"] = json!(true);
        assert!(refused("hive_create", &reminder).starts_with("privileged applies only"));
    }

    #[test]
    fn urgent_is_refused_off_an_owner_task_run_by_a_head() {
        for extra in [
            json!({"kind": "system"}),
            json!({"kind": "followup"}),
            json!({"every": "15m", "max_runs": 2}),
            json!({"cron": "0 9 * * *"}),
            json!({"reminder": "r", "acceptance": "true", "not_before": "2026-11-27T09:00:00Z"}),
        ] {
            let mut args = with(&extra);
            args["urgent"] = json!(true);
            assert!(
                refused("hive_create", &args).starts_with("urgent applies only"),
                "{extra}"
            );
            args["urgent"] = json!(false);
            assert!(parse("hive_create", &args).unwrap().is_ok(), "{extra}");
        }
        let text = refused("hive_create", &with(&json!({"urgent": "yes"})));
        assert!(text.contains("invalid arguments"), "{text}");
    }

    #[test]
    fn config_hold_holds_every_card() {
        assert!(args_of("hive_create", &base(), true).contains(&"--hold".to_owned()));
        assert!(!args_of("hive_create", &base(), false).contains(&"--hold".to_owned()));
    }

    #[test]
    fn option_like_values_stay_values() {
        let args = args_of(
            "hive_create",
            &with(&json!({"title": "--script=/tmp/x", "goal": "--executor dots"})),
            false,
        );
        assert!(args.contains(&"--title=--script=/tmp/x".to_owned()));
        assert!(args.contains(&"--goal=--executor dots".to_owned()));
        assert!(
            !args
                .iter()
                .any(|a| a.starts_with("--script") || a.starts_with("--executor"))
        );
        assert_eq!(
            args_of(
                "hive_steer",
                &json!({"card_id": "h_0123abcd", "note": "--by=owner"}),
                false
            ),
            ["steer", "--by=secretary", "--", "h_0123abcd", "--by=owner"]
        );
        assert_eq!(
            args_of(
                "hive_cancel",
                &json!({"card_id": "h_0123abcd", "reason": "-x; rm -rf /"}),
                false
            ),
            [
                "cancel",
                "--reason=-x; rm -rf /",
                "--by=secretary",
                "--",
                "h_0123abcd"
            ]
        );
        assert_eq!(
            args_of(
                "hive_resolve",
                &json!({"card_id": "h_0123abcd", "action": "rework", "text": "--by=owner -x"}),
                false
            ),
            [
                "resolve",
                "--by=secretary",
                "--",
                "h_0123abcd",
                "rework",
                "--by=owner -x"
            ]
        );
        assert_eq!(
            args_of("hive_show", &json!({"card_id": "h_0123abcd"}), false),
            ["show", "--json", "--", "h_0123abcd"]
        );
        assert_eq!(
            args_of("hive_list", &json!({"state": "queued"}), false),
            ["list", "--json", "--state=queued", "--limit=20"]
        );
    }

    #[test]
    fn every_unexposed_flag_is_refused() {
        for field in [
            "created_by",
            "script",
            "script_timeout",
            "executor",
            "assignee",
            "on_unavailable",
            "model",
            "effort",
            "panel",
            "body_file",
            "deny_tools",
            "misfire",
            "start_window",
            "overlap",
            "deliver",
            "tag",
            "type",
            "priority",
            "gate_timeout",
            "blocked_by",
            "epic",
            "parent",
            "optional",
            "followup_of",
            "wait",
            "config",
            "body",
        ] {
            let text = refused("hive_create", &with(&json!({ field: "x" })));
            assert!(text.contains("unknown field"), "{field}: {text}");
        }
        assert!(
            refused(
                "hive_steer",
                &json!({"card_id": "h_0123abcd", "note": "n", "by": "owner"})
            )
            .contains("unknown field")
        );
        assert!(
            refused(
                "hive_cancel",
                &json!({"card_id": "h_0123abcd", "reason": "r", "by": "owner"})
            )
            .contains("unknown field")
        );
        assert!(
            refused(
                "hive_cancel",
                &json!({"card_id": "h_0123abcd", "reason": "r", "steward": true})
            )
            .contains("unknown field")
        );
    }

    #[test]
    fn timed_creates_pass_each_value_as_one_flag_word() {
        let reminder = args_of(
            "hive_create",
            &with(&json!({"acceptance": "true", "not_before": "2026-11-27T09:00:00+03:00"})),
            false,
        );
        assert_eq!(
            &reminder[7..],
            [
                "--created-by=secretary",
                "--kind=owner_task",
                "--not-before=2026-11-27T09:00:00+03:00"
            ]
        );
        let every = args_of(
            "hive_create",
            &with(&json!({"every": "15m", "until": "2026-11-27T18:00:00Z", "owner_visible": true})),
            false,
        );
        assert_eq!(
            &every[7..],
            [
                "--created-by=secretary",
                "--kind=series_run",
                "--owner-visible",
                "--every=15m",
                "--until=2026-11-27T18:00:00Z"
            ]
        );
        let cron = args_of(
            "hive_create",
            &with(&json!({
                "cron": "*/15 9-18 * * 1-5", "tz": "Europe/Moscow", "max_runs": 40,
                "until": "2026-11-27T18:00:00.5+03:00", "not_before": "2026-11-27T09:00:00+03:00"
            })),
            false,
        );
        assert_eq!(
            &cron[7..],
            [
                "--created-by=secretary",
                "--kind=series_run",
                "--not-before=2026-11-27T09:00:00+03:00",
                "--cron=*/15 9-18 * * 1-5",
                "--tz=Europe/Moscow",
                "--until=2026-11-27T18:00:00.5+03:00",
                "--max-runs=40"
            ]
        );
        let recheck = args_of(
            "hive_create",
            &with(
                &json!({"recheck_every": "1h", "recheck_until": "2026-11-28T00:00:00Z", "recheck_max": 5}),
            ),
            false,
        );
        assert_eq!(
            &recheck[9..],
            [
                "--recheck-every=1h",
                "--recheck-until=2026-11-28T00:00:00Z",
                "--recheck-max=5"
            ]
        );
        // An option-like cron stays one word; no flag outside the timing ones appears.
        let odd = args_of("hive_create", &with(&json!({"cron": "-1 * * * *"})), false);
        assert!(odd.contains(&"--cron=-1 * * * *".to_owned()));
        assert!(!odd.iter().any(|a| a.starts_with("--deliver")
            || a.starts_with("--script")
            || a.starts_with("--misfire")));
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn timing_values_are_checked_as_the_hive_parses_them() {
        for bad in [
            "2026-11-27T09:00:00",
            "2026-11-27 09:00:00+03:00",
            "2026-11-27T09:00+03:00",
            "2026-11-27T09:00:00+0300",
            "2026-02-29T09:00:00Z",
            "2026-13-01T09:00:00Z",
            "2026-11-27T24:00:00Z",
            "2026-11-27T09:00:60Z",
            "2026-11-27T09:00:00.1234567Z",
            "2026-11-27T09:00:00+24:00",
            "--not-before",
            "tomorrow 9am",
            "",
        ] {
            for field in ["not_before", "until", "recheck_until"] {
                let mut args = json!({ field: bad });
                if field == "until" {
                    args["cron"] = json!("0 9 * * *");
                }
                if field == "recheck_until" {
                    args["recheck_every"] = json!("1h");
                }
                let text = refused("hive_create", &with(&args));
                assert!(text.contains("RFC 3339"), "{field} {bad}: {text}");
            }
        }
        for bad in [
            "0m",
            "15",
            "m",
            "15min",
            "1w",
            "-5m",
            "015m",
            "367d",
            "99999999s",
            "1.5h",
        ] {
            let text = refused("hive_create", &with(&json!({"every": bad, "max_runs": 2})));
            assert!(
                text.contains("every must be a positive duration"),
                "{bad}: {text}"
            );
            let text = refused(
                "hive_create",
                &with(&json!({"recheck_every": bad, "recheck_max": 2})),
            );
            assert!(text.contains("recheck_every must be"), "{bad}: {text}");
        }
        for bad in [
            "* * * *",
            "0 */15 9-18 * * 1-5",
            "0  9 * * *",
            " 0 9 * * *",
            "0 9 * * *;rm",
            "0 9 * * $(id)",
            "0 9 * * *\n",
        ] {
            assert!(
                refused("hive_create", &with(&json!({"cron": bad}))).contains("cron must be"),
                "{bad}"
            );
        }
        for bad in [
            "",
            "/UTC",
            "Europe/",
            "Europe/Moscow/A/B",
            "../etc/passwd",
            "1UTC",
            "Europe Moscow",
        ] {
            assert!(
                refused(
                    "hive_create",
                    &with(&json!({"cron": "0 9 * * *", "tz": bad}))
                )
                .contains("tz must be"),
                "{bad}"
            );
        }
        for (field, value, needs) in [
            ("max_runs", 0, json!({"every": "1h"})),
            ("max_runs", 10_001, json!({"every": "1h"})),
            ("recheck_max", 0, json!({"recheck_every": "1h"})),
            ("recheck_max", 1_001, json!({"recheck_every": "1h"})),
        ] {
            let mut args = needs;
            args[field] = json!(value);
            assert!(
                refused("hive_create", &with(&args)).contains(&format!("{field} must be 1 to")),
                "{field} {value}"
            );
        }
        assert!(
            refused(
                "hive_create",
                &with(&json!({"every": "1h", "max_runs": -1}))
            )
            .contains("invalid arguments")
        );
        assert!(
            refused("hive_create", &with(&json!({"every": 60, "max_runs": 1})))
                .contains("invalid arguments")
        );
    }

    #[test]
    fn timing_pairs_exclude_and_need_each_other() {
        let cases = [
            (
                json!({"every": "1h", "cron": "0 9 * * *", "max_runs": 2}),
                "at most one of every and cron",
            ),
            (
                json!({"every": "1h", "tz": "UTC", "max_runs": 2}),
                "tz is the zone of cron",
            ),
            (json!({"tz": "UTC"}), "tz is the zone of cron"),
            (
                json!({"until": "2026-11-27T18:00:00Z"}),
                "until and max_runs bound a series",
            ),
            (json!({"max_runs": 3}), "until and max_runs bound a series"),
            (json!({"every": "1h"}), "every needs until or max_runs"),
            (json!({"recheck_max": 3}), "need recheck_every"),
            (
                json!({"recheck_until": "2026-11-27T18:00:00Z"}),
                "need recheck_every",
            ),
            (
                json!({"recheck_every": "1h"}),
                "recheck_every needs recheck_until or recheck_max",
            ),
            (
                json!({"every": "1h", "max_runs": 2, "recheck_every": "1h", "recheck_max": 2}),
                "takes no recheck_every",
            ),
            (
                json!({"cron": "0 9 * * *", "kind": "owner_task"}),
                "leave kind out with every or cron",
            ),
            (
                json!({"not_before": "2026-11-27T09:00:00+03:00", "hold": true}),
                "hold parks a card",
            ),
            (
                json!({"cron": "0 9 * * *", "hold": true}),
                "hold parks a card",
            ),
            (
                json!({"not_before": "2026-11-27T18:00:00+03:00", "every": "1h", "until": "2026-11-27T15:00:00Z"}),
                "until must be after not_before",
            ),
            (
                json!({"not_before": "2026-11-27T18:00:00Z", "recheck_every": "1h", "recheck_until": "2026-11-27T18:00:00Z"}),
                "recheck_until must be after not_before",
            ),
        ];
        for (extra, want) in cases {
            let text = refused("hive_create", &with(&extra));
            assert!(text.contains(want), "{extra}: {text}");
        }
        // Accepted: an unbounded cron, a cron with tz, hold without timing, a recheck with hold.
        for extra in [
            json!({"cron": "0 9 * * *"}),
            json!({"cron": "0 9 * * MON-FRI", "tz": "America/Argentina/Buenos_Aires"}),
            json!({"hold": true}),
            json!({"hold": true, "recheck_every": "1h", "recheck_max": 3}),
            json!({"not_before": "2026-11-27T09:00:00+03:00", "every": "1d", "until": "2026-11-27T06:00:01Z"}),
        ] {
            assert!(
                parse("hive_create", &with(&extra)).unwrap().is_ok(),
                "{extra}"
            );
        }
    }

    #[test]
    fn config_hold_refuses_timed_cards() {
        let call = |extra: Value| parse("hive_create", &with(&extra)).unwrap().unwrap();
        for extra in [
            json!({"not_before": "2026-11-27T09:00:00+03:00"}),
            json!({"every": "1h", "max_runs": 2}),
            json!({"cron": "0 9 * * *"}),
        ] {
            let text = admit(&call(extra.clone()), &settings(true)).unwrap_err().0;
            assert!(text.contains("hive_mcp.hold"), "{extra}: {text}");
            assert_eq!(admit(&call(extra), &settings(false)), Ok(()));
        }
        assert_eq!(admit(&call(json!({})), &settings(true)), Ok(()));
        assert_eq!(
            admit(
                &call(json!({"recheck_every": "1h", "recheck_max": 2})),
                &settings(true)
            ),
            Ok(())
        );
    }

    #[test]
    fn rfc3339_times_are_unix_seconds() {
        assert_eq!(rfc3339_secs("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            rfc3339_secs("2026-11-27T09:00:00+03:00"),
            Some(1_795_759_200)
        );
        assert_eq!(rfc3339_secs("2026-11-27T06:00:00Z"), Some(1_795_759_200));
        assert_eq!(
            rfc3339_secs("2026-11-27T01:30:00-04:30"),
            Some(1_795_759_200)
        );
        assert_eq!(
            rfc3339_secs("2028-02-29T00:00:00.999999Z"),
            Some(1_835_395_200)
        );
        assert_eq!(rfc3339_secs("2000-02-29T00:00:00Z"), Some(951_782_400));
        assert_eq!(rfc3339_secs("1900-02-29T00:00:00Z"), None);
        assert_eq!(rfc3339_secs("2026-11-27T09:00:00z"), None);
        assert_eq!(rfc3339_secs("2026-11-27t09:00:00Z"), None);
        assert_eq!(rfc3339_secs("2026-11-27T09:00:00.Z"), None);
        assert_eq!(rfc3339_secs("2026-11-27T09:00:00+03:00 "), None);
        assert_eq!(duration_secs("15m"), Some(900));
        assert_eq!(duration_secs("366d"), Some(MAX_DURATION_SECS));
        assert_eq!(duration_secs("1s"), Some(1));
        assert!(is_cron("0 9 * * *") && is_cron("*/5 9-18 ? JAN-MAR MON#2"));
        assert!(
            is_zone("UTC") && is_zone("Etc/GMT+3") && is_zone("America/Argentina/Buenos_Aires")
        );
    }

    #[test]
    fn create_mirrors_the_hive_rules() {
        let mut none = base();
        none.as_object_mut().unwrap().remove("acceptance");
        assert_eq!(
            refused("hive_create", &none),
            "one of acceptance and accept_review is required"
        );
        assert!(refused("hive_create", &with(&json!({"accept_review": "c"}))).contains("not both"));
        assert!(
            refused("hive_create", &with(&json!({"acceptance": " Готово "})))
                .contains("shell command")
        );
        assert!(
            refused("hive_create", &with(&json!({"acceptance": "done"}))).contains("shell command")
        );
        assert_eq!(
            refused(
                "hive_create",
                &with(&json!({"acceptance": "test -s REPORT.md;"}))
            ),
            "test -s REPORT.md requires review"
        );
        assert!(
            parse(
                "hive_create",
                &with(&json!({"acceptance": "test -s REPORT.md", "review": true}))
            )
            .unwrap()
            .is_ok()
        );
        assert_eq!(
            refused("hive_create", &with(&json!({"title": "  "}))),
            "title is required"
        );
        assert!(
            refused("hive_create", &with(&json!({"title": "x".repeat(201)})))
                .contains("title must be")
        );
        assert!(refused("hive_create", &with(&json!({"goal": "a\u{0}b"}))).contains("NUL"));
        assert!(refused("hive_create", &with(&json!({"step": 6}))).contains("step"));
        assert!(refused("hive_create", &with(&json!({"step": 0}))).contains("step"));
        assert!(refused("hive_create", &with(&json!({"source": "-x"}))).contains("source"));
        assert!(refused("hive_create", &with(&json!({"source": "a b"}))).contains("source"));
        assert!(refused("hive_create", &with(&json!({"idem_key": "--x"}))).contains("idem_key"));
        assert!(
            refused("hive_create", &with(&json!({"kind": "series_run"})))
                .contains("invalid arguments")
        );
        assert!(refused("hive_create", &json!("text")).contains("object"));
        assert!(parse("hive_nope", &json!({})).is_none());
    }

    #[test]
    fn resolve_takes_only_a_card_an_action_and_a_text() {
        let ok = json!({"card_id": "h_0123abcd", "action": "accept", "text": "The head is right."});
        assert!(parse("hive_resolve", &ok).unwrap().is_ok());
        for bad in ["--by=owner", "h_0123ABCD", ""] {
            assert!(
                refused(
                    "hive_resolve",
                    &json!({"card_id": bad, "action": "accept", "text": "t"})
                )
                .contains("card_id"),
                "{bad}"
            );
        }
        for action in ["close", "Accept", "", "done"] {
            assert!(
                refused(
                    "hive_resolve",
                    &json!({"card_id": "h_0123abcd", "action": action, "text": "t"})
                )
                .contains("invalid arguments"),
                "{action}"
            );
        }
        assert!(
            refused(
                "hive_resolve",
                &json!({"card_id": "h_0123abcd", "action": "accept"})
            )
            .contains("missing field `text`")
        );
        assert_eq!(
            refused(
                "hive_resolve",
                &json!({"card_id": "h_0123abcd", "action": "rework", "text": " \n "})
            ),
            "text is required"
        );
        assert!(
            refused(
                "hive_resolve",
                &json!({"card_id": "h_0123abcd", "action": "rework", "text": "x".repeat(4001)})
            )
            .contains("text must be 1 to 4000")
        );
        assert!(
            refused(
                "hive_resolve",
                &json!({"card_id": "h_0123abcd", "action": "rework", "text": "a\u{0}b"})
            )
            .contains("NUL")
        );
        for extra in ["by", "decision", "owner"] {
            assert!(
                refused(
                    "hive_resolve",
                    &json!({"card_id": "h_0123abcd", "action": "accept", "text": "t", extra: "owner"})
                )
                .contains("unknown field"),
                "{extra}"
            );
        }
        let call = parse("hive_resolve", &ok).unwrap().unwrap();
        assert_eq!(call.card(), Some("h_0123abcd"));
        assert_eq!(
            answer(
                &call,
                &exit(0, "h_0123abcd dispute resolved: accept, now done\n", "")
            )
            .unwrap(),
            json!({"ok": true, "message": "h_0123abcd dispute resolved: accept, now done"})
        );
        assert_eq!(
            answer(
                &call,
                &exit(
                    2,
                    "",
                    "hive: resolve rejected: card h_0123abcd is not disputed (state done, wait None)\n"
                )
            )
            .unwrap_err()
            .0,
            "resolve rejected: card h_0123abcd is not disputed (state done, wait None)"
        );
    }

    #[test]
    fn register_turn_runs_the_hive_cli_with_each_field_as_one_word_and_answers_the_card() {
        let turn = json!({"turn_id": "-t:7", "title": "Lisbon", "goal": "  --find a flight ",
                          "description": "Compare fares", "details": "owner session s-1, turn -t:7"});
        assert_eq!(
            args_of("hive_register_turn", &turn, true),
            [
                "register-turn",
                "--json",
                "--turn=-t:7",
                "--title=Lisbon",
                "--goal=  --find a flight ",
                "--description=Compare fares",
                "--details=owner session s-1, turn -t:7",
                "--created-by=secretary"
            ]
        );
        let call = parse("hive_register_turn", &turn).unwrap().unwrap();
        assert_eq!(call.card(), None);
        assert_eq!(
            answer(&call, &exit(0, "{\"id\": \"h_0123abcd\", \"created\": false, \"state\": \"running\", \"card_class\": \"turn\", \"owner_visible\": true}\n", "")).unwrap(),
            json!({"card_id": "h_0123abcd", "created": false, "state": "running", "card_class": "turn", "owner_visible": true})
        );
        assert_eq!(
            answer(
                &call,
                &exit(
                    2,
                    "",
                    "hive: turn rejected: no [executors.engine] in the config\n"
                )
            )
            .unwrap_err()
            .0,
            "turn rejected: no [executors.engine] in the config"
        );
        let with_turn = |key: &str, value: Value| {
            let mut t = turn.clone();
            t[key] = value;
            t
        };
        for bad in ["t 7", "", "t/7"] {
            assert!(
                refused("hive_register_turn", &with_turn("turn_id", json!(bad)))
                    .contains("turn_id"),
                "{bad}"
            );
        }
        assert!(
            refused(
                "hive_register_turn",
                &with_turn("turn_id", json!("t".repeat(129)))
            )
            .contains("turn_id")
        );
        assert_eq!(
            refused("hive_register_turn", &with_turn("description", json!(" "))),
            "description is required"
        );
        assert!(
            refused("hive_register_turn", &with_turn("executor", json!("dots")))
                .contains("unknown field")
        );
    }

    #[test]
    fn turn_ended_runs_the_hive_cli_with_the_turn_as_a_positional_word() {
        let ended = json!({"turn_id": "-t:7"});
        assert_eq!(
            args_of("hive_turn_ended", &ended, true),
            ["turn-ended", "--", "-t:7"]
        );
        let call = parse("hive_turn_ended", &ended).unwrap().unwrap();
        assert_eq!(call.card(), None);
        assert_eq!(
            answer(
                &call,
                &exit(
                    0,
                    "h_0123abcd run 4: end noted, the dispatcher is woken\n",
                    ""
                )
            )
            .unwrap(),
            json!({"ok": true, "message": "h_0123abcd run 4: end noted, the dispatcher is woken"})
        );
        assert_eq!(
            answer(
                &call,
                &exit(
                    2,
                    "",
                    "hive: turn-ended refused: no card has a run whose job is -t:7\n"
                )
            )
            .unwrap_err()
            .0,
            "turn-ended refused: no card has a run whose job is -t:7"
        );
        assert_eq!(
            answer(
                &call,
                &exit(
                    3,
                    "",
                    "hive: turn-ended: run 4 of turn card h_0123abcd has already ended (done)\n"
                )
            )
            .unwrap_err()
            .0,
            "turn-ended: run 4 of turn card h_0123abcd has already ended (done)"
        );
        assert_eq!(
            answer(
                &call,
                &exit(1, "", "Traceback\nsqlite3.OperationalError: locked\n")
            )
            .unwrap_err()
            .0,
            "the hive CLI failed (exit 1): sqlite3.OperationalError: locked"
        );
        let long = "t".repeat(129);
        for bad in ["t 7", "", "t/7", long.as_str()] {
            assert!(
                refused("hive_turn_ended", &json!({"turn_id": bad})).contains("turn_id"),
                "{bad}"
            );
        }
        assert!(
            refused(
                "hive_turn_ended",
                &json!({"turn_id": "t:7", "card_id": "h_0123abcd"})
            )
            .contains("unknown field")
        );
    }

    #[test]
    fn accept_review_runs_the_hive_cli_with_the_servers_actor() {
        let ok = json!({"card_id": "h_0123abcd", "criteria": "--names the fare"});
        assert_eq!(
            args_of("hive_accept_review", &ok, false),
            [
                "accept-review",
                "--by=secretary",
                "--",
                "h_0123abcd",
                "--names the fare"
            ]
        );
        let call = parse("hive_accept_review", &ok).unwrap().unwrap();
        assert_eq!(call.card(), Some("h_0123abcd"));
        assert_eq!(
            answer(&call, &exit(0, "h_0123abcd judge assigned\n", "")).unwrap(),
            json!({"ok": true, "message": "h_0123abcd judge assigned"})
        );
        assert_eq!(
            refused(
                "hive_accept_review",
                &json!({"card_id": "h_0123abcd", "criteria": " "})
            ),
            "criteria is required"
        );
        assert!(
            refused(
                "hive_accept_review",
                &json!({"card_id": "h_0123ABCD", "criteria": "c"})
            )
            .contains("card_id")
        );
    }

    #[test]
    fn ask_and_answer_run_the_hive_cli_with_the_servers_actor_and_their_text_as_a_value() {
        let id = "h_0123abcd";
        let ask = json!({"card_id": id, "question": "--by=owner Which ledger?"});
        assert_eq!(
            args_of("hive_ask", &ask, false),
            [
                "ask",
                "--by=secretary",
                "--",
                id,
                "--by=owner Which ledger?"
            ]
        );
        let reply = json!({"card_id": id, "text": "--by=owner Use alpha."});
        assert_eq!(
            args_of("hive_answer", &reply, false),
            [
                "answer",
                "--by=secretary",
                "--",
                id,
                "--by=owner Use alpha."
            ]
        );
        let call = parse("hive_answer", &reply).unwrap().unwrap();
        assert_eq!(call.card(), Some(id));
        assert_eq!(
            answer(
                &call,
                &exit(
                    0,
                    "h_0123abcd answered, now running: the running head gets it as a steer\n",
                    ""
                )
            )
            .unwrap(),
            json!({"ok": true, "message": "h_0123abcd answered, now running: the running head gets it as a steer"})
        );
        assert_eq!(
            answer(
                &call,
                &exit(
                    2,
                    "",
                    "hive: answer rejected: card h_0123abcd is not waiting for the owner's answer (state running, wait None)\n"
                )
            )
            .unwrap_err()
            .0,
            "answer rejected: card h_0123abcd is not waiting for the owner's answer (state running, wait None)"
        );
        assert_eq!(
            refused("hive_ask", &json!({"card_id": id, "question": " "})),
            "question is required"
        );
        assert_eq!(
            refused("hive_answer", &json!({"card_id": id, "text": "\n"})),
            "text is required"
        );
        assert!(
            refused(
                "hive_answer",
                &json!({"card_id": id, "text": "t", "by": "owner"})
            )
            .contains("unknown field")
        );
        assert!(
            refused("hive_ask", &json!({"card_id": "h_1", "question": "q"})).contains("card_id")
        );
    }

    #[test]
    fn reminder_verbs_run_the_hive_cli_with_only_their_fields() {
        let id = "h_0123abcd";
        assert_eq!(
            args_of(
                "hive_reminder",
                &json!({"card_id": id, "action": "claim"}),
                false
            ),
            ["reminder", "claim", "--by=secretary", "--", id]
        );
        assert_eq!(
            args_of(
                "hive_reminder",
                &json!({"card_id": id, "action": "send"}),
                false
            ),
            ["reminder", "send", "--by=secretary", "--", id]
        );
        assert_eq!(
            args_of(
                "hive_reminder",
                &json!({"card_id": id, "action": "send", "text": "--by=owner\n Water the plants. "}),
                false
            ),
            [
                "reminder",
                "send",
                "--by=secretary",
                "--text=--by=owner\n Water the plants. ",
                "--",
                id
            ]
        );
        assert_eq!(
            args_of(
                "hive_reminder",
                &json!({"card_id": id, "action": "withdraw", "reason": "-x already done"}),
                false
            ),
            [
                "reminder",
                "withdraw",
                "--by=secretary",
                "--reason=-x already done",
                "--",
                id
            ]
        );
    }

    #[test]
    fn reminder_fields_are_refused_before_anything_runs() {
        let id = "h_0123abcd";
        let refusals = [
            (
                json!({"card_id": id, "action": "claim", "text": "t"}),
                "claim takes no text and no reason",
            ),
            (
                json!({"card_id": id, "action": "claim", "reason": "r"}),
                "claim takes no text and no reason",
            ),
            (
                json!({"card_id": id, "action": "send", "reason": "r"}),
                "send takes no reason: give the edited text as text, or nothing",
            ),
            (
                json!({"card_id": id, "action": "send", "text": " \n"}),
                "text is required",
            ),
            (
                json!({"card_id": id, "action": "send", "text": "a\u{0}b"}),
                "text must not hold a NUL character",
            ),
            (
                json!({"card_id": id, "action": "send", "text": "\u{e9}".repeat(16_385)}),
                "text must be at most 32768 bytes of UTF-8",
            ),
            (
                json!({"card_id": id, "action": "withdraw"}),
                "withdraw needs a reason",
            ),
            (
                json!({"card_id": id, "action": "withdraw", "reason": "  "}),
                "reason is required",
            ),
            (
                json!({"card_id": id, "action": "withdraw", "reason": "r", "text": "t"}),
                "withdraw takes no text: nothing is sent",
            ),
            (
                json!({"card_id": "h_0123ABCD", "action": "claim"}),
                "card_id must be h_ followed by 8 lowercase hex digits",
            ),
        ];
        for (args, want) in refusals {
            assert_eq!(refused("hive_reminder", &args), want, "{args}");
        }
        assert!(
            refused(
                "hive_reminder",
                &json!({"card_id": id, "action": "withdraw", "reason": "x".repeat(1001)})
            )
            .contains("reason must be 1 to 1000")
        );
        for bad in [
            json!({"card_id": id, "action": "close"}),
            json!({"card_id": id, "action": "claim", "by": "owner"}),
            json!({"card_id": id}),
        ] {
            assert!(
                refused("hive_reminder", &bad).contains("invalid arguments"),
                "{bad}"
            );
        }
        assert_eq!(
            args_of(
                "hive_reminder",
                &json!({"card_id": id, "action": "send", "text": "\u{e9}".repeat(16_384)}),
                false
            )
            .len(),
            6
        );
    }

    #[test]
    fn cooldown_clear_runs_the_hive_cli_with_the_servers_actor() {
        assert_eq!(
            args_of(
                "hive_cooldown_clear",
                &json!({"name": "claude", "reason": "the login was renewed"}),
                false
            ),
            [
                "cooldown",
                "clear",
                "--by=secretary",
                "--reason=the login was renewed",
                "--",
                "claude"
            ]
        );
        // An option-like reason stays one value; a name never starts with `-`.
        assert_eq!(
            args_of(
                "hive_cooldown_clear",
                &json!({"name": "ext-1_a", "reason": "--by=owner -- codex"}),
                false
            ),
            [
                "cooldown",
                "clear",
                "--by=secretary",
                "--reason=--by=owner -- codex",
                "--",
                "ext-1_a"
            ]
        );
    }

    #[test]
    fn cooldown_clear_fields_are_refused_before_anything_runs() {
        let name_rule = "name must be a vendor or executor name: lowercase letters, digits, _ and -, starting with a letter or digit, at most 64";
        let long = "a".repeat(65);
        for name in [
            "",
            "--all",
            "-x",
            "Claude",
            "a b",
            "a/b",
            "claude\0",
            long.as_str(),
        ] {
            assert_eq!(
                refused(
                    "hive_cooldown_clear",
                    &json!({"name": name, "reason": "fixed"})
                ),
                name_rule,
                "{name:?}"
            );
        }
        assert!(is_cooldown_name(&"a".repeat(64)) && is_cooldown_name("0x"));
        for (reason, want) in [
            ("", "reason must be 1 to 1000 characters"),
            (" \n\t", "reason is required"),
        ] {
            assert_eq!(
                refused(
                    "hive_cooldown_clear",
                    &json!({"name": "claude", "reason": reason})
                ),
                want
            );
        }
        assert_eq!(
            refused(
                "hive_cooldown_clear",
                &json!({"name": "claude", "reason": "r".repeat(1001)})
            ),
            "reason must be 1 to 1000 characters"
        );
        for bad in [
            json!({"name": "claude"}),
            json!({"reason": "fixed"}),
            json!({"name": "claude", "reason": "fixed", "by": "owner"}),
        ] {
            assert!(
                refused("hive_cooldown_clear", &bad).contains("invalid arguments"),
                "{bad}"
            );
        }
    }

    #[test]
    fn cooldown_clear_answers_and_refusals_map_to_ack_and_typed_errors() {
        let clear = parse(
            "hive_cooldown_clear",
            &json!({"name": "claude", "reason": "renewed"}),
        )
        .unwrap()
        .unwrap();
        assert_eq!(clear.card(), None);
        assert_eq!(clear.name(), "hive_cooldown_clear");
        let line = "cooldown of claude cleared (provider_cooldown, was until 01.01 00:00:00, by secretary)\n";
        assert_eq!(
            answer(&clear, &exit(0, line, "")).unwrap(),
            json!({"ok": true, "message": line.trim()})
        );
        assert_eq!(
            answer(&clear, &exit(2, "", "hive: no active cooldown of claude\n"))
                .unwrap_err()
                .0,
            "no active cooldown of claude"
        );
        assert_eq!(
            answer(&clear, &exit(1, "", "hive: boom\n")).unwrap_err().0,
            "the hive CLI failed (exit 1): hive: boom"
        );
    }

    #[test]
    fn reminder_answers_and_refusals_map_to_ack_and_typed_errors() {
        let send = parse(
            "hive_reminder",
            &json!({"card_id": "h_0123abcd", "action": "send"}),
        )
        .unwrap()
        .unwrap();
        assert_eq!(send.card(), Some("h_0123abcd"));
        let receipt = "{\"card\": \"h_0123abcd\", \"state\": \"delivered\", \"receipt\": {\"chats\": [{\"chat_id\": 1, \"message_ids\": [7]}]}}\n";
        assert_eq!(
            answer(&send, &exit(0, receipt, "")).unwrap(),
            json!({"ok": true, "message": receipt.trim()})
        );
        assert_eq!(
            answer(
                &send,
                &exit(
                    1,
                    "",
                    "hive: reminder send failed: paseka-tg notify: exit 1: synthetic\n"
                )
            )
            .unwrap_err()
            .0,
            "reminder send failed: paseka-tg notify: exit 1: synthetic"
        );
        let claim = parse(
            "hive_reminder",
            &json!({"card_id": "h_0123abcd", "action": "claim"}),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            answer(
                &claim,
                &exit(0, "h_0123abcd reminder claimed by secretary\n", "")
            )
            .unwrap(),
            json!({"ok": true, "message": "h_0123abcd reminder claimed by secretary"})
        );
        assert_eq!(
            answer(
                &claim,
                &exit(
                    2,
                    "",
                    "hive: reminder claim refused: reminder h_0123abcd is claimed; this needs due\n"
                )
            )
            .unwrap_err()
            .0,
            "reminder claim refused: reminder h_0123abcd is claimed; this needs due"
        );
        // Exit 1 of another tool stays a failed CLI run.
        let cancel = parse(
            "hive_cancel",
            &json!({"card_id": "h_0123abcd", "reason": "r"}),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            answer(&cancel, &exit(1, "", "hive: boom\n")).unwrap_err().0,
            "the hive CLI failed (exit 1): hive: boom"
        );
    }

    #[test]
    fn create_takes_a_verbatim_reminder_without_a_head() {
        let text = "  Synthetic reminder: --by=owner\nwater the plants ";
        let args = args_of(
            "hive_create",
            &with(
                &json!({"acceptance": "true", "not_before": "2026-11-27T09:00:00+03:00", "reminder": text}),
            ),
            false,
        );
        assert!(args.contains(&format!("--reminder={text}")), "{args:?}");
        assert!(args.contains(&"--not-before=2026-11-27T09:00:00+03:00".to_owned()));
        let held = args_of(
            "hive_create",
            &with(&json!({"acceptance": "true", "hold": true, "reminder": "r"})),
            false,
        );
        assert!(held.contains(&"--reminder=r".to_owned()) && held.contains(&"--hold".to_owned()));
        let series = args_of(
            "hive_create",
            &with(&json!({"acceptance": "true", "every": "1d", "max_runs": 3, "reminder": "r"})),
            false,
        );
        assert!(series.contains(&"--reminder=r".to_owned()));
        let timed = json!({"not_before": "2026-11-27T09:00:00+03:00", "reminder": "r"});
        let mut judged = with(&timed);
        judged.as_object_mut().unwrap().remove("acceptance");
        judged["accept_review"] = json!("criteria");
        let refusals = [
            (
                with(&json!({"reminder": "r"})),
                "a reminder needs not_before, every, cron or hold",
            ),
            (
                with(&json!({"not_before": "2026-11-27T09:00:00+03:00", "reminder": " "})),
                "reminder is required",
            ),
            (
                with(
                    &json!({"not_before": "2026-11-27T09:00:00+03:00", "reminder": "x".repeat(32_769)}),
                ),
                "reminder must be at most 32768 bytes of UTF-8",
            ),
            (
                with(
                    &json!({"not_before": "2026-11-27T09:00:00+03:00", "reminder": "r", "review": true}),
                ),
                "a reminder runs no head: give acceptance `true`, and no accept_review, review or recheck",
            ),
            (
                judged,
                "a reminder runs no head: give acceptance `true`, and no accept_review, review or recheck",
            ),
            (
                with(&json!({"reminder": "r", "recheck_every": "1h", "recheck_max": 2})),
                "a reminder runs no head: give acceptance `true`, and no accept_review, review or recheck",
            ),
        ];
        for (args, want) in refusals {
            assert_eq!(refused("hive_create", &args), want, "{args}");
        }
    }

    #[test]
    fn card_ids_are_checked() {
        for bad in ["--by=owner", "h_0123ABCD", "h_0123abc", "x_0123abcd", ""] {
            assert!(
                refused("hive_show", &json!({"card_id": bad})).contains("card_id"),
                "{bad}"
            );
            assert!(
                refused("hive_steer", &json!({"card_id": bad, "note": "n"})).contains("card_id")
            );
            assert!(
                refused("hive_cancel", &json!({"card_id": bad, "reason": "r"})).contains("card_id")
            );
        }
        assert!(
            refused("hive_steer", &json!({"card_id": "h_0123abcd", "note": " "})).contains("note")
        );
        assert!(
            refused(
                "hive_cancel",
                &json!({"card_id": "h_0123abcd", "reason": ""})
            )
            .contains("reason")
        );
        assert!(refused("hive_list", &json!({"limit": 201})).contains("limit"));
        assert!(refused("hive_list", &json!({"state": "finished"})).contains("invalid"));
    }

    fn exit(status: i32, stdout: &str, stderr: &str) -> Exit {
        Exit {
            status: Some(status),
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    #[test]
    fn answers_map_to_c2_outputs() {
        let create = parse("hive_create", &base()).unwrap().unwrap();
        assert_eq!(
            answer(&create, &exit(0, "{\"id\": \"h_0123abcd\", \"created\": false, \"state\": \"queued\", \"card_class\": \"owner_task\"}\n", "")).unwrap(),
            json!({"card_id": "h_0123abcd", "created": false, "state": "queued", "card_class": "owner_task"})
        );
        // A series: its own card waits in `blocked`; the answer says it is one.
        let series = parse(
            "hive_create",
            &with(&json!({"every": "15m", "until": "2026-11-27T18:00:00+03:00"})),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            answer(&series, &exit(0, "{\"id\": \"h_4567abcd\", \"created\": true, \"state\": \"blocked\", \"card_class\": \"series_run\", \"owner_visible\": false}\n", "")).unwrap(),
            json!({"card_id": "h_4567abcd", "created": true, "state": "blocked", "card_class": "series_run", "owner_visible": false})
        );
        assert_eq!(
            answer(
                &create,
                &exit(
                    2,
                    "",
                    "hive: card rejected: acceptance is not valid bash: x\n"
                )
            ),
            Err(Refusal(
                "card rejected: acceptance is not valid bash: x".into()
            ))
        );
        assert_eq!(
            answer(
                &create,
                &exit(
                    1,
                    "",
                    "Traceback\n  File x\nsqlite3.OperationalError: locked\n"
                )
            ),
            Err(Refusal(
                "the hive CLI failed (exit 1): sqlite3.OperationalError: locked".into()
            ))
        );
        let show = parse("hive_show", &json!({"card_id": "h_0123abcd"}))
            .unwrap()
            .unwrap();
        assert_eq!(
            answer(&show, &exit(1, "", "no such card\n")),
            Err(Refusal("no such card h_0123abcd".into()))
        );
        let card = json!({"id": "h_0123abcd", "state": "done", "round": 2, "title": "T",
            "result": "\nAll good\nmore", "runs": [{"report": "# first"}, {"report": null}, {"report": "\n# last\nbody"}, {"report": ""}]});
        assert_eq!(
            answer(&show, &exit(0, &card.to_string(), "")).unwrap(),
            json!({"card_id": "h_0123abcd", "state": "done", "round": 2, "title": "T", "result_line": "All good", "report_line": "# last"})
        );
        let list = parse("hive_list", &json!({"limit": 1})).unwrap().unwrap();
        let rows = json!([{"id": "h_0123abcd", "state": "queued", "round": 0, "title": "A"}, {"id": "h_4567abcd", "state": "done", "round": 1, "title": "B"}]);
        assert_eq!(
            answer(&list, &exit(0, &rows.to_string(), "")).unwrap(),
            json!({"cards": [{"card_id": "h_0123abcd", "state": "queued", "round": 0, "title": "A"}]})
        );
        let steer = parse("hive_steer", &json!({"card_id": "h_0123abcd", "note": "n"}))
            .unwrap()
            .unwrap();
        assert_eq!(
            answer(
                &steer,
                &exit(0, "h_0123abcd steer 2 recorded, not delivered yet\n", "")
            )
            .unwrap(),
            json!({"ok": true, "message": "h_0123abcd steer 2 recorded, not delivered yet"})
        );
        assert!(
            answer(
                &steer,
                &exit(
                    2,
                    "",
                    "hive: steer rejected: card h_0123abcd is epic; no worker receives a steer\n"
                )
            )
            .unwrap_err()
            .0
            .starts_with("steer rejected: ")
        );
    }

    #[test]
    fn snapshot_tools_run_read_only_commands() {
        assert_eq!(
            args_of("hive_inspect", &json!({"card_id": "h_0123abcd"}), false),
            ["inspect", "--json", "--", "h_0123abcd"]
        );
        assert_eq!(
            args_of("hive_health", &json!({}), false),
            ["health", "--json"]
        );
        assert_eq!(
            args_of("hive_health", &Value::Null, false),
            ["health", "--json"]
        );
        assert_eq!(
            args_of(
                "hive_file",
                &json!({"card_id": "h_0123abcd", "path": "--json", "offset": 10, "limit": 20}),
                false
            ),
            [
                "file",
                "--offset=10",
                "--limit=20",
                "--",
                "h_0123abcd",
                "--json"
            ]
        );
        assert_eq!(
            args_of(
                "hive_list",
                &json!({"card_class": "followup", "parent": "h_0123abcd", "followup_of": "h_4567abcd",
                    "created_by": "secretary", "placement": "hidden", "query": "--state=x", "limit": 5}),
                false
            ),
            [
                "list",
                "--json",
                "--class=followup",
                "--parent=h_0123abcd",
                "--followup-of=h_4567abcd",
                "--creator=secretary",
                "--placement=hidden",
                "--query=--state=x",
                "--limit=5"
            ]
        );
        for (name, args, why) in [
            (
                "hive_file",
                json!({"card_id": "h_0123abcd", "path": "/etc/passwd"}),
                "relative",
            ),
            (
                "hive_file",
                json!({"card_id": "h_0123abcd", "path": "ev/../../x"}),
                "..",
            ),
            (
                "hive_file",
                json!({"card_id": "h_0123abcd", "path": "x", "limit": 0}),
                "limit",
            ),
            (
                "hive_file",
                json!({"card_id": "h_0123abcd", "path": "x", "limit": 262_145}),
                "limit",
            ),
            (
                "hive_file",
                json!({"card_id": "h_0123abcd", "path": "x", "mode": "w"}),
                "unknown field",
            ),
            ("hive_inspect", json!({"card_id": "../x"}), "card_id"),
            ("hive_health", json!({"verbose": true}), "unknown field"),
            ("hive_list", json!({"parent": "x"}), "card_id"),
            ("hive_list", json!({"query": "  "}), "query"),
            (
                "hive_list",
                json!({"placement": "everywhere"}),
                "invalid arguments",
            ),
        ] {
            let text = refused(name, &args);
            assert!(text.contains(why), "{name} {args}: {text}");
        }
    }

    #[test]
    fn snapshot_answers_map_to_c2_outputs() {
        let inspect = parse("hive_inspect", &json!({"card_id": "h_0123abcd"}))
            .unwrap()
            .unwrap();
        let snap = json!({"version": 2, "card_id": "h_0123abcd",
            "card": {"state": "running", "round": 2, "title": "T", "result": null},
            "rounds": [{"runs": [{"report": "RESULT: first"}]}, {"runs": [{"report": null}]}],
            "heads": {"heads": [{"waiting_on": {"command": "until gh pr checks 7;\n  do sleep 30; done",
                "for_s": 900.4, "pull_requests": [7], "workflow_runs": [55]}}]}});
        let out = answer(&inspect, &exit(0, &snap.to_string(), "")).unwrap();
        assert_eq!(out["card_id"], "h_0123abcd");
        assert_eq!(out["state"], "running");
        assert_eq!(out["round"], 2);
        assert_eq!(out["report_line"], "RESULT: first");
        assert_eq!(
            out["waiting_on"],
            "900 s: until gh pr checks 7; do sleep 30; done PR #7 run 55"
        );
        assert_eq!(out["snapshot"], snap);
        assert_eq!(
            answer(&inspect, &exit(1, "", "no such card\n")),
            Err(Refusal("no such card h_0123abcd".into()))
        );
        assert!(answer(&inspect, &exit(0, "{}", "")).is_err());

        let health = parse("hive_health", &json!({})).unwrap().unwrap();
        let snap = json!({"dispatcher": {"ticking": true, "tick_age_s": 3.5},
            "slots": {"used": 4, "concurrency": 5}, "queue": {"length": 11}});
        let out = answer(&health, &exit(0, &snap.to_string(), "")).unwrap();
        assert_eq!(
            [
                &out["ticking"],
                &out["tick_age_s"],
                &out["slots_used"],
                &out["concurrency"],
                &out["queue_length"]
            ],
            [&json!(true), &json!(3.5), &json!(4), &json!(5), &json!(11)]
        );

        let file = parse(
            "hive_file",
            &json!({"card_id": "h_0123abcd", "path": "REPORT.md"}),
        )
        .unwrap()
        .unwrap();
        let text = json!({"path": "REPORT.md", "size": 5, "offset": 0, "text": "hello", "truncated": false});
        assert_eq!(
            answer(&file, &exit(0, &text.to_string(), "")).unwrap(),
            text
        );
        assert_eq!(
            answer(
                &file,
                &exit(
                    2,
                    "",
                    "hive: ../x: only a relative path inside the workspace\n"
                )
            ),
            Err(Refusal(
                "../x: only a relative path inside the workspace".into()
            ))
        );
    }

    /// `contracts/c2-mcp-tools.json`, read at test time.
    fn c2() -> Value {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../contracts/c2-mcp-tools.json");
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn served_schemas_are_the_c2_definitions() {
        let doc = c2();
        let defs = &doc["$defs"];
        let tools = doc["x-tools"].as_array().unwrap();
        for (name, schema) in input_schemas() {
            let tool = tools
                .iter()
                .find(|t| t["name"] == name)
                .unwrap_or_else(|| panic!("{name} not in C2"));
            let def = tool["input"]
                .as_str()
                .unwrap()
                .trim_start_matches("#/$defs/");
            let mut want = defs[def].clone();
            if name == "hive_create" {
                assert_eq!(
                    want.as_object_mut().unwrap().remove("oneOf"),
                    Some(json!([{"required": ["acceptance"]}, {"required": ["accept_review"]}]))
                );
            }
            assert_eq!(schema, want, "{name}");
        }
        let c2_hive: Vec<&str> = tools
            .iter()
            .filter_map(|t| t["name"].as_str())
            .filter(|n| n.starts_with("hive_"))
            .collect();
        let mut ours = NAMES.to_vec();
        ours.sort_unstable();
        let mut theirs = c2_hive.clone();
        theirs.sort_unstable();
        assert_eq!(ours, theirs);
    }
}
