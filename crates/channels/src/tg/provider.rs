// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! Provider and gateway failures reduced to short category replies before they reach the chat
//! (`_gateway_provider_error_reply`, `_looks_like_gateway_provider_error`), and the channel's
//! fixed failure replies in the install language.
//!
//! The reference's case-insensitive patterns are written in a small notation matched over the
//! lowercased text: ` ` is `\s+`, `~` is `\s*`, `#` is `\d+`, `@` is one `\d`, `!` is `\b`.

use paseka_contracts::config::Language;

use crate::render::pytext::{is_space, is_word};

/// A fixed failure reply of the channel, worded in the install language; a command inside it
/// is the same in every language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureReply {
    /// The model is not signed in: the gateway or the provider refused the login.
    Auth,
    /// The provider refused the request by its policy.
    Policy,
    /// The provider is rate-limiting.
    RateLimit,
    /// The model endpoint is unreachable.
    Connection,
    /// Any other provider failure.
    Provider,
    /// The engine could not take a turn or a command, or lost a turn.
    EngineUnreachable,
    /// The engine was draining, restarting or not up yet and did not take a turn or a command
    /// within the hold of the engine thread (ADR-0033, amendment of 2026-12-06).
    EngineRestarting,
    /// The local model gateway refused the turn because it is busy, after the engine's resends.
    GatewayBusy,
    /// The turn failed with a transient gateway error (`unavailable`, `overloaded` other than
    /// qb's busy answer) after the engine's resends of the step.
    Transient,
}

/// The Russian of [`FailureReply::EngineRestarting`], a locale file.
const RESTARTING_RU: &str = include_str!("restarting.ru.txt");
/// The Russian of [`FailureReply::GatewayBusy`], a locale file.
const GATEWAY_BUSY_RU: &str = include_str!("gateway_busy.ru.txt");
/// The Russian of [`FailureReply::Transient`], a locale file.
const TRANSIENT_RU: &str = include_str!("transient.ru.txt");

impl FailureReply {
    /// The reply's text in `language`.
    pub fn text(self, language: Language) -> &'static str {
        match (self, language) {
            (Self::Auth, Language::Ru) => {
                "⚠️ Модель не подключена: вход в qb не выполнен. Выполните на сервере под учётной \
                 записью установки:\n\
                 `qb login --config $HOME/.config/qb/gateway.toml anthropic-1`\n\
                 `XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user reload qb-gateway.service`\n\
                 Проверка: `paseka doctor`"
            }
            (Self::Auth, Language::En) => {
                "⚠️ The model is not connected: qb is not signed in. Run on the server as the \
                 install account:\n\
                 `qb login --config $HOME/.config/qb/gateway.toml anthropic-1`\n\
                 `XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user reload qb-gateway.service`\n\
                 Check: `paseka doctor`"
            }
            (Self::Policy, Language::Ru) => {
                "⚠️ Провайдер модели отклонил запрос. Исходную ошибку провайдера я в чат не \
                 вывожу; подробности в логах шлюза, или попробуйте переформулировать."
            }
            (Self::Policy, Language::En) => {
                "⚠️ The model provider rejected the request. I kept the raw provider error out of \
                 chat; check gateway logs for details or try rephrasing."
            }
            (Self::RateLimit, Language::Ru) => {
                "⏱️ Провайдер модели ограничивает частоту запросов. Подождите немного и \
                 попробуйте ещё раз."
            }
            (Self::RateLimit, Language::En) => {
                "⏱️ The model provider is rate-limiting requests. Please wait a moment and try \
                 again."
            }
            (Self::Connection, Language::Ru) => {
                "⚠️ Сервер модели не отвечает: похоже, настроенный адрес модели не запущен или \
                 недоступен."
            }
            (Self::Connection, Language::En) => {
                "⚠️ The model server is not responding — it looks like the configured model \
                 endpoint is not running or is unreachable."
            }
            (Self::Provider, Language::Ru) => {
                "⚠️ Провайдер модели не ответил и после повторных попыток. Подробности ошибки \
                 я в чат не вывожу; смотрите логи шлюза."
            }
            (Self::Provider, Language::En) => {
                "⚠️ The model provider failed after retries. I kept raw provider details out of \
                 chat; check gateway logs for diagnostics."
            }
            (Self::EngineUnreachable, Language::Ru) => {
                "⚠️ Движок Пасеки недоступен. Проверьте на сервере: `paseka doctor`"
            }
            (Self::EngineUnreachable, Language::En) => {
                "⚠️ The paseka engine is unreachable. Check on the server: `paseka doctor`"
            }
            (Self::EngineRestarting, Language::Ru) => RESTARTING_RU.trim_end(),
            (Self::EngineRestarting, Language::En) => {
                "⏳ The paseka engine is restarting or unavailable, so this message did not reach \
                 it. Send it again in a minute; if this repeats, run `paseka doctor` on the server."
            }
            (Self::GatewayBusy, Language::Ru) => GATEWAY_BUSY_RU.trim_end(),
            (Self::GatewayBusy, Language::En) => {
                "⏳ The local model gateway is busy with other requests, so this message got no \
                 answer. Send it again in a minute."
            }
            (Self::Transient, Language::Ru) => TRANSIENT_RU.trim_end(),
            (Self::Transient, Language::En) => {
                "⚠️ Could not answer: the connection to the model broke several times in a row. \
                 It is a temporary provider failure; send the message again in a minute."
            }
        }
    }
}

const AUTH: &[&str] = &[
    "provider authentication failed",
    "incorrect api key",
    "invalid api key",
    "!401!",
];

const POLICY: &[&str] = &[
    "cybersecurity risk",
    "security policy",
    "safety policy",
    "policy violation",
    "violate",
    "violation",
    "blocked because",
    "blocked by",
    "blocked under",
    "request blocked",
    "request rejected",
    "request was blocked",
    "request was rejected",
    "disallowed",
    "moderation",
];

const RATE_LIMIT: &[&str] = &[
    "rate limit",
    "rate-limited",
    "!429!",
    "quota",
    "usage limit",
];

const CONNECTION: &[&str] = &[
    "connection~error",
    "connection~timeout",
    "connect~error",
    "connect~timeout",
    "connection refused",
    "connection reset",
    "connection aborted",
    "actively refused",
    "winerror 10061",
    "errno 111",
    "no route to host",
    "network is unreachable",
    "cannot connect",
    "failed to establish",
    "could not connect",
];

/// The markers a provider failure starts with.
const SHAPE: &[&str] = &[
    "api call failed",
    "api failed",
    "provider authentication failed",
    "non-retryable error",
    "rate limited after # retries",
    "error code~:",
    "http~@@@!",
    "incorrect api key",
    "invalid api key",
    "connection refused",
    "connection reset",
    "connection aborted",
    "actively refused",
    "winerror 10061",
    "errno 111",
    "all connection attempts failed",
];

/// The markers of [`SHAPE`] that may follow one `\w+\.` qualifier, as in `httpx.ConnectError`.
const QUALIFIED_SHAPE: &[&str] = &[
    "api~connection~error",
    "api~connection~timeout",
    "connection~error",
    "connection~timeout",
    "connect~error",
    "connect~timeout",
];

/// A failure longer than this many characters is taken for prose.
const SHAPE_MAX_CHARS: usize = 400;
/// A failure with more newlines than this is taken for prose.
const SHAPE_MAX_NEWLINES: usize = 4;

/// The category reply to the provider failure `text`: auth, provider policy, rate limit,
/// connection, else the generic one.
pub(super) fn reply(text: &str) -> FailureReply {
    let text = lowered(text);
    if found(&text, AUTH) {
        FailureReply::Auth
    } else if found(&text, POLICY) {
        FailureReply::Policy
    } else if found(&text, RATE_LIMIT) {
        FailureReply::RateLimit
    } else if found(&text, CONNECTION) {
        FailureReply::Connection
    } else {
        FailureReply::Provider
    }
}

/// Whether `text` is a provider failure envelope rather than an answer: short, and a failure
/// marker at its start behind at most non-word characters.
pub(super) fn looks_like_error(text: &str) -> bool {
    let body = text.trim_matches(is_space);
    if body.is_empty()
        || body.chars().count() > SHAPE_MAX_CHARS
        || body.matches('\n').count() > SHAPE_MAX_NEWLINES
    {
        return false;
    }
    let body = lowered(body);
    let Some(start) = body.iter().position(|&c| is_word(c)) else {
        return false;
    };
    if SHAPE.iter().any(|p| matches_at(&body, start, p)) {
        return true;
    }
    let word_end = body[start..]
        .iter()
        .position(|&c| !is_word(c))
        .map_or(body.len(), |n| start + n);
    let qualified = (body.get(word_end) == Some(&'.')).then_some(word_end + 1);
    [Some(start), qualified]
        .into_iter()
        .flatten()
        .any(|at| QUALIFIED_SHAPE.iter().any(|p| matches_at(&body, at, p)))
}

fn lowered(text: &str) -> Vec<char> {
    text.chars().flat_map(char::to_lowercase).collect()
}

fn found(text: &[char], patterns: &[&str]) -> bool {
    (0..=text.len()).any(|at| patterns.iter().any(|p| matches_at(text, at, p)))
}

/// Whether `pattern` in the module's notation matches `text` from index `at`. Each run is
/// greedy without backtracking, which is exact for these patterns: no run is followed by a
/// character it could also take.
fn matches_at(text: &[char], mut at: usize, pattern: &str) -> bool {
    let run = |at: &mut usize, class: fn(char) -> bool| {
        let from = *at;
        while text.get(*at).is_some_and(|&c| class(c)) {
            *at += 1;
        }
        *at - from
    };
    for p in pattern.chars() {
        let ok = match p {
            ' ' => run(&mut at, is_space) > 0,
            '~' => {
                run(&mut at, is_space);
                true
            }
            '#' => run(&mut at, |c| c.is_ascii_digit()) > 0,
            '@' => {
                let digit = text.get(at).is_some_and(char::is_ascii_digit);
                at += 1;
                digit
            }
            '!' => {
                let before = at.checked_sub(1).and_then(|i| text.get(i));
                before.is_some_and(|&c| is_word(c)) != text.get(at).is_some_and(|&c| is_word(c))
            }
            c => {
                let same = text.get(at) == Some(&c);
                at += 1;
                same
            }
        };
        if !ok {
            return false;
        }
    }
    true
}
