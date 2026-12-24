//! `paseka-api`: the one HTTP backend of the owner's clients (ADR-0126 section 5, ADR-0130): the
//! embedded web dashboard, its one-time login links and sessions, the core settings, and each
//! enabled plugin's views and `client` tools passed through the plugin host's client socket
//! unchanged, the core's prompts through the engine's C6 socket (ADR-0138), and the people through
//! the garden's C7 socket. It computes nothing a plugin computes.

pub mod assets;
pub mod board;
pub mod config;
pub mod engine;
pub mod gzip;
pub mod host;
pub mod http;
pub mod models;
pub mod people;
pub mod server;
pub mod session;
pub mod unix_http;
