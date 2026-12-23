// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! Skills as files: a directory holding one directory per skill with its `SKILL.md`, grouped
//! under category directories. The system prompt indexes them and the skill tools list and
//! read them; both scan the directory only when they run. [`nudge`] is the hint of an owner turn
//! to save the previous turn's way as a skill.

pub mod frontmatter;

use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Component, Path, PathBuf};

use frontmatter::{Mapping, Yaml};
use paseka_contracts::generated::c4g::{BlockType, Message, Role};

use crate::tools::{is_py_space, normalize_line_endings, repr};

/// Directories no scan enters: version control, environments, caches and archives.
const EXCLUDED_DIRS: [&str; 14] = [
    ".git",
    ".github",
    ".hub",
    ".archive",
    ".venv",
    "venv",
    "node_modules",
    "site-packages",
    "__pycache__",
    ".tox",
    ".nox",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
];

/// Directories of a skill holding its linked files, which `skill_view` reads on request.
pub(crate) const SUPPORT_DIRS: [&str; 4] = ["references", "templates", "assets", "scripts"];

/// The mirror of organisation-shared skills at the top of the directory; never scanned.
const ORG_MIRROR_DIR: &str = "_org";

/// Platform names of the `platforms` frontmatter key and the platform prefix each stands for.
const PLATFORM_MAP: [(&str, &str); 3] = [
    ("macos", "darwin"),
    ("linux", "linux"),
    ("windows", "win32"),
];

/// The platform the engine runs on, as the `platforms` key names it after mapping.
const PLATFORM: &str = "linux";

/// Most bytes [`read_frontmatter`] reads at a time.
const READ_CHUNK: usize = 8192;

/// The byte order mark of UTF-8.
const BOM: &[u8] = b"\xef\xbb\xbf";

/// The skills directory and the skills turned off in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skills {
    /// The directory of skill directories.
    pub dir: PathBuf,
    /// Names of disabled skills: a frontmatter `name` or a skill directory name.
    pub disabled: Vec<String>,
}

impl Skills {
    pub(crate) fn is_disabled(&self, name: &str) -> bool {
        self.disabled.iter().any(|d| d == name)
    }
}

/// Paths of the files named `filename` under `dir` in path order. The walk follows symlinks
/// but never into a directory it is already inside, and skips [`EXCLUDED_DIRS`], the
/// organisation mirror and the support directories of a skill.
pub(crate) fn index_files(dir: &Path, filename: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let top: Vec<PathBuf> = fs::canonicalize(dir).into_iter().collect();
    let mut stack = vec![(dir.to_path_buf(), top)];
    while let Some((root, inside)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        let (mut dirs, mut files) = (Vec::new(), Vec::new());
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.path().is_dir() {
                dirs.push(name);
            } else {
                files.push(name);
            }
        }
        let has_skill = files.iter().any(|f| f == "SKILL.md");
        dirs.retain(|d| {
            !(EXCLUDED_DIRS.contains(&d.as_str())
                || (root == dir && d == ORG_MIRROR_DIR)
                || (has_skill && SUPPORT_DIRS.contains(&d.as_str())))
        });
        if files.iter().any(|f| f == filename) {
            found.push(root.join(filename));
        }
        for d in dirs {
            let path = root.join(d);
            if let Ok(real) = fs::canonicalize(&path)
                && !inside.contains(&real)
            {
                let mut chain = inside.clone();
                chain.push(real);
                stack.push((path, chain));
            }
        }
    }
    crate::sort::sort_by(&mut found, |a, b| a.as_os_str().cmp(b.as_os_str()));
    found
}

/// Whether a component of `path` is in [`EXCLUDED_DIRS`].
pub(crate) fn in_excluded_dir(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, Component::Normal(name) if EXCLUDED_DIRS.iter().any(|d| name == *d)))
}

/// Whether `path` lies in a support directory directly inside a directory with a `SKILL.md`.
pub(crate) fn is_support_path(path: &Path) -> bool {
    let parts: Vec<Component<'_>> = path
        .components()
        .filter(|c| *c != Component::CurDir)
        .collect();
    (1..parts.len().saturating_sub(1)).any(|at| {
        matches!(parts[at], Component::Normal(name) if SUPPORT_DIRS.iter().any(|d| name == *d))
            && parts[..at]
                .iter()
                .collect::<PathBuf>()
                .join("SKILL.md")
                .exists()
    })
}

/// Whether the `platforms` of `frontmatter` admit the engine's platform; none admits all.
pub(crate) fn matches_platform(frontmatter: &Mapping) -> bool {
    let platforms = match frontmatter::get(frontmatter, "platforms") {
        Some(value) if truthy(value) => value,
        _ => return true,
    };
    let list = match platforms {
        Yaml::List(items) => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    list.iter().any(|platform| {
        let normalized = py_str(platform).to_lowercase();
        let normalized = normalized.trim();
        let mapped = PLATFORM_MAP
            .iter()
            .find(|(name, _)| *name == normalized)
            .map_or(normalized, |(_, prefix)| prefix);
        PLATFORM.starts_with(mapped)
    })
}

/// The file at `path`, open for reading.
///
/// # Errors
/// The open failure; a file that is neither regular nor a directory, which a read could block on.
fn open(path: &Path) -> io::Result<File> {
    let kind = fs::metadata(path)?.file_type();
    if !kind.is_file() && !kind.is_dir() {
        return Err(io::Error::other(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    File::open(path)
}

/// The text of the file at `path` with universal newlines: lossy UTF-8 without a leading byte
/// order mark.
///
/// # Errors
/// The failure to open or read the file, which a directory gives too.
pub(crate) fn read_text(path: &Path) -> io::Result<String> {
    let mut bytes = Vec::new();
    open(path)?.read_to_end(&mut bytes)?;
    Ok(decode(&bytes))
}

/// The first `chars` characters of [`read_text`], from no more bytes than they can take.
///
/// # Errors
/// As [`read_text`].
pub(crate) fn read_text_head(path: &Path, chars: usize) -> io::Result<String> {
    let most = BOM.len() + chars * char::MAX.len_utf8();
    let mut bytes = Vec::new();
    open(path)?.take(most as u64).read_to_end(&mut bytes)?;
    Ok(decode(&bytes).chars().take(chars).collect())
}

fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(BOM).unwrap_or(bytes);
    normalize_line_endings(&String::from_utf8_lossy(bytes), "\n")
}

/// The frontmatter of the file at `path` as [`frontmatter::parse`] finds it in the text of
/// [`read_text`] when `lossy`, else in its strict UTF-8 text with the byte order mark. Memory
/// holds the file up to the closing `---` line, or to its end without one, and one chunk.
///
/// # Errors
/// A failure to open the file or to read any part of it; when not `lossy`, invalid UTF-8 anywhere
/// in a file that opens with `---`.
pub(crate) fn read_frontmatter(path: &Path, lossy: bool) -> io::Result<Mapping> {
    let mut file = open(path)?;
    let mut read_more = |chunk: &mut Vec<u8>| {
        let room = READ_CHUNK - chunk.len();
        file.by_ref().take(room as u64).read_to_end(chunk)
    };
    let mut chunk = Vec::with_capacity(READ_CHUNK);
    read_more(&mut chunk)?;
    if lossy && chunk.starts_with(BOM) {
        chunk.drain(..BOM.len());
    }
    let start = chunk.strip_prefix(BOM).unwrap_or(&chunk);
    if !start.starts_with(b"---") {
        return Ok(Vec::new());
    }
    let (mut head, mut line, mut closed) = (Vec::new(), 0, false);
    loop {
        let whole = if lossy {
            chunk.len()
        } else {
            whole_chars(&chunk)?
        };
        if !closed {
            for piece in chunk[..whole].split_inclusive(|b| matches!(b, b'\n' | b'\r')) {
                head.extend_from_slice(piece);
                if matches!(piece.last(), Some(b'\n' | b'\r')) {
                    closed = line > 0 && closes(&head[line..]);
                    if closed {
                        break;
                    }
                    line = head.len();
                }
            }
        }
        chunk.drain(..whole);
        if read_more(&mut chunk)? == 0 {
            break;
        }
    }
    if !chunk.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if !closed {
        return Ok(Vec::new());
    }
    let text = normalize_line_endings(&String::from_utf8_lossy(&head), "\n");
    Ok(frontmatter::parse(&text).0)
}

/// Length of `bytes` without a character cut at their end.
///
/// # Errors
/// Bytes that no continuation makes UTF-8.
fn whole_chars(bytes: &[u8]) -> io::Result<usize> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text.len()),
        Err(e) if e.error_len().is_none() => Ok(e.valid_up_to()),
        Err(e) => Err(io::Error::new(io::ErrorKind::InvalidData, e)),
    }
}

/// Whether `line`, its line break included, is a closing line to [`frontmatter::parse`].
fn closes(line: &[u8]) -> bool {
    line.strip_prefix(b"---")
        .and_then(|rest| std::str::from_utf8(rest).ok())
        .is_some_and(|rest| rest.chars().all(is_py_space))
}

/// Python's truth value of `value`: null and empty values are false.
pub(crate) fn truthy(value: &Yaml) -> bool {
    match value {
        Yaml::Null => false,
        Yaml::Str(s) => !s.is_empty(),
        Yaml::List(items) => !items.is_empty(),
        Yaml::Map(entries) => !entries.is_empty(),
    }
}

/// Python's `str()` of `value`.
pub(crate) fn py_str(value: &Yaml) -> String {
    match value {
        Yaml::Str(s) => s.clone(),
        other => py_repr(other),
    }
}

fn py_repr(value: &Yaml) -> String {
    match value {
        Yaml::Null => "None".to_owned(),
        Yaml::Str(s) => repr(s),
        Yaml::List(items) => format!(
            "[{}]",
            items.iter().map(py_repr).collect::<Vec<_>>().join(", ")
        ),
        Yaml::Map(entries) => format!(
            "{{{}}}",
            entries
                .iter()
                .map(|(k, v)| format!("{}: {}", repr(k), py_repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The tool steps of a turn from which the next owner turn suggests saving a skill: the
/// reference's `creation_nudge_interval` (ADR-0195 section 2).
pub const NUDGE_STEPS: usize = 10;

/// The line for an owner turn's ephemeral context, never journaled, when the turn `history`
/// ends with took at least [`NUDGE_STEPS`] steps with tool calls and none of them called
/// `skill_manage` (ADR-0195 section 2): the reference's nudge after `creation_nudge_interval`
/// tool iterations, stateless, in place of its background review fork.
pub fn nudge(history: &[Message]) -> Option<String> {
    let mut steps = 0;
    for message in history.iter().rev() {
        let mut calls = message
            .content
            .iter()
            .filter(|b| b.r#type == BlockType::ToolUse)
            .peekable();
        if message.role == Role::Assistant {
            steps += usize::from(calls.peek().is_some());
            if calls.any(|b| {
                b.name
                    .as_deref()
                    .is_some_and(|n| n.ends_with("skill_manage"))
            }) {
                return None;
            }
        } else if message.role == Role::User
            && !message
                .content
                .iter()
                .any(|b| b.r#type == BlockType::ToolResult)
        {
            break;
        }
    }
    (steps >= NUDGE_STEPS).then(|| {
        format!(
            "The previous task took {steps} tool steps. If it worked out a reusable way of doing \
             something, offer the owner to record it with skill_manage for future reuse."
        )
    })
}

#[cfg(test)]
mod tests {
    use paseka_contracts::generated::c4g::Block;

    use super::*;

    fn message(role: Role, kind: BlockType, name: &str) -> Message {
        Message {
            role,
            content: vec![Block {
                r#type: kind,
                text: (kind == BlockType::Text).then(|| name.to_owned()),
                media_type: None,
                path: None,
                base64: None,
                id: None,
                name: (kind == BlockType::ToolUse).then(|| name.to_owned()),
                input: None,
                content: None,
                is_error: None,
                parts: None,
                vendor: None,
                opaque: None,
            }],
        }
    }

    /// An owner message, then `steps` steps each calling `tool`, then the answer.
    fn turn(steps: usize, tool: &str) -> Vec<Message> {
        let mut history = vec![message(Role::User, BlockType::Text, "Sort it out.")];
        for _ in 0..steps {
            history.push(message(Role::Assistant, BlockType::ToolUse, tool));
            history.push(message(Role::User, BlockType::ToolResult, ""));
        }
        history.push(message(Role::Assistant, BlockType::Text, "Done."));
        history
    }

    #[test]
    fn ten_tool_steps_without_skill_manage_bring_the_nudge() {
        let line = nudge(&turn(10, "terminal")).unwrap();
        assert!(
            line.starts_with("The previous task took 10 tool steps."),
            "{line}"
        );
        assert_eq!(nudge(&turn(9, "terminal")), None);
        assert_eq!(nudge(&turn(12, "mcp__plugins__skill_manage")), None);
        // Only the last turn counts.
        let mut history = turn(10, "terminal");
        history.extend(turn(2, "terminal"));
        assert_eq!(nudge(&history), None);
        assert_eq!(nudge(&[]), None);
    }
}
