//! The Google source connectors of C11 (ADR-0191): stdio connectors that read the owner's Google
//! data through the runner's broker, which holds the owner's `google` grant (ADR-0159 section 6)
//! and sends only the reads a background run may make, and put each record into the archive
//! through the runner.
//!
//! - [`gmail`]: `paseka-connector-gmail`, the owner's Gmail messages.
//! - [`calendar`]: `paseka-connector-calendar`, the events of the owner's primary calendar.
//! - [`broker`]: the run's calls through the runner's broker.
//! - [`stdio`]: the C11 `Request` line and the `Line`s of a run.
//! - [`mime`]: the header fields and the plain text of a message.
//! - [`times`]: the times given to cancellations without one, kept between runs.

#![forbid(unsafe_code)]

mod b64;
pub mod broker;
pub mod calendar;
pub mod gmail;
pub mod mime;
pub mod stdio;
pub mod times;
