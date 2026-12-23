// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! The agent's own skill writer `skill_manage` (ADR-0195 section 2), served on the plugin host's
//! MCP face while `engine.skills_dir` is set: `create`, `edit`, `patch`, `write_file`,
//! `remove_file` and `delete` with the reference's argument shapes, checks and texts, the lint
//! ([`super::skill_lint`]) attached to a created skill as advice.
//!
//! It writes only the agent's own layer of the skills directory: a name or category that is a
//! layer's directory (`core`, `plugin-<name>`), a skill of the core's or a plugin's layer, a new
//! skill whose name any skill already holds and a path that leaves the skills directory are
//! refused with a text the model sees. `delete` never deletes: it moves the skill into
//! [`ARCHIVE`] with the skills' curator's note [`NOTE`] (reason `deleted`), as the curator
//! archives a skill.
//! A file is written whole through a temporary file and a rename, mode [`MODE`].

use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value, json};

use super::core_skills;
use super::skill_curator::{ARCHIVE, NOTE};
use super::skill_lint::{
    self, Known, MAX_NAME_LENGTH, MAX_SKILL_CONTENT_CHARS, MAX_SKILL_FILE_BYTES,
    PROMPT_DESCRIPTION_LIMIT, Severity,
};

/// The tool's name.
pub const SKILL_MANAGE: &str = "skill_manage";
/// The subdirectories of a skill that `write_file` and `remove_file` may touch, sorted.
pub const ALLOWED_SUBDIRS: [&str; 4] = ["assets", "references", "scripts", "templates"];
/// The mode of a written file.
pub const MODE: u32 = 0o644;
/// The prefix of a plugin layer's directory.
const PLUGIN_LAYER: &str = "plugin-";
/// The lint rules of the reference's hard frontmatter checks, which refuse a write.
const HARD_RULES: [&str; 4] = ["empty", "frontmatter", "description-length", "empty-body"];
/// The characters of a file the answer to a failed patch shows.
const PREVIEW_CHARS: usize = 500;
/// The text of a patch whose old and new strings are the same.
const IDENTICAL_STRINGS: &str = "No edit was applied because old_string and new_string are \
    identical. Provide the existing text to replace in old_string and the changed replacement \
    text in new_string.";

const DESCRIPTION: &str = "Manage your own skills (create, update, delete). Skills are your \
procedural memory \u{2014} reusable approaches for recurring task types. New skills go into your \
own skills; the core's skills (core/) and the plugins' skills (plugin-*/) are read-only and never \
written: to change one, create your own skill instead.\n\n\
Actions: create (full SKILL.md + optional category), patch (old_string/new_string \u{2014} \
preferred for fixes), edit (full SKILL.md rewrite \u{2014} major overhauls only), delete (moves \
the skill to the archive), write_file, remove_file.\n\n\
On delete, pass `absorbed_into=<umbrella>` when you're merging this skill's content into another \
one, or `absorbed_into=\"\"` when you're pruning it with no forwarding target. This lets the \
curator tell consolidation from pruning without guessing. The target you name in `absorbed_into` \
must already exist \u{2014} create/patch the umbrella first, then delete.\n\n\
Create when: complex task succeeded (5+ calls), errors overcome, user-corrected approach worked, \
non-trivial workflow discovered, or user asks you to remember a procedure.\n\
Update when: instructions stale/wrong, OS-specific failures, missing steps or pitfalls found \
during use. If you used a skill and hit issues not covered by it, patch it immediately.\n\n\
After difficult/iterative tasks, offer to save as a skill. Skip for simple one-offs. Confirm \
with user before creating/deleting.\n\n\
Good skills: trigger conditions, numbered steps with exact commands, pitfalls section, \
verification steps. Use skill_view() to see format examples.\n\n\
Description: long descriptions are truncated to the first 57 chars plus '...' in the system \
prompt skill index; longer text is visible via skills_list/skill_view. Keep the trigger \
self-contained in that first 57-char window: 'Use when <trigger>. <one-line behavior>.'";

const SCHEMA: &str = r#"{"type":"object","properties":{
"action":{"type":"string","enum":["create","patch","edit","delete","write_file","remove_file"],"description":"The action to perform."},
"name":{"type":"string","description":"Skill name (lowercase, hyphens/underscores, max 64 chars). Must match an existing skill for patch/edit/delete/write_file/remove_file."},
"content":{"type":"string","description":"Full SKILL.md content (YAML frontmatter + markdown body). Required for 'create' and 'edit'. For 'edit', read the skill first with skill_view() and provide the complete updated text."},
"old_string":{"type":"string","description":"Text to find in the file (required for 'patch'). Must be unique unless replace_all=true. Include enough surrounding context to ensure uniqueness."},
"new_string":{"type":"string","description":"Replacement text (required for 'patch'); must differ from old_string. Can be empty string to delete the matched text."},
"replace_all":{"type":"boolean","description":"For 'patch': replace all occurrences instead of requiring a unique match (default: false)."},
"category":{"type":"string","description":"Optional category/domain for organizing the skill (e.g., 'devops', 'data-science', 'mlops'). Creates a subdirectory grouping. Only used with 'create'."},
"file_path":{"type":"string","description":"Path to a supporting file within the skill directory. For 'write_file'/'remove_file': required, must be under references/, templates/, scripts/, or assets/. For 'patch': optional, defaults to SKILL.md if omitted."},
"file_content":{"type":"string","description":"Content for the file. Required for 'write_file'."},
"absorbed_into":{"type":"string","description":"For 'delete' only — declares intent so the curator can tell consolidation from pruning without guessing. Pass the umbrella skill name when this skill's content was merged into another (the target must already exist). Pass an empty string when the skill is truly stale and being pruned with no forwarding target."}},
"required":["action","name"]}"#;

/// The tool as `tools/list` shows it.
pub fn tool() -> Value {
    let schema: Value = serde_json::from_slice(SCHEMA.as_bytes()).unwrap_or_else(|_| json!({}));
    json!({"name": SKILL_MANAGE, "description": DESCRIPTION, "inputSchema": schema})
}

/// The answer of a refused or failed call.
fn failure(error: impl Into<String>) -> Value {
    json!({"success": false, "error": error.into()})
}

/// The arguments of one call.
struct Args<'a> {
    name: &'a str,
    content: Option<&'a str>,
    category: Option<&'a str>,
    file_path: Option<&'a str>,
    file_content: Option<&'a str>,
    old_string: Option<&'a str>,
    new_string: Option<&'a str>,
    replace_all: bool,
    absorbed_into: Option<&'a str>,
}

impl<'a> Args<'a> {
    fn of(arguments: &'a Map<String, Value>) -> Self {
        let text = |key: &str| arguments.get(key).and_then(Value::as_str);
        Self {
            name: text("name").unwrap_or_default(),
            content: text("content"),
            category: text("category"),
            file_path: text("file_path"),
            file_content: text("file_content"),
            old_string: text("old_string"),
            new_string: text("new_string"),
            replace_all: arguments
                .get("replace_all")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            absorbed_into: text("absorbed_into"),
        }
    }
}

/// `text` when it is given and not empty.
fn nonempty(text: Option<&str>) -> Option<&str> {
    text.filter(|t| !t.is_empty())
}

/// Runs one call of the tool on the skills directory `skills_dir` at Unix time `now`; the JSON
/// answer the model sees, `success` true or false.
pub fn call(skills_dir: &Path, arguments: &Map<String, Value>, now: i64) -> Value {
    let action = arguments
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let args = Args::of(arguments);
    let skills = Skills { dir: skills_dir };
    match action {
        "create" => nonempty(args.content).map_or_else(
            || {
                failure(
                    "content is required for 'create'. Provide the full SKILL.md text \
                     (frontmatter + body).",
                )
            },
            |content| skills.create(args.name, content, args.category),
        ),
        "edit" => nonempty(args.content).map_or_else(
            || failure("content is required for 'edit'. Provide the full updated SKILL.md text."),
            |content| skills.edit(args.name, content),
        ),
        "patch" => match (nonempty(args.old_string), args.new_string) {
            (None, _) => failure("old_string is required for 'patch'. Provide the text to find."),
            (Some(_), None) => failure(
                "new_string is required for 'patch'. Use empty string to delete matched text.",
            ),
            (Some(old), Some(new)) => skills.patch(
                args.name,
                old,
                new,
                nonempty(args.file_path),
                args.replace_all,
            ),
        },
        "delete" => skills.delete(args.name, args.absorbed_into, now),
        "write_file" => match (nonempty(args.file_path), args.file_content) {
            (None, _) => failure(
                "file_path is required for 'write_file'. Example: 'references/api-guide.md'",
            ),
            (Some(_), None) => failure("file_content is required for 'write_file'."),
            (Some(path), Some(content)) => skills.write_file(args.name, path, content),
        },
        "remove_file" => nonempty(args.file_path).map_or_else(
            || failure("file_path is required for 'remove_file'."),
            |path| skills.remove_file(args.name, path),
        ),
        _ => failure(format!(
            "Unknown action '{action}'. Use: create, edit, patch, delete, write_file, remove_file"
        )),
    }
}

/// Whether `segment`, a skill's name or category or the first directory under the skills
/// directory, is a read-only layer's directory: the core's or a plugin's.
fn read_only_layer(segment: &str) -> bool {
    segment == core_skills::LAYER || segment.starts_with(PLUGIN_LAYER)
}

/// `n` with a comma between each group of three digits, as the reference formats a count.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The error for a skill name, or none when it is valid.
fn validate_name(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("Skill name is required.".into());
    }
    if name.len() > MAX_NAME_LENGTH {
        return Some(format!("Skill name exceeds {MAX_NAME_LENGTH} characters."));
    }
    if !skill_lint::valid_name(name) {
        return Some(format!(
            "Invalid skill name '{name}'. Use lowercase letters, numbers, hyphens, dots, and \
             underscores. Must start with a letter or digit."
        ));
    }
    None
}

/// The error for a category used as one directory, or none when it is valid or empty.
fn validate_category(category: &str) -> Option<String> {
    let invalid = || {
        format!(
            "Invalid category '{category}'. Use lowercase letters, numbers, hyphens, dots, and \
             underscores. Categories must be a single directory name."
        )
    };
    if category.is_empty() {
        return None;
    }
    if category.contains(['/', '\\']) {
        return Some(invalid());
    }
    if category.len() > MAX_NAME_LENGTH {
        return Some(format!("Category exceeds {MAX_NAME_LENGTH} characters."));
    }
    (!skill_lint::valid_name(category)).then(invalid)
}

/// The description of `content` as the skills index reads it: stripped, without quotes.
fn description(content: &str) -> String {
    skill_lint::field(content, "description")
        .map(|d| d.trim().trim_matches(['\'', '"']).to_owned())
        .unwrap_or_default()
}

/// The first hard error of `content`'s frontmatter, or none: the reference's checks, as the
/// lint finds them, and for a new skill a description within the index's 60 characters.
fn validate_frontmatter(content: &str, new_skill: bool) -> Option<String> {
    let findings = skill_lint::lint_content(content, None, Known::default());
    if let Some(hard) = findings
        .iter()
        .find(|f| f.severity == Severity::Error && HARD_RULES.contains(&f.rule))
    {
        return Some(hard.message.clone());
    }
    let length = description(content).chars().count();
    if new_skill && length > PROMPT_DESCRIPTION_LIMIT {
        return Some(format!(
            "Description is {length} chars \u{2014} new skills must fit the \
             {PROMPT_DESCRIPTION_LIMIT}-char system-prompt budget (one sentence, trigger first, \
             ends with a period). The skill index truncates longer descriptions to {} chars + \
             '...', destroying the routing signal. Move detail into the skill body.",
            PROMPT_DESCRIPTION_LIMIT - 3
        ));
    }
    None
}

/// The error for content of more than [`MAX_SKILL_CONTENT_CHARS`] characters.
fn validate_content_size(content: &str, label: &str) -> Option<String> {
    let chars = content.chars().count();
    (chars > MAX_SKILL_CONTENT_CHARS).then(|| {
        format!(
            "{label} content is {} characters (limit: {}). Consider splitting into a smaller \
             SKILL.md with supporting files in references/ or templates/.",
            grouped(chars as u64),
            grouped(MAX_SKILL_CONTENT_CHARS as u64)
        )
    })
}

/// The parts of a supporting file's path, or the error for it: no `..`, under one of
/// [`ALLOWED_SUBDIRS`] with a file name, or `SKILL.md` itself.
fn validate_file_path(file_path: &str) -> Result<Vec<&str>, String> {
    let path = Path::new(file_path);
    if path.components().any(|c| c == Component::ParentDir) {
        return Err("Path traversal ('..') is not allowed.".into());
    }
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_str().unwrap_or_default()),
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) | Component::ParentDir => {
                parts.push("/");
            }
        }
    }
    if parts.last() == Some(&"SKILL.md") && (1..=2).contains(&parts.len()) && parts[0] != "/" {
        return Ok(parts);
    }
    if !parts
        .first()
        .is_some_and(|first| ALLOWED_SUBDIRS.contains(first))
    {
        let allowed = ALLOWED_SUBDIRS.join(", ");
        return Err(format!(
            "File must be under one of: {allowed}. Got: '{file_path}'"
        ));
    }
    if parts.len() < 2 {
        return Err(format!(
            "Provide a file path, not just a directory. Example: '{}/myfile.md'",
            parts[0]
        ));
    }
    Ok(parts)
}

/// Writes `text` to `path` through a temporary file beside it and a rename, the file with mode
/// [`MODE`].
fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("no directory"))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("no file name"))?;
    let temporary = dir.join(format!(
        ".{}.{}.tmp",
        name.to_string_lossy(),
        std::process::id()
    ));
    let _ = fs::remove_file(&temporary);
    let written = write_new(&temporary, text).and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Writes `text` into the new file `path` with mode [`MODE`] and syncs it.
fn write_new(path: &Path, text: &str) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    file.set_permissions(fs::Permissions::from_mode(MODE))?;
    file.sync_all()
}

/// `path` resolved through its links, or when it does not exist the nearest directory above it
/// that does.
fn resolve_existing(path: &Path) -> io::Result<PathBuf> {
    let mut probe = path;
    while fs::symlink_metadata(probe).is_err() {
        probe = probe
            .parent()
            .ok_or_else(|| io::Error::other("no directory exists above the path"))?;
    }
    fs::canonicalize(probe)
}

/// The skills directory the tool works on.
struct Skills<'a> {
    dir: &'a Path,
}

impl Skills<'_> {
    /// `path` relative to the skills directory, for an answer.
    fn shown(&self, path: &Path) -> String {
        path.strip_prefix(self.dir)
            .unwrap_or(path)
            .display()
            .to_string()
    }

    /// Every directory of a skill named `name` (a directory of that name holding a `SKILL.md`)
    /// in path order, outside hidden directories and skills' supporting directories, never
    /// following a link.
    fn find_all(&self, name: &str) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut stack = vec![self.dir.to_path_buf()];
        while let Some(next) = stack.pop() {
            let Ok(entries) = fs::read_dir(&next) else {
                continue;
            };
            for entry in entries.flatten() {
                let file_name = entry.file_name();
                let file_name = file_name.to_string_lossy();
                let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
                if !is_dir || file_name.starts_with('.') || ALLOWED_SUBDIRS.contains(&&*file_name) {
                    continue;
                }
                let path = entry.path();
                if file_name == name && path.join("SKILL.md").is_file() {
                    found.push(path.clone());
                }
                stack.push(path);
            }
        }
        found.sort();
        found
    }

    /// The read-only layer `path` is in: the first directory under the skills directory when it
    /// is `core` or `plugin-<name>`.
    fn layer(&self, path: &Path) -> Option<String> {
        let rel = path.strip_prefix(self.dir).ok()?;
        let Some(Component::Normal(first)) = rel.components().next() else {
            return None;
        };
        let first = first.to_string_lossy();
        read_only_layer(&first).then(|| first.into_owned())
    }

    /// The skill named `name` of the agent's own layer, or the error the model sees: not found,
    /// or a skill of a read-only layer.
    fn own(&self, name: &str, not_found_suffix: &str) -> Result<PathBuf, String> {
        let found = self.find_all(name);
        if let Some(own) = found.iter().find(|dir| self.layer(dir).is_none()) {
            self.inside(own)?;
            return Ok(own.clone());
        }
        Err(found.first().and_then(|dir| self.layer(dir)).map_or_else(
            || {
                format!(
                    "Skill '{name}' not found. Use skills_list() to see available skills.\
                     {not_found_suffix}"
                )
            },
            |layer| {
                format!(
                    "Skill '{name}' belongs to the {layer} layer, which is read-only; create \
                     your own skill instead."
                )
            },
        ))
    }

    /// Whether `path`, or the nearest directory above it that exists, resolves inside the
    /// skills directory and outside a read-only layer; else the error.
    fn inside(&self, path: &Path) -> Result<(), String> {
        let escapes = || format!("Path escapes allowed directory: {}", self.shown(path));
        let root = fs::canonicalize(self.dir).map_err(|_| escapes())?;
        let resolved = resolve_existing(path).map_err(|_| escapes())?;
        let rel = resolved.strip_prefix(&root).map_err(|_| escapes())?;
        if let Some(Component::Normal(first)) = rel.components().next()
            && read_only_layer(&first.to_string_lossy())
        {
            return Err(format!(
                "Path {} is in the {} layer, which is read-only; write your own skill instead.",
                self.shown(path),
                first.to_string_lossy()
            ));
        }
        Ok(())
    }

    /// The names of every skill of every layer, for the lint's `load <name>` check.
    fn names(&self) -> Vec<String> {
        skill_lint::skill_names(&skill_lint::skill_files(self.dir))
    }

    fn create(&self, name: &str, content: &str, category: Option<&str>) -> Value {
        let category = category.map(str::trim).filter(|c| !c.is_empty());
        if let Some(error) = validate_name(name).or_else(|| category.and_then(validate_category)) {
            return failure(error);
        }
        if let Some(category) = category.filter(|c| read_only_layer(c)) {
            return failure(format!(
                "Category '{category}' is the directory of a read-only layer (the core's or a \
                 plugin's skills); choose another category."
            ));
        }
        if category.is_none() && read_only_layer(name) {
            return failure(format!(
                "Skill name '{name}' is the directory of a read-only layer (the core's or a \
                 plugin's skills); choose another name."
            ));
        }
        if let Some(error) = validate_frontmatter(content, true)
            .or_else(|| validate_content_size(content, "SKILL.md"))
        {
            return failure(error);
        }
        if let Some(existing) = self.find_all(name).first() {
            return failure(format!(
                "A skill named '{name}' already exists at {}.",
                self.shown(existing)
            ));
        }
        let skill_dir = category.map_or_else(
            || self.dir.join(name),
            |category| self.dir.join(category).join(name),
        );
        if let Err(error) = self.inside(&skill_dir) {
            return failure(error);
        }
        let skill_md = skill_dir.join("SKILL.md");
        if let Err(e) =
            fs::create_dir_all(&skill_dir).and_then(|()| write_atomic(&skill_md, content))
        {
            return failure(format!("Could not write {}: {e}", self.shown(&skill_md)));
        }
        let mut result = json!({
            "success": true,
            "message": format!("Skill '{name}' created."),
            "path": self.shown(&skill_dir),
            "skill_md": self.shown(&skill_md),
            "hint": format!(
                "To add reference files, templates, or scripts, use skill_manage(action='write_file', \
                 name='{name}', file_path='references/example.md', file_content='...')"
            ),
        });
        if let Some(category) = category {
            result["category"] = json!(category);
        }
        add_description_preview(&mut result, content);
        self.attach_lint(&mut result, &skill_md);
        result
    }

    /// The lint's findings on `skill_md` as advice, as the reference attaches its linter's.
    fn attach_lint(&self, result: &mut Value, skill_md: &Path) {
        let names = self.names();
        let known = Known {
            tools: &[],
            skills: &names,
        };
        let Ok(findings) = skill_lint::lint_skill(skill_md, known) else {
            return;
        };
        if findings.is_empty() {
            return;
        }
        let listed: Vec<Value> = findings
            .iter()
            .map(|f| {
                let severity = match f.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                };
                json!({"severity": severity, "rule": f.rule, "message": f.message})
            })
            .collect();
        result["lint_warnings"] = Value::Array(listed);
        result["lint_hint"] = json!(
            "The skill was created. These are advisory authoring-convention findings (not \
             blockers) \u{2014} fix them with skill_manage(action='patch') to match the skill \
             standards."
        );
    }

    fn edit(&self, name: &str, content: &str) -> Value {
        if let Some(error) = validate_frontmatter(content, false)
            .or_else(|| validate_content_size(content, "SKILL.md"))
        {
            return failure(error);
        }
        let skill_dir = match self.own(name, "") {
            Ok(dir) => dir,
            Err(error) => return failure(error),
        };
        let skill_md = skill_dir.join("SKILL.md");
        if let Err(e) = write_atomic(&skill_md, content) {
            return failure(format!("Could not write {}: {e}", self.shown(&skill_md)));
        }
        let mut result = json!({
            "success": true,
            "message": format!("Skill '{name}' updated (full rewrite)."),
            "path": self.shown(&skill_dir),
        });
        add_description_preview(&mut result, content);
        result
    }

    /// The file `file_path` names in `skill_dir`, checked to stay inside it; `SKILL.md` and
    /// `<name>/SKILL.md` both name the skill's own `SKILL.md`.
    fn target(&self, skill_dir: &Path, file_path: &str) -> Result<PathBuf, String> {
        let parts = validate_file_path(file_path)?;
        let target = if parts.last() == Some(&"SKILL.md") && parts.len() <= 2 {
            skill_dir.join("SKILL.md")
        } else {
            parts
                .iter()
                .fold(skill_dir.to_path_buf(), |p, part| p.join(part))
        };
        let root = fs::canonicalize(skill_dir).map_err(|e| e.to_string())?;
        if resolve_existing(&target).is_ok_and(|resolved| resolved.starts_with(&root)) {
            Ok(target)
        } else {
            Err(format!(
                "Path escapes allowed directory: {}",
                self.shown(&target)
            ))
        }
    }

    fn patch(
        &self,
        name: &str,
        old: &str,
        new: &str,
        file_path: Option<&str>,
        replace_all: bool,
    ) -> Value {
        let skill_dir = match self.own(name, "") {
            Ok(dir) => dir,
            Err(error) => return failure(error),
        };
        let target = file_path.map_or_else(
            || Ok(skill_dir.join("SKILL.md")),
            |path| self.target(&skill_dir, path),
        );
        let target = match target {
            Ok(target) => target,
            Err(error) => return failure(error),
        };
        let label = file_path.unwrap_or("SKILL.md");
        if !target.is_file() {
            return failure(format!(
                "File not found: {}",
                target.strip_prefix(&skill_dir).unwrap_or(&target).display()
            ));
        }
        let content = match fs::read_to_string(&target) {
            Ok(content) => content,
            Err(e) => return failure(format!("Could not read {label}: {e}")),
        };
        let (patched, count) = match find_and_replace(&content, old, new, replace_all) {
            Ok(done) => done,
            Err(error) => {
                let mut preview: String = content.chars().take(PREVIEW_CHARS).collect();
                if content.chars().count() > PREVIEW_CHARS {
                    preview.push_str("...");
                }
                return json!({"success": false, "error": error, "file_preview": preview});
            }
        };
        if let Some(error) = validate_content_size(&patched, label) {
            return failure(error);
        }
        if file_path.is_none()
            && let Some(error) = validate_frontmatter(&patched, false)
        {
            return failure(format!("Patch would break SKILL.md structure: {error}"));
        }
        if let Err(e) = write_atomic(&target, &patched) {
            return failure(format!("Could not write {label}: {e}"));
        }
        let plural = if count > 1 { "s" } else { "" };
        json!({
            "success": true,
            "message": format!("Patched {label} in skill '{name}' ({count} replacement{plural})."),
        })
    }

    fn write_file(&self, name: &str, file_path: &str, file_content: &str) -> Value {
        if let Err(error) = validate_file_path(file_path) {
            return failure(error);
        }
        let bytes = file_content.len() as u64;
        if bytes > MAX_SKILL_FILE_BYTES {
            return failure(format!(
                "File content is {} bytes (limit: {} bytes / 1 MiB). Consider splitting into \
                 smaller files.",
                grouped(bytes),
                grouped(MAX_SKILL_FILE_BYTES)
            ));
        }
        if let Some(error) = validate_content_size(file_content, file_path) {
            return failure(error);
        }
        let skill_dir = match self.own(name, " Create it first with action='create'.") {
            Ok(dir) => dir,
            Err(error) => return failure(error),
        };
        let target = match self.target(&skill_dir, file_path) {
            Ok(target) => target,
            Err(error) => return failure(error),
        };
        let written = target
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| self.inside(&target).map_err(io::Error::other))
            .and_then(|()| write_atomic(&target, file_content));
        if let Err(e) = written {
            return failure(format!("Could not write {file_path}: {e}"));
        }
        json!({
            "success": true,
            "message": format!("File '{file_path}' written to skill '{name}'."),
            "path": self.shown(&target),
        })
    }

    fn remove_file(&self, name: &str, file_path: &str) -> Value {
        if let Err(error) = validate_file_path(file_path) {
            return failure(error);
        }
        let skill_dir = match self.own(name, "") {
            Ok(dir) => dir,
            Err(error) => return failure(error),
        };
        let target = match self.target(&skill_dir, file_path) {
            Ok(target) => target,
            Err(error) => return failure(error),
        };
        if fs::symlink_metadata(&target).is_err() {
            let available = supporting_files(&skill_dir);
            let available = if available.is_empty() {
                Value::Null
            } else {
                json!(available)
            };
            return json!({
                "success": false,
                "error": format!("File '{file_path}' not found in skill '{name}'."),
                "available_files": available,
            });
        }
        if let Err(e) = fs::remove_file(&target) {
            return failure(format!("Could not remove {file_path}: {e}"));
        }
        if let Some(parent) = target.parent().filter(|p| *p != skill_dir.as_path()) {
            let _ = fs::remove_dir(parent);
        }
        json!({
            "success": true,
            "message": format!("File '{file_path}' removed from skill '{name}'."),
        })
    }

    /// Moves the skill into [`ARCHIVE`] as `<name>-<now>` with its note; deletes nothing.
    fn delete(&self, name: &str, absorbed_into: Option<&str>, now: i64) -> Value {
        let skill_dir = match self.own(name, "") {
            Ok(dir) => dir,
            Err(error) => return failure(error),
        };
        let absorbed = absorbed_into.map(str::trim).unwrap_or_default();
        if !absorbed.is_empty() {
            if absorbed == name {
                return failure(format!(
                    "absorbed_into='{absorbed}' cannot equal the skill being deleted."
                ));
            }
            if self.find_all(absorbed).is_empty() {
                return failure(format!(
                    "absorbed_into='{absorbed}' does not exist. Create or patch the umbrella \
                     skill first, then retry the delete."
                ));
            }
        }
        let archive = self.dir.join(ARCHIVE);
        let mut dest = archive.join(format!("{name}-{now}"));
        let mut n = 1;
        while fs::symlink_metadata(&dest).is_ok() {
            n += 1;
            dest = archive.join(format!("{name}-{now}-{n}"));
        }
        let from = self.shown(&skill_dir);
        if let Err(e) = fs::create_dir_all(&archive).and_then(|()| fs::rename(&skill_dir, &dest)) {
            return failure(format!("Could not archive '{name}': {e}"));
        }
        let note = json!({
            "reason": "deleted",
            "archived_at": now,
            "from": from,
            "absorbed_into": (!absorbed.is_empty()).then_some(absorbed),
            "restore": "move this directory back to `from` and remove this note",
        });
        let _ = write_atomic(&dest.join(NOTE), &format!("{note:#}\n"));
        if let Some(parent) = skill_dir.parent().filter(|p| *p != self.dir) {
            let _ = fs::remove_dir(parent);
        }
        let mut message = format!("Skill '{name}' archived ({}).", self.shown(&dest));
        if !absorbed.is_empty() {
            let _ = write!(message, " Content absorbed into '{absorbed}'.");
        }
        json!({"success": true, "message": message, "archived": self.shown(&dest)})
    }
}

/// The files under the allowed subdirectories of `skill_dir`, relative to it, sorted.
fn supporting_files(skill_dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack: Vec<PathBuf> = ALLOWED_SUBDIRS.iter().map(|d| skill_dir.join(d)).collect();
    while let Some(next) = stack.pop() {
        let Ok(entries) = fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(path),
                Ok(_) => found.push(
                    path.strip_prefix(skill_dir)
                        .unwrap_or(&path)
                        .display()
                        .to_string(),
                ),
                Err(_) => {}
            }
        }
    }
    found.sort();
    found
}

/// Adds `system_prompt_preview` when the skills index will cut the description of `content`.
fn add_description_preview(result: &mut Value, content: &str) {
    let description = description(content);
    if description.chars().count() > PROMPT_DESCRIPTION_LIMIT {
        let shown: String = description
            .chars()
            .take(PROMPT_DESCRIPTION_LIMIT - 3)
            .collect();
        result["system_prompt_preview"] = json!(format!(
            "System prompt will show: \"{shown}...\" \u{2014} keep the trigger self-contained in \
             the first {} chars.",
            PROMPT_DESCRIPTION_LIMIT - 3
        ));
    }
}

/// `start..end` byte spans of matches in a text.
type Span = (usize, usize);

/// The exact occurrences of `pattern` in `content`.
fn exact(content: &str, pattern: &str) -> Vec<Span> {
    content
        .match_indices(pattern)
        .map(|(at, m)| (at, at + m.len()))
        .collect()
}

/// The runs of whole lines of `content` equal to the lines of `pattern`, each line compared
/// without its surrounding whitespace; overlapping runs after the first are left out.
fn line_trimmed(content: &str, pattern: &str) -> Vec<Span> {
    let lines: Vec<&str> = content.split('\n').collect();
    let wanted: Vec<&str> = pattern.split('\n').map(str::trim).collect();
    let mut starts = Vec::with_capacity(lines.len() + 1);
    let mut at = 0;
    starts.push(0);
    for line in &lines {
        at += line.len() + 1;
        starts.push(at);
    }
    let Some(last) = lines.len().checked_sub(wanted.len()) else {
        return Vec::new();
    };
    let mut found: Vec<Span> = Vec::new();
    for i in 0..=last {
        let same = lines[i..i + wanted.len()]
            .iter()
            .copied()
            .map(str::trim)
            .eq(wanted.iter().copied());
        let start = starts[i];
        if same && found.last().is_none_or(|&(_, end)| end < start) {
            found.push((start, (starts[i + wanted.len()] - 1).min(content.len())));
        }
    }
    found
}

/// Up to five `  L<line>: <snippet>` rows for the matches, then `  ... and N more`.
fn match_locations(content: &str, matches: &[Span]) -> String {
    let mut rows = String::new();
    for &(start, _) in matches.iter().take(5) {
        let line_no = content[..start].matches('\n').count() + 1;
        let line_start = content[..start].rfind('\n').map_or(0, |at| at + 1);
        let line_end = content[line_start..]
            .find('\n')
            .map_or(content.len(), |at| line_start + at);
        let snippet = content[line_start..line_end].trim();
        let snippet = if snippet.chars().count() > 80 {
            format!("{}...", snippet.chars().take(77).collect::<String>())
        } else {
            snippet.to_owned()
        };
        let _ = write!(rows, "\n  L{line_no}: {snippet}");
    }
    if matches.len() > 5 {
        let _ = write!(rows, "\n  ... and {} more", matches.len() - 5);
    }
    rows
}

/// `content` with `old` replaced by `new` and the count of replacements: an exact match first,
/// else a match of whole lines without their surrounding whitespace; the error text the model
/// sees when nothing is replaced.
fn find_and_replace(
    content: &str,
    old: &str,
    new: &str,
    replace_all: bool,
) -> Result<(String, usize), String> {
    if old.trim().is_empty() {
        return Err(
            "old_string is only whitespace \u{2014} provide non-blank text to match".into(),
        );
    }
    if old == new {
        return Err(IDENTICAL_STRINGS.into());
    }
    let strategies: [fn(&str, &str) -> Vec<Span>; 2] = [exact, line_trimmed];
    for strategy in strategies {
        let matches = strategy(content, old);
        if matches.is_empty() {
            continue;
        }
        if matches.len() > 1 && !replace_all {
            return Err(format!(
                "Found {} matches for old_string. Provide more context to make it unique, or \
                 use replace_all=True. Matches:{}",
                matches.len(),
                match_locations(content, &matches)
            ));
        }
        let mut result = String::with_capacity(content.len());
        let mut at = 0;
        for &(start, end) in &matches {
            result.push_str(&content[at..start]);
            result.push_str(new);
            at = end;
        }
        result.push_str(&content[at..]);
        return Ok((result, matches.len()));
    }
    Err("Could not find a match for old_string in the file".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "---\nname: tidy-notes\ndescription: When the owner asks to tidy \
                        notes.\nversion: 1.0.0\nauthor: Paseka\nlicense: MIT\nmetadata:\n  \
                        paseka:\n    tags: [notes]\n---\n# Tidy notes\n\n## When to use\n- \
                        Tidy the notes.\n  - Keep the headings.\n";

    /// A scratch skills directory with a core skill `daily-briefings` and a plugin skill
    /// `food-log` of plugin `nutrition`, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("paseka-skill-manage-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            for (layer, name) in [
                ("core", "daily-briefings"),
                ("plugin-nutrition", "food-log"),
            ] {
                let skill = dir.join(layer).join(name);
                fs::create_dir_all(&skill).unwrap();
                fs::write(skill.join("SKILL.md"), GOOD.replace("tidy-notes", name)).unwrap();
            }
            Self(dir)
        }

        fn call(&self, arguments: &Value) -> Value {
            call(&self.0, arguments.as_object().unwrap(), 1_700_000_000)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn error(answer: &Value) -> &str {
        assert_eq!(answer["success"], json!(false), "{answer}");
        answer["error"].as_str().unwrap()
    }

    fn ok(answer: &Value) {
        assert_eq!(answer["success"], json!(true), "{answer}");
    }

    fn create(s: &Scratch) {
        ok(&s.call(&json!({"action": "create", "name": "tidy-notes", "content": GOOD})));
    }

    #[test]
    fn create_writes_the_skill_in_the_own_layer_with_its_mode_and_the_lint() {
        let s = Scratch::new("create");
        let answer = s.call(
            &json!({"action": "create", "name": "tidy-notes", "content": GOOD,
                                    "category": "notes"}),
        );
        ok(&answer);
        assert_eq!(answer["path"], json!("notes/tidy-notes"));
        assert_eq!(answer["category"], json!("notes"));
        let file = s.0.join("notes/tidy-notes/SKILL.md");
        assert_eq!(fs::read_to_string(&file).unwrap(), GOOD);
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            MODE
        );
        assert!(answer.get("lint_warnings").is_none(), "{answer}");

        let bare = GOOD
            .replace("tidy-notes", "bare")
            .replace("license: MIT\n", "");
        let answer = s.call(&json!({"action": "create", "name": "bare", "content": bare}));
        ok(&answer);
        assert_eq!(
            answer["lint_warnings"][0]["rule"],
            json!("missing-metadata")
        );
        assert!(answer["lint_hint"].as_str().unwrap().contains("advisory"));
    }

    #[test]
    fn create_refuses_what_the_reference_refuses() {
        let s = Scratch::new("refuse");
        let create = |name: &str, content: &str| {
            s.call(&json!({"action": "create", "name": name, "content": content}))
        };
        assert_eq!(
            error(&create("Bad Name", GOOD)),
            "Invalid skill name 'Bad Name'. Use lowercase letters, numbers, hyphens, dots, and \
             underscores. Must start with a letter or digit."
        );
        assert_eq!(
            error(&s.call(&json!({"action": "create", "name": "x"}))),
            "content is required for 'create'. Provide the full SKILL.md text (frontmatter + \
             body)."
        );
        assert_eq!(
            error(&create("x", "no fence")),
            "SKILL.md must start with YAML frontmatter (---). See existing skills for format."
        );
        assert_eq!(
            error(&create("x", "---\nname: x\n---\nbody\n")),
            "Frontmatter must include 'description' field."
        );
        let long = GOOD.replace(
            "When the owner asks to tidy notes.",
            "When the owner asks to tidy every note he ever wrote down, all of them.",
        );
        assert!(error(&create("x", &long)).starts_with("Description is 71 chars"));
        let huge = format!("{GOOD}{}", "x".repeat(MAX_SKILL_CONTENT_CHARS));
        assert!(error(&create("x", &huge)).contains("(limit: 100,000)"));
        assert_eq!(
            error(
                &s.call(&json!({"action": "create", "name": "x", "content": GOOD,
                                  "category": "a/b"}))
            ),
            "Invalid category 'a/b'. Use lowercase letters, numbers, hyphens, dots, and \
             underscores. Categories must be a single directory name."
        );
        assert_eq!(
            error(&s.call(&json!({"action": "nope", "name": "x"}))),
            "Unknown action 'nope'. Use: create, edit, patch, delete, write_file, remove_file"
        );
    }

    #[test]
    fn the_core_and_plugin_layers_are_never_written() {
        let s = Scratch::new("layers");
        for category in ["core", "plugin-nutrition"] {
            let answer = s.call(&json!({"action": "create", "name": "mine", "content": GOOD,
                                        "category": category}));
            assert!(error(&answer).contains("read-only layer"), "{answer}");
        }
        for name in ["core", "plugin-x"] {
            let answer = s.call(&json!({"action": "create", "name": name, "content": GOOD}));
            assert!(error(&answer).contains("read-only layer"), "{answer}");
        }
        let answer =
            s.call(&json!({"action": "create", "name": "daily-briefings", "content": GOOD}));
        assert_eq!(
            error(&answer),
            "A skill named 'daily-briefings' already exists at core/daily-briefings."
        );
        let core = s.0.join("core/daily-briefings/SKILL.md");
        let before = fs::read_to_string(&core).unwrap();
        for arguments in [
            json!({"action": "edit", "name": "daily-briefings", "content": GOOD}),
            json!({"action": "patch", "name": "daily-briefings", "old_string": "Tidy",
                   "new_string": "Sort"}),
            json!({"action": "write_file", "name": "daily-briefings",
                   "file_path": "references/a.md", "file_content": "x"}),
            json!({"action": "remove_file", "name": "daily-briefings", "file_path": "SKILL.md"}),
            json!({"action": "delete", "name": "daily-briefings"}),
        ] {
            assert_eq!(
                error(&s.call(&arguments)),
                "Skill 'daily-briefings' belongs to the core layer, which is read-only; create \
                 your own skill instead.",
                "{arguments}"
            );
        }
        assert_eq!(fs::read_to_string(&core).unwrap(), before);
        let answer = s.call(&json!({"action": "delete", "name": "food-log"}));
        assert!(
            error(&answer).contains("the plugin-nutrition layer, which is read-only"),
            "{answer}"
        );
        assert!(s.0.join("plugin-nutrition/food-log/SKILL.md").is_file());
    }

    #[test]
    fn edit_and_patch_change_an_own_skill() {
        let s = Scratch::new("patch");
        create(&s);
        let file = s.0.join("tidy-notes/SKILL.md");
        let edited = GOOD.replace("Tidy the notes.", "Tidy the notes daily.");
        ok(&s.call(&json!({"action": "edit", "name": "tidy-notes", "content": edited})));
        assert_eq!(fs::read_to_string(&file).unwrap(), edited);

        let answer = s.call(&json!({"action": "patch", "name": "tidy-notes",
                                    "old_string": "daily", "new_string": "weekly"}));
        ok(&answer);
        assert_eq!(
            answer["message"],
            json!("Patched SKILL.md in skill 'tidy-notes' (1 replacement).")
        );
        assert!(
            fs::read_to_string(&file)
                .unwrap()
                .contains("Tidy the notes weekly.")
        );
        // A whole line matched without its indentation.
        ok(&s.call(&json!({"action": "patch", "name": "tidy-notes",
                           "old_string": "   - Keep the headings.", "new_string": "  - Keep links."})));
        assert!(
            fs::read_to_string(&file)
                .unwrap()
                .ends_with("\n  - Keep links.\n")
        );
        let answer = s.call(&json!({"action": "patch", "name": "tidy-notes",
                                    "old_string": "absent", "new_string": "x"}));
        assert_eq!(
            error(&answer),
            "Could not find a match for old_string in the file"
        );
        assert!(
            answer["file_preview"]
                .as_str()
                .unwrap()
                .starts_with("---\n")
        );
        let answer = s.call(&json!({"action": "patch", "name": "tidy-notes",
                                    "old_string": "---", "new_string": "==="}));
        assert!(error(&answer).starts_with("Found 2 matches for old_string."));
        let answer = s.call(&json!({"action": "patch", "name": "tidy-notes",
                                    "old_string": "---", "new_string": "===",
                                    "replace_all": true}));
        assert!(error(&answer).starts_with("Patch would break SKILL.md structure: "));
        assert_eq!(
            error(&s.call(&json!({"action": "edit", "name": "absent", "content": GOOD}))),
            "Skill 'absent' not found. Use skills_list() to see available skills."
        );
    }

    #[test]
    fn supporting_files_are_written_and_removed_only_under_the_allowed_directories() {
        let s = Scratch::new("files");
        create(&s);
        let answer = s.call(&json!({"action": "write_file", "name": "tidy-notes",
                                    "file_path": "references/api.md", "file_content": "API"}));
        ok(&answer);
        assert_eq!(answer["path"], json!("tidy-notes/references/api.md"));
        let file = s.0.join("tidy-notes/references/api.md");
        assert_eq!(fs::read_to_string(&file).unwrap(), "API");
        ok(&s.call(
            &json!({"action": "patch", "name": "tidy-notes", "file_path": "references/api.md",
                           "old_string": "API", "new_string": "The API"}),
        ));
        assert_eq!(fs::read_to_string(&file).unwrap(), "The API");
        for (path, want) in [
            ("../escape.md", "Path traversal ('..') is not allowed."),
            (
                "references/../../x.md",
                "Path traversal ('..') is not allowed.",
            ),
            (
                "notes/x.md",
                "File must be under one of: assets, references, scripts, templates. Got: \
                 'notes/x.md'",
            ),
            (
                "/etc/x",
                "File must be under one of: assets, references, scripts, templates. Got: '/etc/x'",
            ),
            (
                "references",
                "Provide a file path, not just a directory. Example: 'references/myfile.md'",
            ),
        ] {
            let answer = s.call(&json!({"action": "write_file", "name": "tidy-notes",
                                        "file_path": path, "file_content": "x"}));
            assert_eq!(error(&answer), want);
        }
        assert!(
            error(&s.call(&json!({"action": "write_file", "name": "absent",
                                  "file_path": "references/a.md", "file_content": "x"})))
            .ends_with(" Create it first with action='create'.")
        );
        let answer = s.call(&json!({"action": "remove_file", "name": "tidy-notes",
                                    "file_path": "references/none.md"}));
        assert_eq!(answer["available_files"], json!(["references/api.md"]));
        ok(
            &s.call(&json!({"action": "remove_file", "name": "tidy-notes",
                           "file_path": "references/api.md"})),
        );
        assert!(!s.0.join("tidy-notes/references").exists());
    }

    #[test]
    fn a_link_out_of_the_skill_or_into_a_read_only_layer_is_refused() {
        let s = Scratch::new("links");
        create(&s);
        let outside = s.0.with_extension("outside");
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, s.0.join("tidy-notes/assets")).unwrap();
        let answer = s.call(&json!({"action": "write_file", "name": "tidy-notes",
                                    "file_path": "assets/x.md", "file_content": "x"}));
        assert!(
            error(&answer).starts_with("Path escapes allowed directory"),
            "{answer}"
        );
        assert!(!outside.join("x.md").exists());
        std::os::unix::fs::symlink(s.0.join("core"), s.0.join("ops")).unwrap();
        let answer = s.call(&json!({"action": "create", "name": "mine", "content": GOOD,
                                    "category": "ops"}));
        assert!(
            error(&answer).contains("core layer, which is read-only"),
            "{answer}"
        );
        assert!(!s.0.join("core/mine").exists());
        fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn delete_archives_the_skill_with_a_note_and_deletes_nothing() {
        let s = Scratch::new("delete");
        create(&s);
        ok(
            &s.call(&json!({"action": "create", "name": "notes-all", "content":
                           GOOD.replace("tidy-notes", "notes-all"), "category": "notes"})),
        );
        assert_eq!(
            error(&s.call(&json!({"action": "delete", "name": "tidy-notes",
                                  "absorbed_into": "absent"}))),
            "absorbed_into='absent' does not exist. Create or patch the umbrella skill first, \
             then retry the delete."
        );
        assert_eq!(
            error(&s.call(&json!({"action": "delete", "name": "tidy-notes",
                                  "absorbed_into": "tidy-notes"}))),
            "absorbed_into='tidy-notes' cannot equal the skill being deleted."
        );
        let answer = s.call(&json!({"action": "delete", "name": "tidy-notes",
                                    "absorbed_into": "notes-all"}));
        ok(&answer);
        assert_eq!(
            answer["message"],
            json!(
                "Skill 'tidy-notes' archived (.archive/tidy-notes-1700000000). Content absorbed \
                 into 'notes-all'."
            )
        );
        let archived = s.0.join(".archive/tidy-notes-1700000000");
        assert_eq!(fs::read_to_string(archived.join("SKILL.md")).unwrap(), GOOD);
        let note: Value =
            serde_json::from_str(&fs::read_to_string(archived.join(NOTE)).unwrap()).unwrap();
        assert_eq!(note["reason"], "deleted");
        assert_eq!(note["from"], "tidy-notes");
        assert_eq!(note["absorbed_into"], "notes-all");
        assert!(!s.0.join("tidy-notes").exists());
        // The archive is not searched: the name is free again, and a second archive of the
        // same second keeps the first.
        create(&s);
        ok(&s.call(&json!({"action": "delete", "name": "tidy-notes"})));
        assert!(
            s.0.join(".archive/tidy-notes-1700000000-2/SKILL.md")
                .is_file()
        );
        ok(&s.call(&json!({"action": "delete", "name": "notes-all"})));
        assert!(!s.0.join("notes").exists(), "the empty category goes");
    }

    #[test]
    fn the_listed_tool_has_its_schema() {
        let listed = tool();
        assert_eq!(listed["name"], json!(SKILL_MANAGE));
        assert_eq!(listed["inputSchema"]["required"], json!(["action", "name"]));
        assert_eq!(
            listed["inputSchema"]["properties"]["action"]["enum"],
            json!([
                "create",
                "patch",
                "edit",
                "delete",
                "write_file",
                "remove_file"
            ])
        );
    }

    #[test]
    fn counts_are_grouped_by_thousands() {
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(100_000), "100,000");
        assert_eq!(grouped(1_048_576), "1,048,576");
    }
}
