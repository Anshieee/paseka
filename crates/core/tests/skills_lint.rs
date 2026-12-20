//! The lint of every skill the repository ships (ADR-0195 section 4): the core's skills of
//! `crates/core/src/plugins/core_skills/` and the plugins' skills of `plugins/<name>/skills/`. Errors fail the test; warnings
//! are printed. The tools a skill may name are every quoted snake-case word of the engine, the
//! hive's tools server, the plugin host and the plugins' manifests, a superset of the tools the
//! agent can have; the skills it may load are the shipped ones.

#![allow(missing_docs, clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};

use paseka_core::plugins::skill_curator::PASEKA_TOOLS;
use paseka_core::plugins::skill_lint::{self, Known, Severity, TOOL_FAMILIES};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every file under `dir` whose name ends with `suffix`.
fn files(dir: &Path, suffix: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in fs::read_dir(&next).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.to_string_lossy().ends_with(suffix) {
                found.push(path);
            }
        }
    }
    found
}

/// Every word of `text` between two `"` made of lowercase letters, digits and `_`, with at
/// least one `_`, wherever the quotes stand (in a raw string of JSON too).
fn quoted_snake_words(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (at, _) in text.match_indices('"') {
        let rest = &text[at + 1..];
        let end = rest
            .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
            .unwrap_or(rest.len());
        let word = &rest[..end];
        if rest[end..].starts_with('"')
            && word.contains('_')
            && word.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        {
            found.push(word.to_owned());
        }
    }
    found
}

fn known_tools() -> Vec<String> {
    let root = root();
    let mut sources = Vec::new();
    for dir in [
        "crates/engine/src",
        "crates/hive-mcp/src",
        "crates/core/src/plugins",
    ] {
        sources.extend(files(&root.join(dir), ".rs"));
    }
    sources.extend(files(&root.join("plugins"), "plugin.toml"));
    let mut tools: Vec<String> = sources
        .iter()
        .flat_map(|path| quoted_snake_words(&fs::read_to_string(path).unwrap()))
        .collect();
    tools.sort();
    tools.dedup();
    tools
}

fn shipped_skills() -> Vec<PathBuf> {
    let root = root();
    let mut found = skill_lint::skill_files(&root.join("crates/core/src/plugins/core_skills"));
    for entry in fs::read_dir(root.join("plugins")).unwrap().flatten() {
        found.extend(skill_lint::skill_files(&entry.path().join("skills")));
    }
    found
}

#[test]
fn every_shipped_skill_passes_the_lint() {
    let skills = shipped_skills();
    assert!(
        skills.len() >= 9,
        "the six core skills and the plugins' skills: {skills:?}"
    );
    let tools = known_tools();
    for tool in [
        "hive_create",
        "mail_draft",
        "garden_propose",
        "skill_view",
        "web_search",
    ] {
        assert!(tools.iter().any(|t| t == tool), "{tool} is known");
    }
    let names = skill_lint::skill_names(&skills);
    let known = Known {
        tools: &tools,
        skills: &names,
    };
    let mut errors = Vec::new();
    for skill in &skills {
        let rel = skill
            .strip_prefix(root())
            .unwrap_or(skill)
            .display()
            .to_string();
        for finding in skill_lint::lint_skill(skill, known).unwrap() {
            println!("{rel}: {}", finding.line());
            if finding.severity == Severity::Error {
                errors.push(format!("{rel}: {}", finding.line()));
            }
        }
    }
    assert!(
        errors.is_empty(),
        "skill lint errors:\n{}",
        errors.join("\n")
    );
}

#[test]
fn every_core_skill_is_marked_as_the_core_layer_and_written_in_ascii() {
    for skill in skill_lint::skill_files(&root().join("crates/core/src/plugins/core_skills")) {
        let text = fs::read_to_string(&skill).unwrap();
        assert!(text.contains("    layer: core\n"), "{}", skill.display());
        assert!(text.is_ascii(), "{} is English ASCII", skill.display());
    }
}

/// The curator's built-in tools (ADR-0195 section 3) are the words of a tool family of the
/// engine's, the hive tools server's and the plugin host's sources, so the curator's lint of the
/// agent's own skills knows what CI knows; the plugins' tools it reads from the packages.
#[test]
fn the_curators_tools_are_the_family_words_of_the_sources() {
    let root = root();
    let own = [
        root.join("crates/core/src/plugins/skill_curator.rs"),
        root.join("crates/core/src/plugins/skill_lint.rs"),
    ];
    let mut words: Vec<String> = Vec::new();
    for dir in [
        "crates/engine/src",
        "crates/hive-mcp/src",
        "crates/core/src/plugins",
    ] {
        for path in files(&root.join(dir), ".rs") {
            if own.contains(&path) {
                continue;
            }
            words.extend(
                quoted_snake_words(&fs::read_to_string(&path).unwrap())
                    .into_iter()
                    .filter(|w| TOOL_FAMILIES.iter().any(|f| w.starts_with(f))),
            );
        }
    }
    words.sort();
    words.dedup();
    let listed: Vec<String> = PASEKA_TOOLS.iter().map(|t| (*t).to_owned()).collect();
    assert_eq!(
        listed, words,
        "skill_curator::PASEKA_TOOLS must list these words, sorted"
    );
}
