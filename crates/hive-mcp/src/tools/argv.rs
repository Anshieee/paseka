//! The argv of the hive's CLI a checked call becomes.

use paseka_contracts::generated::c2::{
    HiveCreateInput, HiveCreateInputKind, HiveFileInput, HiveListInput, HiveListInputCardClass,
    HiveListInputPlacement, HiveListInputState, HiveRegisterTurnInput,
};

use super::{Call, DEFAULT_LIST_LIMIT};
use crate::config::Settings;

fn kind_name(kind: HiveCreateInputKind) -> &'static str {
    kind.as_str()
}

/// The arguments of the hive's CLI after its command for `call`: every value as one
/// `--flag=value` word, positionals after `--`.
pub fn argv(call: &Call, settings: &Settings) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    match call {
        Call::Create(c) => create_argv(c, settings, &mut args),
        Call::RegisterTurn(t) => register_turn_argv(t, settings, &mut args),
        Call::TurnEnded(t) => {
            args.extend(["turn-ended".into(), "--".into(), t.turn_id.clone()]);
        }
        Call::List(l) => list_argv(l, &mut args),
        Call::Inspect(c) => {
            args.extend([
                "inspect".into(),
                "--json".into(),
                "--".into(),
                c.card_id.clone(),
            ]);
        }
        Call::Health => args.extend(["health".into(), "--json".into()]),
        Call::File(f) => file_argv(f, &mut args),
        Call::Show(s) => {
            args.extend([
                "show".into(),
                "--json".into(),
                "--".into(),
                s.card_id.clone(),
            ]);
        }
        Call::Steer(_)
        | Call::Cancel(_)
        | Call::Resolve(_)
        | Call::Reminder(_)
        | Call::CooldownClear(_)
        | Call::AcceptReview(_)
        | Call::Ask(_)
        | Call::Answer(_) => {
            write_argv(call, settings, &mut args);
        }
    }
    args
}

/// The arguments of `create` for the input `c`: the server's actor as `--created-by`, every
/// value as one `--flag=value` word.
fn create_argv(c: &HiveCreateInput, settings: &Settings, args: &mut Vec<String>) {
    let flag = |name: &str, value: &str| format!("--{name}={value}");
    args.extend(["create".into(), "--json".into()]);
    args.push(flag("title", &c.title));
    args.push(flag("goal", &c.goal));
    if let Some(acceptance) = &c.acceptance {
        args.push(flag("acceptance", acceptance));
    }
    if let Some(criteria) = &c.accept_review {
        args.push(flag("accept-review", criteria));
    }
    args.push(flag("step", &c.step.to_string()));
    args.push(flag("source", &c.source));
    args.push(flag("created-by", &settings.actor));
    let series = c.every.is_some() || c.cron.is_some();
    args.push(flag(
        "kind",
        if series {
            "series_run"
        } else {
            kind_name(c.kind.unwrap_or(HiveCreateInputKind::OwnerTask))
        },
    ));
    if let Some(details) = c.details.as_deref().filter(|d| !d.is_empty()) {
        args.push(flag("body", details));
    }
    if c.review == Some(true) {
        args.push("--review".into());
    }
    if c.urgent == Some(true) {
        args.push("--urgent".into());
    }
    if let Some(via) = &c.via {
        args.push(flag("via", via));
    }
    if c.privileged == Some(true) {
        args.push("--privileged".into());
    }
    if settings.hold || c.hold == Some(true) {
        args.push("--hold".into());
    }
    match c.owner_visible {
        Some(true) => args.push("--owner-visible".into()),
        Some(false) => args.push("--no-owner-visible".into()),
        None => {}
    }
    if let Some(key) = &c.idem_key {
        args.push(flag("idem", key));
    }
    if let Some(text) = &c.reminder {
        args.push(flag("reminder", text));
    }
    let timing = [
        ("not-before", c.not_before.clone()),
        ("recheck-every", c.recheck_every.clone()),
        ("recheck-until", c.recheck_until.clone()),
        ("recheck-max", c.recheck_max.map(|n| n.to_string())),
        ("every", c.every.clone()),
        ("cron", c.cron.clone()),
        ("tz", c.tz.clone()),
        ("until", c.until.clone()),
        ("max-runs", c.max_runs.map(|n| n.to_string())),
    ];
    for (name, value) in timing {
        if let Some(value) = value {
            args.push(flag(name, &value));
        }
    }
}

/// The arguments of the commands that change the hive (`steer`, `cancel`, `resolve`, `reminder`,
/// `cooldown clear`, `accept-review`, `ask`, `answer`): the server's actor as `--by`, the input's
/// values as one word each.
fn write_argv(call: &Call, settings: &Settings, args: &mut Vec<String>) {
    let by = format!("--by={}", settings.actor);
    match call {
        Call::Steer(s) => {
            args.extend([
                "steer".into(),
                by,
                "--".into(),
                s.card_id.clone(),
                s.note.clone(),
            ]);
        }
        Call::Cancel(c) => {
            args.extend([
                "cancel".into(),
                format!("--reason={}", c.reason),
                by,
                "--".into(),
                c.card_id.clone(),
            ]);
        }
        Call::Resolve(r) => {
            args.extend([
                "resolve".into(),
                by,
                "--".into(),
                r.card_id.clone(),
                r.action.as_str().into(),
                r.text.clone(),
            ]);
        }
        Call::Reminder(r) => {
            args.extend(["reminder".into(), r.action.as_str().into(), by]);
            if let Some(text) = &r.text {
                args.push(format!("--text={text}"));
            }
            if let Some(reason) = &r.reason {
                args.push(format!("--reason={reason}"));
            }
            args.extend(["--".into(), r.card_id.clone()]);
        }
        Call::CooldownClear(c) => {
            args.extend([
                "cooldown".into(),
                "clear".into(),
                by,
                format!("--reason={}", c.reason),
                "--".into(),
                c.name.clone(),
            ]);
        }
        Call::AcceptReview(r) => {
            args.extend([
                "accept-review".into(),
                by,
                "--".into(),
                r.card_id.clone(),
                r.criteria.clone(),
            ]);
        }
        Call::Ask(q) => {
            args.extend([
                "ask".into(),
                by,
                "--".into(),
                q.card_id.clone(),
                q.question.clone(),
            ]);
        }
        Call::Answer(a) => {
            args.extend([
                "answer".into(),
                by,
                "--".into(),
                a.card_id.clone(),
                a.text.clone(),
            ]);
        }
        _ => {}
    }
}

/// The arguments of `register-turn`: every field as one `--flag=value` word, the server's actor
/// as `--created-by`.
fn register_turn_argv(t: &HiveRegisterTurnInput, settings: &Settings, args: &mut Vec<String>) {
    args.extend(["register-turn".into(), "--json".into()]);
    for (name, value) in [
        ("turn", &t.turn_id),
        ("title", &t.title),
        ("goal", &t.goal),
        ("description", &t.description),
        ("details", &t.details),
        ("created-by", &settings.actor),
    ] {
        args.push(format!("--{name}={value}"));
    }
}

/// The arguments of `list` after its command: each filter given, and the limit.
fn list_argv(l: &HiveListInput, args: &mut Vec<String>) {
    let flag = |name: &str, value: &str| format!("--{name}={value}");
    args.extend(["list".into(), "--json".into()]);
    let filters = [
        ("state", l.state.map(HiveListInputState::as_str)),
        ("class", l.card_class.map(HiveListInputCardClass::as_str)),
        ("parent", l.parent.as_deref()),
        ("followup-of", l.followup_of.as_deref()),
        ("creator", l.created_by.as_deref()),
        ("placement", l.placement.map(HiveListInputPlacement::as_str)),
        ("query", l.query.as_deref()),
    ];
    for (name, value) in filters {
        if let Some(value) = value {
            args.push(flag(name, value));
        }
    }
    let limit = l
        .limit
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(DEFAULT_LIST_LIMIT);
    args.push(flag("limit", &limit.to_string()));
}

/// The arguments of `file`: offset and limit as flags, the card and the path after `--`.
fn file_argv(f: &HiveFileInput, args: &mut Vec<String>) {
    args.push("file".into());
    if let Some(offset) = f.offset {
        args.push(format!("--offset={offset}"));
    }
    if let Some(limit) = f.limit {
        args.push(format!("--limit={limit}"));
    }
    args.extend(["--".into(), f.card_id.clone(), f.path.clone()]);
}
