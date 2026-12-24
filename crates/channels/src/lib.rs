//! Owner channels (Telegram first): ingress, coalescing, delivery.
//!
//! This crate talks to other modules only through `paseka-contracts` and the wire; see
//! `AGENTS.md` and `docs/dev/architecture/adr/0001-*.md`.

#![forbid(unsafe_code)]

pub mod alert;
pub mod bot_api;
mod c1;
pub mod c6;
pub mod connector;
pub mod ingress;
mod locale;
pub mod notify;
pub mod oauth;
pub mod render;
pub mod stt;
pub mod tg;
pub mod uds;

/// Wire types of the contracts this module speaks (`[package.metadata.paseka] contracts`).
pub mod wire {
    pub use paseka_contracts::generated::{c1, c6};
}
