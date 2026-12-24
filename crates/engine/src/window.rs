// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! The context window of a route alias: `engine.routes.<alias>.context_length`, else the
//! default of the model the gateway pins to the alias, else none.

use std::ffi::OsString;
use std::fmt::Write as _;

use paseka_contracts::generated::c4g::RoutesAnswer;

use crate::config::{self, Config};

/// Context lengths in tokens of model families, each keyed by text a lowercase model id contains.
const DEFAULT_CONTEXT_LENGTHS: &[(&str, u64)] = &[
    ("claude-fable-5", 1_000_000),
    ("claude-fable", 1_000_000),
    ("claude-opus-5", 1_000_000),
    ("claude-sonnet-5", 1_000_000),
    ("claude-opus-4-8", 1_000_000),
    ("claude-opus-4.8", 1_000_000),
    ("claude-opus-4-7", 1_000_000),
    ("claude-opus-4.7", 1_000_000),
    ("claude-opus-4-6", 1_000_000),
    ("claude-sonnet-4-6", 1_000_000),
    ("claude-opus-4.6", 1_000_000),
    ("claude-sonnet-4.6", 1_000_000),
    ("claude", 200_000),
    ("gpt-5.6-luna", 1_050_000),
    ("gpt-5.6-terra", 1_050_000),
    ("gpt-5.6-sol", 1_050_000),
    ("gpt-5.5", 1_050_000),
    ("gpt-5.4-nano", 400_000),
    ("gpt-5.4-mini", 400_000),
    ("gpt-5.4", 1_050_000),
    ("gpt-5.3-codex-spark", 128_000),
    ("gpt-5.1-chat", 128_000),
    ("gpt-5", 400_000),
    ("gpt-4.1", 1_047_576),
    ("gpt-4", 128_000),
    ("gemini", 1_048_576),
    ("gemma-4", 256_000),
    ("gemma4", 256_000),
    ("gemma-4-31b", 256_000),
    ("gemma-3", 131_072),
    ("gemma", 8_192),
    ("deepseek-v4-pro", 1_000_000),
    ("deepseek-v4-flash", 1_000_000),
    ("deepseek-chat", 1_000_000),
    ("deepseek-reasoner", 1_000_000),
    ("deepseek", 128_000),
    ("llama", 131_072),
    ("qwen3.8-max", 1_000_000),
    ("qwen3.6-plus", 1_048_576),
    ("qwen3.7-plus", 1_048_576),
    ("qwen3-coder-plus", 1_000_000),
    ("qwen3-coder", 262_144),
    ("qwen3-max", 262_144),
    ("qwen", 131_072),
    ("minimax-m3", 1_000_000),
    ("minimax", 204_800),
    ("glm-5.2", 1_048_576),
    ("glm-5.2:free", 256_000),
    ("glm", 202_752),
    ("grok-composer", 200_000),
    ("grok-build-latest", 500_000),
    ("grok-build", 256_000),
    ("grok-code-fast", 256_000),
    ("grok-2-vision", 8_192),
    ("grok-4-fast", 2_000_000),
    ("grok-4.20", 2_000_000),
    ("grok-4.6", 500_000),
    ("grok-4.5", 500_000),
    ("grok-4.3", 1_000_000),
    ("grok-4", 256_000),
    ("grok-3", 131_072),
    ("grok-2", 131_072),
    ("grok", 131_072),
    ("kimi-k3", 1_048_576),
    ("kimi", 262_144),
    ("solar-open2", 262_144),
    ("solar-pro3", 131_072),
    ("solar-pro2", 65_536),
    ("solar-mini", 32_768),
    ("hy3-preview", 262_144),
    ("hy3", 262_144),
    ("x-preview-f", 1_048_576),
    ("ox-alpha", 1_048_576),
    ("nemotron-3.5-lightning", 1_000_000),
    ("nemotron", 131_072),
    ("laguna-s-2.1", 262_144),
    ("laguna-xs-2.1", 262_144),
    ("trinity", 262_144),
    ("elephant", 262_144),
    ("mimo-v2-pro", 1_048_576),
    ("mimo-v2.5-pro", 1_048_576),
    ("mimo-v2.5", 1_048_576),
    ("mimo-v2-omni", 262_144),
    ("mimo-v2-flash", 262_144),
];

/// The default context length of `model`: the value of the longest table key its lowercase id
/// contains, the earlier key on a tie; `None` when no key matches.
pub fn model_default(model: &str) -> Option<u64> {
    let model = model.to_lowercase();
    let mut best: Option<(&str, u64)> = None;
    for &(key, tokens) in DEFAULT_CONTEXT_LENGTHS {
        if model.contains(key) && best.is_none_or(|(longest, _)| key.len() > longest.len()) {
            best = Some((key, tokens));
        }
    }
    best.map(|(_, tokens)| tokens)
}

/// Where the context length of a route came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Its setting `engine.routes.<alias>.context_length`.
    Setting,
    /// The default of this model, which the gateway pins to the alias.
    Model(String),
}

/// The context length of route `alias` and its source: its setting, else the default of the
/// model `routes` names for the alias; `None` when neither gives one.
///
/// # Errors
/// [`config::Error`] for a setting that is not a positive integer or an alias with a `.`.
pub fn resolve(
    config: &Config,
    env: &dyn Fn(&str) -> Option<OsString>,
    alias: &str,
    routes: Option<&RoutesAnswer>,
) -> Result<Option<(u64, Source)>, config::Error> {
    if let Some(tokens) = config.route_positive(config::ROUTE_CONTEXT_LENGTH, alias, env)? {
        return Ok(Some((tokens, Source::Setting)));
    }
    let model = routes.and_then(|routes| pinned_model(routes, alias));
    Ok(model.and_then(|model| model_default(model).map(|t| (t, Source::Model(model.to_owned())))))
}

/// The model `routes` names for `alias`: its pinned model, or a ready chain route's first step;
/// `None` for a ladder route and an alias `routes` does not list.
pub fn pinned_model<'a>(routes: &'a RoutesAnswer, alias: &str) -> Option<&'a str> {
    routes
        .routes
        .iter()
        .find(|route| route.alias == alias)
        .and_then(|route| route.model.as_deref())
}

/// The line of the window of every alias `routes` lists and of each of `configured` it does not,
/// ending with the aliases that have none; `routes` is the gateway's answer, or why it could not
/// be read, which leaves the settings alone.
pub fn line(
    config: &Config,
    env: &dyn Fn(&str) -> Option<OsString>,
    configured: &[&str],
    routes: Result<&RoutesAnswer, &str>,
) -> String {
    let mut aliases: Vec<&str> = routes
        .map(|answer| answer.routes.iter().map(|r| r.alias.as_str()).collect())
        .unwrap_or_default();
    for alias in configured {
        if !aliases.contains(alias) {
            aliases.push(alias);
        }
    }
    let mut text = String::from("paseka-engine windows:");
    if let Err(why) = routes {
        let _ = write!(text, " gateway unreachable ({why}), settings only;");
    }
    let mut missing = Vec::new();
    for (n, alias) in aliases.iter().enumerate() {
        let separator = if n == 0 { " " } else { ", " };
        let _ = match resolve(config, env, alias, routes.ok()) {
            Ok(Some((tokens, Source::Setting))) => {
                write!(text, "{separator}{alias} {tokens} (setting)")
            }
            Ok(Some((tokens, Source::Model(model)))) => {
                write!(text, "{separator}{alias} {tokens} ({model})")
            }
            Ok(None) => {
                missing.push(*alias);
                write!(text, "{separator}{alias} none")
            }
            Err(e) => {
                missing.push(*alias);
                write!(text, "{separator}{alias} none ({e})")
            }
        };
    }
    if missing.is_empty() {
        text.push_str("; every route has a window");
    } else {
        let _ = write!(text, "; without a window: {}", missing.join(", "));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::model_default;

    #[test]
    fn the_longest_contained_key_names_the_window() {
        for (model, want) in [
            ("claude-opus-5-6", Some(1_000_000)),
            ("claude-sonnet-5-6", Some(1_000_000)),
            ("claude-opus-5-5", Some(1_000_000)),
            ("claude-sonnet-5-5", Some(1_000_000)),
            ("claude-opus-4-8", Some(1_000_000)),
            ("claude-opus-4.8-20261001", Some(1_000_000)),
            ("Claude-Haiku-4-5", Some(200_000)),
            ("anthropic/claude-sonnet-4-5", Some(200_000)),
            ("gpt-5.4-mini", Some(400_000)),
            ("gpt-5.4", Some(1_050_000)),
            ("glm-5.2:free", Some(256_000)),
            ("model-a", None),
        ] {
            assert_eq!(model_default(model), want, "{model}");
        }
    }
}
