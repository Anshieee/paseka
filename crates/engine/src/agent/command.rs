//! What the debug trace keeps of a `terminal` call besides its timing: a coarse class of the
//! command and the command itself, masked and cut (ADR-0092, amendment of 2026-12-15). A reader
//! of the trace sees which commands make the owner's turns slow.
//!
//! The text is the call's input as the model wrote it, before the references `{{secret:NAME}}`
//! are resolved (ADR-0128), so a stored value never reaches it; a value the model wrote in
//! the command anyway is masked by shape (the redaction of the tool results plus the flags
//! that take a credential). The event journal projects neither field.

use std::borrow::Cow;
use std::ops::Range;

use serde_json::{Map, Value};

use crate::tools::TERMINAL;
use crate::tools::redact::{Flags, Redactor, mask_credentials};
use crate::tools::{basename, shlex};

/// Longest `command` of a `tool` line, in characters, with its ellipsis.
pub(super) const COMMAND_CHARS: usize = 300;
/// How much of a command is masked before it is cut: more than the line keeps, so a credential
/// that starts before the cut is seen whole.
const SCAN_CHARS: usize = 4 * COMMAND_CHARS;
/// What replaces a credential.
const MASK: &str = "***";
/// Most commands a `bash -c` text nests when the class is looked for.
const MAX_NESTING: usize = 2;

/// The classes of a command, the `class` of a `tool` line.
#[cfg(test)]
pub(super) const CLASSES: [&str; 7] = ["ssh", "build", "git", "copy", "curl", "python", "other"];

/// Words that start a segment without being its command; the command follows.
const WRAPPERS: &[&str] = &[
    "sudo", "nice", "ionice", "time", "timeout", "env", "nohup", "exec", "command", "stdbuf",
    "setsid", "chrt", "doas",
];
/// Segments of setup that decide nothing about a command line's cost.
const SETUP: &[&str] = &[
    "cd", "export", "set", "unset", "source", ".", "umask", "true", ":", "pushd", "popd", "echo",
    "printf", "test", "[",
];
/// Shells whose `-c` text is a command line of its own.
const SHELLS: &[&str] = &["bash", "sh", "zsh", "dash", "ash"];
/// Words of a flag that make the value after it a credential.
const SECRET_WORDS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "token",
    "secret",
    "api-key",
    "apikey",
    "api_key",
    "credential",
    "bearer",
];

/// The `class` and the masked `command` of the call of `tool` with `input`; `None` for a tool
/// without a command or a call that carries none.
pub(super) fn describe(tool: &str, input: &Map<String, Value>) -> Option<(&'static str, String)> {
    if tool != TERMINAL {
        return None;
    }
    let command = input.get("command")?.as_str()?;
    Some((class_of(command), masked(command)))
}

/// The class of `command`: its first command that is not setup (`cd`, `export`, ...), looked up
/// by the word that names it; `other` when none matches.
pub(super) fn class_of(command: &str) -> &'static str {
    class_within(command, MAX_NESTING)
}

fn class_within(command: &str, nesting: usize) -> &'static str {
    let tokens = shlex::split(command, ";&|()", false)
        .unwrap_or_else(|| command.split_whitespace().map(str::to_owned).collect());
    let separator = |t: &String| t.chars().all(|c| ";&|()".contains(c));
    for segment in tokens.split(separator) {
        let Some((at, word)) = command_word(segment) else {
            continue;
        };
        if SETUP.contains(&word) {
            continue;
        }
        if nesting > 0 && SHELLS.contains(&word) {
            let text = segment[at + 1..]
                .windows(2)
                .find(|pair| pair[0].starts_with('-') && pair[0].contains('c'))
                .map(|pair| pair[1].as_str());
            if let Some(text) = text {
                return class_within(text, nesting - 1);
            }
        }
        return class_of_word(word, segment);
    }
    "other"
}

/// The index and the base name of the word of `segment` that names its command, past the
/// assignments of variables and the wrappers with their flags and numbers.
fn command_word(segment: &[String]) -> Option<(usize, &str)> {
    let mut wrapped = false;
    for (at, token) in segment.iter().enumerate() {
        if assignment(token) || (wrapped && (token.starts_with('-') || number(token))) {
            continue;
        }
        let word = basename(token);
        if WRAPPERS.contains(&word) {
            wrapped = true;
            continue;
        }
        return Some((at, word));
    }
    None
}

fn assignment(token: &str) -> bool {
    token.split_once('=').is_some_and(|(name, _)| {
        name.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// A count or a duration such as `19` or `30s`.
fn number(token: &str) -> bool {
    let digits = token.trim_end_matches(['s', 'm', 'h', 'd']);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

fn class_of_word(word: &str, segment: &[String]) -> &'static str {
    match word {
        "ssh" | "sshpass" | "sftp" | "autossh" | "mosh" => "ssh",
        "cargo" | "rustc" | "make" | "cmake" | "ninja" | "npm" | "npx" | "pnpm" | "yarn" | "go"
        | "gcc" | "g++" | "cc" | "c++" | "clang" | "clang++" | "mvn" | "gradle" | "bazel" => {
            "build"
        }
        "docker" | "podman" if segment.iter().any(|t| t == "build" || t == "buildx") => "build",
        "git" | "gh" => "git",
        "cp" | "rsync" | "scp" | "mv" => "copy",
        "curl" | "wget" | "http" | "https" => "curl",
        "uv" | "pytest" => "python",
        w if w.starts_with("python") || w.starts_with("pypy") || is_py_file(w) => "python",
        _ => "other",
    }
}

/// Whether the word is a Python file, whatever the case of its extension.
fn is_py_file(word: &str) -> bool {
    std::path::Path::new(word)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("py"))
}

/// `command` with its credentials replaced by [`MASK`], whitespace runs as one space and at most
/// [`COMMAND_CHARS`] characters.
pub(super) fn masked(command: &str) -> String {
    let head: String = command.chars().take(SCAN_CHARS).collect();
    let flat = head.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = mask_credential_flags(&flat);
    let text = mask_credentials(&text).replace("[REDACTED]", MASK);
    let text = Redactor { enabled: true }.sensitive_text(
        &text,
        Flags {
            force: true,
            redact_url_credentials: true,
            ..Flags::default()
        },
    );
    cut(&text, COMMAND_CHARS)
}

/// `text` of at most `limit` characters, the end of a longer one an ellipsis.
fn cut(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(limit - 1).collect();
    cut.push('…');
    cut
}

/// The words of `text` as byte ranges: split at blanks outside quotes, a backslash escaping the
/// next character.
fn words(text: &str) -> Vec<Range<usize>> {
    let (mut out, mut start, mut quote, mut escaped) = (Vec::new(), None, None, false);
    for (at, c) in text.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            escaped = true;
            start.get_or_insert(at);
        } else if let Some(open) = quote {
            if c == open {
                quote = None;
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
            start.get_or_insert(at);
        } else if c.is_whitespace() {
            if let Some(from) = start.take() {
                out.push(from..at);
            }
        } else {
            start.get_or_insert(at);
        }
    }
    if let Some(from) = start {
        out.push(from..text.len());
    }
    out
}

/// Whether `flag` (`--password`, `-token`, ...) names a credential.
fn secret_flag(flag: &str) -> bool {
    let name = flag.trim_start_matches('-').to_ascii_lowercase();
    flag.starts_with('-') && SECRET_WORDS.iter().any(|w| name.contains(w))
}

/// `text` with the value of each flag that names a credential masked, in `--flag=value` and
/// `--flag value` form, and the values of `curl -u`, `--user` and `sshpass -p`.
fn mask_credential_flags(text: &str) -> Cow<'_, str> {
    let spans = words(text);
    let word = |i: usize| &text[spans[i].clone()];
    let first = (0..spans.len())
        .map(word)
        .find(|w| !assignment(w) && !WRAPPERS.contains(&basename(w)))
        .map(basename);
    let mut edits: Vec<Range<usize>> = Vec::new();
    for i in 0..spans.len() {
        let (w, range) = (word(i), spans[i].clone());
        let next =
            (i + 1 < spans.len() && !word(i + 1).starts_with('-')).then(|| spans[i + 1].clone());
        if let Some((flag, _)) = w.split_once('=').filter(|(flag, _)| secret_flag(flag)) {
            edits.push(range.start + flag.len() + 1..range.end);
        } else if secret_flag(w)
            || (matches!(w, "-u" | "--user" | "--proxy-user") && first == Some("curl"))
            || (w == "-p" && first == Some("sshpass"))
        {
            edits.extend(next);
        }
    }
    if edits.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for edit in edits {
        if edit.start < done {
            continue;
        }
        out.push_str(&text[done..edit.start]);
        out.push_str(MASK);
        done = edit.end;
    }
    out.push_str(&text[done..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_command_is_classed_by_the_first_word_that_is_not_setup() {
        let class = class_of;
        assert_eq!(class("ssh host.example uptime"), "ssh");
        assert_eq!(class("cd /work && cargo test -p one"), "build");
        assert_eq!(class("FOO=1 nice -n 19 ionice -c3 make all"), "build");
        assert_eq!(class("timeout 300 git status"), "git");
        assert_eq!(class("rsync -a src/ dst/"), "copy");
        assert_eq!(class("/usr/bin/curl -s https://example.com | jq ."), "curl");
        assert_eq!(class("python3 - <<'EOF'\nprint(1)\nEOF"), "python");
        assert_eq!(class("./check.py --all"), "python");
        assert_eq!(class("bash -lc 'cd x && cargo build'"), "build");
        assert_eq!(class("docker build ."), "build");
        assert_eq!(class("docker ps"), "other");
        assert_eq!(class("ls -la"), "other");
        assert_eq!(class(""), "other");
        assert_eq!(class("echo 'unclosed"), "other");
        assert!(CLASSES.contains(&class("anything")));
    }

    #[test]
    fn only_terminal_has_a_command_to_describe() {
        let input = json!({"command": "git log"});
        let input = input.as_object().unwrap();
        assert_eq!(describe("terminal", input), Some(("git", "git log".into())));
        assert_eq!(describe("read_file", input), None);
        assert_eq!(describe("terminal", &Map::new()), None);
    }

    #[test]
    fn references_stay_and_credential_values_go() {
        // Built at run time so the source holds no credential-shaped literal for the secret scan.
        let fake_token = ["ghp", "_0123456789abcdefghijklmnopqrstuvwxyzAB"].concat();
        let login = ["user", ":", "hunter2"].concat();
        let header = ["Authorization", ": ", "Bearer ", &fake_token].concat();
        let command = format!(
            "curl -u {login} -H '{header}' --password 'two words' \
             --api-key=abc123 --token {{{{secret:GH}}}} API_TOKEN={fake_token} https://example.com"
        );
        let out = masked(&command);
        for leaked in [
            "hunter2",
            "two words",
            "abc123",
            &fake_token[..10],
            &fake_token[30..],
        ] {
            assert!(!out.contains(leaked), "{leaked} in {out}");
        }
        assert!(out.starts_with("curl -u ***"), "{out}");
        assert!(out.ends_with("https://example.com"), "{out}");
        assert!(out.contains("--password ***"), "{out}");
    }

    #[test]
    fn a_plain_command_keeps_its_arguments() {
        assert_eq!(
            masked("cargo   test -p one \n  --lib   name"),
            "cargo test -p one --lib name"
        );
        assert_eq!(
            masked("sshpass -p pw ssh h uptime"),
            "sshpass -p *** ssh h uptime"
        );
        assert_eq!(masked("ssh -p 2222 h uptime"), "ssh -p 2222 h uptime");
    }

    #[test]
    fn a_long_command_is_cut_to_the_limit_and_a_late_credential_does_not_survive() {
        let command = format!("echo {} --token abcdefghij", "x".repeat(1000));
        let out = masked(&command);
        assert_eq!(out.chars().count(), COMMAND_CHARS);
        assert!(out.ends_with('…'));
        let multibyte = format!("echo {}", "é".repeat(1000));
        assert_eq!(masked(&multibyte).chars().count(), COMMAND_CHARS);
    }
}
