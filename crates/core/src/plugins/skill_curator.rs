// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! The skills' curator (ADR-0195 section 3): the deterministic pass of the reference's curator
//! over the agent's own skills of `engine.skills_dir`, never the core layer
//! ([`core_skills::LAYER`]), a plugin's `plugin-<name>` layer or a dot directory. A skill's last
//! activity is the newest of its last line in the engine's usage log [`USAGE_LOG`], the mtime of
//! its `SKILL.md` and the curator's first night; unused for [`STALE_AFTER_DAYS`] it is reported
//! stale, for [`ARCHIVE_AFTER_DAYS`] it moves into [`ARCHIVE`] with a note [`NOTE`]. Two own
//! skills with one name or one body are joined: the one with the newer activity stays, the other
//! moves into the archive with an `absorbed_into` note. A skill the lint finds an error in is
//! reported and left as it is. Nothing is ever deleted: a skill only moves, and only the usage
//! log's lines older than [`ARCHIVE_AFTER_DAYS`] are dropped. Each pass appends one metrics line
//! of counts to [`METRICS`] in `plugins.state`. The plugin host's loop runs it once a logical day
//! at [`NIGHT_AT`], after the night gardener ([`nightly`]); `paseka-plugins skills-curate` runs it
//! by hand.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::Host;
use super::core_skills;
use super::host::date_of_days;
use super::manifest::Package;
use super::skill_lint::{self, Known, Severity};

/// Days without activity after which an own skill is reported stale.
pub const STALE_AFTER_DAYS: i64 = 30;
/// Days without activity after which an own skill moves into the archive.
pub const ARCHIVE_AFTER_DAYS: i64 = 90;
/// The archive under `engine.skills_dir`; no scan of the engine or the curator enters it.
pub const ARCHIVE: &str = ".archive";
/// The engine's usage log under `engine.skills_dir`: one `<unix seconds>\t<name>` line per
/// `SKILL.md` that `skill_view` served.
pub const USAGE_LOG: &str = ".usage.log";
/// The note the curator leaves in a skill directory it moved into the archive.
pub const NOTE: &str = ".curator.json";
/// The metrics file in `plugins.state`: one JSON line per pass.
pub const METRICS: &str = "skills-curator.jsonl";
/// The last pass's report in `plugins.state`, rewritten by each pass that is not a dry run.
pub const REPORT: &str = "skills-curator.report";
/// The curator's state in `plugins.state`: its first night and the last logical day it ran.
pub const STATE: &str = "skills-curator.state";
/// The lock of a pass that changes something, in `plugins.state`.
const LOCK: &str = "skills-curator.lock";
/// The local time of the nightly pass in minutes after midnight: after the night gardener's
/// 03:30 timer, its randomized delay and its run.
pub const NIGHT_AT: u32 = 5 * 60;
/// The prefix of a plugin's skills layer.
const PLUGIN_LAYER_PREFIX: &str = "plugin-";
const DAY: i64 = 86_400;

/// The tools of the engine, the hive's tools server and the plugin host whose names fall in a
/// tool family of the lint: every quoted snake-case word of their sources with a family prefix,
/// a superset of their tools. `tests/skills_lint.rs` keeps it equal to the sources. The plugins'
/// tools come from the installed packages at run time.
pub const PASEKA_TOOLS: [&str; 79] = [
    "aim_append",
    "aim_close",
    "aim_create",
    "aim_edit",
    "aim_history",
    "aim_reminders",
    "aim_reminders_due_days",
    "aim_reminders_silence_days",
    "aim_reminders_step_days",
    "aim_reminders_step_every_days",
    "aim_reminders_still_needed_days",
    "aim_state",
    "aim_step",
    "aim_update",
    "archive_read",
    "archive_search",
    "archive_sync",
    "calendar_add",
    "calendar_delete",
    "calendar_events",
    "core_prompt_decide",
    "core_prompt_propose",
    "core_prompt_restore",
    "core_prompt_set",
    "garden_error",
    "garden_propose",
    "garden_review",
    "garden_search",
    "goal_nudges",
    "goal_nudges_exclude",
    "goal_nudges_intensity",
    "goal_nudges_lone_message",
    "goal_nudges_max_per_day",
    "goal_nudges_min_gap_hours",
    "goal_state",
    "hive_",
    "hive_accept_review",
    "hive_answer",
    "hive_ask",
    "hive_cancel",
    "hive_command",
    "hive_config",
    "hive_cooldown_clear",
    "hive_create",
    "hive_file",
    "hive_health",
    "hive_inspect",
    "hive_list",
    "hive_nope",
    "hive_register_turn",
    "hive_reminder",
    "hive_resolve",
    "hive_show",
    "hive_steer",
    "hive_turn_ended",
    "mail_draft",
    "mail_label",
    "mail_read",
    "mail_search",
    "mail_send",
    "mail_trash",
    "plugin_disable",
    "plugin_enable",
    "plugin_settings",
    "plugins_list",
    "secrets_list",
    "session_id",
    "session_key",
    "session_limit",
    "session_meta",
    "session_search",
    "skill_dir",
    "skill_manage",
    "skill_md",
    "skill_view",
    "skills_list",
    "view_image",
    "web_extract",
    "web_search",
];

/// Why a pass runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// The plugin host's nightly pass.
    Night,
    /// `paseka-plugins skills-curate`.
    Manual,
}

impl Trigger {
    fn as_str(self) -> &'static str {
        match self {
            Self::Night => "night",
            Self::Manual => "manual",
        }
    }
}

/// One pass: where, when and how.
#[derive(Debug, Clone)]
pub struct Pass<'a> {
    /// `engine.skills_dir`.
    pub skills_dir: &'a Path,
    /// `plugins.state`: the metrics, the report, the state and the lock.
    pub state_dir: &'a Path,
    /// The tools a skill may name.
    pub tools: &'a [String],
    /// The pass's Unix time.
    pub now: i64,
    /// The curator's first night: no activity counts as older.
    pub since: i64,
    /// Change nothing, write nothing; only report.
    pub dry_run: bool,
    /// Why it runs.
    pub trigger: Trigger,
}

/// The skills of each layer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Layers {
    /// The core layer.
    pub core: usize,
    /// The plugins' layers.
    pub plugin: usize,
    /// The agent's own skills.
    pub own: usize,
}

/// An own skill moved into the archive, or that a dry run would move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    /// Its name.
    pub name: String,
    /// Its directory relative to `engine.skills_dir`.
    pub from: String,
    /// Its directory in the archive, relative to `engine.skills_dir`.
    pub to: String,
    /// Its last activity, Unix seconds.
    pub last_activity: i64,
    /// The directory of the skill it was joined into, for a duplicate.
    pub absorbed_into: Option<String>,
}

/// What a pass found and did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// The pass's Unix time.
    pub time: i64,
    /// Whether it was a dry run, which changed nothing.
    pub dry_run: bool,
    /// The skills of each layer before the pass.
    pub layers: Layers,
    /// Uses of every skill in the last [`STALE_AFTER_DAYS`] days.
    pub uses: usize,
    /// Uses of each own skill in that time, by name.
    pub own_uses: Vec<(String, usize)>,
    /// Own skills unused for [`STALE_AFTER_DAYS`] days and not archived, with their last activity.
    pub stale: Vec<(String, i64)>,
    /// Own skills unused for [`ARCHIVE_AFTER_DAYS`] days, moved into the archive.
    pub archived: Vec<Moved>,
    /// Duplicates joined: each moved into the archive, absorbed into another.
    pub joined: Vec<Moved>,
    /// Own skills with lint errors, with the rules found; never changed.
    pub broken: Vec<(String, Vec<&'static str>)>,
    /// Lines of the usage log dropped as older than [`ARCHIVE_AFTER_DAYS`] days, or malformed.
    pub compacted: usize,
    /// What failed, one line each; the rest of the pass went on.
    pub failures: Vec<String>,
}

impl Report {
    /// The one line of counts the host says on stderr.
    pub fn summary(&self) -> String {
        let mut line = format!(
            "skills curator{}: core {}, plugin {}, own {}, uses in 30 days {}, stale {}, \
             archived {}, duplicates joined {}, broken {}",
            if self.dry_run { " (dry run)" } else { "" },
            self.layers.core,
            self.layers.plugin,
            self.layers.own,
            self.uses,
            self.stale.len(),
            self.archived.len(),
            self.joined.len(),
            self.broken.len()
        );
        if !self.failures.is_empty() {
            let _ = write!(line, ", failures {}", self.failures.len());
        }
        line
    }

    /// The report for a person: the summary, then one line per skill it names.
    pub fn text(&self) -> String {
        let mut text = format!("{}\n", self.summary());
        if self.dry_run {
            text.push_str("dry run: nothing was moved or written\n");
        }
        let verb = if self.dry_run { "would move" } else { "moved" };
        for (name, count) in &self.own_uses {
            let _ = writeln!(text, "uses {name}: {count}");
        }
        for (name, at) in &self.stale {
            let _ = writeln!(text, "stale {name}: last activity {}", date(*at));
        }
        for moved in &self.archived {
            let _ = writeln!(
                text,
                "archived {}: last activity {}, {verb} {} to {}",
                moved.name,
                date(moved.last_activity),
                moved.from,
                moved.to
            );
        }
        for moved in &self.joined {
            let _ = writeln!(
                text,
                "joined {}: absorbed into {}, {verb} {} to {}",
                moved.name,
                moved.absorbed_into.as_deref().unwrap_or_default(),
                moved.from,
                moved.to
            );
        }
        for (name, rules) in &self.broken {
            let _ = writeln!(text, "broken {name}: {}", rules.join(", "));
        }
        if self.compacted > 0 {
            let _ = writeln!(
                text,
                "usage log: {} old lines {}",
                self.compacted,
                if self.dry_run {
                    "would be dropped"
                } else {
                    "dropped"
                }
            );
        }
        for failure in &self.failures {
            let _ = writeln!(text, "failed: {failure}");
        }
        text
    }

    /// The metrics line of the pass: counts only, and the names of the own skills with their
    /// uses.
    pub fn metrics(&self, trigger: Trigger) -> Value {
        let own: Map<String, Value> = self
            .own_uses
            .iter()
            .map(|(name, count)| (name.clone(), json!(count)))
            .collect();
        json!({
            "time": self.time,
            "trigger": trigger.as_str(),
            "skills": {
                "core": self.layers.core,
                "plugin": self.layers.plugin,
                "own": self.layers.own,
            },
            "uses_30d": { "total": self.uses, "own": own },
            "stale": self.stale.len(),
            "archived": self.archived.len(),
            "duplicates_joined": self.joined.len(),
            "broken": self.broken.len(),
        })
    }
}

/// `YYYY-MM-DD` (UTC) of Unix time `t`.
fn date(t: i64) -> String {
    date_of_days(t.div_euclid(DAY))
}

/// The curator's state: its first night and the last logical day of its nightly pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    /// The Unix time it first saw the skills; none before.
    pub since: Option<i64>,
    /// The last logical day its nightly pass ran, `YYYY-MM-DD`.
    pub last_day: Option<String>,
}

impl State {
    /// The state in `state_dir`; a missing or unreadable file is the empty state.
    pub fn read(state_dir: &Path) -> Self {
        let Ok(text) = fs::read_to_string(state_dir.join(STATE)) else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_slice::<Value>(text.as_bytes()) else {
            return Self::default();
        };
        Self {
            since: value.get("since").and_then(Value::as_i64),
            last_day: value
                .get("last_day")
                .and_then(Value::as_str)
                .map(str::to_owned),
        }
    }

    /// Writes the state into `state_dir` through a temporary file and a rename.
    ///
    /// # Errors
    /// The file cannot be written, naming it.
    pub fn write(&self, state_dir: &Path) -> Result<(), String> {
        let text = format!(
            "{}\n",
            json!({ "since": self.since, "last_day": self.last_day })
        );
        replace(&state_dir.join(STATE), text.as_bytes())
            .map_err(|e| format!("{}: {e}", state_dir.join(STATE).display()))
    }
}

/// Writes `bytes` to `path` through a temporary file beside it (mode 0600) and a rename.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("no directory"))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("no file name"))?;
    let temporary = dir.join(format!("{}.tmp", name.to_string_lossy()));
    let _ = fs::remove_file(&temporary);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)
}

/// A skill found in `engine.skills_dir`.
#[derive(Debug, Clone)]
struct Skill {
    name: String,
    dir: PathBuf,
    rel: String,
    file: PathBuf,
    modified: i64,
}

/// The layer a skill directory, relative to `engine.skills_dir`, belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layer {
    Core,
    Plugin,
    Own,
}

fn layer_of(rel: &Path) -> Layer {
    match rel.components().next() {
        Some(first) if first.as_os_str() == core_skills::LAYER => Layer::Core,
        Some(first)
            if first
                .as_os_str()
                .to_string_lossy()
                .starts_with(PLUGIN_LAYER_PREFIX) =>
        {
            Layer::Plugin
        }
        _ => Layer::Own,
    }
}

/// The skills under `dir` with their layers: each directory with a `SKILL.md`, never one under
/// a dot directory or a symbolic link, and never one inside another skill's directory.
fn scan(dir: &Path) -> Vec<(Layer, Skill)> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        let skill_md = next.join("SKILL.md");
        if next != dir && fs::symlink_metadata(&skill_md).is_ok_and(|m| m.is_file()) {
            let rel_path = next.strip_prefix(dir).unwrap_or(&next).to_path_buf();
            let name = skill_lint::skill_names(std::slice::from_ref(&skill_md))
                .pop()
                .unwrap_or_default();
            let modified = fs::metadata(&skill_md)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
            found.push((
                layer_of(&rel_path),
                Skill {
                    name,
                    dir: next.clone(),
                    rel: rel_path.to_string_lossy().into_owned(),
                    file: skill_md,
                    modified,
                },
            ));
            continue;
        }
        let Ok(entries) = fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if !hidden && entry.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(entry.path());
            }
        }
    }
    found.sort_by(|a, b| a.1.rel.cmp(&b.1.rel));
    found
}

/// The lines of the usage log as `(seconds, name)`, and how many lines were malformed.
fn read_usage(path: &Path) -> (Vec<(i64, String)>, usize) {
    let Ok(bytes) = fs::read(path) else {
        return (Vec::new(), 0);
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = Vec::new();
    let mut malformed = 0;
    for line in text.lines() {
        match line
            .split_once('\t')
            .and_then(|(secs, name)| Some((secs.parse::<i64>().ok()?, name)))
        {
            Some((secs, name)) if !name.is_empty() => lines.push((secs, name.to_owned())),
            _ => malformed += 1,
        }
    }
    (lines, malformed)
}

/// The body of a `SKILL.md`: what follows its frontmatter, trimmed.
fn body(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("---") else {
        return text.trim();
    };
    let mut at = 0;
    for (i, line) in rest.split_inclusive('\n').enumerate() {
        if i > 0 && line.trim_end() == "---" {
            return rest[at + line.len()..].trim();
        }
        at += line.len();
    }
    text.trim()
}

/// The tools a skill may name: [`PASEKA_TOOLS`] and every tool of `packages`.
pub fn known_tools(packages: &[Package]) -> Vec<String> {
    let mut tools: Vec<String> = PASEKA_TOOLS.iter().map(|t| (*t).to_owned()).collect();
    for package in packages {
        tools.extend(package.tools().iter().map(|t| t.name.clone()));
    }
    tools.sort();
    tools.dedup();
    tools
}

/// Runs one pass; see the module's documentation. A dry run changes and writes nothing.
///
/// # Errors
/// Another pass holds the lock, or the lock cannot be taken; a failure inside the pass is a line
/// of the report's `failures` instead.
pub fn curate(pass: &Pass<'_>) -> Result<Report, String> {
    let _lock = if pass.dry_run {
        None
    } else {
        Some(take_lock(pass.state_dir)?)
    };
    let mut report = Report {
        time: pass.now,
        dry_run: pass.dry_run,
        ..Report::default()
    };
    let skills = scan(pass.skills_dir);
    let mut own = Vec::new();
    for (layer, skill) in &skills {
        match layer {
            Layer::Core => report.layers.core += 1,
            Layer::Plugin => report.layers.plugin += 1,
            Layer::Own => {
                report.layers.own += 1;
                own.push(skill.clone());
            }
        }
    }
    let (usage, malformed) = read_usage(&pass.skills_dir.join(USAGE_LOG));
    let recent = pass.now - STALE_AFTER_DAYS * DAY;
    let mut last_use: HashMap<&str, i64> = HashMap::new();
    let mut uses: HashMap<&str, usize> = HashMap::new();
    for (secs, name) in &usage {
        let last = last_use.entry(name.as_str()).or_insert(*secs);
        *last = (*last).max(*secs);
        if *secs > recent {
            report.uses += 1;
            *uses.entry(name.as_str()).or_default() += 1;
        }
    }
    let activity = |skill: &Skill| {
        let seen = last_use.get(skill.name.as_str()).copied().unwrap_or(0);
        seen.max(skill.modified).max(pass.since)
    };
    let mut names: Vec<&str> = own.iter().map(|s| s.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    report.own_uses = names
        .iter()
        .map(|name| ((*name).to_owned(), uses.get(name).copied().unwrap_or(0)))
        .collect();

    let kept = join_duplicates(pass, &own, &activity, &mut report);
    let mut left = Vec::new();
    for skill in kept {
        let at = activity(&skill);
        if at <= pass.now - ARCHIVE_AFTER_DAYS * DAY {
            let moved = Moved {
                name: skill.name.clone(),
                from: skill.rel.clone(),
                to: String::new(),
                last_activity: at,
                absorbed_into: None,
            };
            if let Some(moved) = archive(pass, &skill, moved, &mut report) {
                report.archived.push(moved);
                continue;
            }
        } else if at <= recent {
            report.stale.push((skill.name.clone(), at));
        }
        left.push(skill);
    }
    report.broken = broken(pass, &skills, &left);
    compact(pass, &usage, malformed, &mut report);
    if !pass.dry_run {
        write_outputs(pass, &report);
    }
    Ok(report)
}

/// The own skills that stay after joining duplicates: the skills sorted by newer activity
/// first, each kept unless a kept one has its name or its body, else moved into the archive
/// with an `absorbed_into` note naming the kept one.
fn join_duplicates(
    pass: &Pass<'_>,
    own: &[Skill],
    activity: &dyn Fn(&Skill) -> i64,
    report: &mut Report,
) -> Vec<Skill> {
    let mut ordered: Vec<(i64, &Skill, Option<String>)> = own
        .iter()
        .map(|skill| {
            let text = fs::read(&skill.file)
                .ok()
                .map(|b| body(&String::from_utf8_lossy(&b)).to_owned())
                .filter(|b| !b.is_empty());
            (activity(skill), skill, text)
        })
        .collect();
    ordered.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.rel.cmp(&b.1.rel)));
    let mut kept: Vec<(&Skill, Option<String>)> = Vec::new();
    for (at, skill, text) in ordered {
        let into = kept.iter().find(|(other, other_text)| {
            other.name == skill.name || (text.is_some() && *other_text == text)
        });
        let Some((into, _)) = into else {
            kept.push((skill, text));
            continue;
        };
        let moved = Moved {
            name: skill.name.clone(),
            from: skill.rel.clone(),
            to: String::new(),
            last_activity: at,
            absorbed_into: Some(into.rel.clone()),
        };
        match archive(pass, skill, moved, report) {
            Some(moved) => report.joined.push(moved),
            None => kept.push((skill, text)),
        }
    }
    let mut kept: Vec<Skill> = kept.into_iter().map(|(s, _)| s.clone()).collect();
    kept.sort_by(|a, b| a.rel.cmp(&b.rel));
    kept
}

/// Moves `skill` into the archive as `<dir name>-<now>` (a free name with a counter when that is
/// taken) and leaves the note there; a dry run only names the target. None when the move failed,
/// with a line in the report's failures.
fn archive(pass: &Pass<'_>, skill: &Skill, mut moved: Moved, report: &mut Report) -> Option<Moved> {
    let root = pass.skills_dir.join(ARCHIVE);
    let base = skill
        .dir
        .file_name()
        .map_or_else(|| skill.name.clone(), |n| n.to_string_lossy().into_owned());
    let mut target = root.join(format!("{base}-{}", pass.now));
    let mut n = 1;
    while fs::symlink_metadata(&target).is_ok() {
        n += 1;
        target = root.join(format!("{base}-{}-{n}", pass.now));
    }
    moved.to = target
        .strip_prefix(pass.skills_dir)
        .unwrap_or(&target)
        .to_string_lossy()
        .into_owned();
    if pass.dry_run {
        return Some(moved);
    }
    let made = fs::DirBuilder::new()
        .recursive(true)
        .create(&root)
        .and_then(|()| fs::rename(&skill.dir, &target));
    if let Err(e) = made {
        report
            .failures
            .push(format!("archive {}: {e}", skill.dir.display()));
        return None;
    }
    let note = json!({
        "reason": if moved.absorbed_into.is_some() { "duplicate" } else { "unused" },
        "archived_at": pass.now,
        "last_activity": moved.last_activity,
        "from": moved.from,
        "absorbed_into": moved.absorbed_into,
        "restore": "move this directory back to `from` and remove this note",
    });
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(target.join(NOTE))
        .and_then(|mut file| file.write_all(format!("{note:#}\n").as_bytes()));
    if let Err(e) = written {
        report
            .failures
            .push(format!("note {}: {e}", target.join(NOTE).display()));
    }
    Some(moved)
}

/// The own skills of `left` with lint errors and the rules found, with the tools of the pass and
/// the names of every skill of every layer.
fn broken(
    pass: &Pass<'_>,
    skills: &[(Layer, Skill)],
    left: &[Skill],
) -> Vec<(String, Vec<&'static str>)> {
    let names: Vec<String> = skills.iter().map(|(_, s)| s.name.clone()).collect();
    let known = Known {
        tools: pass.tools,
        skills: &names,
    };
    let mut found = Vec::new();
    for skill in left {
        let Ok(findings) = skill_lint::lint_skill(&skill.file, known) else {
            continue;
        };
        let mut rules: Vec<&'static str> = findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
            .map(|f| f.rule)
            .collect();
        rules.dedup();
        if !rules.is_empty() {
            found.push((skill.name.clone(), rules));
        }
    }
    found
}

/// Drops the usage log's lines older than [`ARCHIVE_AFTER_DAYS`] days and its malformed lines,
/// rewriting it through a temporary file and a rename; a dry run only counts them. A line the
/// engine appends between the read and the rename is lost, which costs one use.
fn compact(pass: &Pass<'_>, usage: &[(i64, String)], malformed: usize, report: &mut Report) {
    let cutoff = pass.now - ARCHIVE_AFTER_DAYS * DAY;
    let keep: Vec<&(i64, String)> = usage.iter().filter(|(secs, _)| *secs > cutoff).collect();
    let dropped = usage.len() - keep.len() + malformed;
    if dropped == 0 {
        return;
    }
    report.compacted = dropped;
    if pass.dry_run {
        return;
    }
    let mut text = String::new();
    for (secs, name) in keep {
        let _ = writeln!(text, "{secs}\t{name}");
    }
    let log = pass.skills_dir.join(USAGE_LOG);
    if let Err(e) = replace(&log, text.as_bytes()) {
        report.failures.push(format!("{}: {e}", log.display()));
    }
}

/// Appends the metrics line and rewrites the report file; a failure is a line of the report.
fn write_outputs(pass: &Pass<'_>, report: &Report) {
    let metrics = pass.state_dir.join(METRICS);
    let line = format!("{}\n", report.metrics(pass.trigger));
    let appended = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(&metrics)
        .and_then(|mut file| file.write_all(line.as_bytes()));
    if let Err(e) = appended {
        eprintln!("paseka-plugins: {}: {e}", metrics.display());
    }
    let path = pass.state_dir.join(REPORT);
    if let Err(e) = replace(&path, report.text().as_bytes()) {
        eprintln!("paseka-plugins: {}: {e}", path.display());
    }
}

/// The lock of a changing pass, taken without waiting.
fn take_lock(state_dir: &Path) -> Result<File, String> {
    fs::DirBuilder::new()
        .recursive(true)
        .create(state_dir)
        .map_err(|e| format!("{}: {e}", state_dir.display()))?;
    let path = state_dir.join(LOCK);
    let file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err("another skills curator pass is running".into()),
        Err(TryLockError::Error(e)) => Err(format!("{}: {e}", path.display())),
    }
}

/// The Unix time of [`NIGHT_AT`] in the logical day of `t`.
fn night_at(host: &Host, t: i64) -> i64 {
    let begin = host.next_boundary(t) - DAY;
    let start = i64::from(host.settings().day_start);
    begin + (i64::from(NIGHT_AT) - start).rem_euclid(1_440) * 60
}

/// The host's nightly pass: once a logical day at [`NIGHT_AT`] or, when the host was down then,
/// at its next pass of the loop that day; answers when to look again, none without
/// `engine.skills_dir`. The first night only records it (the reference defers its first run by
/// an interval), so a skill's clock starts then. It says one line on stderr and never fails the
/// host.
pub fn nightly(host: &Host, now: i64) -> Option<i64> {
    let skills_dir = host.settings().skills_dir.clone()?;
    let state_dir = host.settings().state.clone();
    let day = host.day_of(now);
    let tomorrow = night_at(host, host.next_boundary(now) + 60);
    let mut state = State::read(&state_dir);
    if state.last_day.as_deref().is_some_and(|d| d >= day.as_str()) {
        return Some(tomorrow);
    }
    let at = night_at(host, now);
    if now < at {
        return Some(at);
    }
    match state.since {
        None => {
            state.since = Some(now);
            eprintln!(
                "paseka-plugins: skills curator: first night recorded; the first pass is the next night"
            );
        }
        Some(since) => {
            let tools = known_tools(&host.packages());
            let pass = Pass {
                skills_dir: &skills_dir,
                state_dir: &state_dir,
                tools: &tools,
                now,
                since,
                dry_run: false,
                trigger: Trigger::Night,
            };
            match curate(&pass) {
                Ok(report) => eprintln!("paseka-plugins: {}", report.summary()),
                Err(e) => eprintln!("paseka-plugins: skills curator: {e}"),
            }
        }
    }
    state.last_day = Some(day);
    if let Err(e) = state.write(&state_dir) {
        eprintln!("paseka-plugins: skills curator: {e}");
    }
    Some(tomorrow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const NOW: i64 = 1_800_000_000;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("paseka-skill-curator-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("skills")).unwrap();
            fs::create_dir_all(dir.join("state")).unwrap();
            Self(dir)
        }

        fn skills(&self) -> PathBuf {
            self.0.join("skills")
        }

        fn state(&self) -> PathBuf {
            self.0.join("state")
        }

        /// Writes the skill `rel` named after its directory, with `body`, its mtime `days`
        /// before [`NOW`].
        fn skill(&self, rel: &str, body: &str, days: i64) {
            let dir = self.skills().join(rel);
            fs::create_dir_all(&dir).unwrap();
            let name = Path::new(rel).file_name().unwrap().to_string_lossy();
            let text = format!(
                "---\nname: {name}\ndescription: A fictional skill.\n---\n# Steps\n\n{body}\n"
            );
            let path = dir.join("SKILL.md");
            fs::write(&path, text).unwrap();
            let at = std::time::UNIX_EPOCH
                + std::time::Duration::from_secs(u64::try_from(NOW - days * DAY).unwrap());
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(at)
                .unwrap();
        }

        fn used(&self, name: &str, days: i64) {
            let mut log = OpenOptions::new()
                .append(true)
                .create(true)
                .open(self.skills().join(USAGE_LOG))
                .unwrap();
            writeln!(log, "{}\t{name}", NOW - days * DAY).unwrap();
        }

        fn pass(&self, tools: &[String], dry_run: bool) -> Report {
            curate(&Pass {
                skills_dir: &self.skills(),
                state_dir: &self.state(),
                tools,
                now: NOW,
                since: 0,
                dry_run,
                trigger: Trigger::Manual,
            })
            .unwrap()
        }

        /// Every file under the skills directory, relative, with its bytes.
        fn tree(&self) -> Vec<(String, Vec<u8>)> {
            let root = self.skills();
            let mut found = Vec::new();
            let mut stack = vec![root.clone()];
            while let Some(dir) = stack.pop() {
                for entry in fs::read_dir(&dir).unwrap().flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else {
                        let rel = path.strip_prefix(&root).unwrap().to_string_lossy();
                        found.push((rel.into_owned(), fs::read(&path).unwrap()));
                    }
                }
            }
            found.sort();
            found
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn names(report: &Report) -> (Vec<&str>, Vec<&str>, Vec<&str>) {
        (
            report.stale.iter().map(|(n, _)| n.as_str()).collect(),
            report.archived.iter().map(|m| m.name.as_str()).collect(),
            report.joined.iter().map(|m| m.name.as_str()).collect(),
        )
    }

    #[test]
    fn thresholds_follow_the_last_activity_of_use_and_mtime() {
        let s = Scratch::new("thresholds");
        s.skill("fresh", "Fresh steps.", 29);
        s.skill("stale", "Stale steps.", 31);
        s.skill("old", "Old steps.", 91);
        s.skill("old-but-used", "Used steps.", 200);
        s.used("old-but-used", 10);
        s.skill("old-used-long-ago", "Long ago steps.", 200);
        s.used("old-used-long-ago", 95);
        let report = s.pass(&[], false);
        assert_eq!(
            names(&report),
            (vec!["stale"], vec!["old", "old-used-long-ago"], vec![])
        );
        assert_eq!(report.stale[0].1, NOW - 31 * DAY);
        let old = &report.archived[0];
        assert_eq!(old.from, "old");
        assert_eq!(old.to, format!(".archive/old-{NOW}"));
        let moved = s.skills().join(&old.to);
        assert!(moved.join("SKILL.md").is_file());
        assert!(!s.skills().join("old").exists());
        let note: Value =
            serde_json::from_str(&fs::read_to_string(moved.join(NOTE)).unwrap()).unwrap();
        assert_eq!(note["reason"], "unused");
        assert_eq!(note["from"], "old");
        assert_eq!(note["last_activity"], NOW - 91 * DAY);
        assert_eq!(note["archived_at"], NOW);
        assert_eq!(
            report.archived[1].last_activity,
            NOW - 95 * DAY,
            "the newest of use and mtime"
        );
    }

    #[test]
    fn the_first_night_holds_every_clock() {
        let s = Scratch::new("since");
        s.skill("ancient", "Ancient steps.", 400);
        let report = curate(&Pass {
            skills_dir: &s.skills(),
            state_dir: &s.state(),
            tools: &[],
            now: NOW,
            since: NOW - 40 * DAY,
            dry_run: false,
            trigger: Trigger::Night,
        })
        .unwrap();
        assert_eq!(names(&report), (vec!["ancient"], vec![], vec![]));
    }

    #[test]
    fn core_plugin_and_dot_directories_are_never_touched() {
        let s = Scratch::new("layers");
        s.skill("core/hive-tasks", "Core steps.", 400);
        s.skill("plugin-garden/watering", "Plugin steps.", 400);
        s.skill(".hidden/secret", "Hidden steps.", 400);
        s.skill(".archive/older-1", "Archived steps.", 400);
        s.skill("household/laundry", "Own steps.", 400);
        // A second skill named like a core one and one with a core skill's body are own ones.
        s.skill("mine/hive-tasks", "Own copy.", 1);
        let before: Vec<_> = s
            .tree()
            .into_iter()
            .filter(|(rel, _)| !rel.starts_with("household") && !rel.starts_with("mine"))
            .collect();
        let report = s.pass(&[], false);
        assert_eq!(
            report.layers,
            Layers {
                core: 1,
                plugin: 1,
                own: 2
            }
        );
        assert_eq!(names(&report), (vec![], vec!["laundry"], vec![]));
        let after: Vec<_> = s
            .tree()
            .into_iter()
            .filter(|(rel, _)| {
                !rel.starts_with("household")
                    && !rel.starts_with("mine")
                    && !rel.starts_with(&format!(".archive/laundry-{NOW}"))
            })
            .collect();
        assert_eq!(before, after);
    }

    #[test]
    fn duplicates_keep_the_newer_activity_and_archive_the_other() {
        let s = Scratch::new("duplicates");
        s.skill("a/notes", "Same name, older.", 20);
        s.skill("b/notes", "Same name, newer.", 2);
        s.skill("tidy", "One body.", 5);
        s.skill("tidy-copy", "One body.", 10);
        s.used("tidy-copy", 1);
        let report = s.pass(&[], false);
        let joined: Vec<(&str, &str, Option<&str>)> = report
            .joined
            .iter()
            .map(|m| (m.name.as_str(), m.from.as_str(), m.absorbed_into.as_deref()))
            .collect();
        assert_eq!(
            joined,
            [
                ("tidy", "tidy", Some("tidy-copy")),
                ("notes", "a/notes", Some("b/notes"))
            ]
        );
        assert!(s.skills().join("b/notes/SKILL.md").is_file());
        assert!(s.skills().join("tidy-copy/SKILL.md").is_file());
        assert!(!s.skills().join("a/notes").exists());
        let note: Value = serde_json::from_str(
            &fs::read_to_string(s.skills().join(&report.joined[1].to).join(NOTE)).unwrap(),
        )
        .unwrap();
        assert_eq!(note["reason"], "duplicate");
        assert_eq!(note["absorbed_into"], "b/notes");
        assert_eq!(
            fs::read_to_string(s.skills().join(&report.joined[1].to).join("SKILL.md")).unwrap(),
            "---\nname: notes\ndescription: A fictional skill.\n---\n# Steps\n\nSame name, older.\n",
            "the text is never merged"
        );
        assert_eq!(report.layers.own, 4);
    }

    #[test]
    fn a_broken_skill_is_reported_and_left_as_it_is() {
        let s = Scratch::new("broken");
        s.skill(
            "letters",
            "Call hive_creat, then load no-such-skill; keep notes in /Users/someone/x.",
            1,
        );
        s.skill("fine", "Call hive_create.", 1);
        let before = s.tree();
        let tools = vec!["hive_create".to_owned()];
        let report = s.pass(&tools, false);
        assert_eq!(
            report.broken,
            [(
                "letters".to_owned(),
                vec!["unknown-tool", "unknown-skill", "home-path"]
            )]
        );
        let after: Vec<_> = s
            .tree()
            .into_iter()
            .filter(|(rel, _)| rel != USAGE_LOG)
            .collect();
        assert_eq!(before, after);
    }

    #[test]
    fn a_pass_never_deletes_a_file_and_a_dry_run_changes_nothing() {
        let s = Scratch::new("never-deletes");
        s.skill("old", "Old steps.", 120);
        fs::create_dir_all(s.skills().join("old/references")).unwrap();
        fs::write(s.skills().join("old/references/a.md"), "a\n").unwrap();
        s.skill("twin", "Twin.", 3);
        s.skill("twin-b", "Twin.", 4);
        s.used("old", 200);
        let before = s.tree();
        let dry = s.pass(&[], true);
        assert_eq!(s.tree(), before, "a dry run moves nothing");
        assert!(
            fs::read_dir(s.state()).unwrap().next().is_none(),
            "nor writes"
        );
        assert_eq!(names(&dry), (vec![], vec!["old"], vec!["twin-b"]));
        assert_eq!(dry.compacted, 1);
        let real = s.pass(&[], false);
        assert_eq!(names(&real), names(&dry));
        let mut contents: Vec<Vec<u8>> = s
            .tree()
            .into_iter()
            .filter(|(rel, _)| rel != USAGE_LOG && !rel.ends_with(NOTE))
            .map(|(_, bytes)| bytes)
            .collect();
        let mut expected: Vec<Vec<u8>> = before
            .into_iter()
            .filter(|(rel, _)| rel != USAGE_LOG)
            .map(|(_, bytes)| bytes)
            .collect();
        contents.sort();
        expected.sort();
        assert_eq!(contents, expected, "every file is still there");
    }

    #[test]
    fn the_usage_log_keeps_only_its_last_ninety_days() {
        let s = Scratch::new("compact");
        s.skill("kept", "Kept.", 1);
        s.used("kept", 100);
        s.used("kept", 89);
        s.used("kept", 3);
        let log = s.skills().join(USAGE_LOG);
        let mut file = OpenOptions::new().append(true).open(&log).unwrap();
        file.write_all(b"not a line\n").unwrap();
        drop(file);
        let report = s.pass(&[], false);
        assert_eq!(report.compacted, 2);
        assert_eq!(report.uses, 1);
        assert_eq!(
            fs::read_to_string(&log).unwrap(),
            format!("{}\tkept\n{}\tkept\n", NOW - 89 * DAY, NOW - 3 * DAY)
        );
        assert_eq!(
            fs::metadata(&log).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let again = s.pass(&[], false);
        assert_eq!(again.compacted, 0);
    }

    #[test]
    fn each_pass_appends_one_metrics_line_of_counts() {
        let s = Scratch::new("metrics");
        s.skill("core/outbound-writing", "Core.", 1);
        s.skill("plugin-garden/watering", "Plugin.", 1);
        s.skill("notes", "Notes.", 40);
        s.skill("letters", "Letters.", 1);
        s.used("letters", 2);
        s.used("letters", 3);
        s.used("outbound-writing", 1);
        s.pass(&[], false);
        s.pass(&[], false);
        let text = fs::read_to_string(s.state().join(METRICS)).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[0],
            json!({
                "time": NOW,
                "trigger": "manual",
                "skills": {"core": 1, "plugin": 1, "own": 2},
                "uses_30d": {"total": 3, "own": {"letters": 2, "notes": 0}},
                "stale": 1,
                "archived": 0,
                "duplicates_joined": 0,
                "broken": 0,
            })
        );
        let report = fs::read_to_string(s.state().join(REPORT)).unwrap();
        assert!(report.starts_with("skills curator: core 1, plugin 1, own 2, uses in 30 days 3, stale 1, archived 0, duplicates joined 0, broken 0\n"), "{report}");
        assert!(report.contains("stale notes: last activity "), "{report}");
    }

    #[test]
    fn the_state_reads_what_it_wrote_and_survives_a_bad_file() {
        let s = Scratch::new("state");
        assert_eq!(State::read(&s.state()), State::default());
        let state = State {
            since: Some(NOW),
            last_day: Some("2027-01-15".into()),
        };
        state.write(&s.state()).unwrap();
        assert_eq!(State::read(&s.state()), state);
        fs::write(s.state().join(STATE), "{").unwrap();
        assert_eq!(State::read(&s.state()), State::default());
    }

    #[test]
    fn a_second_changing_pass_waits_for_the_first() {
        let s = Scratch::new("lock");
        let _held = take_lock(&s.state()).unwrap();
        let tried = curate(&Pass {
            skills_dir: &s.skills(),
            state_dir: &s.state(),
            tools: &[],
            now: NOW,
            since: 0,
            dry_run: false,
            trigger: Trigger::Manual,
        });
        assert!(tried.is_err());
    }
}
