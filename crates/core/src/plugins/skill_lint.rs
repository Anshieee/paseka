// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! The lint of a skill's `SKILL.md` (ADR-0195 section 4): the hard checks of the reference's
//! skill writer (fences, a mapping with `name` and `description`, the description's and the
//! file's size, a body) as errors, its convention checks as warnings, and paseka's own checks of
//! what a skill points to: a tool, a skill or a path that does not exist is an error, and so is a
//! path in a home directory. No model, no network: the CI test `tests/skills_lint.rs` runs it on
//! every skill of the repository, and the skills' curator runs it on the agent's own layer.

use std::fs;
use std::path::Path;

/// Longest skill name.
pub const MAX_NAME_LENGTH: usize = 64;
/// Longest description.
pub const MAX_DESCRIPTION_LENGTH: usize = 1024;
/// Description characters the skills index shows; a longer one is cut there.
pub const PROMPT_DESCRIPTION_LIMIT: usize = 60;
/// Most characters of a `SKILL.md`.
pub const MAX_SKILL_CONTENT_CHARS: usize = 100_000;
/// Most bytes of a supporting file.
pub const MAX_SKILL_FILE_BYTES: u64 = 1_048_576;

/// Shell utilities the agent has native tools for, and the tool the prose should name.
const SHELL_UTIL_TO_TOOL: [(&str, &str); 9] = [
    ("grep", "search_files"),
    ("rg", "search_files"),
    ("cat", "read_file"),
    ("head", "read_file"),
    ("tail", "read_file"),
    ("sed", "patch"),
    ("awk", "patch"),
    ("find", "search_files (target='files')"),
    ("ls", "search_files (target='files')"),
];

/// Words a description must not use.
const MARKETING_WORDS: [&str; 8] = [
    "powerful",
    "comprehensive",
    "seamless",
    "advanced",
    "cutting-edge",
    "state-of-the-art",
    "revolutionary",
    "robust",
];

/// Scaffolding files a skill does not ship.
const FORBIDDEN_FILES: [&str; 6] = [
    "README.md",
    "CHANGELOG.md",
    "install.sh",
    ".env",
    ".env.example",
    ".gitignore",
];

/// The platforms the `platforms` key may name.
const PLATFORMS: [&str; 4] = ["linux", "macos", "windows", "darwin"];

/// The families of tool names: a snake-case word starting with one of these names a tool, and
/// the lint checks that the tool exists.
pub const TOOL_FAMILIES: [&str; 20] = [
    "activity_",
    "aim_",
    "archive_",
    "calendar_",
    "core_prompt_",
    "finances_",
    "garden_",
    "garmin_",
    "goal_",
    "hive_",
    "mail_",
    "nutrition_",
    "plugin_",
    "plugins_",
    "secrets_",
    "session_",
    "skill_",
    "skills_",
    "view_",
    "web_",
];

/// The first components of an absolute path that make it a person's home directory: personal,
/// never in a shipped skill. A path starting with `~/` is one too.
const HOME_ROOTS: [&str; 3] = ["home", "root", "Users"];

/// Whether `word` is a path in a home directory.
fn home_path(word: &str) -> bool {
    word.starts_with("~/")
        || word
            .strip_prefix('/')
            .and_then(|rest| rest.split_once('/'))
            .is_some_and(|(first, _)| HOME_ROOTS.contains(&first))
}

/// How much a finding weighs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The skill is broken: CI fails, the agent's write is refused.
    Error,
    /// A convention the skill does not keep.
    Warning,
}

/// One finding of the lint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// Error or warning.
    pub severity: Severity,
    /// The rule's id, such as `name-dir-mismatch`.
    pub rule: &'static str,
    /// What is wrong, for a person or the model.
    pub message: String,
}

impl Finding {
    fn error(rule: &'static str, message: String) -> Self {
        Self {
            severity: Severity::Error,
            rule,
            message,
        }
    }

    fn warning(rule: &'static str, message: String) -> Self {
        Self {
            severity: Severity::Warning,
            rule,
            message,
        }
    }

    /// One line: `error [rule] message` or `warning [rule] message`.
    pub fn line(&self) -> String {
        let badge = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        format!("{badge} [{}] {}", self.rule, self.message)
    }
}

/// Whether `findings` hold an error.
pub fn has_errors(findings: &[Finding]) -> bool {
    findings.iter().any(|f| f.severity == Severity::Error)
}

/// What a skill may point to; an empty list checks nothing of its kind.
#[derive(Debug, Clone, Copy, Default)]
pub struct Known<'a> {
    /// The names of the tools the agent may have.
    pub tools: &'a [String],
    /// The names of the skills it may load.
    pub skills: &'a [String],
}

/// The frontmatter of a `SKILL.md` as the lint reads it: the top-level keys with their scalar
/// text (a block or flow list joined by commas), and the keys nested under `metadata`.
#[derive(Debug, Default)]
struct Front {
    keys: Vec<(String, String)>,
    metadata: Vec<String>,
}

impl Front {
    fn get(&self, key: &str) -> Option<&str> {
        self.keys
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// The frontmatter and the body of `content`, or the hard error that stops the lint.
fn split(content: &str) -> Result<(Front, &str), Finding> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    if content.trim().is_empty() {
        return Err(Finding::error("empty", "Content cannot be empty.".into()));
    }
    let Some(rest) = content.strip_prefix("---") else {
        return Err(Finding::error(
            "frontmatter",
            "SKILL.md must start with YAML frontmatter (---). See existing skills for format."
                .into(),
        ));
    };
    let Some(end) = find_closing_fence(rest) else {
        return Err(Finding::error(
            "frontmatter",
            "SKILL.md frontmatter is not closed. Ensure you have a closing '---' line.".into(),
        ));
    };
    let yaml = &rest[..end.0];
    let body = &rest[end.1..];
    let mut front = Front::default();
    let mut current: Option<String> = None;
    for line in yaml.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            let item = line.trim();
            match current.as_deref() {
                Some("metadata") => {
                    let key = item.split(':').next().unwrap_or("").trim().to_owned();
                    front.metadata.push(key);
                }
                Some(key) => {
                    if let Some(value) = item.strip_prefix("- ")
                        && let Some((_, text)) = front.keys.iter_mut().find(|(k, _)| k == key)
                    {
                        if !text.is_empty() {
                            text.push_str(", ");
                        }
                        text.push_str(unquote(value.trim()));
                    }
                }
                None => {}
            }
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            return Err(Finding::error(
                "frontmatter",
                "Frontmatter must be a YAML mapping (key: value pairs).".into(),
            ));
        };
        let key = key.trim().to_owned();
        let value = value.trim();
        let value = value
            .strip_prefix('[')
            .and_then(|v| v.strip_suffix(']'))
            .map_or_else(
                || unquote(value).to_owned(),
                |items| {
                    items
                        .split(',')
                        .map(|i| unquote(i.trim()))
                        .collect::<Vec<_>>()
                        .join(", ")
                },
            );
        current = Some(key.clone());
        front.keys.push((key, value));
    }
    Ok((front, body))
}

/// The byte range of the closing `---` line in `rest`: where the frontmatter ends and where the
/// body starts.
fn find_closing_fence(rest: &str) -> Option<(usize, usize)> {
    let mut at = 0;
    while let Some(found) = rest[at..].find("\n---") {
        let start = at + found;
        let after = start + 4;
        let line_end = rest[after..].find('\n').map_or(rest.len(), |n| after + n);
        if rest[after..line_end].trim().is_empty() && line_end < rest.len() {
            return Some((start, line_end + 1));
        }
        at = after;
    }
    None
}

fn unquote(value: &str) -> &str {
    let value = value.trim();
    for quote in ['"', '\''] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|v| v.strip_suffix(quote))
        {
            return inner;
        }
    }
    value
}

/// `body` without its fenced code blocks.
fn prose(body: &str) -> String {
    let mut out = String::new();
    let mut fenced = false;
    for line in body.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if !fenced {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// The words of `text` made of ASCII letters, digits, `_`, `-`, `.` and `/`, with the character
/// before each.
fn words(text: &str) -> Vec<(Option<char>, &str)> {
    let is_word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '~');
    let mut found = Vec::new();
    let mut start: Option<usize> = None;
    let mut before: Option<char> = None;
    let mut previous: Option<char> = None;
    for (i, c) in text.char_indices() {
        if is_word(c) {
            if start.is_none() {
                start = Some(i);
                before = previous;
            }
        } else if let Some(s) = start.take() {
            found.push((before, &text[s..i]));
        }
        previous = Some(c);
    }
    if let Some(s) = start {
        found.push((before, &text[s..]));
    }
    found
}

/// Whether `name` is a skill or category name: lowercase letters, digits, `.`, `_` and `-`,
/// starting with a letter or a digit.
pub fn valid_name(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

/// Lints the text of a `SKILL.md`; `skill_dir`, when given, adds the checks on disk: the name
/// against the directory, the linked files, the scaffolding files and the supporting files' size.
pub fn lint_content(content: &str, skill_dir: Option<&Path>, known: Known<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    let chars = content.chars().count();
    if chars > MAX_SKILL_CONTENT_CHARS {
        findings.push(Finding::error(
            "size",
            format!(
                "SKILL.md content is {chars} characters (limit: {MAX_SKILL_CONTENT_CHARS}). \
                 Consider splitting into a smaller SKILL.md with supporting files in \
                 references/ or templates/."
            ),
        ));
    }
    let (front, body) = match split(content) {
        Ok(parts) => parts,
        Err(finding) => {
            findings.push(finding);
            return findings;
        }
    };
    check_front(&front, skill_dir, &mut findings);
    if body.trim().is_empty() {
        findings.push(Finding::error(
            "empty-body",
            "SKILL.md must have content after the frontmatter (instructions, procedures, etc.)."
                .into(),
        ));
    }
    let prose = prose(body);
    for (util, tool) in SHELL_UTIL_TO_TOOL {
        if prose.contains(&format!("`{util}`")) {
            findings.push(Finding::warning(
                "shell-utility-reference",
                format!("prose references `{util}`; name the native tool `{tool}` instead."),
            ));
        }
    }
    let sections = ["When to Use", "When to use"];
    if !body.lines().any(|line| {
        let heading = line.trim_start_matches('#');
        heading.len() < line.len() && sections.iter().any(|s| heading.trim_start().starts_with(s))
    }) {
        findings.push(Finding::warning(
            "missing-section",
            "no '## When to Use' section found; skills need explicit trigger conditions near the \
             top."
                .into(),
        ));
    }
    check_references(&front, body, skill_dir, known, &mut findings);
    if let Some(dir) = skill_dir {
        check_files(dir, &mut findings);
    }
    findings
}

fn check_front(front: &Front, skill_dir: Option<&Path>, findings: &mut Vec<Finding>) {
    let name = front.get("name");
    match name {
        None => findings.push(Finding::error(
            "frontmatter",
            "Frontmatter must include 'name' field.".into(),
        )),
        Some(name) if !valid_name(name) || name.len() > MAX_NAME_LENGTH => {
            findings.push(Finding::error(
                "name-format",
                format!(
                    "name '{name}' must be lowercase letters, digits, hyphens, dots and \
                     underscores, at most {MAX_NAME_LENGTH} characters."
                ),
            ));
        }
        Some(name) => {
            if let Some(dir) = skill_dir.and_then(Path::file_name)
                && dir.to_string_lossy() != name
            {
                findings.push(Finding::error(
                    "name-dir-mismatch",
                    format!(
                        "frontmatter name '{name}' does not match directory '{}'; they must be \
                         identical.",
                        dir.to_string_lossy()
                    ),
                ));
            }
        }
    }
    match front.get("description") {
        None => findings.push(Finding::error(
            "frontmatter",
            "Frontmatter must include 'description' field.".into(),
        )),
        Some(description) => check_description(description, findings),
    }
    for key in ["version", "author", "license"] {
        if front.get(key).is_none() {
            findings.push(Finding::warning(
                "missing-metadata",
                format!("frontmatter is missing '{key}'; every peer skill has it."),
            ));
        }
    }
    if front.get("metadata").is_none() || front.metadata.is_empty() {
        findings.push(Finding::warning(
            "missing-metadata",
            "frontmatter is missing a metadata block.".into(),
        ));
    }
    if let Some(platforms) = front.get("platforms") {
        let bad: Vec<&str> = platforms
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty() && !PLATFORMS.contains(&p.to_lowercase().as_str()))
            .collect();
        if !bad.is_empty() {
            findings.push(Finding::warning(
                "platforms-value",
                format!(
                    "platforms contains unrecognized value(s) {bad:?}; expected a subset of \
                     {PLATFORMS:?}."
                ),
            ));
        }
    }
}

fn check_description(description: &str, findings: &mut Vec<Finding>) {
    let length = description.chars().count();
    if length > MAX_DESCRIPTION_LENGTH {
        findings.push(Finding::error(
            "description-length",
            format!("Description exceeds {MAX_DESCRIPTION_LENGTH} characters."),
        ));
    } else if length > PROMPT_DESCRIPTION_LIMIT {
        findings.push(Finding::warning(
            "description-length",
            format!(
                "description is {length} chars; the skill index truncates past \
                 {PROMPT_DESCRIPTION_LIMIT} chars + '...', losing routing signal. Keep \
                 it to one sentence."
            ),
        ));
    }
    let lower = description.to_lowercase();
    let hits: Vec<&str> = MARKETING_WORDS
        .into_iter()
        .filter(|w| words(&lower).iter().any(|(_, word)| word == w))
        .collect();
    if !hits.is_empty() {
        findings.push(Finding::warning(
            "description-marketing",
            format!(
                "description contains marketing words {hits:?}; state the capability, \
                 not adjectives."
            ),
        ));
    }
}

/// The tools, skills and paths `body` names, each checked.
fn check_references(
    front: &Front,
    body: &str,
    skill_dir: Option<&Path>,
    known: Known<'_>,
    findings: &mut Vec<Finding>,
) {
    let mut seen: Vec<String> = Vec::new();
    let mut once = |key: String| {
        if seen.contains(&key) {
            false
        } else {
            seen.push(key);
            true
        }
    };
    let found = words(body);
    for (i, (before, word)) in found.iter().enumerate() {
        let word = word.trim_end_matches(['.', '-', '/']);
        // A tool: a snake-case word of a tool family, not a dotted setting key.
        if !known.tools.is_empty()
            && *before != Some('.')
            && !word.contains(['.', '/', '-'])
            && TOOL_FAMILIES.iter().any(|f| word.starts_with(f))
            && !known.tools.iter().any(|t| t == word)
            && once(format!("tool {word}"))
        {
            findings.push(Finding::error(
                "unknown-tool",
                format!("body names the tool '{word}', which no part of paseka provides."),
            ));
        }
        // A skill: `load <name>` or `skill_view(name)`.
        let loads = i > 0 && matches!(found[i - 1].1, "load" | "Load" | "skill_view");
        if loads
            && !known.skills.is_empty()
            && word.contains('-')
            && valid_name(word)
            && !known.skills.iter().any(|s| s == word)
            && once(format!("skill {word}"))
        {
            findings.push(Finding::error(
                "unknown-skill",
                format!("body loads the skill '{word}', which does not exist."),
            ));
        }
        // A path in a home directory.
        if home_path(word) && once(format!("home {word}")) {
            findings.push(Finding::error(
                "home-path",
                format!(
                    "body names the path '{word}' in a home directory; name the place by its \
                     role or a setting instead."
                ),
            ));
        }
        // A file of the skill.
        if let Some(dir) = skill_dir
            && ["references/", "templates/", "assets/"]
                .iter()
                .any(|p| word.starts_with(p))
            && !word.contains('*')
            && !dir.join(word).exists()
            && once(format!("file {word}"))
        {
            findings.push(Finding::error(
                "dangling-reference",
                format!(
                    "body references '{word}' but that file does not exist in the skill \
                     directory."
                ),
            ));
        }
    }
    if let Some(related) = front.get("related_skills") {
        for name in related.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            if !known.skills.is_empty() && !known.skills.iter().any(|s| s == name) {
                findings.push(Finding::error(
                    "unknown-skill",
                    format!("related_skills names '{name}', which does not exist."),
                ));
            }
        }
    }
}

fn check_files(dir: &Path, findings: &mut Vec<Finding>) {
    for name in FORBIDDEN_FILES {
        if dir.join(name).exists() {
            findings.push(Finding::warning(
                "forbidden-file",
                format!(
                    "skill ships '{name}'; skills should not include scaffolding/config files."
                ),
            ));
        }
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        let Ok(entries) = fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
            } else if meta.len() > MAX_SKILL_FILE_BYTES {
                findings.push(Finding::error(
                    "file-size",
                    format!(
                        "{} is {} bytes (limit: {MAX_SKILL_FILE_BYTES}).",
                        path.strip_prefix(dir).unwrap_or(&path).display(),
                        meta.len()
                    ),
                ));
            }
        }
    }
}

/// Lints the `SKILL.md` at `skill_md` with every check on disk.
///
/// # Errors
/// The file cannot be read.
pub fn lint_skill(skill_md: &Path, known: Known<'_>) -> Result<Vec<Finding>, String> {
    let bytes = fs::read(skill_md).map_err(|e| format!("{}: {e}", skill_md.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(lint_content(&text, skill_md.parent(), known))
}

/// The `SKILL.md` files under `dir` in path order, outside hidden directories.
pub fn skill_files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        let Ok(entries) = fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if path.is_dir() && !hidden {
                stack.push(path);
            } else if entry.file_name() == "SKILL.md" {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// The text of the top-level frontmatter key `key` of `content`, unquoted; none when the
/// frontmatter is malformed or lacks the key.
pub fn field(content: &str, key: &str) -> Option<String> {
    let (front, _) = split(content).ok()?;
    front.get(key).map(str::to_owned)
}

/// The frontmatter `name` of each `SKILL.md` of `files`, else its directory's name.
pub fn skill_names(files: &[std::path::PathBuf]) -> Vec<String> {
    files
        .iter()
        .filter_map(|file| {
            let text = fs::read_to_string(file).ok()?;
            let from_front = split(&text)
                .ok()
                .and_then(|(front, _)| front.get("name").map(str::to_owned));
            from_front.or_else(|| {
                file.parent()
                    .and_then(Path::file_name)
                    .map(|n| n.to_string_lossy().into_owned())
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "---\nname: tidy-notes\ndescription: When the owner asks to tidy \
                        notes.\nversion: 1.0.0\nauthor: Paseka\nlicense: MIT\nmetadata:\n  \
                        paseka:\n    tags: [notes]\n---\n# Tidy notes\n\n## When to use\n- \
                        Tidy notes with read_file and patch; load mail-triage for letters.\n";

    fn rules(findings: &[Finding]) -> Vec<&'static str> {
        findings.iter().map(|f| f.rule).collect()
    }

    fn known<'a>(tools: &'a [String], skills: &'a [String]) -> Known<'a> {
        Known { tools, skills }
    }

    #[test]
    fn a_skill_in_form_has_no_findings() {
        let tools = vec!["read_file".to_owned(), "patch".to_owned()];
        let skills = vec!["mail-triage".to_owned()];
        let findings = lint_content(GOOD, None, known(&tools, &skills));
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn the_hard_checks_are_errors() {
        let none = Known::default();
        assert_eq!(rules(&lint_content("", None, none)), ["empty"]);
        assert_eq!(
            rules(&lint_content("# no fence\n", None, none)),
            ["frontmatter"]
        );
        assert_eq!(
            rules(&lint_content("---\nname: a\n", None, none)),
            ["frontmatter"]
        );
        let no_body = "---\nname: a\ndescription: b\nversion: 1\nauthor: x\nlicense: MIT\n\
                       metadata:\n  k: v\n---\n";
        assert!(rules(&lint_content(no_body, None, none)).contains(&"empty-body"));
        let bad_name = GOOD.replace("name: tidy-notes", "name: Tidy Notes");
        assert!(rules(&lint_content(&bad_name, None, none)).contains(&"name-format"));
        let huge = format!("{GOOD}{}", "x".repeat(MAX_SKILL_CONTENT_CHARS));
        let findings = lint_content(&huge, None, none);
        assert!(rules(&findings).contains(&"size") && has_errors(&findings));
    }

    #[test]
    fn unknown_tools_skills_and_home_paths_are_errors() {
        let tools = vec!["read_file".to_owned(), "patch".to_owned()];
        let skills = vec!["mail-triage".to_owned()];
        let text = GOOD.replace(
            "load mail-triage for letters.",
            "load mail-sorting, call hive_creat, keep engine.skills_dir, see /Users/someone/x.",
        );
        let findings = lint_content(&text, None, known(&tools, &skills));
        assert_eq!(
            rules(&findings),
            ["unknown-skill", "unknown-tool", "home-path"],
            "{findings:?}"
        );
    }

    #[test]
    fn conventions_are_warnings() {
        let text = GOOD
            .replace(
                "description: When the owner asks to tidy notes.",
                "description: A powerful way to tidy every note the owner ever wrote down today.",
            )
            .replace("license: MIT\n", "")
            .replace("## When to use", "## Steps")
            .replace("with read_file", "with `grep`");
        let findings = lint_content(&text, None, Known::default());
        assert!(!has_errors(&findings), "{findings:?}");
        assert_eq!(
            rules(&findings),
            [
                "description-length",
                "description-marketing",
                "missing-metadata",
                "shell-utility-reference",
                "missing-section"
            ]
        );
    }

    #[test]
    fn a_name_must_match_its_directory_and_linked_files_must_exist() {
        let dir = std::env::temp_dir().join(format!("paseka-lint-{}", std::process::id()));
        let skill = dir.join("other-name");
        fs::create_dir_all(&skill).unwrap();
        let text = GOOD.replace("for letters.", "for letters, see references/api.md.");
        fs::write(skill.join("SKILL.md"), &text).unwrap();
        let findings = lint_skill(&skill.join("SKILL.md"), Known::default()).unwrap();
        assert_eq!(
            rules(&findings),
            ["name-dir-mismatch", "dangling-reference"]
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
