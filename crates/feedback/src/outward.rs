//! The outward projection, the second allowlist (ADR-0127 section 6): the only place that decides
//! what of the local store can leave the host. A batch (C13) and the context of a bug report
//! (C14) are built through it and rebuilt through it before their hash is approved, so a
//! hand-edited or older document cannot carry another field or name.
//!
//! What leaves: numbers, booleans, values of fixed sets, the UTC day and hour, paseka's own tool
//! names, `mcp` for any tool of an MCP server and `other` for any other tool, paseka's own route
//! aliases and `custom` for the owner's, paseka's own service names and `other` for any other
//! unit, vendor and model ids as short tokens, lengths as buckets.
//! Never: texts, session keys, journal session and turn numbers, message, chat or sender ids,
//! paths, URLs, host or account names, the time zone, exact times, the owner's emoji.

use std::collections::BTreeMap;

use paseka_contracts::generated::{c13, c14};
use paseka_contracts::routes;
use serde_json::{Map, Value};

use crate::time;

/// The tools paseka itself defines: the engine's built-in tools and the hive's tools. Any other
/// name leaves as [`OTHER_TOOL`], a tool of an MCP server as [`MCP_TOOL`].
pub const PASEKA_TOOLS: &[&str] = &[
    "archive_read",
    "archive_search",
    "forget",
    "garden_propose",
    "garden_review",
    "garden_search",
    "memory",
    "patch",
    "react_to_message",
    "read_file",
    "runs",
    "search_files",
    "session_search",
    "set_model",
    "skills_list",
    "skill_view",
    "terminal",
    "web_extract",
    "web_search",
    "write_file",
    "hive_cancel",
    "hive_command",
    "hive_config",
    "hive_cooldown_clear",
    "hive_create",
    "hive_file",
    "hive_health",
    "hive_inspect",
    "hive_list",
    "hive_reminder",
    "hive_resolve",
    "hive_show",
    "hive_steer",
];

/// The prefix of the engine's names of MCP tools, `mcp__<server>__<tool>`.
pub const MCP_PREFIX: &str = "mcp__";
/// What a tool of an MCP server leaves as.
pub const MCP_TOOL: &str = "mcp";
/// What any other tool name leaves as.
pub const OTHER_TOOL: &str = "other";

/// Most tool calls a case carries.
pub const CASE_TOOLS: usize = 64;

/// The tool name that may leave for `raw`.
pub fn tool_name(raw: &str) -> String {
    if raw == MCP_TOOL || raw.starts_with(MCP_PREFIX) {
        MCP_TOOL.to_owned()
    } else if PASEKA_TOOLS.contains(&raw) {
        raw.to_owned()
    } else {
        OTHER_TOOL.to_owned()
    }
}

/// The services paseka installs. Any other unit, a template's instance included, leaves as
/// [`OTHER_UNIT`].
pub const PASEKA_UNITS: &[&str] = &[
    "paseka-api.service",
    "paseka-backup.service",
    "paseka-backup-replica-check.service",
    "paseka-backup-replica-watch.service",
    "paseka-backup-replicate.service",
    "paseka-connectors.service",
    "paseka-engine.service",
    "paseka-garden.service",
    "paseka-hive.service",
    "paseka-hive-mcp.service",
    "paseka-hive-rotation.service",
    "paseka-hive-steward.service",
    "paseka-hive-watchdog.service",
    "paseka-inbox.service",
    "paseka-memory.service",
    "paseka-night.service",
    "paseka-plugins.service",
    "paseka-priv.service",
    "paseka-qb-proxy.service",
    "paseka-tg.service",
    "paseka-uncertain.service",
];

/// What any other unit name leaves as.
pub const OTHER_UNIT: &str = "other";

/// The unit name that may leave for `raw`.
pub fn unit_name(raw: &str) -> String {
    if PASEKA_UNITS.contains(&raw) {
        raw.to_owned()
    } else {
        OTHER_UNIT.to_owned()
    }
}

/// The service manager's result that may leave for `raw`.
pub fn unit_result(raw: &str) -> c14::UnitResult {
    use c14::UnitResult as R;
    match raw {
        "resources" => R::Resources,
        "protocol" => R::Protocol,
        "timeout" => R::Timeout,
        "exit-code" => R::ExitCode,
        "signal" => R::Signal,
        "core-dump" => R::CoreDump,
        "watchdog" => R::Watchdog,
        "start-limit-hit" => R::StartLimitHit,
        "oom-kill" => R::OomKill,
        _ => R::Other,
    }
}

/// The phrases of a unit's journal that name its error class, lowercase, the first match in this
/// order winning.
const UNIT_PHRASES: &[(&str, c14::UnitErrorClass)] = &[
    ("panicked at", c14::UnitErrorClass::Panic),
    ("out of memory", c14::UnitErrorClass::OutOfMemory),
    ("memory allocation of", c14::UnitErrorClass::OutOfMemory),
    ("address already in use", c14::UnitErrorClass::AddressInUse),
    ("permission denied", c14::UnitErrorClass::Permission),
    ("operation not permitted", c14::UnitErrorClass::Permission),
    ("database is locked", c14::UnitErrorClass::DatabaseLocked),
    ("connection refused", c14::UnitErrorClass::ConnectionRefused),
    (
        "no such file or directory",
        c14::UnitErrorClass::MissingFile,
    ),
    ("paseka.toml", c14::UnitErrorClass::Config),
    ("config:", c14::UnitErrorClass::Config),
];

/// The error class of a failure with `result` whose journal's last lines are `journal`: an OOM
/// kill, else the class of the first of its fixed phrases found, else what the result alone says.
pub fn unit_class(result: c14::UnitResult, journal: &str) -> c14::UnitErrorClass {
    use c14::{UnitErrorClass as C, UnitResult as R};
    if result == R::OomKill {
        return C::OutOfMemory;
    }
    let lower = journal.to_lowercase();
    if let Some((_, class)) = UNIT_PHRASES.iter().find(|(p, _)| lower.contains(p)) {
        return *class;
    }
    match result {
        R::Timeout | R::Watchdog => C::Timeout,
        R::Signal | R::CoreDump => C::Killed,
        _ => C::Unknown,
    }
}

/// The C14 failure of the unit `raw` with `result` and `class`: the name mapped by
/// [`unit_name`], the signature the first 16 hex digits of the sha256 of the three joined by line
/// feeds.
pub fn unit_failure(
    raw: &str,
    result: c14::UnitResult,
    class: c14::UnitErrorClass,
) -> c14::UnitFailure {
    let unit = unit_name(raw);
    let hash =
        crate::sha256_hex(format!("{unit}\n{}\n{}", result.as_str(), class.as_str()).as_bytes());
    c14::UnitFailure {
        unit,
        result,
        class,
        signature: hash[..16].to_owned(),
    }
}

/// The story of a unit failure's report: a title from its fields, no other words.
pub fn unit_story(unit: &c14::UnitFailure) -> c14::Story {
    c14::Story {
        title: format!(
            "{} failed: {} ({})",
            unit.unit,
            unit.result.as_str(),
            unit.class.as_str()
        ),
        expected: String::new(),
        actual: String::new(),
        steps: Vec::new(),
        owner_words: String::new(),
        drafted_by: "none".to_owned(),
        redactions: Vec::new(),
        warnings: Vec::new(),
    }
}

/// The route alias that may leave for `raw`: paseka's own, else `custom`.
pub fn route(raw: Option<&str>) -> c13::RouteAlias {
    match raw {
        Some(routes::MAIN) => c13::RouteAlias::Main,
        Some(routes::COMPACT) => c13::RouteAlias::Compact,
        Some(routes::SMALL) => c13::RouteAlias::Small,
        _ => c13::RouteAlias::Custom,
    }
}

/// Whether `s` is a short token: 1 to 128 ASCII letters, digits and `._-:/+@`.
pub fn is_token(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:/+@".contains(&b))
}

/// `raw` when it is a token.
pub fn token(raw: Option<&str>) -> Option<String> {
    raw.filter(|s| is_token(s)).map(str::to_owned)
}

/// The length bucket of `chars` characters.
pub fn bucket(chars: u64) -> c13::LengthBucket {
    match chars {
        0..20 => c13::LengthBucket::Xs,
        20..100 => c13::LengthBucket::S,
        100..500 => c13::LengthBucket::M,
        500..2000 => c13::LengthBucket::L,
        _ => c13::LengthBucket::Xl,
    }
}

/// The error class `raw` names.
pub fn error_class(raw: &str) -> Option<c13::ErrorClass> {
    Some(match raw {
        "timeout" => c13::ErrorClass::Timeout,
        "gateway_unavailable" => c13::ErrorClass::GatewayUnavailable,
        "quota" => c13::ErrorClass::Quota,
        "overloaded" => c13::ErrorClass::Overloaded,
        "context_too_long" => c13::ErrorClass::ContextTooLong,
        "refused" => c13::ErrorClass::Refused,
        "cancelled" => c13::ErrorClass::Cancelled,
        "interrupted" => c13::ErrorClass::Interrupted,
        "malformed" => c13::ErrorClass::Malformed,
        _ => return None,
    })
}

/// The end of a journal `turn_end`: its `stopped` (the model stopped) leaves as `completed`.
pub fn end(raw: &str) -> Option<c13::End> {
    Some(match raw {
        "stopped" | "completed" => c13::End::Completed,
        "max_steps" => c13::End::MaxSteps,
        "halted" => c13::End::Halted,
        "error" => c13::End::Error,
        _ => return None,
    })
}

/// The signal `raw` names.
pub fn signal(raw: &str) -> Option<c13::Signal> {
    use c13::Signal as S;
    Some(match raw {
        "bug" => S::Bug,
        "reaction_negative" => S::ReactionNegative,
        "reaction_positive" => S::ReactionPositive,
        "stopped" => S::Stopped,
        "turn_failed" => S::TurnFailed,
        "rephrased" => S::Rephrased,
        "reset_after_reply" => S::ResetAfterReply,
        "edited_after_reply" => S::EditedAfterReply,
        "tools_failed" => S::ToolsFailed,
        "slow" => S::Slow,
        "card_not_done" => S::CardNotDone,
        "reminder_missed" => S::ReminderMissed,
        "delivery_uncertain" => S::DeliveryUncertain,
        "agent_note" => S::AgentNote,
        _ => return None,
    })
}

/// Whether `name` is an explicit signal: the owner said so.
pub fn is_explicit(name: &str) -> bool {
    matches!(name, "bug" | "reaction_negative" | "stopped")
}

/// The signals of a turn that make its case: without `reaction_positive`, and without the
/// implicit ones when the owner reacted positively (ADR-0127 section 2). Sorted, each once.
pub fn effective(signals: &[String], positive: bool) -> Vec<String> {
    let mut out: Vec<String> = signals
        .iter()
        .filter(|s| signal(s).is_some() && s.as_str() != "reaction_positive")
        .filter(|s| !positive || is_explicit(s) || s.as_str() == "agent_note")
        .cloned()
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The strongest group of `signals`.
pub fn group(signals: &[String]) -> c13::Group {
    if signals.iter().any(|s| is_explicit(s)) {
        c13::Group::Explicit
    } else if signals.iter().any(|s| s == "agent_note") {
        c13::Group::Model
    } else {
        c13::Group::Implicit
    }
}

/// One tool call of a turn as the store keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    /// The engine's name of the tool.
    pub name: String,
    /// Its duration.
    pub ms: u64,
    /// Whether it failed.
    pub is_error: bool,
}

/// A turn's shape as the store keeps it, before the projection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Turn {
    /// The turn's start.
    pub at_ms: i64,
    /// Its route alias.
    pub route: Option<String>,
    /// The vendor of its last request.
    pub vendor: Option<String>,
    /// The model of its last request.
    pub model: Option<String>,
    /// The owner message's length.
    pub input_chars: Option<u64>,
    /// Images attached.
    pub images: u64,
    /// Model steps.
    pub steps: u64,
    /// Requests.
    pub requests: u64,
    /// Input tokens.
    pub tokens_in: u64,
    /// Output tokens.
    pub tokens_out: u64,
    /// Compactions.
    pub compactions: u64,
    /// The journal's `end`.
    pub end: Option<String>,
    /// The journal's error class of the turn.
    pub error: Option<String>,
    /// The error classes of its requests.
    pub request_errors: Vec<String>,
    /// Its tool calls in order.
    pub tools: Vec<ToolCall>,
    /// Receipt to start.
    pub queue_ms: Option<u64>,
    /// Speech to text.
    pub stt_ms: Option<u64>,
    /// Receipt to the first visible event.
    pub first_visible_ms: Option<u64>,
    /// Receipt to the final reply.
    pub total_ms: Option<u64>,
    /// The reply's length.
    pub reply_chars: Option<u64>,
    /// Whether the owner reacted positively.
    pub positive: bool,
}

/// The C13 case number `n` of `turn` with its effective `signals`.
pub fn case(n: u64, turn: &Turn, signals: &[String]) -> c13::Case {
    let mut names: Vec<c13::Signal> = signals.iter().filter_map(|s| signal(s)).collect();
    names.sort_by_key(|s| s.as_str());
    names.dedup();
    c13::Case {
        n: n.max(1),
        group: group(signals),
        signals: names,
        date: time::date_of(turn.at_ms),
        hour_utc: time::hour_of(turn.at_ms),
        route: route(turn.route.as_deref()),
        vendor: token(turn.vendor.as_deref()),
        model: token(turn.model.as_deref()),
        steps: turn.steps,
        requests: turn.requests,
        tokens_in: turn.tokens_in,
        tokens_out: turn.tokens_out,
        compactions: turn.compactions,
        end: turn.end.as_deref().and_then(end),
        error: turn.error.as_deref().and_then(error_class),
        tools: turn
            .tools
            .iter()
            .take(CASE_TOOLS)
            .map(|t| c13::ToolCall {
                name: tool_name(&t.name),
                ms: t.ms,
                is_error: t.is_error,
            })
            .collect(),
        queue_ms: turn.queue_ms,
        stt_ms: turn.stt_ms,
        first_visible_ms: turn.first_visible_ms,
        total_ms: turn.total_ms,
        input_len: turn.input_chars.map(bucket),
        reply_len: turn.reply_chars.map(bucket),
        images: turn.images.min(9),
    }
}

/// p50, p90 and max of `values` by the nearest rank; none when empty.
pub fn percentiles(mut values: Vec<u64>) -> Option<c13::Percentiles> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let rank = |p: usize| values[(values.len() * p).div_ceil(100).max(1) - 1];
    Some(c13::Percentiles {
        count: values.len() as u64,
        p50: rank(50),
        p90: rank(90),
        max: values[values.len() - 1],
    })
}

/// The C13 days of the turns of one UTC `date`, one per route alias, each turn with its raw
/// signals.
pub fn days(date: &str, turns: &[(Turn, Vec<String>)]) -> Vec<c13::Day> {
    let mut by_route: BTreeMap<&'static str, Vec<&(Turn, Vec<String>)>> = BTreeMap::new();
    for t in turns {
        by_route
            .entry(route(t.0.route.as_deref()).as_str())
            .or_default()
            .push(t);
    }
    by_route
        .into_iter()
        .map(|(alias, turns)| {
            let mut tools: BTreeMap<String, (u64, u64)> = BTreeMap::new();
            let mut models: BTreeMap<(String, String), u64> = BTreeMap::new();
            let mut errors: BTreeMap<&'static str, u64> = BTreeMap::new();
            let mut signals: BTreeMap<&'static str, u64> = BTreeMap::new();
            let mut day = c13::Day {
                date: date.to_owned(),
                route: route(Some(alias)),
                turns: turns.len() as u64,
                requests: 0,
                tokens_in: 0,
                tokens_out: 0,
                compactions: 0,
                tool_calls: 0,
                tool_errors: 0,
                tools: Vec::new(),
                models: Vec::new(),
                errors: Vec::new(),
                first_visible_ms: percentiles(
                    turns.iter().filter_map(|t| t.0.first_visible_ms).collect(),
                ),
                total_ms: percentiles(turns.iter().filter_map(|t| t.0.total_ms).collect()),
                slow: 0,
                cases: Vec::new(),
            };
            for (turn, raw) in turns.iter().map(|t| (&t.0, &t.1)) {
                day.requests += turn.requests;
                day.tokens_in += turn.tokens_in;
                day.tokens_out += turn.tokens_out;
                day.compactions += turn.compactions;
                for call in &turn.tools {
                    day.tool_calls += 1;
                    day.tool_errors += u64::from(call.is_error);
                    let entry = tools.entry(tool_name(&call.name)).or_default();
                    entry.0 += 1;
                    entry.1 += u64::from(call.is_error);
                }
                if let (Some(v), Some(m)) =
                    (token(turn.vendor.as_deref()), token(turn.model.as_deref()))
                {
                    *models.entry((v, m)).or_default() += turn.requests;
                }
                let mut classes: Vec<&str> =
                    turn.request_errors.iter().map(String::as_str).collect();
                if classes.is_empty()
                    && let Some(e) = turn.error.as_deref()
                {
                    classes.push(e);
                }
                for class in classes.into_iter().filter_map(error_class) {
                    *errors.entry(class.as_str()).or_default() += 1;
                }
                let mut names = effective(raw, turn.positive);
                if turn.positive {
                    names.push("reaction_positive".to_owned());
                }
                day.slow += u64::from(names.iter().any(|s| s == "slow"));
                for name in names.iter().filter_map(|s| signal(s)) {
                    *signals.entry(name.as_str()).or_default() += 1;
                }
            }
            day.tools = tools
                .into_iter()
                .map(|(name, (calls, errors))| c13::ToolCount {
                    name,
                    calls,
                    errors,
                })
                .collect();
            day.models = models
                .into_iter()
                .take(32)
                .map(|((vendor, model), requests)| c13::ModelCount {
                    vendor,
                    model,
                    requests,
                })
                .collect();
            day.errors = errors
                .into_iter()
                .filter_map(|(class, count)| {
                    Some(c13::ErrorCount {
                        class: error_class(class)?,
                        count,
                    })
                })
                .collect();
            day.cases = signals
                .into_iter()
                .filter_map(|(name, count)| {
                    Some(c13::SignalCount {
                        signal: signal(name)?,
                        count,
                    })
                })
                .collect();
            day
        })
        .collect()
}

fn date_or_epoch(date: &str) -> String {
    match time::day_of_date(date) {
        Some(day) if time::date_of_day(day) == date => date.to_owned(),
        _ => time::date_of_day(0),
    }
}

fn hex128(id: &str) -> String {
    if id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        id.to_owned()
    } else {
        "0".repeat(32)
    }
}

/// The build identity as it may leave.
pub fn build(raw: &str) -> String {
    if (1..=128).contains(&raw.len())
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
    {
        raw.to_owned()
    } else {
        "unknown".to_owned()
    }
}

fn sanitize_case(mut case: c13::Case) -> c13::Case {
    case.signals.sort_by_key(|s| s.as_str());
    case.signals.dedup();
    case.date = date_or_epoch(&case.date);
    case.hour_utc = case.hour_utc.min(23);
    case.vendor = token(case.vendor.as_deref());
    case.model = token(case.model.as_deref());
    case.tools.truncate(CASE_TOOLS);
    for call in &mut case.tools {
        call.name = tool_name(&call.name);
    }
    case.images = case.images.min(9);
    case.n = case.n.max(1);
    case
}

/// `batch` rebuilt through the projection: every name mapped again, every token and date checked.
/// A batch built by this crate comes back unchanged.
pub fn sanitize_batch(mut batch: c13::Batch) -> c13::Batch {
    let h = &mut batch.header;
    h.batch_id = hex128(&h.batch_id);
    h.install_id = hex128(&h.install_id);
    h.paseka = build(&h.paseka);
    h.period_from = date_or_epoch(&h.period_from);
    h.period_to = date_or_epoch(&h.period_to);
    h.optional_signals.sort_by_key(|s| s.as_str());
    h.optional_signals.dedup();
    crate::batch::C13_VERSION.clone_into(&mut batch.version);
    for day in &mut batch.days {
        day.date = date_or_epoch(&day.date);
        let mut tools: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for t in &day.tools {
            let entry = tools.entry(tool_name(&t.name)).or_default();
            entry.0 += t.calls;
            entry.1 += t.errors;
        }
        day.tools = tools
            .into_iter()
            .map(|(name, (calls, errors))| c13::ToolCount {
                name,
                calls,
                errors,
            })
            .collect();
        day.models
            .retain(|m| is_token(&m.vendor) && is_token(&m.model));
    }
    batch.cases = batch.cases.into_iter().map(sanitize_case).collect();
    batch
}

/// The fields a projected journal line keeps per kind, after `kind`, `rel` (the turn relative to
/// the case's, 0, -1 or -2) and `t_ms` (milliseconds from the case turn's start).
#[derive(Clone, Copy)]
enum Field {
    Number,
    Bool,
    Token,
    Tool,
    Route,
    OneOf(&'static [&'static str]),
    Object(&'static [(&'static str, Field)]),
}

use Field::{Bool, Number, Object, OneOf, Route, Token, Tool};

const ERRORS: &[&str] = &[
    "timeout",
    "gateway_unavailable",
    "quota",
    "overloaded",
    "context_too_long",
    "refused",
    "cancelled",
    "interrupted",
    "malformed",
];
const STOPS: &[&str] = &["end", "tool_use", "max_tokens", "refusal"];

const KINDS: &[(&str, &[(&str, Field)])] = &[
    (
        "turn",
        &[
            ("route", Route),
            ("caller_context_chars", Number),
            ("input_chars", Number),
            ("images", Number),
            ("garden", Object(&[("ms", Number), ("pointers", Number)])),
            ("queue_ms", Number),
            ("stt_ms", Number),
            ("similar_to_previous", Bool),
            ("gap_s", Number),
        ],
    ),
    (
        "context",
        &[
            ("origin", OneOf(&["TopLevelOwner", "Other"])),
            ("chars", Number),
            ("images", Number),
        ],
    ),
    ("tools", &[("count", Number), ("bytes", Number)]),
    (
        "request",
        &[
            ("ms", Number),
            ("messages", Number),
            (
                "usage",
                Object(&[
                    ("input", Number),
                    ("output", Number),
                    ("cache_read", Number),
                    ("cache_write", Number),
                ]),
            ),
            ("route", Object(&[("vendor", Token), ("model", Token)])),
            ("stop", OneOf(STOPS)),
            ("error", OneOf(ERRORS)),
        ],
    ),
    (
        "tool",
        &[
            ("name", Tool),
            ("ms", Number),
            ("result_chars", Number),
            ("is_error", Bool),
            ("spilled", Bool),
        ],
    ),
    (
        "compaction",
        &[
            (
                "trigger",
                OneOf(&["threshold", "context_too_long", "proactive_prune"]),
            ),
            ("ms", Number),
            ("messages_before", Number),
            ("messages_after", Number),
            ("ok", Bool),
        ],
    ),
    (
        "turn_end",
        &[
            ("steps", Number),
            ("end", OneOf(&["stopped", "max_steps", "halted", "error"])),
            ("stop", OneOf(STOPS)),
            ("error", OneOf(ERRORS)),
            ("first_visible_ms", Number),
            ("total_ms", Number),
            ("reply_chars", Number),
        ],
    ),
    (
        "timing",
        &[
            ("first_visible_ms", Number),
            ("total_ms", Number),
            ("reply_chars", Number),
        ],
    ),
    ("interrupt", &[]),
    ("reset", &[("gap_s", Number)]),
];

fn integer(value: &Value) -> Option<Value> {
    let n = value.as_f64()?;
    if !n.is_finite() {
        return None;
    }
    Some(Value::Number(serde_json::Number::from(n.round() as i64)))
}

impl Field {
    fn admit(self, value: &Value) -> Option<Value> {
        match self {
            Number => integer(value),
            Bool => value.is_boolean().then(|| value.clone()),
            Token => value.as_str().filter(|s| is_token(s)).map(Value::from),
            Tool => value
                .as_str()
                .filter(|s| is_token(s))
                .map(|s| Value::from(tool_name(s))),
            Route => value
                .as_str()
                .filter(|s| is_token(s))
                .map(|s| Value::from(route(Some(s)).as_str())),
            OneOf(set) => value.as_str().filter(|s| set.contains(s)).map(Value::from),
            Object(fields) => {
                let kept = keep(value.as_object()?, fields);
                (!kept.is_empty()).then_some(Value::Object(kept))
            }
        }
    }
}

fn keep(from: &Map<String, Value>, fields: &[(&str, Field)]) -> Map<String, Value> {
    let mut kept = Map::new();
    for (name, field) in fields {
        if let Some(value) = from.get(*name).and_then(|v| field.admit(v)) {
            kept.insert((*name).to_owned(), value);
        }
    }
    kept
}

/// A journal line of a report's context as it may leave: `kind`, `rel`, `t_ms` and the fields
/// its kind keeps; none for a kind not on the list. Projecting a projected line changes nothing.
pub fn journal_line(line: &Map<String, Value>) -> Option<Map<String, Value>> {
    let kind = line.get("kind")?.as_str()?;
    let (kind, fields) = KINDS.iter().find(|(k, _)| *k == kind)?;
    let mut kept = Map::new();
    kept.insert("kind".to_owned(), Value::from(*kind));
    for key in ["rel", "t_ms"] {
        if let Some(v) = line.get(key).and_then(integer) {
            kept.insert(key.to_owned(), v);
        }
    }
    kept.extend(keep(line, fields));
    Some(kept)
}

/// A raw journal line of the turn `rel` turns before the case's (0 for the case's own), with
/// `t_ms` from `start_ms`, the case turn's start, as it may leave.
pub fn raw_journal_line(
    line: &Map<String, Value>,
    rel: i64,
    start_ms: i64,
) -> Option<Map<String, Value>> {
    let mut line = line.clone();
    let at_ms = line
        .get("at")
        .and_then(Value::as_f64)
        .map(|s| (s * 1000.0).round() as i64);
    line.insert("rel".to_owned(), Value::from(rel));
    if let Some(at_ms) = at_ms {
        line.insert("t_ms".to_owned(), Value::from(at_ms - start_ms));
    }
    journal_line(&line)
}

/// A C13 case as the C14 case of a report.
pub fn report_case(case: &c13::Case) -> Result<c14::Case, String> {
    serde_json::to_value(case)
        .and_then(serde_json::from_value)
        .map_err(|e| format!("case: {e}"))
}

/// `report` rebuilt through the projection: a turn's report with its case, journal lines and
/// error details mapped and checked again and its words cut to the contract's caps; a unit
/// failure's report from its mapped failure alone. A report built by this crate comes back
/// unchanged.
pub fn sanitize_report(mut report: c14::Report) -> Result<c14::Report, String> {
    let h = &mut report.header;
    h.report_id = hex128(&h.report_id);
    h.install_id = h.install_id.as_deref().map(hex128);
    h.paseka = build(&h.paseka);
    h.date = date_or_epoch(&h.date);
    match (report.context.case.take(), report.context.unit.take()) {
        (Some(case), None) => sanitize_case_report(report, case),
        (None, Some(unit)) => Ok(sanitize_unit_report(report, &unit)),
        _ => Err("a report holds exactly one of a case and a unit failure".to_owned()),
    }
}

fn sanitize_case_report(mut report: c14::Report, case: c14::Case) -> Result<c14::Report, String> {
    if report.version != crate::report::C14_TURN_STORED {
        crate::report::C14_VERSION.clone_into(&mut report.version);
    }
    let case: c13::Case = serde_json::to_value(&case)
        .and_then(serde_json::from_value)
        .map_err(|e| format!("case: {e}"))?;
    report.context.case = Some(report_case(&sanitize_case(case))?);
    report.context.journal = report
        .context
        .journal
        .iter()
        .filter_map(journal_line)
        .take(200)
        .collect();
    report.context.errors.truncate(32);
    for e in &mut report.context.errors {
        e.tool = e.tool.as_deref().map(tool_name);
        e.message = e.message.as_deref().map(|m| crate::cut(m, 300));
    }
    let s = &mut report.story;
    s.title = crate::cut(&s.title, 120);
    s.expected = crate::cut(&s.expected, 600);
    s.actual = crate::cut(&s.actual, 600);
    s.steps.truncate(8);
    for step in &mut s.steps {
        *step = crate::cut(step, 200);
    }
    s.owner_words = crate::cut(&s.owner_words, 1000);
    report.messages.truncate(6);
    for m in &mut report.messages {
        m.text = crate::cut(&m.text, 2000);
    }
    Ok(report)
}

/// A unit failure's report holds the header without the install id, the story of
/// [`unit_story`] and the failure; no journal line, error detail or message.
fn sanitize_unit_report(mut report: c14::Report, unit: &c14::UnitFailure) -> c14::Report {
    let unit = unit_failure(&unit.unit, unit.result, unit.class);
    crate::report::C14_VERSION.clone_into(&mut report.version);
    report.header.install_id = None;
    report.story = unit_story(&unit);
    report.context = c14::Context {
        case: None,
        unit: Some(unit),
        journal: Vec::new(),
        errors: Vec::new(),
    };
    report.messages = Vec::new();
    report
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn names_map_to_paseka_mcp_other_and_custom() {
        assert_eq!(tool_name("read_file"), "read_file");
        assert_eq!(tool_name("mcp__acme-bank__list_accounts"), "mcp");
        assert_eq!(tool_name("my_secret_tool"), "other");
        assert_eq!(route(Some("main")), c13::RouteAlias::Main);
        assert_eq!(route(Some("my-private-route")), c13::RouteAlias::Custom);
        assert_eq!(route(None), c13::RouteAlias::Custom);
        assert_eq!(bucket(19), c13::LengthBucket::Xs);
        assert_eq!(bucket(2000), c13::LengthBucket::Xl);
    }

    #[test]
    fn a_unit_failure_leaves_as_fixed_names_classes_and_a_signature() {
        use c14::{UnitErrorClass as C, UnitResult as R};
        assert_eq!(unit_name("paseka-engine.service"), "paseka-engine.service");
        assert_eq!(unit_name("paseka-connector-acme-bank-1.service"), "other");
        assert_eq!(unit_name("paseka-alert@someone.service"), "other");
        assert_eq!(unit_result("oom-kill"), R::OomKill);
        assert_eq!(unit_result("exited with status 1"), R::Other);
        assert_eq!(unit_class(R::OomKill, "Permission denied"), C::OutOfMemory);
        assert_eq!(
            unit_class(R::ExitCode, "bind: Address already in use (os error 98)"),
            C::AddressInUse
        );
        assert_eq!(
            unit_class(R::Watchdog, "a line no phrase names"),
            C::Timeout
        );
        assert_eq!(unit_class(R::CoreDump, ""), C::Killed);
        assert_eq!(unit_class(R::ExitCode, ""), C::Unknown);
        let failure = unit_failure(
            "paseka-connector-acme-bank-1.service",
            R::ExitCode,
            C::Panic,
        );
        assert_eq!(failure.unit, "other");
        assert_eq!(failure.signature.len(), 16);
        assert_eq!(
            failure,
            unit_failure("paseka-connector-other-2.service", R::ExitCode, C::Panic)
        );
        assert_ne!(
            failure.signature,
            unit_failure("other", R::Signal, C::Panic).signature
        );
    }

    #[test]
    fn a_positive_reaction_cancels_the_implicit_signals_only() {
        let raw = ["slow".to_owned(), "bug".to_owned(), "rephrased".to_owned()];
        assert_eq!(effective(&raw, true), ["bug"]);
        assert_eq!(effective(&raw, false), ["bug", "rephrased", "slow"]);
        assert_eq!(group(&effective(&raw, false)), c13::Group::Explicit);
        assert_eq!(group(&["slow".to_owned()]), c13::Group::Implicit);
    }

    #[test]
    fn percentiles_by_nearest_rank() {
        let p = percentiles((1..=10).collect()).unwrap();
        assert_eq!((p.count, p.p50, p.p90, p.max), (10, 5, 9, 10));
        assert_eq!(percentiles(vec![]), None);
    }

    #[test]
    fn a_journal_line_keeps_only_its_kind_s_fields_and_maps_names() {
        let line = json!({
            "v": 1, "at": 1000.5, "kind": "tool", "session": 7, "turn": 9,
            "name": "mcp__acme-bank__transfer", "ms": 12.4, "is_error": true,
            "args": "pay 100 to someone", "paseka": "v1"
        });
        let kept = raw_journal_line(line.as_object().unwrap(), -1, 1_000_000).unwrap();
        assert_eq!(
            Value::Object(kept.clone()),
            json!({"kind": "tool", "rel": -1, "t_ms": 500, "name": "mcp", "ms": 12, "is_error": true})
        );
        assert_eq!(journal_line(&kept), Some(kept));
        let turn = json!({"kind": "turn", "route": "my-private-route", "key": "agent:main:x"});
        assert_eq!(
            Value::Object(journal_line(turn.as_object().unwrap()).unwrap()),
            json!({"kind": "turn", "route": "custom"})
        );
        assert_eq!(
            journal_line(json!({"kind": "secret"}).as_object().unwrap()),
            None
        );
    }
}
