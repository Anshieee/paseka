//! The core's skills (ADR-0195 section 1): the files of the repository's `skills/`, built into
//! the plugin host and written at each start of `serve` into the core layer [`LAYER`] of
//! `engine.skills_dir`, each read-only ([`MODE`]). The layer's manifest [`MANIFEST`] lists the
//! files the host wrote, so a file a later release no longer ships is removed, and nothing else
//! in the layer is ever touched.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path};

/// The core layer's directory under `engine.skills_dir`. The agent's `skill_manage` and the
/// skills' curator never write it, as they never write a `plugin-<name>` layer.
pub const LAYER: &str = "core";
/// The manifest of the files the host wrote into the layer, one relative path per line.
pub const MANIFEST: &str = ".paseka-core.manifest";
/// The mode of a written file: read-only for everyone.
pub const MODE: u32 = 0o444;

/// Every file of the repository's `skills/`, its path relative to it and its text. A test checks
/// that the list is the tree.
pub const FILES: [(&str, &str); 6] = [
    (
        "daily-briefings/SKILL.md",
        include_str!("../../../../skills/daily-briefings/SKILL.md"),
    ),
    (
        "grounded-search/SKILL.md",
        include_str!("../../../../skills/grounded-search/SKILL.md"),
    ),
    (
        "hive-tasks/SKILL.md",
        include_str!("../../../../skills/hive-tasks/SKILL.md"),
    ),
    (
        "inbound-documents/SKILL.md",
        include_str!("../../../../skills/inbound-documents/SKILL.md"),
    ),
    (
        "mail-triage/SKILL.md",
        include_str!("../../../../skills/mail-triage/SKILL.md"),
    ),
    (
        "outbound-writing/SKILL.md",
        include_str!("../../../../skills/outbound-writing/SKILL.md"),
    ),
];

/// What a sync changed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Synced {
    /// Files written: new, or with other bytes than the shipped ones.
    pub written: usize,
    /// Files of the manifest the release no longer ships, removed.
    pub removed: usize,
}

/// Writes [`FILES`] into the core layer of `skills_dir`; see [`sync_files`].
///
/// # Errors
/// Those of [`sync_files`].
pub fn sync(skills_dir: &Path) -> Result<Synced, String> {
    sync_files(skills_dir, &FILES)
}

/// Writes `files` into the core layer of `skills_dir`: a file whose bytes differ, or that is
/// missing, is written through a temporary file and a rename, with mode [`MODE`]; a file with the
/// shipped bytes only gets its mode back. Then each file the old manifest lists and `files` no
/// longer holds is removed, with the directories it leaves empty inside the layer, and the
/// manifest is rewritten when it changed. A file of the layer that no manifest listed stays.
///
/// # Errors
/// A directory, a file or the manifest that cannot be written or removed, naming its path.
pub fn sync_files(skills_dir: &Path, files: &[(&str, &str)]) -> Result<Synced, String> {
    let layer = skills_dir.join(LAYER);
    let mut synced = Synced::default();
    for (rel, text) in files {
        if !safe(rel) {
            return Err(format!("core skill path {rel} is not relative"));
        }
        let path = layer.join(rel);
        if fs::read(&path).is_ok_and(|bytes| bytes == text.as_bytes()) {
            let mode = fs::metadata(&path).map(|m| m.permissions().mode() & 0o777);
            if mode.is_ok_and(|mode| mode != MODE) {
                fs::set_permissions(&path, fs::Permissions::from_mode(MODE))
                    .map_err(|e| format!("{}: {e}", path.display()))?;
            }
            continue;
        }
        write_read_only(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
        synced.written += 1;
    }
    let manifest = layer.join(MANIFEST);
    let old = fs::read_to_string(&manifest).unwrap_or_default();
    for rel in old.lines().filter(|rel| safe(rel)) {
        if files.iter().any(|(shipped, _)| *shipped == rel) {
            continue;
        }
        let path = layer.join(rel);
        match fs::remove_file(&path) {
            Ok(()) => synced.removed += 1,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
        let mut dir = path.parent();
        while let Some(parent) = dir.filter(|d| *d != layer && d.starts_with(&layer)) {
            if fs::remove_dir(parent).is_err() {
                break;
            }
            dir = parent.parent();
        }
    }
    let mut listed: Vec<&str> = files.iter().map(|(rel, _)| *rel).collect();
    listed.sort_unstable();
    let mut new = listed.join("\n");
    if !new.is_empty() {
        new.push('\n');
    }
    if new != old {
        write_read_only(&manifest, new.as_bytes())
            .map_err(|e| format!("{}: {e}", manifest.display()))?;
    }
    Ok(synced)
}

/// Whether `rel` is a plain relative path: no root, no `..`, not empty.
fn safe(rel: &str) -> bool {
    let path = Path::new(rel);
    !rel.is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

/// Writes `bytes` to `path` through a temporary file beside it and a rename, the file with
/// mode [`MODE`], making its directories.
fn write_read_only(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("no directory"))?;
    fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("no file name"))?;
    let temporary = dir.join(format!(".{}.tmp", name.to_string_lossy()));
    let _ = fs::remove_file(&temporary);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(MODE)
        .open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("paseka-core-skills-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn the_shipped_list_is_every_file_of_the_skills_tree() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
        let mut found = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let rel = path.strip_prefix(&root).unwrap();
                    found.push(rel.to_string_lossy().into_owned());
                }
            }
        }
        found.sort();
        let mut listed: Vec<String> = FILES.iter().map(|(rel, _)| (*rel).to_owned()).collect();
        listed.sort();
        assert_eq!(listed, found, "FILES must list skills/ exactly");
        for (rel, text) in FILES {
            assert_eq!(
                fs::read_to_string(root.join(rel)).unwrap(),
                text,
                "{rel} is built in as it is"
            );
        }
    }

    #[test]
    fn a_sync_writes_the_layer_read_only_and_a_second_one_changes_nothing() {
        let scratch = Scratch::new("write");
        let synced = sync(&scratch.0).unwrap();
        assert_eq!(synced.written, FILES.len());
        for (rel, text) in FILES {
            let path = scratch.0.join(LAYER).join(rel);
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
            assert_eq!(mode(&path), MODE, "{rel}");
        }
        assert_eq!(sync(&scratch.0).unwrap(), Synced::default());
    }

    #[test]
    fn a_changed_file_is_written_again_and_a_dropped_one_removed_but_no_foreign_file() {
        let scratch = Scratch::new("upgrade");
        let old = [("a/SKILL.md", "old a\n"), ("gone/SKILL.md", "gone\n")];
        sync_files(&scratch.0, &old).unwrap();
        let layer = scratch.0.join(LAYER);
        fs::create_dir_all(layer.join("mine")).unwrap();
        fs::write(layer.join("mine/SKILL.md"), "the owner's\n").unwrap();
        fs::set_permissions(layer.join("a/SKILL.md"), fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(layer.join("a/SKILL.md"), "edited by hand\n").unwrap();

        let new = [("a/SKILL.md", "new a\n"), ("b/SKILL.md", "b\n")];
        let synced = sync_files(&scratch.0, &new).unwrap();
        assert_eq!(
            synced,
            Synced {
                written: 2,
                removed: 1
            }
        );
        assert_eq!(
            fs::read_to_string(layer.join("a/SKILL.md")).unwrap(),
            "new a\n"
        );
        assert_eq!(mode(&layer.join("a/SKILL.md")), MODE);
        assert!(
            !layer.join("gone").exists(),
            "an emptied directory goes too"
        );
        assert_eq!(
            fs::read_to_string(layer.join("mine/SKILL.md")).unwrap(),
            "the owner's\n"
        );
        assert_eq!(
            fs::read_to_string(layer.join(MANIFEST)).unwrap(),
            "a/SKILL.md\nb/SKILL.md\n"
        );
    }

    #[test]
    fn a_manifest_line_outside_the_layer_is_never_removed() {
        let scratch = Scratch::new("escape");
        let outside = scratch.0.join("outside.md");
        fs::write(&outside, "keep\n").unwrap();
        let layer = scratch.0.join(LAYER);
        fs::create_dir_all(&layer).unwrap();
        fs::write(layer.join(MANIFEST), "../outside.md\n/etc/hostname\n").unwrap();
        sync_files(&scratch.0, &[("a/SKILL.md", "a\n")]).unwrap();
        assert!(outside.exists());
    }
}
