//! The upload of approved documents to the project's intake (ADR-0137). The network itself is
//! the binary `paseka-feedback-upload` beside this one, run with exactly the approved bytes on its
//! standard input: this binary links no TLS and that one opens no store (ADR-0127 section 9.2).
//! Here: only an `approved` document goes, after [`batch::rebuilt`] passes again, and it becomes
//! `sent` only when the intake's answer names its sha256. Nothing here runs unless the owner ran
//! `upload` (or `/feedback send <hash>`).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::batch::{self, Doc};
use crate::config::{Endpoint, Settings};
use crate::store::Store;

/// Most characters of an answer quoted in an error.
pub const QUOTE_CHARS: usize = 300;

/// One delivered document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uploaded {
    /// The document, now `sent`.
    pub doc: Doc,
    /// The intake's id of it.
    pub id: String,
}

/// The `paseka-feedback-upload` beside this executable, never one from `PATH`.
pub fn helper() -> Result<PathBuf, String> {
    std::env::current_exe()
        .map(|exe| exe.with_file_name("paseka-feedback-upload"))
        .map_err(|e| format!("own executable path unknown: {e}"))
}

/// The first [`QUOTE_CHARS`] characters of an answer on one line.
pub fn quote(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes).replace(['\n', '\r'], " ");
    let text = text.trim();
    let mut out: String = text.chars().take(QUOTE_CHARS).collect();
    if text.chars().count() > QUOTE_CHARS {
        out.push('…');
    }
    out
}

/// Posts `doc`'s bytes to `endpoint` through `helper` and returns the intake's id of it.
///
/// # Errors
/// One line: the helper could not run or failed (no connection, an answer other than 200 or
/// 201), or the answer does not name this document's sha256.
pub fn post(helper: &Path, endpoint: &Endpoint, doc: &Doc) -> Result<String, String> {
    let host = &endpoint.host;
    let route = match doc.kind.as_str() {
        "report" => "report",
        "batch" => "batch",
        other => return Err(format!("unknown document kind {other}")),
    };
    let mut child = Command::new(helper)
        .args([endpoint.url.as_str(), route, doc.sha256.as_str()])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", helper.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        // A helper that exits early says why on its standard error.
        let _ = stdin.write_all(&doc.bytes);
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("{}: {e}", helper.display()))?;
    if !out.status.success() {
        return Err(format!("the intake at {host}: {}", quote(&out.stderr)));
    }
    let body = out.stdout;
    let answer: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|_| format!("the intake at {host} gave no JSON answer: {}", quote(&body)))?;
    if answer["sha256"].as_str() != Some(doc.sha256.as_str()) {
        return Err(format!(
            "the intake at {host} answered for another sha256: {}",
            quote(&body)
        ));
    }
    match answer["id"].as_str() {
        Some(id)
            if !id.is_empty()
                && id.len() <= 64
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') =>
        {
            Ok(id.to_owned())
        }
        _ => Err(format!(
            "the intake at {host} gave no usable id: {}",
            quote(&body)
        )),
    }
}

/// Uploads through `helper` the approved document whose sha256 starts with `prefix`, else every
/// approved one, oldest first; each delivered one becomes `sent` with the intake's id in the sent
/// log. Stops at the first failure: what was delivered before it, and the failure.
///
/// # Errors
/// Before anything runs: the endpoint is off, no document has the hash, the document is not
/// `approved`, or its stored bytes no longer pass [`batch::rebuilt`].
pub fn upload(
    store: &mut Store,
    settings: &Settings,
    prefix: Option<&str>,
    now_ms: i64,
    helper: &Path,
) -> Result<(Vec<Uploaded>, Option<String>), String> {
    let endpoint = settings.endpoint.as_ref().ok_or(
        "feedback.endpoint is off: nothing is uploaded; `paseka feedback export` writes the file to forward",
    )?;
    let docs = match prefix {
        Some(prefix) => {
            let doc = batch::find(&store.conn, prefix)?
                .ok_or_else(|| format!("no document has the hash {}", prefix.trim()))?;
            match doc.state.as_str() {
                "approved" => vec![doc],
                "sent" => return Err("that document was already sent".to_owned()),
                "pending" => {
                    return Err(
                        "that document is pending: approve it by its hash first; nothing was sent"
                            .to_owned(),
                    );
                }
                state => return Err(format!("that document is {state}; nothing was sent")),
            }
        }
        None => batch::approved(&store.conn)?,
    };
    for doc in &docs {
        batch::rebuilt(doc)?;
    }
    let mut done = Vec::new();
    for doc in docs {
        match post(helper, endpoint, &doc) {
            Ok(id) => {
                batch::record_upload(store, &doc, &endpoint.host, &id, now_ms)?;
                done.push(Uploaded {
                    doc: Doc {
                        state: "sent".to_owned(),
                        ..doc
                    },
                    id,
                });
            }
            Err(e) => return Ok((done, Some(e))),
        }
    }
    Ok((done, None))
}
