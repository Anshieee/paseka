// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! Labels of forwarded messages (`[Forwarded from <author>, dd.mm.yyyy HH:MM]` in the install
//! language) in the configured zone, with ` · <media>, M:SS` for a voice note, video note or audio file, and
//! the rendering of batches that mix forwarded and own chunks.

use std::path::PathBuf;

use paseka_civil::Zone;
use paseka_contracts::config::Language;

use super::prepare::format_duration;
use super::update::{Chat, Message, User};
use super::words::words;

fn person_label(user: &User) -> String {
    let name = user.full_name();
    let name = name.trim();
    match user.username.as_deref().filter(|u| !u.is_empty()) {
        Some(username) if name.is_empty() => format!("@{username}"),
        Some(username) => format!("{name} (@{username})"),
        None if name.is_empty() => format!("id {}", user.id),
        None => name.to_owned(),
    }
}

fn chat_label(chat: &Chat, signature: Option<&str>, language: Language) -> String {
    let title = chat
        .title
        .clone()
        .filter(|t| !t.is_empty())
        .or_else(|| chat.full_name());
    let username = chat.username.as_deref().filter(|u| !u.is_empty());
    let label = match (title, username) {
        (Some(title), Some(username)) => format!("{title} (@{username})"),
        (Some(title), None) => title,
        (None, Some(username)) => format!("@{username}"),
        (None, None) => format!("{} {}", words(language, "chat"), chat.id),
    };
    match signature.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sig) => format!("{label}, {} {sig}", words(language, "author")),
        None => label,
    }
}

/// ` · <media word>, M:SS` for a message carrying a voice note, video note or audio file;
/// empty otherwise.
fn media_suffix(message: &Message, language: Language) -> String {
    let (key, file) = if let Some(v) = &message.voice {
        ("voice", v)
    } else if let Some(v) = &message.video_note {
        ("video_note", v)
    } else if let Some(a) = &message.audio {
        ("audio", a)
    } else {
        return String::new();
    };
    let word = words(language, key);
    match file.duration {
        Some(d) => format!(" · {word}, {}", format_duration(d)),
        None => format!(" · {word}"),
    }
}

/// The label of a forwarded message in `language` (author, date and the media suffix of
/// [`media_suffix`]), `None` otherwise.
///
/// Reads `forward_origin` and falls back to the legacy `forward_*` fields.
pub(crate) fn forward_label(message: &Message, zone: &Zone, language: Language) -> Option<String> {
    let (author, date) = if let Some(origin) = &message.forward_origin {
        let kind = origin.kind.as_str();
        if !matches!(kind, "user" | "hidden_user" | "chat" | "channel") && origin.date.is_none() {
            return None;
        }
        let author = match kind {
            "user" => origin.sender_user.as_ref().map(person_label),
            "hidden_user" => origin.sender_user_name.clone().filter(|n| !n.is_empty()),
            "chat" => origin
                .sender_chat
                .as_ref()
                .map(|c| chat_label(c, origin.author_signature.as_deref(), language)),
            "channel" => origin
                .chat
                .as_ref()
                .map(|c| chat_label(c, origin.author_signature.as_deref(), language)),
            _ => None,
        };
        (author, origin.date)
    } else {
        let date = message.forward_date?;
        let author = if let Some(user) = &message.forward_from {
            Some(person_label(user))
        } else if let Some(name) = message
            .forward_sender_name
            .clone()
            .filter(|n| !n.is_empty())
        {
            Some(name)
        } else {
            message
                .forward_from_chat
                .as_ref()
                .map(|c| chat_label(c, message.forward_signature.as_deref(), language))
        };
        (author, Some(date))
    };
    let author = author.unwrap_or_else(|| words(language, "unknown_sender").to_owned());
    let media = media_suffix(message, language);
    let from = words(language, "forward_from");
    Some(match date {
        Some(date) => {
            let date = zone.local(date).dmy_hm();
            format!("{from} {author}, {date}{media}]")
        }
        None => format!("{from} {author}{media}]"),
    })
}

/// One message of a batched turn: whether it was forwarded, its text, and the paths of its
/// attachments, so that a transcript lands under its own message's label.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Chunk {
    pub(crate) forwarded: bool,
    pub(crate) text: String,
    pub(crate) paths: Vec<PathBuf>,
}

/// Text of a batch with at least one forwarded chunk: forwarded chunks keep their own label,
/// each run of own chunks is opened by the marker of the owner's own message in `language`; chunks
/// are joined by a blank line.
pub(crate) fn render_forward_batch(chunks: &[Chunk], language: Language) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut prev_forwarded: Option<bool> = None;
    for Chunk {
        forwarded, text, ..
    } in chunks
    {
        if text.is_empty() {
            continue;
        }
        if *forwarded {
            parts.push(text.clone());
        } else if prev_forwarded == Some(false) && !parts.is_empty() {
            if let Some(last) = parts.last_mut() {
                last.push('\n');
                last.push_str(text);
            }
        } else {
            parts.push(format!("{}\n{text}", words(language, "own_chunk")));
        }
        prev_forwarded = Some(*forwarded);
    }
    parts.join("\n\n")
}
