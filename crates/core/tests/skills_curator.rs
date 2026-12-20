//! `paseka-plugins skills-curate` (ADR-0195 section 3) on a synthetic skills directory: the dry
//! run prints what a pass would do and changes nothing, the pass moves an unused skill and a
//! duplicate into the archive, reports a broken one, never touches the core or a plugin layer and
//! writes its metrics line; without `engine.skills_dir` there is nothing to curate. Fictional
//! skills only.

#![allow(missing_docs, clippy::unwrap_used)]

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

use paseka_core::plugins::skill_curator::{ARCHIVE, METRICS, State};

const DAY: u64 = 86_400;

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("paseka-skills-curate-{tag}-{}", std::process::id()));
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

/// Writes the skill `rel` named after its directory, its `SKILL.md` last changed `days` ago.
fn skill(skills: &Path, rel: &str, body: &str, days: u64) {
    let dir = skills.join(rel);
    fs::create_dir_all(&dir).unwrap();
    let name = Path::new(rel).file_name().unwrap().to_string_lossy();
    let path = dir.join("SKILL.md");
    fs::write(
        &path,
        format!("---\nname: {name}\ndescription: A fictional skill.\n---\n# Steps\n\n{body}\n"),
    )
    .unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(days * DAY))
        .unwrap();
}

/// Every file under `dir`, relative, with its bytes.
fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in fs::read_dir(&next).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let rel = path.strip_prefix(dir).unwrap().to_string_lossy();
                found.push((rel.into_owned(), fs::read(&path).unwrap()));
            }
        }
    }
    found.sort();
    found
}

fn config(root: &Path, skills: Option<&Path>) -> PathBuf {
    let engine = skills.map_or_else(String::new, |dir| {
        format!("[engine]\nskills_dir = \"{}\"\n\n", dir.display())
    });
    let path = root.join("paseka.toml");
    fs::write(
        &path,
        format!(
            "{engine}[plugins]\ndir = \"{}\"\nstate = \"{}\"\nsocket = \"{}\"\nenv_file = \"{}\"\n",
            root.join("packages").display(),
            root.join("state").display(),
            root.join("plugins.sock").display(),
            root.join("mcp.env").display(),
        ),
    )
    .unwrap();
    path
}

fn curate(config: &Path, dry_run: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_paseka-plugins"));
    command.arg("skills-curate");
    if dry_run {
        command.arg("--dry-run");
    }
    command
        .arg("--config")
        .arg(config)
        .env_remove("PASEKA_CONFIG")
        .output()
        .unwrap()
}

#[test]
fn a_dry_run_reports_and_changes_nothing_and_a_pass_moves_only_own_skills() {
    let scratch = Scratch::new("pass");
    let root = &scratch.0;
    let skills = root.join("skills");
    let state = root.join("state");
    fs::create_dir_all(&state).unwrap();
    skill(&skills, "core/outbound-writing", "Core steps.", 400);
    skill(&skills, "plugin-garden/watering", "Plugin steps.", 400);
    skill(&skills, "household/old-chores", "Old steps.", 120);
    skill(&skills, "twin", "Twin steps.", 3);
    skill(&skills, "twin-b", "Twin steps.", 4);
    skill(&skills, "letters", "Call hive_creat for each letter.", 1);
    // The curator's clock started long ago.
    State {
        since: Some(0),
        last_day: None,
    }
    .write(&state)
    .unwrap();
    let config = config(root, Some(&skills));

    let before = tree(&skills);
    let dry = curate(&config, true);
    assert!(
        dry.status.success(),
        "{}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let shown = String::from_utf8_lossy(&dry.stdout);
    assert!(
        shown.starts_with(
            "skills curator (dry run): core 1, plugin 1, own 4, uses in 30 days 0, stale 0, \
             archived 1, duplicates joined 1, broken 1\n"
        ),
        "{shown}"
    );
    assert!(
        shown.contains("dry run: nothing was moved or written\n"),
        "{shown}"
    );
    assert!(
        shown.contains("archived old-chores: last activity "),
        "{shown}"
    );
    assert!(
        shown.contains("would move household/old-chores to .archive/old-chores-"),
        "{shown}"
    );
    assert!(
        shown.contains("joined twin-b: absorbed into twin, would move twin-b to .archive/twin-b-"),
        "{shown}"
    );
    assert!(shown.contains("broken letters: unknown-tool\n"), "{shown}");
    assert_eq!(tree(&skills), before, "a dry run moves nothing");
    assert!(!state.join(METRICS).exists(), "a dry run writes nothing");

    let real = curate(&config, false);
    assert!(
        real.status.success(),
        "{}",
        String::from_utf8_lossy(&real.stderr)
    );
    let shown = String::from_utf8_lossy(&real.stdout);
    assert!(
        shown.contains("moved household/old-chores to .archive/old-chores-"),
        "{shown}"
    );
    assert!(!skills.join("household/old-chores").exists());
    assert!(!skills.join("twin-b").exists());
    for kept in [
        "core/outbound-writing",
        "plugin-garden/watering",
        "twin",
        "letters",
    ] {
        assert!(skills.join(kept).join("SKILL.md").is_file(), "{kept}");
    }
    let archived: Vec<String> = fs::read_dir(skills.join(ARCHIVE))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(archived.len(), 2, "{archived:?}");
    let metrics = fs::read_to_string(state.join(METRICS)).unwrap();
    assert_eq!(metrics.lines().count(), 1);
    let line: serde_json::Value = serde_json::from_str(metrics.trim()).unwrap();
    assert_eq!(line["trigger"], "manual");
    assert_eq!(line["archived"], 1);
    assert_eq!(line["duplicates_joined"], 1);
    assert_eq!(line["broken"], 1);
}

#[test]
fn without_a_skills_directory_there_is_nothing_to_curate() {
    let scratch = Scratch::new("unset");
    let config = config(&scratch.0, None);
    let out = curate(&config, true);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("engine.skills_dir is not set"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
