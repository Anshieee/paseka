//! The run of a registered custom connector without a recipe (ADR-0193 section 11): the wrapper
//! with `--explore` prints one line, and its listing is stored as data in `listing.json` of the
//! connector's state; the run then ends `internal` unexplored, never `ok`.

use std::io::Read as _;
use std::path::Path;
use std::process::Child;

use paseka_contracts::generated::c11::{Error, ErrorCode};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Stop, cursor};

/// The listing's file name in `<connectors.state>/<name>`.
const LISTING: &str = "listing.json";
/// Most bytes of the wrapper's line, its newline not counted.
const MAX_LISTING: u64 = 256 * 1024;
/// The message of the run that stored a listing.
const UNEXPLORED: &str = "unexplored: listing stored, no recipe";

/// The wrapper's line.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Line {
    Listing(Value),
    Error(Error),
}

/// Reads the wrapper's line from `child`'s stdout and stores its listing in `state_dir` with the
/// run's start `at`, replacing an older one; the run ends `internal` unexplored once it is
/// stored, or with the error the wrapper printed, `protocol` for a line over 256 KiB, or as its
/// unit ended for no line, and then nothing is stored.
pub(super) fn feed(child: &mut Child, state_dir: &Path, at: Option<f64>) -> Stop {
    drop(child.stdin.take());
    let Some(stdout) = child.stdout.take() else {
        return Stop::Protocol("no stdout pipe".to_owned());
    };
    let mut printed = Vec::new();
    if let Err(e) = stdout.take(MAX_LISTING + 2).read_to_end(&mut printed) {
        return Stop::Protocol(format!("stdout: {e}"));
    }
    if printed.is_empty() {
        return Stop::End(None);
    }
    let line = printed.strip_suffix(b"\n").unwrap_or(&printed);
    if u64::try_from(line.len()).unwrap_or(u64::MAX) > MAX_LISTING {
        return Stop::Protocol(format!(
            "too_large: the listing is over {MAX_LISTING} bytes, so none is stored"
        ));
    }
    match serde_json::from_slice(line) {
        Ok(Line::Error(error)) => Stop::Error(
            error.code.as_str().to_owned(),
            error.message,
            error.retry_after,
        ),
        Ok(Line::Listing(listing)) => {
            let stored = json!({"at": at, "listing": listing}).to_string();
            match cursor::replace(state_dir, LISTING, stored.as_bytes()) {
                Ok(()) => Stop::Error(
                    ErrorCode::Internal.as_str().to_owned(),
                    UNEXPLORED.to_owned(),
                    None,
                ),
                Err(e) => Stop::Archive(format!("{}: {e}", state_dir.join(LISTING).display())),
            }
        }
        Err(e) => Stop::Protocol(format!(
            "the wrapper's line is neither a listing nor an error: {e}"
        )),
    }
}
