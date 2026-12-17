//! The Google source connectors of C11 (ADR-0191): stdio connectors that read the owner's Google
//! data read-only with the owner's `google` grant (ADR-0159 section 6) and put each record into
//! the archive through the runner.
//!
//! - [`gmail`]: `paseka-connector-gmail`, the owner's Gmail messages.
//! - [`google`]: the run's key, the token refresh and the registry entry they come from.
//! - [`guard`]: the read-only guard, the one place that decides which calls may be sent.
//! - [`broker`]: the run's network through the runner's broker.
//! - [`stdio`]: the C11 `Request` line and the `Line`s of a run.
//! - [`mime`]: the header fields and the plain text of a message.

#![forbid(unsafe_code)]

mod b64;
pub mod broker;
pub mod gmail;
pub mod google;
pub mod guard;
pub mod mime;
pub mod stdio;
