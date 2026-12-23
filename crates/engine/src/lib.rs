//! Own synchronous agent loop: tool loop, tools, sessions; all model calls go to the qb gateway.
//!
//! This crate talks to other modules only through `paseka-contracts` and the wire; see
//! `AGENTS.md` and `docs/dev/architecture/adr/0001-*.md`.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), warn(clippy::disallowed_methods))]

pub mod agent;
pub mod aim_explore;
pub mod aim_run;
pub mod aim_sources;
pub mod archive;
pub mod compress;
pub mod config;
pub mod day_summary;
pub mod events;
pub mod executor;
pub mod feedback;
pub mod garden;
pub mod gateway;
pub mod goals;
pub mod hive;
pub mod images;
pub mod jobs;
pub mod journal;
pub mod mcp;
pub mod night;
pub mod owner_turn;
mod plugin_host;
pub mod policy;
pub mod prompt;
pub mod provider_signals;
pub mod serve;
pub mod skills;
mod sort;
pub mod tools;
pub mod trace;
pub mod turn_tokens;
#[cfg(feature = "web")]
pub mod web;
pub mod weekly_limit;
pub mod window;
pub mod zone;

/// Wire types of the contracts this module speaks (`[package.metadata.paseka] contracts`).
pub mod wire {
    pub use paseka_contracts::generated::{c2, c4, c4g, c6, c7, c8, c10, c11, c12};
}
