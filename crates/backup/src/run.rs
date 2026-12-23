//! `paseka-backup backup` (ADR-0118 sections 6, 8, 9 and 11): the spool, restic and its password,
//! the `[[pre]]` commands, the plan, the database copies and the command states, `manifest.json`
//! and the stale spool files, the two lists, then per repository its init when it is a new local
//! one or an `s3:` one its probe does not find, `unlock` of its stale locks, a `restic copy` of its
//! source's new snapshot or a direct `restic backup`, and after its snapshot `forget` and `check`;
//! then the night against its `[budget]` (ADR-0176).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Display;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use paseka_contracts::generated::c1;
use serde_json::json;

use crate::budget::{self, Night};
use crate::child::{self, Lines, Stderr};
use crate::command::capture;
use crate::config::{Config, CopyMethod, Kind, NIGHTLY_TAG, Pre, Repository, Url};
use crate::copy::{self, Copies, FINGERPRINTS, MIB};
use crate::day::Day;
use crate::init::{create, exists, write_key};
use crate::plan::{self, CommandState, Plan, shown_argv};
use crate::restic::{Output, RETRY_LOCK, Restic, ended, sftp_options, url_arg};
use crate::spool::{LOCK, Spool, write_atomic};
use crate::{Dirs, inbox, shown, sqlite, unwritten};

/// The list of spool files with their sources, read by a restore.
pub const MANIFEST: &str = "manifest.json";
/// restic's `--files-from-verbatim`, removed after the run.
pub const FILES_FROM: &str = ".files-from";
/// restic's `--exclude-file`, removed after the run.
pub const EXCLUDES: &str = ".excludes";

/// The parts of `check --read-data-subset`: every pack is read once in this many weeks.
const READ_DATA_PARTS: i64 = 28;

/// The spool's own files, which are no state's.
const OWN: [&str; 5] = [LOCK, FINGERPRINTS, MANIFEST, FILES_FROM, EXCLUDES];

/// The run's two lists and, while `max_added_packed` is set, the paths of its list that restic's
/// `verbose_status` bytes are counted under.
struct Lists<'a> {
    files_from: &'a Path,
    excludes: &'a Path,
    roots: Option<&'a [PathBuf]>,
}

/// One spool file a state of this run names.
struct Named {
    source: PathBuf,
    kind: &'static str,
    module: String,
    /// A rows copy, listed with `"copy": "rows"`.
    rows: bool,
}

/// A command's stdout and its failures, each one stderr line. The first failed write to stdout
/// is a failure, and nothing more is written there.
pub(crate) struct Report<W: Write> {
    out: W,
    failures: usize,
    broken: bool,
}

impl<W: Write> Report<W> {
    pub(crate) fn new(out: W) -> Self {
        Self {
            out,
            failures: 0,
            broken: false,
        }
    }

    pub(crate) fn failures(&self) -> usize {
        self.failures
    }

    pub(crate) fn flush(&mut self) {
        if !self.broken {
            let flushed = self.out.flush();
            self.written(flushed);
        }
    }

    pub(crate) fn line(&mut self, line: impl Display) {
        if !self.broken {
            let written = writeln!(self.out, "{line}");
            self.written(written);
        }
    }

    pub(crate) fn fail(&mut self, line: impl Display) {
        self.flush();
        eprintln!("{line}");
        self.failures += 1;
    }

    fn written(&mut self, result: std::io::Result<()>) {
        if let Err(e) = result {
            self.broken = true;
            self.fail(unwritten(&e));
        }
    }

    /// One line a child printed, escaped and clipped, under `label`.
    fn output(&mut self, label: &str, line: &[u8]) {
        self.line(format_args!("{label}: {}", child::printable(line)));
    }

    /// restic's error messages and its last other lines under `label`.
    pub(crate) fn restic(&mut self, label: &str, out: &Output) {
        for error in &out.errors {
            self.line(format_args!("{label} error: {error}"));
        }
        if out.error_count > out.errors.len() {
            self.line(format_args!(
                "{label}: {} more errors",
                out.error_count - out.errors.len()
            ));
        }
        for line in &out.other {
            self.line(format_args!("{label} restic: {line}"));
        }
    }
}

/// Runs `backup` for `config` with the parent's environment `env` on the UTC day `today`; returns
/// the exit code.
pub fn backup(
    config: &Config,
    dirs: &Dirs,
    env: &[(OsString, OsString)],
    today: Day,
    out: impl Write,
) -> u8 {
    let started = Instant::now();
    let start = unix_now().as_secs();
    let mut report = Report::new(out);
    let spool = match Spool::open(&config.spool) {
        Ok(spool) => spool,
        Err(line) => {
            report.fail(line);
            return 1;
        }
    };
    let ready = Restic::find(dirs, env, &config.password_file).and_then(|restic| {
        restic.check_version()?;
        Ok((first_use(config)?, restic))
    });
    let (first_use, restic) = match ready {
        Ok(ready) => ready,
        Err(line) => {
            report.fail(line);
            return 1;
        }
    };

    for pre in config.manifests.iter().flat_map(|m| &m.pre) {
        run_pre(&restic, pre, &mut report);
    }
    let plan = plan::plan(config, dirs);
    for line in &plan.skipped {
        report.line(line);
    }
    for line in &plan.failures {
        report.fail(line);
    }
    let phase = Instant::now();
    let reserve = plan.commands.iter().fold(0u64, |sum, c| {
        sum.saturating_add(c.max_mb.saturating_mul(MIB))
    });
    let copies = match copy::copy_databases(&spool, &plan.databases, reserve, &sqlite::LIMITS) {
        Ok(copies) => copies,
        Err(line) => {
            report.fail(line);
            return 1;
        }
    };
    for line in &copies.lines {
        report.line(line);
    }
    for line in &copies.failures {
        report.fail(line);
    }
    report.line(format_args!(
        "phase copies {} ms",
        phase.elapsed().as_millis()
    ));
    for state in &plan.commands {
        command_state(&restic, &spool, state, &mut report);
    }

    let mut named = named(config, &plan, &copies);
    stale(&spool, &mut named, &plan.unread, &mut report);
    let listed = manifest(&spool, &named, &mut report);
    let lists = lists(&spool, &plan, &listed, &mut report);
    let roots: Option<Vec<PathBuf>> = config
        .budget
        .max_added_packed
        .map(|_| plan.paths.iter().chain(&listed).cloned().collect());
    if let Some((files_from, excludes)) = &lists {
        let keyed = !first_use
            || match write_key(&config.password_file) {
                Ok(()) => {
                    report.line(format_args!(
                        "password {}: written for the first use",
                        shown(&config.password_file)
                    ));
                    true
                }
                Err(line) => {
                    report.fail(line);
                    false
                }
            };
        if keyed {
            let lists = Lists {
                files_from,
                excludes,
                roots: roots.as_deref(),
            };
            let nights = repositories(&restic, config, &lists, today, &mut report);
            over_budget(config, &nights, started.elapsed(), start, &mut report);
        }
        for list in [files_from, excludes] {
            match fs::remove_file(list) {
                Err(e) if e.kind() != ErrorKind::NotFound => report.fail(format_args!(
                    "paseka-backup: list: {} cannot be removed: {e}",
                    shown(list)
                )),
                _ => {}
            }
        }
    }
    finish(started, &mut report);
    u8::from(report.failures > 0)
}

/// One `[[pre]]` (section 6 step 4): its stdout and stderr into the run's output, then a line of
/// how it ended; a non-zero exit, a timeout, an exec error or an unread output warns, or fails
/// the run when `fatal`.
fn run_pre(restic: &Restic, pre: &Pre, report: &mut Report<impl Write>) {
    let shown = shown_argv(&pre.argv);
    let started = Instant::now();
    let mut command = restic.child(&pre.argv[0]);
    command.args(&pre.argv[1..]);
    let mut lines = Lines::default();
    let ran = child::run(
        command,
        &Stderr::Merged,
        Some(Duration::from_secs(pre.timeout_s)),
        |block| {
            lines.feed(block, |line| report.output("pre output", line));
            true
        },
    );
    lines.finish(|line| report.output("pre output", line));
    let problem = match ran {
        Ok(done) if done.timed_out => format!("timed out after {} s", pre.timeout_s),
        Ok(child::Ended {
            unread: Some(e), ..
        }) => format!("its output cannot be read: {e}"),
        Ok(done) if done.status.success() => {
            report.line(format_args!(
                "pre {shown}: exited 0 ({} ms)",
                started.elapsed().as_millis()
            ));
            return;
        }
        Ok(done) => ended(done.status),
        Err(e) => format!("cannot be run: {e}"),
    };
    if pre.fatal {
        report.fail(format_args!("paseka-backup: pre: {shown}: {problem}"));
    } else {
        report.line(format_args!(
            "warning: pre {shown}: {problem}; the run goes on with the data as it is"
        ));
    }
}

/// One due command state (section 6 step 7): its new output in the spool, or one failure line
/// and its previous output kept.
fn command_state(
    restic: &Restic,
    spool: &Spool,
    state: &CommandState,
    report: &mut Report<impl Write>,
) {
    let label = state.spool_name.to_string_lossy().into_owned();
    let dest = spool.dir().join(&state.spool_name);
    let started = Instant::now();
    let mut command = restic.child(&state.argv[0]);
    command.args(&state.argv[1..]);
    let captured = capture(command, &dest, state.max_mb, state.timeout_s);
    for line in &captured.stderr {
        report.line(format_args!("command {label} stderr: {line}"));
    }
    match captured.bytes {
        Ok(bytes) => report.line(format_args!(
            "command {label} -> {}: {bytes} B ({} ms)",
            shown(&dest),
            started.elapsed().as_millis()
        )),
        Err(reason) => {
            let kept = if dest.symlink_metadata().is_ok() {
                "; the previous output is kept"
            } else {
                ""
            };
            report.fail(format_args!(
                "paseka-backup: command: {label}: {reason}{kept}"
            ));
        }
    }
}

/// Whether this is the first use of section 8: no password file, and every repository local
/// without a `config` or the `s3:` one of the R2 target, which its init probes.
///
/// # Errors
/// The one line of a password file that is missing outside the first use or cannot be opened.
fn first_use(config: &Config) -> Result<bool, String> {
    let file = &config.password_file;
    match File::open(file) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if config.repositories.iter().all(|r| match &r.url {
                Url::Local(path) => !holds_config(path),
                Url::S3 { .. } => true,
                Url::Sftp { .. } | Url::Rclone(_) => false,
            }) {
                Ok(true)
            } else {
                Err(format!(
                    "paseka-backup: password: {} does not exist, and a repository is not a new local one",
                    shown(file)
                ))
            }
        }
        Err(e) => Err(format!(
            "paseka-backup: password: {} cannot be opened: {e}",
            shown(file)
        )),
    }
}

fn holds_config(repository: &Path) -> bool {
    repository.join("config").symlink_metadata().is_ok()
}

/// The spool files the states of this run name, by spool name: every database copied, reused or
/// failed but not gone, every required `sqlite` state, every `command` state.
fn named(config: &Config, plan: &Plan, copies: &Copies) -> BTreeMap<PathBuf, Named> {
    let mut named = BTreeMap::new();
    for db in &plan.databases {
        if !copies.dropped.contains(&db.spool_name) {
            named.insert(
                db.spool_name.clone(),
                Named {
                    source: db.path.clone(),
                    kind: "sqlite",
                    module: db.module.clone(),
                    rows: db.rows,
                },
            );
        }
    }
    for state in config.manifests.iter().flat_map(|m| &m.states) {
        let keeps = match state.kind {
            Kind::Sqlite { replicate, .. } => !state.optional && !replicate,
            Kind::Command { .. } => true,
            Kind::Dir { .. } | Kind::File => false,
        };
        if let (true, Some(name)) = (keeps, state.spool_name()) {
            named.entry(PathBuf::from(name)).or_insert_with(|| Named {
                source: state.path.clone(),
                kind: state.kind.name(),
                module: state.module.clone(),
                rows: matches!(
                    state.kind,
                    Kind::Sqlite {
                        copy: CopyMethod::Rows,
                        ..
                    }
                ),
            });
        }
    }
    named
}

/// Writes `manifest.json` of the named spool files that exist when it changes, and returns their
/// paths and its own.
fn manifest(
    spool: &Spool,
    named: &BTreeMap<PathBuf, Named>,
    report: &mut Report<impl Write>,
) -> Vec<PathBuf> {
    let mut listed = Vec::new();
    let mut files = Vec::new();
    for (name, file) in named {
        let path = spool.dir().join(name);
        if path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            let mut entry = json!({
                "spool": name.to_string_lossy(),
                "source": file.source.to_string_lossy(),
                "kind": file.kind,
                "module": file.module,
            });
            if file.rows {
                entry["copy"] = json!("rows");
            }
            files.push(entry);
            listed.push(path);
        }
    }
    let path = spool.dir().join(MANIFEST);
    let mut bytes = match serde_json::to_vec_pretty(&json!({ "files": files })) {
        Ok(bytes) => bytes,
        Err(e) => {
            report.fail(format_args!("paseka-backup: manifest: cannot be made: {e}"));
            return listed;
        }
    };
    bytes.push(b'\n');
    let unchanged = fs::read(&path).is_ok_and(|old| old == bytes);
    if unchanged {
        report.line(format_args!(
            "manifest {}: {} files, unchanged",
            shown(&path),
            files.len()
        ));
    } else if let Err(e) = write_atomic(&path, &bytes) {
        report.fail(format_args!(
            "paseka-backup: manifest: {} cannot be written: {e}",
            shown(&path)
        ));
        return listed;
    } else {
        report.line(format_args!(
            "manifest {}: {} files, written",
            shown(&path),
            files.len()
        ));
    }
    listed.push(path);
    listed
}

/// Deletes the spool files and fingerprints no state of this run names, with one line of counts.
/// The files and fingerprints under a spool name of `unread` stay, the files named from now on.
fn stale(
    spool: &Spool,
    named: &mut BTreeMap<PathBuf, Named>,
    unread: &[PathBuf],
    report: &mut Report<impl Write>,
) {
    let mut stale = Stale {
        named,
        unread,
        removed: 0,
    };
    stale.remove(spool.dir(), Path::new(""), report);
    let removed = stale.removed;
    let file = spool.dir().join(FINGERPRINTS);
    let (mut store, unreadable) = copy::load(&file);
    let mut entries = 0;
    if unreadable.is_none() {
        let before = store.len();
        store.retain(|key, _| {
            let key = Path::new(key);
            named.contains_key(key) || unread.iter().any(|kept| key.starts_with(kept))
        });
        entries = before - store.len();
        if entries > 0
            && let Err(e) = copy::save(&file, &store)
        {
            report.fail(format_args!(
                "paseka-backup: stale: {} cannot be written: {e}",
                shown(&file)
            ));
        }
    }
    report.line(format_args!(
        "stale: removed {removed} spool files and {entries} fingerprints"
    ));
}

/// The walk of the spool for [`stale`].
struct Stale<'a> {
    named: &'a mut BTreeMap<PathBuf, Named>,
    unread: &'a [PathBuf],
    removed: usize,
}

impl Stale<'_> {
    fn remove(&mut self, dir: &Path, relative: &Path, report: &mut Report<impl Write>) {
        let entries = match fs::read_dir(dir).and_then(Iterator::collect::<Result<Vec<_>, _>>) {
            Ok(entries) => entries,
            Err(e) => {
                report.fail(format_args!(
                    "paseka-backup: stale: {} cannot be read: {e}",
                    shown(dir)
                ));
                return;
            }
        };
        for entry in entries {
            let name = entry.file_name();
            let path = entry.path();
            let inner = relative.join(&name);
            if relative.as_os_str().is_empty() && OWN.iter().any(|own| name == *own) {
                continue;
            }
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(e) => {
                    report.fail(format_args!(
                        "paseka-backup: stale: {} cannot be read: {e}",
                        shown(&path)
                    ));
                    continue;
                }
            };
            if kind.is_dir() {
                self.remove(&path, &inner, report);
                if fs::read_dir(&path).is_ok_and(|mut d| d.next().is_none())
                    && let Err(e) = fs::remove_dir(&path)
                {
                    report.fail(format_args!(
                        "paseka-backup: stale: {} cannot be removed: {e}",
                        shown(&path)
                    ));
                }
            } else if !self.named.contains_key(&inner) {
                if let Some(kept) = self.kept(&inner) {
                    self.named.insert(inner, kept);
                    continue;
                }
                match fs::remove_file(&path) {
                    Ok(()) => self.removed += 1,
                    Err(e) => report.fail(format_args!(
                        "paseka-backup: stale: {} cannot be removed: {e}",
                        shown(&path)
                    )),
                }
            }
        }
    }

    /// The copy at spool name `inner` of a database found earlier where the scan cannot read
    /// now: `<module>/.found/<path>` under a name of `unread`.
    fn kept(&self, inner: &Path) -> Option<Named> {
        self.unread.iter().find(|kept| inner.starts_with(kept))?;
        let mut parts = inner.components();
        let module = parts.next()?.as_os_str().to_string_lossy().into_owned();
        parts.next()?;
        Some(Named {
            source: Path::new("/").join(parts.as_path()),
            kind: "sqlite",
            module,
            rows: false,
        })
    }
}

/// Writes `.files-from` (the present `dir` and `file` states, then `listed`) and `.excludes`;
/// none when either cannot be written.
fn lists(
    spool: &Spool,
    plan: &Plan,
    listed: &[PathBuf],
    report: &mut Report<impl Write>,
) -> Option<(PathBuf, PathBuf)> {
    let mut files = Vec::new();
    for path in plan.paths.iter().chain(listed) {
        let bytes = path.as_os_str().as_bytes();
        if bytes.contains(&b'\n') || bytes.ends_with(b"\r") {
            report.fail(format_args!(
                "paseka-backup: list: {} ends a line inside its name; restic cannot read it from a list",
                shown(path)
            ));
            continue;
        }
        files.extend_from_slice(bytes);
        files.push(b'\n');
    }
    let mut excludes = String::new();
    for pattern in &plan.excludes {
        if pattern.contains('\n') {
            report.fail(format_args!(
                "paseka-backup: list: exclude {} holds a newline; restic cannot read it from a file",
                crate::escape_controls(pattern)
            ));
            continue;
        }
        excludes.push_str(&exclude_line(pattern));
        excludes.push('\n');
    }
    let files_from = spool.dir().join(FILES_FROM);
    let exclude_file = spool.dir().join(EXCLUDES);
    for (path, bytes) in [
        (&files_from, files.as_slice()),
        (&exclude_file, excludes.as_bytes()),
    ] {
        if let Err(e) = write_atomic(path, bytes) {
            report.fail(format_args!(
                "paseka-backup: list: {} cannot be written: {e}",
                shown(path)
            ));
            let _ = fs::remove_file(&files_from);
            return None;
        }
    }
    Some((files_from, exclude_file))
}

/// `pattern` as one line of restic's `--exclude-file`, which trims blanks at both ends of a line
/// and expands `$NAME` and `${NAME}`, `$$` giving one `$`.
pub fn exclude_line(pattern: &str) -> String {
    let mut line = pattern.replace('$', "$$");
    if let Some(last) = line.chars().last().filter(|c| c.is_whitespace()) {
        line.pop();
        line.push('[');
        line.push(last);
        line.push(']');
    }
    line
}

/// Every repository in order (section 6 step 10), each source's new snapshot kept for the
/// repositories that copy it; returns what each direct backup added.
fn repositories(
    restic: &Restic,
    config: &Config,
    lists: &Lists<'_>,
    today: Day,
    report: &mut Report<impl Write>,
) -> Vec<Night> {
    let mut sources = BTreeMap::new();
    let mut nights = Vec::new();
    for repository in &config.repositories {
        let source = repository
            .copy_from
            .as_deref()
            .map(|from| (from, sources.get(from)));
        if let Some(night) = store(restic, config, repository, source, lists, today, report) {
            sources.insert(
                repository.name.as_str(),
                (repository, night.snapshot.clone()),
            );
            nights.push(night);
        }
    }
    nights
}

/// The night against `[budget]` (ADR-0176): one warning line per limit it went over, then the
/// warning published to the owner inbox; only a warning that cannot be published fails the run.
fn over_budget(
    config: &Config,
    nights: &[Night],
    elapsed: Duration,
    start: u64,
    report: &mut Report<impl Write>,
) {
    let Some(warning) = budget::warning(
        &config.budget,
        &config.host,
        nights,
        elapsed.as_secs(),
        start,
    ) else {
        return;
    };
    for line in &warning.lines {
        report.line(line);
    }
    let now = unix_now().as_secs_f64();
    let sent = match &config.budget.inbox {
        Some(Ok(target)) => inbox::publish(
            target,
            c1::Kind::BackupWarning,
            &warning.id,
            warning.payload,
            now,
        ),
        Some(Err(reason)) => Err(reason.clone()),
        None => Err("no paseka.toml was read".into()),
    };
    match sent {
        Ok(()) => report.line(format_args!(
            "budget warning sent to the owner inbox as {}",
            warning.id
        )),
        Err(problem) => report.fail(format_args!(
            "paseka-backup: budget: the warning cannot reach the owner inbox: {problem}"
        )),
    }
}

/// A source repository's name and, when it got one this run, itself with its new snapshot id.
type Source<'a> = (&'a str, Option<&'a (&'a Repository, String)>);

/// One repository (section 6 step 10, sections 8 and 9): its init when it is a new local one, the
/// `unlock` of its stale locks, then a `restic copy` of its source's new snapshot, or a direct `restic backup` when it names no
/// source, the source got no snapshot, its init with the source's chunker parameters fails or the
/// copy fails; after a snapshot, its retention and check. Returns what a direct backup added.
fn store(
    restic: &Restic,
    config: &Config,
    repository: &Repository,
    source: Option<Source<'_>>,
    lists: &Lists<'_>,
    today: Day,
    report: &mut Report<impl Write>,
) -> Option<Night> {
    let name = &repository.name;
    let mut snapshot = match source {
        Some((_, Some((source, id)))) => Some((*source, id.as_str())),
        Some((from, None)) => {
            report.line(format_args!(
                "warning: copy {name}: {from} got no new snapshot this run; a direct backup instead"
            ));
            None
        }
        None => None,
    };
    match init(
        restic,
        config,
        repository,
        snapshot.map(|(source, _)| source),
        report,
    ) {
        Init::Ready => {}
        Init::Plain => snapshot = None,
        Init::Failed => return None,
    }
    unlock(restic, repository, report);
    if let Some((source, id)) = snapshot {
        match copy(restic, config, repository, source, id, report) {
            Ok(()) => {
                retain(restic, config, repository, today, report);
                return None;
            }
            Err(problem) => report.line(format_args!(
                "warning: copy {name}: {problem}; a direct backup instead"
            )),
        }
    }
    let night = back_up(restic, config, repository, lists, report)?;
    retain(restic, config, repository, today, report);
    Some(night)
}

/// How the init of [`store`] left a repository.
enum Init {
    /// It holds a `config`, made with the chunker parameters it was asked for.
    Ready,
    /// Its init with its source's chunker parameters failed and a plain one made it.
    Plain,
    /// It has no `config`.
    Failed,
}

/// `restic init` of a local repository without a `config` or an `s3:` one whose `restic cat
/// config` fails, with the chunker parameters of `source` so that a copy deduplicates, or a plain
/// one with one warning line when that fails.
fn init(
    restic: &Restic,
    config: &Config,
    repository: &Repository,
    source: Option<&Repository>,
    report: &mut Report<impl Write>,
) -> Init {
    let name = &repository.name;
    let present = match &repository.url {
        Url::Local(path) => holds_config(path),
        Url::S3 { .. } => match exists(restic, repository) {
            Ok(present) => present,
            Err(problem) => {
                report.fail(format_args!("paseka-backup: init: {name}: {problem}"));
                return Init::Failed;
            }
        },
        Url::Sftp { .. } | Url::Rclone(_) => true,
    };
    if present {
        return Init::Ready;
    }
    let started = Instant::now();
    let mut made = Init::Ready;
    let mut created = create(restic, config, repository, source, report);
    if let (Err(problem), Some(source)) = (&created, source) {
        report.line(format_args!(
            "warning: init {name}: {problem} with the chunker parameters of {}; a plain init and a direct backup instead",
            source.name
        ));
        made = Init::Plain;
        created = create(restic, config, repository, None, report);
    }
    match created {
        Ok(()) => {
            report.line(format_args!(
                "init {name}: {} ({} ms)",
                repository.url,
                started.elapsed().as_millis()
            ));
            made
        }
        Err(problem) => {
            report.fail(format_args!("paseka-backup: init: {name}: {problem}"));
            Init::Failed
        }
    }
}

/// Retention and check of a repository that got a snapshot (section 9): `forget` of this host's
/// nightly snapshots, then `check`; on the prune day `forget --prune` and a second `check` reading
/// the week's part of the data. A failed call skips the rest.
fn retain(
    restic: &Restic,
    config: &Config,
    repository: &Repository,
    today: Day,
    report: &mut Report<impl Write>,
) {
    let name = &repository.name;
    let kept = &config.retention;
    let prune = today.weekday() == kept.prune_weekday;
    let mut forget = restic.command(Some(repository));
    forget
        .args(["forget", "--tag", NIGHTLY_TAG, "--host", &config.host])
        .args(["--group-by", "host,tags"])
        .arg("--keep-daily")
        .arg(kept.keep_daily.to_string())
        .arg("--keep-weekly")
        .arg(kept.keep_weekly.to_string())
        .arg("--keep-monthly")
        .arg(kept.keep_monthly.to_string());
    for tag in &kept.keep_tags {
        forget.args(["--keep-tag", tag]);
    }
    if prune {
        forget.arg("--prune");
    }
    forget.args(RETRY_LOCK);
    if !step(restic, "forget", name, forget, report) {
        return;
    }
    let mut check = restic.command(Some(repository));
    check.arg("check").args(RETRY_LOCK);
    if !step(restic, "check", name, check, report) || !prune {
        return;
    }
    let part = today.iso_week() % READ_DATA_PARTS + 1;
    let mut sampled = restic.command(Some(repository));
    sampled
        .arg("check")
        .arg(format!("--read-data-subset={part}/{READ_DATA_PARTS}"))
        .args(RETRY_LOCK);
    step(
        restic,
        "check",
        &format!("{name} data {part}/{READ_DATA_PARTS}"),
        sampled,
        report,
    );
}

/// `restic unlock` of `repository` without `--remove-all`, before its backup or copy: it removes
/// only stale locks, those of a dead process of this host or not refreshed within restic's stale
/// timeout, such as the lock of a killed restic. restic takes no lock over a stale one, so a stale
/// exclusive lock, of a killed `prune` say, would fail the backup or copy and with it the retention
/// that ran this unlock before (issue #920). Its failure is one warning line and fails nothing.
fn unlock(restic: &Restic, repository: &Repository, report: &mut Report<impl Write>) {
    let name = &repository.name;
    let started = Instant::now();
    let label = format!("unlock {name}");
    let mut command = restic.command(Some(repository));
    command.arg("unlock");
    let problem = match restic.run(command) {
        Ok(out) => {
            report.restic(&label, &out);
            report.line(format_args!(
                "phase {label} {} ms",
                started.elapsed().as_millis()
            ));
            if out.status.success() {
                return;
            }
            format!("restic {}", ended(out.status))
        }
        Err(problem) => problem,
    };
    report.line(format_args!("warning: {label}: {problem}; the run goes on"));
}

/// One restic call of [`retain`]: its lines and phase under `<verb> <what>`, a failure line when
/// it does not exit 0; true when it does.
fn step(
    restic: &Restic,
    verb: &str,
    what: &str,
    command: Command,
    report: &mut Report<impl Write>,
) -> bool {
    let started = Instant::now();
    let label = format!("{verb} {what}");
    match restic.run(command) {
        Ok(out) => {
            report.restic(&label, &out);
            report.line(format_args!(
                "phase {label} {} ms",
                started.elapsed().as_millis()
            ));
            if out.status.success() {
                return true;
            }
            report.fail(format_args!(
                "paseka-backup: {verb}: {what}: restic {}",
                ended(out.status)
            ));
        }
        Err(problem) => report.fail(format_args!("paseka-backup: {verb}: {what}: {problem}")),
    }
    false
}

/// `restic copy` of snapshot `id` of `source` into `repository`, with the sftp options of both
/// ends.
///
/// # Errors
/// How the copy failed, for the warning line.
fn copy(
    restic: &Restic,
    config: &Config,
    repository: &Repository,
    source: &Repository,
    id: &str,
    report: &mut Report<impl Write>,
) -> Result<(), String> {
    let name = &repository.name;
    let started = Instant::now();
    let mut command = restic.command(Some(repository));
    sftp_options(&mut command, source);
    command
        .arg("copy")
        .arg("--from-repo")
        .arg(url_arg(&source.url))
        .arg("--from-password-file")
        .arg(&config.password_file)
        .arg(id)
        .args(RETRY_LOCK);
    let out = restic.run(command)?;
    let label = format!("copy {name}");
    report.restic(&label, &out);
    report.line(format_args!(
        "phase {label} {} ms",
        started.elapsed().as_millis()
    ));
    if !out.status.success() {
        return Err(format!("restic {}", ended(out.status)));
    }
    report.line(format_args!(
        "{label}: snapshot {} of {}",
        crate::escape_controls(id),
        source.name
    ));
    Ok(())
}

/// `restic backup` into one repository, `--verbose=2` while the lists carry their roots; returns
/// what it added, with the snapshot id of its summary, when the snapshot counts (exit 0 or 3).
fn back_up(
    restic: &Restic,
    config: &Config,
    repository: &Repository,
    lists: &Lists<'_>,
    report: &mut Report<impl Write>,
) -> Option<Night> {
    let name = &repository.name;
    let started = Instant::now();
    let mut command = restic.command(Some(repository));
    command
        .args(["backup", "--json", "--files-from-verbatim"])
        .arg(lists.files_from)
        .arg("--exclude-file")
        .arg(lists.excludes)
        .args(["--tag", NIGHTLY_TAG, "--host", &config.host])
        .args(["--group-by", "host,tags", "--compression", "auto"])
        .args(RETRY_LOCK);
    let ran = match lists.roots {
        Some(roots) => {
            command.arg("--verbose=2");
            restic.run_attributed(command, roots)
        }
        None => restic.run(command),
    };
    let out = match ran {
        Ok(out) => out,
        Err(problem) => {
            report.fail(format_args!("paseka-backup: backup: {name}: {problem}"));
            return None;
        }
    };
    let label = format!("backup {name}");
    report.restic(&label, &out);
    if let Some(summary) = out.summary_line() {
        report.line(format_args!("{label}: {summary}"));
    }
    report.line(format_args!(
        "phase {label} {} ms",
        started.elapsed().as_millis()
    ));
    let snapshot = out.snapshot_id().map(str::to_owned);
    let night = |snapshot: String| Night {
        repository: name.clone(),
        snapshot,
        added: out
            .summary_u64("data_added_packed")
            .or_else(|| out.summary_u64("data_added")),
        files_new: out.summary_u64("files_new"),
        top: out.most_added(budget::TOP),
    };
    match (out.status.code(), snapshot) {
        (Some(0), Some(id)) => return Some(night(id)),
        (Some(0), None) => report.fail(format_args!(
            "paseka-backup: backup: {name}: restic exited 0 without a snapshot in its summary"
        )),
        (Some(3), Some(id)) => {
            report.fail(format_args!(
                "paseka-backup: backup: {name}: restic exited 3, some files could not be read; snapshot {} still counts",
                crate::escape_controls(&id)
            ));
            return Some(night(id));
        }
        _ => report.fail(format_args!(
            "paseka-backup: backup: {name}: restic {}",
            ended(out.status)
        )),
    }
    None
}

/// The time since 1970-01-01T00:00:00Z, zero before it.
fn unix_now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

/// The final line: duration, failures, the run's own and its children's block IO, its `VmHWM`.
fn finish(started: Instant, report: &mut Report<impl Write>) {
    let own = io("/proc/thread-self/io");
    let all = io("/proc/self/io");
    let hwm = vm_hwm();
    let (own, children) = match (own, all) {
        (Ok(own), Ok(all)) => (
            format!("read {} B, wrote {} B", own.0, own.1),
            format!(
                "children read {} B, wrote {} B",
                all.0.saturating_sub(own.0),
                all.1.saturating_sub(own.1)
            ),
        ),
        (Err(line), _) | (_, Err(line)) => {
            report.fail(line);
            ("read unknown".into(), "children unknown".into())
        }
    };
    let hwm = hwm.unwrap_or_else(|line| {
        report.fail(line);
        "unknown".into()
    });
    let failures = report.failures;
    report.line(format_args!(
        "done in {:.1} s, {failures} failures, {own}, {children}, VmHWM {hwm}",
        started.elapsed().as_secs_f64()
    ));
    report.flush();
}

/// `read_bytes` and `write_bytes` of a `/proc` io file. A reaped child's IO counts in its parent's
/// `/proc/self/io` and not in `/proc/thread-self/io` of a single thread.
fn io(file: &str) -> Result<(u64, u64), String> {
    let text = fs::read_to_string(file)
        .map_err(|e| format!("paseka-backup: io: {file} cannot be read: {e}"))?;
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(": ")?.parse().ok())
            .ok_or_else(|| format!("paseka-backup: io: {file} has no {name}"))
    };
    Ok((field("read_bytes")?, field("write_bytes")?))
}

/// `VmHWM` of `/proc/self/status`, as `<n> kB`.
fn vm_hwm() -> Result<String, String> {
    let text = fs::read_to_string("/proc/self/status")
        .map_err(|e| format!("paseka-backup: io: /proc/self/status cannot be read: {e}"))?;
    text.lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .map(|value| value.trim().to_owned())
        .ok_or_else(|| "paseka-backup: io: /proc/self/status has no VmHWM".into())
}
