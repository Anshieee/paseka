//! The hive's board for the dashboard (ADR-0130, amendment of 2026-11-30; ADR-0145): the hive read
//! only through its long-lived reader `<hive_mcp.hive_command> reader` (`HIVE_CONFIG=hive_mcp.hive_config`,
//! the keys `paseka-hive-mcp` reads), asked over its stdin and stdout, so a read costs no process
//! start while somebody looks at the board, and stopped once nothing asked it for [`QUIET`]; the
//! CLI's `board --json`, `inspect` and `file` only while the hive has no reader. The board snapshot is kept for [`FRESH`]; and the plain views the client shows of
//! it: the agents' board in five columns, and Home's "done today" and "next" (held cards and the
//! next start of the owner's series from the board's `series`).
//!
//! Once there is a snapshot, every request is answered from it at once, however old it is, while
//! one background read refreshes it when it is older than [`FRESH`] (the answer says
//! `refreshing` and the snapshot's age); only the first request after a start waits, and
//! [`Board::warm`] reads the first snapshot before any request comes, by the CLI, so that no reader
//! runs until somebody looks.
//!
//! The hive decides where a card stands (`hive-py`, `api.board`); this module only splits the
//! hive's columns `in_progress` and `waiting` by the card's state and wait cause, and writes each
//! time as the install's wall time, so the client converts no epoch (ADR-0130 section 4).

mod reader;
mod view;

use std::time::Duration;

use serde_json::Value;

pub use self::reader::{
    Cli, FRESH, HiveCli, KEPT_ENV, MAX_STDERR, MAX_STDOUT, QUIET, READER_BACKOFF, TIMEOUT,
};
pub use self::view::{
    COLUMNS, HORIZON_S, MAX_ACTIONS, MAX_DONE, MAX_HOME, MAX_LINE, MAX_TEXT, card_view, column_of,
    columns, done_today, next,
};

/// The most characters of a card's report the card view gives (`file <id> REPORT.md`).
pub const MAX_REPORT: usize = 64 * 1024;

/// What gives the hive's board snapshot: the hive, or a stand-in in tests.
pub trait Board: Send + Sync {
    /// The hive's board (`api.board`, the CLI's `board --json`).
    ///
    /// # Errors
    /// One line saying why there is no snapshot.
    fn snapshot(&self) -> Result<Value, String>;

    /// Whether a newer snapshot is being read now, so the client asks again soon.
    fn refreshing(&self) -> bool {
        false
    }

    /// How old the snapshot [`Board::snapshot`] gave is; none when it is read for the request.
    fn age(&self) -> Option<Duration> {
        None
    }

    /// Reads the first snapshot in the background, so that no request waits for it.
    fn warm(&self) {}

    /// One card from the inside, read only: the hive's `inspect` of the card (its dashboard view)
    /// and, when the card's workspace has one, its `REPORT.md`; none for a card the hive does not
    /// know.
    ///
    /// # Errors
    /// One line saying why the card cannot be read.
    fn card(&self, id: &str) -> Result<Option<CardRead>, String> {
        let _ = id;
        Err("this board reads no single card".into())
    }
}

/// What the hive gives of one card.
#[derive(Debug, Clone, PartialEq)]
pub struct CardRead {
    /// The card's `inspect` snapshot.
    pub inspect: Value,
    /// Its `REPORT.md` as `file <id> REPORT.md` gives it, none when the card has no report file.
    pub report: Option<Value>,
}

/// Whether `id` is a hive card's id: `h_` and 4 to 32 lowercase hex digits.
pub fn card_id(id: &str) -> bool {
    id.strip_prefix("h_").is_some_and(|hex| {
        (4..=32).contains(&hex.len())
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_id_is_h_and_hex() {
        assert!(card_id("h_2be7846a"));
        assert!(card_id("h_0000"));
        for bad in [
            "",
            "h_",
            "h_xyz1",
            "h_ABCD",
            "2be7846a",
            "h_2be7846a/..",
            "h_00 1",
            "h_123",
        ] {
            assert!(!card_id(bad), "{bad}");
        }
    }
}
