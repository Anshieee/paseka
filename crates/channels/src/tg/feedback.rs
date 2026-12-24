//! `/bug`, `/feedback` and `/insights` (ADR-0127, ADR-0134): `paseka-tg` answers them by running
//! `paseka-feedback` from its own directory, never from `PATH`, on a thread of their own so a
//! draft never holds up the updates. The model takes no part: no turn starts, and the hash the
//! owner sends back is what `paseka-feedback approve` checks against the bytes it showed.
//! `/feedback send <hash>` approves, then uploads to the project's intake (ADR-0137); when that
//! fails or the endpoint is off, the approved file comes to the chat as in phase 1.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;

use paseka_contracts::config::Language;

use super::outbound::Outbox;
use crate::ingress::FeedbackRequest;

/// Longest reply text, under Telegram's 4,096 characters of a message.
const REPLY_CHARS: usize = 3800;

/// The `paseka-feedback` beside this binary.
fn binary() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("paseka-feedback"))
}

/// Runs `paseka-feedback` with `args`: its stdout on success, else its stderr's line.
fn run(args: &[&str]) -> Result<String, String> {
    let bin = binary().ok_or("paseka-feedback: own executable path unknown")?;
    let out = Command::new(&bin)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {}: {e}", bin.display()))?;
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_owned();
    if out.status.success() {
        Ok(text(&out.stdout))
    } else {
        Err(text(&out.stderr))
    }
}

fn cut(text: &str) -> String {
    if text.chars().count() <= REPLY_CHARS {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(REPLY_CHARS).collect();
    out.push('…');
    out
}

/// The Russian of [`undelivered`] with `{why}` and `{hash}`, a locale file.
const UNDELIVERED_RU: &str = include_str!("feedback.ru.txt");

/// What `paseka-feedback upload` says when `feedback.endpoint` is off.
const ENDPOINT_OFF: &str = "feedback.endpoint is off";

/// The reply after a failed upload: one line in `language` that the document did not reach the
/// developers, that the file can be forwarded by hand and that the command tries again, then the
/// text `export` printed. With the endpoint off (`why` is `None`) only `export`'s text, as in
/// phase 1.
fn undelivered(export_text: &str, why: Option<&str>, hash: &str, language: Language) -> String {
    let Some(why) = why else {
        return export_text.to_owned();
    };
    let why = why.strip_prefix("paseka-feedback: ").unwrap_or(why);
    let line = match language {
        Language::Ru => UNDELIVERED_RU
            .trim_end()
            .replace("{hash}", hash)
            .replace("{why}", why),
        Language::En => format!(
            "Could not deliver it to the developers ({why}). You can forward the file below by hand; /feedback send {hash} tries again."
        ),
    };
    if export_text.is_empty() {
        line
    } else {
        format!("{line}\n{export_text}")
    }
}

/// The path `export` printed on its first line, and the rest of its text.
fn export_parts(out: &str) -> (String, String) {
    let mut lines = out.lines();
    let path = lines.next().unwrap_or_default().to_owned();
    (path, lines.collect::<Vec<_>>().join("\n"))
}

/// The reply of `request`, sent to `chat_id` in reply to `message_id`, in `language`.
fn answer(
    outbox: &Outbox,
    chat_id: i64,
    message_id: i64,
    request: &FeedbackRequest,
    language: Language,
) {
    let reply = |text: String| {
        if let Err(e) = outbox.plain(chat_id, Some(message_id), cut(&text), None) {
            eprintln!("paseka-tg: feedback reply to chat {chat_id} dropped: {e}");
        }
    };
    let failed = |e: String| format!("paseka-feedback: {e}");
    match request {
        FeedbackRequest::Bug(words) => {
            let mut args = vec!["mark", "--kind", "bug"];
            if let Some(w) = words {
                args.extend(["--comment", w.as_str()]);
            }
            let drafted = run(&args).and_then(|_| run(&["draft", "latest"]));
            reply(drafted.unwrap_or_else(failed));
        }
        FeedbackRequest::Digest => reply(run(&["digest"]).unwrap_or_else(failed)),
        FeedbackRequest::Insights(days) => {
            let days = days.unwrap_or(7).to_string();
            reply(run(&["insights", &days]).unwrap_or_else(failed));
        }
        FeedbackRequest::No(hash) => reply(run(&["reject", hash]).unwrap_or_else(failed)),
        FeedbackRequest::Send(hash) => {
            if let Err(e) = run(&["approve", hash]) {
                reply(failed(e));
                return;
            }
            // `upload` prints its own thanks in the install language, with the issue link only
            // when `feedback.issue_link` is on.
            let why = match run(&["upload", hash]) {
                Ok(out) => {
                    reply(out);
                    return;
                }
                Err(e) if e.contains(ENDPOINT_OFF) => None,
                Err(e) => Some(e),
            };
            match run(&["export", hash]) {
                Ok(out) => {
                    let (path, text) = export_parts(&out);
                    reply(undelivered(&text, why.as_deref(), hash, language));
                    if !path.is_empty()
                        && let Err(e) = outbox.deliver(chat_id, None, format!("MEDIA:{path}"))
                    {
                        eprintln!("paseka-tg: feedback file to chat {chat_id} dropped: {e}");
                    }
                }
                Err(e) => reply(failed(e)),
            }
        }
        FeedbackRequest::Reaction { emoji, at_ms } => {
            let at = at_ms.to_string();
            if let Err(e) = run(&["mark", "--reaction", emoji, "--at", &at]) {
                eprintln!("paseka-tg: reaction mark dropped: {e}");
            }
        }
        FeedbackRequest::Usage => reply(
            "/feedback: the pending statistics; /feedback send <hash>: send it to the Paseka \
             developers (again after a failure); /feedback no <hash>; /bug [what went wrong]; \
             /insights [days]"
                .to_owned(),
        ),
    }
}

/// Answers `request` on a thread of its own, in `language`.
pub(super) fn spawn(
    outbox: &Outbox,
    chat_id: i64,
    message_id: i64,
    request: FeedbackRequest,
    language: Language,
) {
    let outbox = outbox.clone();
    let spawned = thread::Builder::new()
        .name("feedback".to_owned())
        .spawn(move || answer(&outbox, chat_id, message_id, &request, language));
    if let Err(e) = spawned {
        eprintln!("paseka-tg: feedback thread: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_upload_says_so_in_the_install_language_and_offers_the_retry() {
        let out = "/state/out/paseka-report-2026-11-30-0123abcd.json\nforward this file to the developers";
        let (path, text) = export_parts(out);
        assert_eq!(path, "/state/out/paseka-report-2026-11-30-0123abcd.json");
        assert_eq!(text, "forward this file to the developers");
        let why = "paseka-feedback: the intake at intake.example.org answered 500: x";
        let en = undelivered(&text, Some(why), "0123abcd", Language::En);
        assert_eq!(
            en,
            "Could not deliver it to the developers (the intake at intake.example.org answered 500: x). \
             You can forward the file below by hand; /feedback send 0123abcd tries again.\n\
             forward this file to the developers"
        );
        let ru = undelivered(&text, Some(why), "0123abcd", Language::Ru);
        assert!(!ru.contains("Could not deliver"), "{ru}");
        for part in ["500: x", "/feedback send 0123abcd", "\nforward this file"] {
            assert!(ru.contains(part), "{part}: {ru}");
        }
        assert!(!ru.contains(['{', '}']), "{ru}");
        // The endpoint off: phase 1's text alone.
        assert_eq!(undelivered(&text, None, "0123abcd", Language::En), text);
    }
}
