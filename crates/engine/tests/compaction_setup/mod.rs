//! A compressor on the fake gateway and the messages it compacts for the engine's tests. A test
//! crate uses it with `mod fake_gateway; mod compaction_setup;`.

#![allow(dead_code, reason = "each test crate uses its own part of the helpers")]

use std::time::Duration;

use paseka_civil::Zone;
use paseka_engine::compress::text::SUMMARY_PREFIX;
use paseka_engine::compress::{Compressor, Prune, Settings};
use paseka_engine::gateway::Client;
use paseka_engine::tools::redact::Redactor;
use paseka_engine::wire::c4g::{Block, Message, Role};
use serde_json::Value;

use crate::fake_gateway::{FakeGateway, text_block};

/// The deadline of a gateway call that answers.
const SLOW: Duration = Duration::from_secs(2);

/// The owner's message `text`.
pub(crate) fn user(text: &str) -> Message {
    Message {
        role: Role::User,
        content: vec![text_block(text)],
    }
}

/// The model's message of `content`.
pub(crate) fn assistant(content: Vec<Block>) -> Message {
    Message {
        role: Role::Assistant,
        content,
    }
}

/// The block `value`.
pub(crate) fn block(value: Value) -> Block {
    serde_json::from_value(value).unwrap()
}

/// The compaction's settings with neither the prune nor the structured summary.
pub(crate) fn settings() -> Settings {
    Settings {
        route: "compact".into(),
        timeout: Some(SLOW),
        max_tokens: 16_384,
        cache: None,
        protect_first_n: 3,
        protect_last_n: 20,
        target_ratio: 0.2,
        threshold: 0.3,
        threshold_tokens: Some(300_000),
        prune: Prune::OFF,
        structured_summary: false,
    }
}

/// A compressor with `settings` that asks `fake` for its summaries.
pub(crate) fn compressor_with(fake: &FakeGateway, settings: Settings) -> Compressor {
    Compressor::new(
        Client::new(fake.socket(), SLOW, SLOW),
        settings,
        Redactor { enabled: true },
        Zone::utc(),
    )
}

/// The summary in `messages`, from its prefix on.
pub(crate) fn summary_of(messages: &[Message]) -> String {
    let text = messages
        .iter()
        .map(paseka_engine::agent::text)
        .find(|t| t.contains(SUMMARY_PREFIX))
        .unwrap();
    text[text.find(SUMMARY_PREFIX).unwrap()..].to_owned()
}
