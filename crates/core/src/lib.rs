//! Core of the ecosystem: owner inbox and events (C1), module registry, config, notify fallback, MCP facade (C2), `paseka` CLI, source connectors' runner (C11), product plugins' host (C12).
//!
//! This crate talks to other modules only through `paseka-contracts` and the wire; see
//! `AGENTS.md` and `docs/dev/architecture/adr/0001-*.md`.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), warn(clippy::disallowed_methods))]

pub mod c6;
pub mod cli;
pub mod config;
pub mod connectors;
pub mod deliver;
pub mod doctor;
mod http_head;
pub mod inbox;
pub mod plugins;
pub mod prompt;
pub mod reconcile;
#[cfg(test)]
mod scratch;
pub mod serve;
pub mod status;
pub mod unit_failed;

/// Generated wire types of C1, C2 and C6, three of the contracts this module speaks
/// (`[package.metadata.paseka] contracts`); its code reaches the others from `paseka_contracts`.
pub mod wire {
    pub use paseka_contracts::generated::{c1, c2, c6};
}
