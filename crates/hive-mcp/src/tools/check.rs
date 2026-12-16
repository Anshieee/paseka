//! The check of a call's arguments, with the rules of the hive's CLI, before anything runs.

use paseka_contracts::generated::c2::{
    CardRef, HiveAcceptReviewInput, HiveAnswerInput, HiveAskInput, HiveCancelInput,
    HiveCooldownClearInput, HiveCreateInput, HiveCreateInputKind, HiveFileInput, HiveListInput,
    HiveRegisterTurnInput, HiveReminderInput, HiveReminderInputAction, HiveResolveInput,
    HiveSteerInput, HiveTurnEndedInput,
};

use super::{Call, MAX_COOLDOWN_NAME_CHARS, MAX_FILE_BYTES, MAX_REMINDER_BYTES, Refusal, refuse};

/// Words an acceptance may not be on its own, as the hive's `VAGUE`.
const VAGUE: [&str; 9] = [
    "готово",
    "сделано",
    "done",
    "ok",
    "ок",
    "todo",
    "tbd",
    "-",
    "",
];

/// The acceptances that prove nothing without a review, as the hive's `empty_acceptance`.
const EMPTY_ACCEPTANCES: [&[&str]; 4] = [
    &["test", "-s", "REPORT.md"],
    &["test", "-s", "./REPORT.md"],
    &["[", "-s", "REPORT.md", "]"],
    &["[", "-s", "./REPORT.md", "]"],
];

/// The end of a text that a history compression cut to its head.
const CUT_SUFFIX: &str = "...[truncated]";

/// The start of the engine's placeholder for a long argument of an old tool call.
const ELIDED_ARGUMENT: &str = "[argument elided by context compression";

/// `text` within `min..=max` characters with no NUL.
fn bounded(field: &str, text: &str, min: usize, max: usize) -> Result<(), Refusal> {
    let count = text.chars().count();
    if count < min || count > max {
        return refuse(format!("{field} must be {min} to {max} characters"));
    }
    if text.contains('\0') {
        return refuse(format!("{field} must not hold a NUL character"));
    }
    Ok(())
}

/// `text` holds something besides whitespace.
fn not_blank(field: &str, text: &str) -> Result<(), Refusal> {
    if text.trim().is_empty() {
        return refuse(format!("{field} is required"));
    }
    Ok(())
}

/// `text` is not a cut or placeholder that history compression left in an earlier call.
fn not_cut(field: &str, text: &str) -> Result<(), Refusal> {
    if text.trim_end().ends_with(CUT_SUFFIX) || text.contains(ELIDED_ARGUMENT) {
        return refuse(format!(
            "{field} was cut by context compression: resend the full text of {field}"
        ));
    }
    Ok(())
}

/// Whether `id` is a card id, `h_` and 8 lowercase hex digits.
pub fn is_card_id(id: &str) -> bool {
    id.len() == 10
        && id.starts_with("h_")
        && id[2..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn card_id(id: &str) -> Result<(), Refusal> {
    if is_card_id(id) {
        Ok(())
    } else {
        refuse("card_id must be h_ followed by 8 lowercase hex digits")
    }
}

/// Whether `text` matches C2's `^[A-Za-z0-9][A-Za-z0-9._:@/+-]{0,127}$` of `source` and
/// `idem_key`.
pub fn is_label(text: &str) -> bool {
    let bytes = text.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 128
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"._:@/+-".contains(b))
}

pub(super) fn create(input: HiveCreateInput) -> Result<Call, Refusal> {
    not_cut("title", &input.title)?;
    bounded("title", &input.title, 1, 200)?;
    not_blank("title", &input.title)?;
    not_cut("goal", &input.goal)?;
    bounded("goal", &input.goal, 1, 8000)?;
    not_blank("goal", &input.goal)?;
    if let Some(details) = &input.details {
        not_cut("details", details)?;
        bounded("details", details, 0, 32000)?;
    }
    if !(1..=5).contains(&input.step) {
        return refuse("step must be 1..5");
    }
    if !is_label(&input.source) {
        return refuse(
            "source must be 1 to 128 of A-Z a-z 0-9 . _ : @ / + - starting with a letter or digit",
        );
    }
    if let Some(key) = &input.idem_key
        && !is_label(key)
    {
        return refuse(
            "idem_key must be 1 to 128 of A-Z a-z 0-9 . _ : @ / + - starting with a letter or digit",
        );
    }
    match (&input.acceptance, &input.accept_review) {
        (Some(_), Some(_)) => {
            return refuse("give exactly one of acceptance and accept_review, not both");
        }
        (None, None) => return refuse("one of acceptance and accept_review is required"),
        (Some(acceptance), None) => {
            not_cut("acceptance", acceptance)?;
            bounded("acceptance", acceptance, 1, 2000)?;
            let lowered = acceptance.trim().to_lowercase();
            if VAGUE.contains(&lowered.as_str()) {
                return refuse("acceptance must be a shell command whose exit 0 means done");
            }
            let words: Vec<&str> = acceptance
                .trim()
                .trim_end_matches(';')
                .split_whitespace()
                .collect();
            if EMPTY_ACCEPTANCES.contains(&words.as_slice()) && input.review != Some(true) {
                return refuse("test -s REPORT.md requires review");
            }
        }
        (None, Some(criteria)) => {
            not_cut("accept_review", criteria)?;
            bounded("accept_review", criteria, 1, 4000)?;
            not_blank("accept_review", criteria)?;
        }
    }
    timing(&input)?;
    if input.urgent == Some(true)
        && (input
            .kind
            .is_some_and(|k| k != HiveCreateInputKind::OwnerTask)
            || input.every.is_some()
            || input.cron.is_some()
            || input.reminder.is_some())
    {
        return refuse(
            "urgent applies only to an owner_task card run by a head: no series or reminder",
        );
    }
    if let Some(via) = &input.via
        && !is_via_name(via)
    {
        return refuse("via must be 1 to 32 of a-z 0-9 _ starting with a letter");
    }
    if input.via.is_some() && input.reminder.is_some() {
        return refuse("via applies only to a card run by a head: no reminder");
    }
    if input.privileged == Some(true) && input.reminder.is_some() {
        return refuse("privileged applies only to a card run by a head: no reminder");
    }
    if let Some(text) = &input.reminder {
        reminder_text("reminder", text)?;
        if input.accept_review.is_some()
            || input.review == Some(true)
            || input.recheck_every.is_some()
        {
            return refuse(
                "a reminder runs no head: give acceptance `true`, and no accept_review, review or recheck",
            );
        }
        let timed = input.not_before.is_some() || input.every.is_some() || input.cron.is_some();
        if !timed && input.hold != Some(true) {
            return refuse("a reminder needs not_before, every, cron or hold");
        }
    }
    Ok(Call::Create(Box::new(input)))
}

/// A reminder text as the hive takes it, verbatim: not blank, at most [`MAX_REMINDER_BYTES`]
/// of UTF-8, and no NUL, which no argv word can hold.
fn reminder_text(field: &str, text: &str) -> Result<(), Refusal> {
    not_blank(field, text)?;
    if text.len() > MAX_REMINDER_BYTES {
        return refuse(format!(
            "{field} must be at most {MAX_REMINDER_BYTES} bytes of UTF-8"
        ));
    }
    if text.contains('\0') {
        return refuse(format!("{field} must not hold a NUL character"));
    }
    Ok(())
}

/// The most seconds of `every` and `recheck_every`: a year of 366 days.
pub const MAX_DURATION_SECS: u64 = 366 * 86_400;

/// The most cards of a series (`max_runs`).
pub const MAX_RUNS: u64 = 10_000;

/// The most rechecks of a card (`recheck_max`).
pub const MAX_RECHECKS: u64 = 1_000;

/// The seconds of a duration as the hive's `parse_duration` reads it, `^[1-9][0-9]*[smhd]$`,
/// here at most [`MAX_DURATION_SECS`].
pub fn duration_secs(text: &str) -> Option<u64> {
    let (digits, unit) = text.split_at(text.len().checked_sub(1)?);
    let size = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3_600,
        "d" => 86_400,
        _ => return None,
    };
    if digits.is_empty()
        || digits.len() > 7
        || digits.starts_with('0')
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let secs = digits.parse::<u64>().ok()?.checked_mul(size)?;
    (secs <= MAX_DURATION_SECS).then_some(secs)
}

/// The Unix time of an RFC 3339 time with an offset, `YYYY-MM-DDTHH:MM:SS[.f{1,6}](Z|+HH:MM|-HH:MM)`:
/// a subset of what the hive's `parse_timestamp` (`datetime.fromisoformat` with an offset)
/// accepts, with every field in range. A time without an offset is `None`, as the hive refuses it.
pub fn rfc3339_secs(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let num = |from: usize, len: usize| -> Option<i64> {
        let part = b.get(from..from + len)?;
        part.iter()
            .all(u8::is_ascii_digit)
            .then(|| part.iter().fold(0i64, |n, d| n * 10 + i64::from(d - b'0')))
    };
    let at = |i: usize, c: u8| b.get(i) == Some(&c);
    if !(at(4, b'-') && at(7, b'-') && at(10, b'T') && at(13, b':') && at(16, b':')) {
        return None;
    }
    let (year, month, day) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (hour, minute, second) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if year < 1 || !(1..=days_in_month).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let mut i = 19;
    if at(i, b'.') {
        let digits = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if !(1..=6).contains(&digits) {
            return None;
        }
        i += 1 + digits;
    }
    let offset = match b.get(i..)? {
        b"Z" => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let (h, m) = (num(i + 1, 2)?, num(i + 4, 2)?);
            if h > 23 || m > 59 {
                return None;
            }
            let secs = h * 3_600 + m * 60;
            if *sign == b'-' { -secs } else { secs }
        }
        _ => return None,
    };
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second - offset)
}

/// Whether `text` is five cron fields of `A-Z a-z 0-9 * / , ? # -` separated by single spaces,
/// at most 100 characters. The hive (`cronsim`) decides whether the fields mean a schedule.
pub fn is_cron(text: &str) -> bool {
    text.len() <= 100
        && text.split(' ').count() == 5
        && text.split(' ').all(|field| {
            !field.is_empty()
                && field
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"*/,?#-".contains(&b))
        })
}

/// Whether `text` has the shape of an IANA zone name, such as `UTC` or `Europe/Moscow`:
/// `^[A-Za-z][A-Za-z0-9_+-]{0,31}(/[A-Za-z0-9_+-]{1,32}){0,2}$`. The hive decides whether the
/// zone exists.
pub fn is_zone(text: &str) -> bool {
    let parts: Vec<&str> = text.split('/').collect();
    let word = |p: &str| {
        (1..=32).contains(&p.len())
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_+-".contains(&b))
    };
    parts.len() <= 3
        && parts[0]
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
        && parts.iter().all(|p| word(p))
}

fn time_field(field: &str, value: Option<&String>) -> Result<Option<i64>, Refusal> {
    value
        .map(|v| {
            rfc3339_secs(v).ok_or_else(|| {
                Refusal(format!(
                    "{field} must be an RFC 3339 time with an offset, such as 2026-11-27T09:00:00+03:00"
                ))
            })
        })
        .transpose()
}

fn duration_field(field: &str, value: Option<&String>) -> Result<(), Refusal> {
    if let Some(v) = value
        && duration_secs(v).is_none()
    {
        return refuse(format!(
            "{field} must be a positive duration Ns, Nm, Nh or Nd of at most 366 days, such as 15m"
        ));
    }
    Ok(())
}

fn count_field(field: &str, value: Option<u64>, max: u64) -> Result<(), Refusal> {
    if let Some(n) = value
        && !(1..=max).contains(&n)
    {
        return refuse(format!("{field} must be 1 to {max}"));
    }
    Ok(())
}

/// The timing fields of a create, checked as the hive's CLI and `api.create` check them
/// (ADR-0082): their formats, then the pairs that exclude or need each other.
fn timing(input: &HiveCreateInput) -> Result<(), Refusal> {
    let not_before = time_field("not_before", input.not_before.as_ref())?;
    let until = time_field("until", input.until.as_ref())?;
    let recheck_until = time_field("recheck_until", input.recheck_until.as_ref())?;
    duration_field("every", input.every.as_ref())?;
    duration_field("recheck_every", input.recheck_every.as_ref())?;
    if let Some(cron) = &input.cron
        && !is_cron(cron)
    {
        return refuse(
            "cron must be five fields (minute hour day month weekday) of A-Z a-z 0-9 * / , ? # - separated by single spaces",
        );
    }
    if let Some(tz) = &input.tz
        && !is_zone(tz)
    {
        return refuse("tz must be an IANA time zone name, such as Europe/Moscow");
    }
    count_field("max_runs", input.max_runs, MAX_RUNS)?;
    count_field("recheck_max", input.recheck_max, MAX_RECHECKS)?;

    let series = input.every.is_some() || input.cron.is_some();
    let recheck = input.recheck_every.is_some();
    if input.every.is_some() && input.cron.is_some() {
        return refuse("give at most one of every and cron");
    }
    if input.tz.is_some() && input.cron.is_none() {
        return refuse("tz is the zone of cron: give it only with cron");
    }
    if !series && (input.until.is_some() || input.max_runs.is_some()) {
        return refuse("until and max_runs bound a series: give them only with every or cron");
    }
    if input.every.is_some() && input.until.is_none() && input.max_runs.is_none() {
        return refuse("every needs until or max_runs");
    }
    if !recheck && (input.recheck_until.is_some() || input.recheck_max.is_some()) {
        return refuse("recheck_until and recheck_max need recheck_every");
    }
    if recheck && input.recheck_until.is_none() && input.recheck_max.is_none() {
        return refuse("recheck_every needs recheck_until or recheck_max");
    }
    if series && recheck {
        return refuse("a series (every or cron) takes no recheck_every");
    }
    if series && input.kind.is_some() {
        return refuse("leave kind out with every or cron: a series is always series_run");
    }
    if input.hold == Some(true) && (not_before.is_some() || series) {
        return refuse(
            "hold parks a card until the owner releases it: give it without not_before, every or cron",
        );
    }
    if let (Some(start), Some(end)) = (not_before, until)
        && start >= end
    {
        return refuse("until must be after not_before");
    }
    if let (Some(start), Some(end)) = (not_before, recheck_until)
        && start >= end
    {
        return refuse("recheck_until must be after not_before");
    }
    Ok(())
}

pub(super) fn list(input: HiveListInput) -> Result<Call, Refusal> {
    if let Some(limit) = input.limit
        && !(1..=200).contains(&limit)
    {
        return refuse("limit must be 1 to 200");
    }
    for id in [&input.parent, &input.followup_of].into_iter().flatten() {
        card_id(id)?;
    }
    if let Some(actor) = &input.created_by
        && !is_label(actor)
    {
        return refuse("created_by must be a label: letters, digits and ._:@/+-, at most 128");
    }
    if let Some(query) = &input.query {
        bounded("query", query, 1, 200)?;
        not_blank("query", query)?;
    }
    Ok(Call::List(input))
}

pub(super) fn inspect(input: CardRef) -> Result<Call, Refusal> {
    card_id(&input.card_id)?;
    Ok(Call::Inspect(input))
}

pub(super) fn file(input: HiveFileInput) -> Result<Call, Refusal> {
    card_id(&input.card_id)?;
    bounded("path", &input.path, 1, 512)?;
    if input.path.starts_with('/') {
        return refuse("path must be relative to the card's workspace");
    }
    if input.path.split('/').any(|p| p == "..") {
        return refuse("path must stay inside the card's workspace: no `..`");
    }
    if let Some(limit) = input.limit
        && !(1..=MAX_FILE_BYTES).contains(&limit)
    {
        return refuse("limit must be 1 to 262144");
    }
    Ok(Call::File(input))
}

pub(super) fn show(input: CardRef) -> Result<Call, Refusal> {
    card_id(&input.card_id)?;
    Ok(Call::Show(input))
}

pub(super) fn steer(input: HiveSteerInput) -> Result<Call, Refusal> {
    card_id(&input.card_id)?;
    bounded("note", &input.note, 1, 4000)?;
    not_blank("note", &input.note)?;
    Ok(Call::Steer(input))
}

pub(super) fn cancel(input: HiveCancelInput) -> Result<Call, Refusal> {
    card_id(&input.card_id)?;
    bounded("reason", &input.reason, 1, 1000)?;
    not_blank("reason", &input.reason)?;
    Ok(Call::Cancel(input))
}

pub(super) fn resolve(input: HiveResolveInput) -> Result<Call, Refusal> {
    card_id(&input.card_id)?;
    bounded("text", &input.text, 1, 4000)?;
    not_blank("text", &input.text)?;
    Ok(Call::Resolve(input))
}

pub(super) fn reminder(input: HiveReminderInput) -> Result<Call, Refusal> {
    card_id(&input.card_id)?;
    match (input.action, &input.text, &input.reason) {
        (HiveReminderInputAction::Claim, None, None) => {}
        (HiveReminderInputAction::Claim, _, _) => {
            return refuse("claim takes no text and no reason");
        }
        (HiveReminderInputAction::Send, text, None) => {
            if let Some(text) = text {
                reminder_text("text", text)?;
            }
        }
        (HiveReminderInputAction::Send, _, Some(_)) => {
            return refuse("send takes no reason: give the edited text as text, or nothing");
        }
        (HiveReminderInputAction::Withdraw, None, Some(reason)) => {
            bounded("reason", reason, 1, 1000)?;
            not_blank("reason", reason)?;
        }
        (HiveReminderInputAction::Withdraw, Some(_), _) => {
            return refuse("withdraw takes no text: nothing is sent");
        }
        (HiveReminderInputAction::Withdraw, None, None) => {
            return refuse("withdraw needs a reason");
        }
    }
    Ok(Call::Reminder(input))
}

/// Whether `name` matches C2's `^[a-z][a-z0-9_]{0,31}$` of a hive card's `via`.
pub fn is_via_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
}

/// Whether `name` matches C2's `^[a-z0-9][a-z0-9_-]*$` of a vendor or executor name, within
/// [`MAX_COOLDOWN_NAME_CHARS`].
pub fn is_cooldown_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_COOLDOWN_NAME_CHARS
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(b))
}

pub(super) fn cooldown_clear(input: HiveCooldownClearInput) -> Result<Call, Refusal> {
    if !is_cooldown_name(&input.name) {
        return refuse(
            "name must be a vendor or executor name: lowercase letters, digits, _ and -, starting with a letter or digit, at most 64",
        );
    }
    bounded("reason", &input.reason, 1, 1000)?;
    not_blank("reason", &input.reason)?;
    Ok(Call::CooldownClear(input))
}

/// Whether `id` matches C6's `TurnId`, `^[a-zA-Z0-9:._-]{1,128}$`.
pub fn is_turn_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":._-".contains(&b))
}

/// `id` as a C6 `TurnId`.
fn turn_id(id: &str) -> Result<(), Refusal> {
    if is_turn_id(id) {
        Ok(())
    } else {
        refuse("turn_id must be 1 to 128 of A-Z a-z 0-9 : . _ -")
    }
}

pub(super) fn register_turn(input: HiveRegisterTurnInput) -> Result<Call, Refusal> {
    turn_id(&input.turn_id)?;
    for (field, text, max) in [
        ("title", &input.title, 200),
        ("goal", &input.goal, 8000),
        ("description", &input.description, 4000),
        ("details", &input.details, 32000),
    ] {
        bounded(field, text, 1, max)?;
        not_blank(field, text)?;
    }
    Ok(Call::RegisterTurn(input))
}

pub(super) fn turn_ended(input: HiveTurnEndedInput) -> Result<Call, Refusal> {
    turn_id(&input.turn_id)?;
    Ok(Call::TurnEnded(input))
}

pub(super) fn accept_review(input: HiveAcceptReviewInput) -> Result<Call, Refusal> {
    card_id(&input.card_id)?;
    bounded("criteria", &input.criteria, 1, 4000)?;
    not_blank("criteria", &input.criteria)?;
    Ok(Call::AcceptReview(input))
}

pub(super) fn ask_owner(input: HiveAskInput) -> Result<Call, Refusal> {
    card_id(&input.card_id)?;
    bounded("question", &input.question, 1, 4000)?;
    not_blank("question", &input.question)?;
    Ok(Call::Ask(input))
}

pub(super) fn owner_answer(input: HiveAnswerInput) -> Result<Call, Refusal> {
    card_id(&input.card_id)?;
    bounded("text", &input.text, 1, 4000)?;
    not_blank("text", &input.text)?;
    Ok(Call::Answer(input))
}
