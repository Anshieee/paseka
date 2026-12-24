//! Stash level 1 (ADR-0128): the owner's secrets, typed into a one-time Telegram form and used by
//! the assistant without their values reaching the conversation.
//!
//! - [`form`]: the server side of the form protocol v1. `paseka-tg` makes a one-time link with a
//!   fresh P-256 key, the page seals the secret to that key, and [`form::Forms::open`] opens the
//!   payload `Telegram.WebApp.sendData` delivered, once.
//! - [`store`]: the secrets at rest under a directory the caller names, each value sealed with
//!   AES-256-GCM under the key file beside it.
//! - [`placeholders`]: the `{{secret:NAME}}` references the engine replaces at execution time.
//! - [`connectors`]: the connector registry, the services whose credentials live here
//!   (ADR-0159).
//! - [`oauth`]: an OAuth connector's client, its grant, its consent page and the form encoding of
//!   its calls (ADR-0159 section 6).
//! - [`r2`]: the R2 backup target that `paseka-tg` derives from the Cloudflare token and
//!   `paseka-backup` reads (ADR-0163).
//!
//! The crate reads no environment or config and opens no socket: the caller hands it the
//! directory and the values ([`default_dir`] takes the variables as arguments).

#![cfg_attr(not(test), warn(clippy::disallowed_methods))]

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

// Public for the fuzz target `stash_b64` (fuzz/), not an interface of the stash.
#[doc(hidden)]
pub mod b64;
pub mod connectors;
pub mod form;
pub mod oauth;
pub mod r2;
pub mod store;

pub use form::{Forms, NewLink, Secret};
pub use store::{Entry, Store, StoreError};

/// The directory of the stash under the state home (`$XDG_STATE_HOME`, else
/// `$HOME/.local/state`): beside the attachments of `paseka-tg`, its one writer.
pub const STATE_SUBDIR: &str = "paseka/telegram/stash";
/// Most characters of a name.
pub const MAX_NAME_CHARS: usize = 64;
/// Most characters of a comment.
pub const MAX_COMMENT_CHARS: usize = 200;
/// Most bytes of a value (UTF-8).
pub const MAX_VALUE_BYTES: usize = 2048;
/// What opens a reference to a secret in a tool call.
pub const PLACEHOLDER_OPEN: &str = "{{secret:";
/// What closes it.
pub const PLACEHOLDER_CLOSE: &str = "}}";

/// The stash directory: [`STATE_SUBDIR`] under `state_home` (the value of `XDG_STATE_HOME`) when
/// it is absolute, else under `.local/state` of `home` (the value of `HOME`) when that is
/// absolute; `None` without either. `paseka-tg` and `paseka-engine` both resolve it this way
/// unless `stash.dir` names one, so a user unit and the system unit of one account agree.
pub fn default_dir(state_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    let state = match absolute(state_home) {
        Some(state) => state.to_path_buf(),
        None => absolute(home)?.join(".local/state"),
    };
    Some(state.join(STATE_SUBDIR))
}

/// `value` as a path when it is absolute.
fn absolute(value: Option<&OsStr>) -> Option<&Path> {
    value.map(Path::new).filter(|p| p.is_absolute())
}

/// Which field of a secret is invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    /// The name is not 1 to 64 letters, digits, `_`, `.` or `-`.
    Name,
    /// The comment is longer than 200 characters.
    Comment,
    /// The value is empty or longer than 2048 bytes.
    Value,
}

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Name => "the name must be 1 to 64 letters, digits, _, . or -",
            Self::Comment => "the comment is longer than 200 characters",
            Self::Value => "the value must be 1 to 2048 bytes",
        })
    }
}

impl std::error::Error for Invalid {}

/// Whether `c` may stand in a name: a Unicode letter or digit, `_`, `.` or `-`.
pub fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '-')
}

/// Whether `name` is 1 to [`MAX_NAME_CHARS`] characters of [`is_name_char`].
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= MAX_NAME_CHARS && name.chars().all(is_name_char)
}

/// Checks a secret: [`valid_name`], a comment of at most [`MAX_COMMENT_CHARS`] characters (empty
/// is fine) and a value of 1 to [`MAX_VALUE_BYTES`] bytes, which may hold newlines.
///
/// # Errors
/// The first field that fails, in that order.
pub fn validate(name: &str, comment: &str, value: &str) -> Result<(), Invalid> {
    if !valid_name(name) {
        return Err(Invalid::Name);
    }
    if comment.chars().count() > MAX_COMMENT_CHARS {
        return Err(Invalid::Comment);
    }
    if value.is_empty() || value.len() > MAX_VALUE_BYTES {
        return Err(Invalid::Value);
    }
    Ok(())
}

/// The reference `{{secret:NAME}}` to the secret `name`.
pub fn placeholder(name: &str) -> String {
    format!("{PLACEHOLDER_OPEN}{name}{PLACEHOLDER_CLOSE}")
}

/// One `{{secret:NAME}}` in a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placeholder<'a> {
    /// Byte offset of its first `{`.
    pub start: usize,
    /// Byte offset just past its last `}`.
    pub end: usize,
    /// The name it refers to.
    pub name: &'a str,
}

/// Every `{{secret:NAME}}` of `text` with a [`valid_name`], in order; a `{{secret:` not followed
/// by such a name and `}}` is left alone.
pub fn placeholders(text: &str) -> Vec<Placeholder<'_>> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(PLACEHOLDER_OPEN) {
        let start = from + at;
        let name_start = start + PLACEHOLDER_OPEN.len();
        let rest = &text[name_start..];
        let name_len = rest
            .char_indices()
            .find(|&(_, c)| !is_name_char(c))
            .map_or(rest.len(), |(i, _)| i);
        let name = &rest[..name_len];
        if valid_name(name) && rest[name_len..].starts_with(PLACEHOLDER_CLOSE) {
            let end = name_start + name_len + PLACEHOLDER_CLOSE.len();
            found.push(Placeholder { start, end, name });
            from = end;
        } else {
            from = start + 1;
        }
    }
    found
}

/// `text` with each `{{secret:NAME}}` replaced by what `each` gives for its name, or the first
/// error of `each`.
///
/// # Errors
/// The first error `each` returns.
pub fn substitute<E>(
    text: &str,
    mut each: impl FnMut(&str) -> Result<String, E>,
) -> Result<String, E> {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for p in placeholders(text) {
        out.push_str(&text[last..p.start]);
        out.push_str(&each(p.name)?);
        last = p.end;
    }
    out.push_str(&text[last..]);
    Ok(out)
}

/// `bytes` in lowercase hex.
pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    bytes
        .iter()
        .flat_map(|b| [DIGITS[usize::from(b >> 4)], DIGITS[usize::from(b & 15)]])
        .map(char::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_letters_digits_and_three_signs() {
        let (longest, too_long) = ("n".repeat(64), "n".repeat(65));
        for good in ["github_token", "a", "ключ.2-x", longest.as_str()] {
            assert!(valid_name(good), "{good}");
        }
        for bad in ["", "with space", "a/b", "a:b", "{x}", too_long.as_str()] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn a_secret_is_checked_field_by_field() {
        assert_eq!(validate("n", "", "v"), Ok(()));
        assert_eq!(validate("n", "", "line\nline"), Ok(()));
        assert_eq!(validate("n n", "", "v"), Err(Invalid::Name));
        assert_eq!(validate("n", &"c".repeat(201), "v"), Err(Invalid::Comment));
        assert_eq!(validate("n", &"к".repeat(200), "v"), Ok(()));
        assert_eq!(validate("n", "", ""), Err(Invalid::Value));
        assert_eq!(validate("n", "", &"v".repeat(2049)), Err(Invalid::Value));
        assert_eq!(validate("n", "", &"v".repeat(2048)), Ok(()));
    }

    #[test]
    fn placeholders_are_found_and_substituted() {
        let text = "a {{secret:x}} b {{secret:bad name}} {{secret:y.2}}{{secret:}} {{secret:z";
        let names: Vec<&str> = placeholders(text).iter().map(|p| p.name).collect();
        assert_eq!(names, ["x", "y.2"]);
        let out = substitute(text, |n| Ok::<_, ()>(format!("<{n}>"))).unwrap();
        assert_eq!(
            out,
            "a <x> b {{secret:bad name}} <y.2>{{secret:}} {{secret:z"
        );
        assert_eq!(substitute(text, |_| Err::<String, _>(7)), Err(7));
        assert_eq!(placeholder("x"), "{{secret:x}}");
    }

    #[test]
    fn the_directory_comes_from_the_state_home_else_home() {
        let dir = default_dir(Some(OsStr::new("/s")), Some(OsStr::new("/h")));
        assert_eq!(dir, Some(PathBuf::from("/s/paseka/telegram/stash")));
        let dir = default_dir(Some(OsStr::new("rel")), Some(OsStr::new("/h")));
        assert_eq!(
            dir,
            Some(PathBuf::from("/h/.local/state/paseka/telegram/stash"))
        );
        assert_eq!(default_dir(None, None), None);
        assert_eq!(default_dir(None, Some(OsStr::new("h"))), None);
    }

    #[test]
    fn an_invalid_field_is_named_with_its_limit() {
        for (invalid, text) in [
            (
                Invalid::Name,
                "the name must be 1 to 64 letters, digits, _, . or -",
            ),
            (
                Invalid::Comment,
                "the comment is longer than 200 characters",
            ),
            (Invalid::Value, "the value must be 1 to 2048 bytes"),
        ] {
            assert_eq!(invalid.to_string(), text);
        }
    }
}
