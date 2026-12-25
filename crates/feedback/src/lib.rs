//! `paseka-feedback`: feedback and anonymous statistics (ADR-0127, ADR-0131).
//!
//! The crate reads the engine's event journal and the channel's marks into a local store of turns,
//! signals, cases and daily aggregates ([`collect`]), shows the owner their own use
//! ([`insights`]), builds the anonymous batch through the one outward allowlist ([`outward`],
//! [`batch`]) and bug reports through the guards of ADR-0127 section 8.5 ([`guard`], [`report`]),
//! offers an anonymous report of each new failure of a paseka unit ([`mod@unit`]), and lets nothing
//! leave but a document the owner approved by its sha256: by one HTTPS request
//! to the project's intake ([`upload`], the crate's one network code, ADR-0137) or as a file the
//! owner forwards ([`batch::export`]).

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::missing_errors_doc,
    clippy::too_many_lines,
    clippy::format_push_string,
    clippy::needless_pass_by_value,
    clippy::similar_names,
    reason = "counts and times are small non-negative numbers; every error is one line for the owner"
)]

pub mod batch;
pub mod collect;
pub mod config;
pub mod engine;
pub mod guard;
pub mod insights;
pub mod journal;
mod locale;
pub mod outward;
pub mod report;
pub mod spool;
pub mod store;
pub mod text;
pub mod time;
pub mod unit;
pub mod upload;

use std::fs::File;
use std::io::Read as _;

use sha2::{Digest as _, Sha256};

/// `bytes` as lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(char::from(DIGITS[usize::from(b >> 4)]));
        out.push(char::from(DIGITS[usize::from(b & 15)]));
    }
    out
}

/// The sha256 of `bytes` as 64 lowercase hex digits.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// 128 random bits from `/dev/urandom` as 32 lowercase hex digits.
pub fn random_id() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| format!("/dev/urandom: {e}"))?;
    Ok(hex(&bytes))
}

/// `text` cut to at most `max` characters.
pub fn cut(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}
