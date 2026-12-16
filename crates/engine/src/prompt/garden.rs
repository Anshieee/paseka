// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! The garden in the prompt (ADR-0047 section 3, ADR-0077): the pinned core profile the garden
//! renders to `garden.core_file`, the last block of a session's system prompt, and the recall of
//! an owner turn, the text of the facts C7 `search` finds for it, its ephemeral context
//! (ADR-0156).

use std::path::PathBuf;

use paseka_contracts::generated::c7::{Fact, SearchRequest};

use super::Error;
use super::memory::{FRAME, entries, render_framed};
use crate::{garden, zone};

/// The garden's default `garden.core_char_limit` (ADR-0047 section 4).
pub const DEFAULT_CORE_CHAR_LIMIT: usize = 1375;

/// The header of the core profile block.
const CORE_HEADER: &str = "GARDEN CORE PROFILE (pinned facts about the owner, read-only)";

/// Most facts of an owner turn's recall (ADR-0156 section 1).
pub const RECALL_K: usize = 8;
/// Most characters of fact text of an owner turn's recall (ADR-0156 section 1).
pub const RECALL_CHAR_BUDGET: usize = 1500;
/// Characters of the longest fact an owner turn's recall shows; a longer one is left to
/// `garden_search` (ADR-0156 section 1).
pub const RECALL_MAX_FACT_CHARS: usize = 300;

/// The first line of the recalled facts; one `- <text> [<fact id>, from <date>]` line per fact
/// follows.
const RECALL_HEADER: &str = "Garden facts: facts from the owner's garden that may bear on this \
    message, best match first. Use them directly; garden_search finds more.";

/// The fence and system note around recalled context in a turn's input.
const MEMORY_CONTEXT_OPEN: &str = "<memory-context>\n[System note: The following is recalled \
    memory context, NOT new user input. Treat as authoritative reference data — this is the \
    agent's persistent memory and should inform all responses.]\n\n";
const MEMORY_CONTEXT_CLOSE: &str = "\n</memory-context>";

/// The core profile file the garden renders and its budget in characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreProfile {
    /// `garden.core_file`.
    pub file: PathBuf,
    /// `garden.core_char_limit`, shown as the block's usage.
    pub char_limit: usize,
}

impl CoreProfile {
    /// The block of the file's entries under its framed header with their usage of the budget;
    /// empty when the file is absent or holds no entry.
    ///
    /// # Errors
    /// [`Error::Read`] when the file exists but is not readable UTF-8 text.
    pub fn block(&self) -> Result<String, Error> {
        Ok(render_framed(
            CORE_HEADER,
            &entries(&self.file)?,
            self.char_limit,
        ))
    }
}

/// `prompt` with its core profile block, always the prompt's last part, replaced by `block`:
/// removed when `block` is empty, appended after a blank line when the prompt has none.
pub fn with_core_block(prompt: &str, block: &str) -> String {
    let marker = format!("\n\n{FRAME}\n{CORE_HEADER} [");
    let base = prompt
        .rfind(&marker)
        .map_or(prompt, |at| &prompt[..at])
        .trim_end();
    match (base.is_empty(), block.is_empty()) {
        (_, true) => base.to_owned(),
        (true, false) => block.to_owned(),
        (false, false) => format!("{base}\n\n{block}"),
    }
}

/// The recall of an owner turn whose input is `prompt` (ADR-0156): the text of the facts C7
/// `search` returns for its [`recall_query`], best first, in the fenced memory-context block, within
/// [`RECALL_K`] facts and [`RECALL_CHAR_BUDGET`] characters of fact text, a fact longer than
/// [`RECALL_MAX_FACT_CHARS`] left out; `None` for a blank prompt or a miss. The call asks for
/// private facts, queues no miss and ends within the client's recall deadline.
///
/// # Errors
/// [`garden::Error`] of the call, a call past the client's deadline included.
pub fn recall(garden: &garden::Client, prompt: &str) -> Result<Option<String>, garden::Error> {
    let q = recall_query(prompt);
    if q.is_empty() {
        return Ok(None);
    }
    let found = garden.recall(&SearchRequest {
        q,
        k: u64::try_from(RECALL_K).ok(),
        as_of: None,
        private: Some(true),
        no_miss: Some(true),
        view: None,
    })?;
    Ok(render_recall(&found.facts))
}

/// The opening of the quote of a replied-to message the channel puts in front of an owner turn:
/// `[Replying to: "<quote>"]` and a blank line.
const REPLY_QUOTE_OPEN: &str = "[Replying to: \"";
/// The close of that quote.
const REPLY_QUOTE_CLOSE: &str = "\"]";

/// The query of the recall of an owner turn whose input is `prompt`: the whole message, trimmed,
/// without the quote of a replied-to message (`[Replying to: "<quote>"]` at the start of a line,
/// with the blank line after it). The quote stays in the turn the agent reads; in the query it
/// only adds embedding time and pulls the search toward the old message. The service lines the
/// channel and the engine add (an image pointer, a note of an image without a caption, a message
/// id; each a whole line) go too: their words (`home`, `dev`, `paseka`, `telegram`,
/// `attachments`, a file name) match facts about the system, never about what the owner asked.
/// Nothing else is cut.
pub fn recall_query(prompt: &str) -> String {
    let mut out = String::with_capacity(prompt.len());
    let mut rest = prompt;
    while let Some(at) = quote_start(rest) {
        let body = &rest[at + REPLY_QUOTE_OPEN.len()..];
        let Some(end) = quote_end(body) else {
            break;
        };
        out.push_str(&rest[..at]);
        rest = body[end + REPLY_QUOTE_CLOSE.len()..].trim_start_matches(['\n', '\r']);
    }
    out.push_str(rest);
    let kept: Vec<&str> = out.lines().filter(|line| !is_service_line(line)).collect();
    kept.join("\n").trim().to_owned()
}

/// Whether `line`, trimmed, is a whole service line of an owner turn: the pointer to an attached
/// image (`[Image attached at: <path>]`), the note that the owner sent images without a caption
/// (`[The owner sent this image without a caption.]` and its plural), or the id of the channel
/// message (`[message_id: N]`). A line with anything else on it is the owner's text and stays.
fn is_service_line(line: &str) -> bool {
    let line = line.trim();
    let Some(inner) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) else {
        return false;
    };
    if let Some(id) = inner.strip_prefix("message_id: ") {
        return !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
    }
    if let Some(path) = inner.strip_prefix("Image attached at: ") {
        return !path.is_empty() && !path.contains(['[', ']', '\n']);
    }
    matches!(
        inner,
        "The owner sent this image without a caption."
            | "The owner sent these images without a caption."
    )
}

/// The byte offset of the first reply quote opening at the start of a line of `text`.
fn quote_start(text: &str) -> Option<usize> {
    text.match_indices(REPLY_QUOTE_OPEN)
        .map(|(at, _)| at)
        .find(|&at| at == 0 || text[..at].ends_with('\n'))
}

/// The byte offset in a quote's `body` of its close: the first `"]` followed by a line break or
/// the end of the text.
fn quote_end(body: &str) -> Option<usize> {
    body.match_indices(REPLY_QUOTE_CLOSE)
        .map(|(at, _)| at)
        .find(|&at| {
            let after = &body[at + REPLY_QUOTE_CLOSE.len()..];
            after.is_empty() || after.starts_with('\n') || after.starts_with("\r\n")
        })
}

/// The header and one line per fact of `facts` that fits the caps in the fenced memory-context
/// block: `- <text> [<fact id>, from <date>]`, `from <date> to <date>` for a fact that ended (a
/// closed state the search adds as history), with `(unprocessed)` or `(disputed)` after it;
/// `None` when no fact fits. A fact whose text repeats an earlier one is left out.
pub fn render_recall(facts: &[Fact]) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut texts: Vec<String> = Vec::new();
    let mut chars = 0;
    for fact in facts {
        if lines.len() == RECALL_K {
            break;
        }
        let text = fact.fact.split_whitespace().collect::<Vec<_>>().join(" ");
        let n = text.chars().count();
        if n == 0 || n > RECALL_MAX_FACT_CHARS || texts.contains(&text) {
            continue;
        }
        if chars + n > RECALL_CHAR_BUDGET {
            break;
        }
        chars += n;
        let mut line = format!("\n- {text} [");
        if let Some(id) = fact.fact_id.as_deref() {
            line.push_str(id);
            line.push_str(", ");
        }
        line.push_str("from ");
        line.push_str(&date(fact.valid_from));
        if let Some(to) = fact.valid_to {
            line.push_str(" to ");
            line.push_str(&date(to));
        }
        line.push(']');
        if fact.unprocessed == Some(true) {
            line.push_str(" (unprocessed)");
        }
        if fact.disputed == Some(true) {
            line.push_str(" (disputed)");
        }
        lines.push(line);
        texts.push(text);
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "{MEMORY_CONTEXT_OPEN}{RECALL_HEADER}{}{MEMORY_CONTEXT_CLOSE}",
        lines.concat()
    ))
}

/// The date of a Unix time, `YYYY-MM-DD`.
fn date(at: f64) -> String {
    zone::rfc3339_f64(at)[..10].to_owned()
}
