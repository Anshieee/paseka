//! Garden: typed facts about the owner's life with a valid-time and a transaction-time axis,
//! provenance and expiry, and hybrid retrieval over them (C7). See `AGENTS.md` and ADR-0043.
//!
//! The shared vocabulary is [`model`], storage on SQLite is [`store`]; retrieval, the edge and
//! the C7 API build on them. [`matrix`] holds the daemon's vectors in memory, [`rerank`]
//! reorders the fused candidates, [`serve`] serves that API on the daemon's socket, [`worker`]
//! runs the daemon's background passes, [`second`] looks up a search miss and [`miss`]
//! publishes the misses it does not answer to the owner inbox, [`profile`] renders the pinned
//! core profile to its file, [`dated`] lists the facts that fall on the days of a range, [`people`] the people with the
//! owner's mark, `person` one person's card and facts, `summary` the summaries of people, [`places`] writes the places bed, [`places_search`] answers it,
//! [`places_import`] reads a places file into it and [`places_cli`] runs the secretary's commands
//! on it, both over C7 through [`places_wire`]. [`merge`] lists pairs of entities that may be one and [`namesakes`] the owner's namesakes. [`translit`] spells a name in ASCII so that its Latin and Cyrillic spellings meet, and [`morph`] stems Russian words so
//! that their forms meet.

#![forbid(unsafe_code)]

pub mod api;
pub mod client;
pub mod dated;
pub mod decisions;
pub mod edge;
pub mod embed;
pub mod eval;
pub mod judge;
pub mod matrix;
pub mod merge;
pub mod miss;
pub mod model;
pub mod morph;
pub mod namesakes;
pub mod people;
mod person;
pub mod places;
pub mod places_cli;
pub mod places_import;
pub mod places_search;
pub mod places_wire;
pub mod profile;
pub mod rerank;
pub mod search;
pub mod second;
pub mod serve;
mod sort;
pub mod store;
mod summary;
pub mod translit;
pub mod worker;

/// Wire types of the contracts this module speaks (`[package.metadata.paseka] contracts`).
pub mod wire {
    pub use paseka_contracts::generated::{c1, c7};
}
