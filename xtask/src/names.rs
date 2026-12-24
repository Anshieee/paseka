//! Old-name guard (ADR-0113): no case-insensitive `ulei` in the path or the contents of a file
//! git tracks or would add, outside the allowlist below, the one place that keeps it.

use std::path::Path;

use crate::util::{self, Errors, Res};

const OLD: &str = "ulei";

/// Files kept byte for byte: the ADRs written under the old name and the rename's own ADR.
const LAST_HISTORY_ADR: u32 = 112;
const RENAME_ADR: &str = "docs/dev/architecture/adr/archive/0113-rename-ulei-to-paseka.md";
/// The ADR index and the list of retired ADRs, which hold those ADRs' titles and file names.
const ADR_INDEX: &str = "docs/dev/architecture/adr/INDEX.md";
const ADR_RETIRED: &str = "docs/dev/architecture/adr/RETIRED.md";
/// The logs of ADR-0087, a history ADR, kept byte for byte beside it; another file of their
/// directory is guarded as any other.
const ENCODER_LOGS: &[&str] = &[
    "docs/dev/architecture/encoder/milestones.md",
    "docs/dev/architecture/encoder/perf.md",
    "docs/dev/architecture/encoder/assurance.md",
];
/// This file, which holds the allowlist and its test cases.
const GUARD: &str = "xtask/src/names.rs";

/// Text that may hold the old name in any file, with why.
const ALLOWED_TEXT: &[(&str, &str)] = &[
    (
        "pasekahq/ulei",
        "the GitHub repository, renamed outside this tree",
    ),
    (
        "ULEIINFW",
        "the 8-byte magic of the engine's weight file, part of its format and content digest",
    ),
    (
        "ulei-infer/",
        "the format identifiers stored in the weight file header, covered by its content digest",
    ),
    (
        "ulei-infer-bert-int8-",
        "the native embedder's model id, stored with every garden vector and compared to it",
    ),
];

pub fn run(root: &Path) -> Res {
    let listing = util::output(
        root,
        "git",
        &["ls-files", "--cached", "--others", "--exclude-standard"],
    )
    .map_err(|e| vec![e])?;
    let mut errors = Errors::new();
    for rel in listing.lines() {
        if allowed_file(rel) {
            continue;
        }
        if rel.to_ascii_lowercase().contains(OLD) {
            errors.push(format!("{rel}: the path holds the old name `{OLD}`"));
        }
        let path = root.join(rel);
        if !path.is_file() {
            continue;
        }
        match std::fs::read(&path) {
            Ok(bytes) => {
                for line in hits(&String::from_utf8_lossy(&bytes)) {
                    errors.push(format!("{rel}:{line}: the old name `{OLD}`"));
                }
            }
            Err(e) => errors.push(format!("{rel}: {e}")),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn allowed_file(rel: &str) -> bool {
    if [RENAME_ADR, GUARD, ADR_INDEX, ADR_RETIRED].contains(&rel) || ENCODER_LOGS.contains(&rel) {
        return true;
    }
    rel.strip_prefix("docs/dev/architecture/adr/")
        .map(|name| name.strip_prefix("archive/").unwrap_or(name))
        .and_then(|name| name.get(..4))
        .and_then(|n| n.parse::<u32>().ok())
        .is_some_and(|n| (1..=LAST_HISTORY_ADR).contains(&n))
}

/// The 1-based lines of `text` that hold the old name outside the allowlist.
fn hits(text: &str) -> Vec<usize> {
    let mut found = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let mut masked = line.to_string();
        for (text, _) in ALLOWED_TEXT {
            masked = masked.replace(text, "");
        }
        if masked.to_ascii_lowercase().contains(OLD) {
            found.push(index + 1);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh git working tree holding `files` (path, contents), none of them committed.
    fn tree(tag: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("xtask-names-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        util::output(&root, "git", &["init", "-q"]).unwrap();
        for (rel, text) in files {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        root
    }

    #[test]
    fn an_old_name_outside_the_allowlist_fails_with_file_and_line() {
        let root = tree(
            "hit",
            &[
                ("README.md", "# paseka\n\nInstall Ulei here.\n"),
                ("deploy/ulei.slice", "[Slice]\n"),
                (
                    "contracts/CHANGELOG.md",
                    "# Contracts changelog\n\n## C9 0.19.0\n- renamed from ulei.toml\n",
                ),
            ],
        );
        let errors = run(&root).unwrap_err();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            errors,
            vec![
                "README.md:3: the old name `ulei`".to_string(),
                "contracts/CHANGELOG.md:4: the old name `ulei`".to_string(),
                "deploy/ulei.slice: the path holds the old name `ulei`".to_string(),
            ]
        );
    }

    #[test]
    fn allowlisted_old_names_pass() {
        let root = tree(
            "allowed",
            &[
                (
                    "docs/dev/architecture/adr/0032-ulei-tg.md",
                    "# ADR-0032: ulei-tg\n",
                ),
                (
                    "docs/dev/architecture/adr/archive/0012-ulei-client.md",
                    "# ADR-0012: ulei\n",
                ),
                (RENAME_ADR, "| `ulei` | `paseka` |\n"),
                (
                    ADR_RETIRED,
                    "| 0010 | `ulei-engine` crate | ADR-0001 | `abc:0010-x.md` |\n",
                ),
                (
                    ADR_INDEX,
                    "| [0032](0032-ulei-tg.md) | ulei-tg | accepted |\n",
                ),
                (
                    "docs/dev/architecture/encoder/milestones.md",
                    "- the helper `ulei-garden-embed`\n",
                ),
                (
                    "Cargo.toml",
                    "repository = \"https://github.com/pasekahq/ulei\"\n",
                ),
                (
                    "crates/infer/src/file.rs",
                    "const MAGIC: [u8; 8] = *b\"ULEIINFW\";\n",
                ),
            ],
        );
        let result = run(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(result, Ok(()));
    }

    #[test]
    fn a_new_file_beside_the_encoder_logs_is_guarded() {
        let root = tree(
            "encoder",
            &[
                (
                    "docs/dev/architecture/encoder/perf.md",
                    "- the helper `ulei-garden-embed`\n",
                ),
                (
                    "docs/dev/architecture/encoder/notes.md",
                    "- the helper `ulei-garden-embed`\n",
                ),
            ],
        );
        let errors = run(&root).unwrap_err();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            errors,
            vec!["docs/dev/architecture/encoder/notes.md:1: the old name `ulei`".to_string()]
        );
    }
}
