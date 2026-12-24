//! `paseka-inbox doctor`: the post-install checks in a fixed order, one `ok <check>: <observed>`
//! or `FAIL <check>: <observed>, <what to do>` line each; a check that cannot run is a `FAIL`.
//!
//! The units check asks the user manager, through the account's runtime directory also when
//! `XDG_RUNTIME_DIR` is unset (`su - <account>`), and the system manager, whose paseka units of
//! this install (`--profile system`'s engine and qb proxy, the root helper `paseka-priv`) count too;
//! the sockets check connects to each socket, so a path nobody listens on fails; the qb check
//! asks the gateway's `health` and the state of the routes the config's turns run on, then
//! checks that a login of the gateway config `deploy/bootstrap.sh` writes has its credential
//! file (ADR-0121); the hive check compares the build identity of the hive release
//! `deploy/install.sh` made current with these binaries' own (ADR-0158), and an `ok rollout` line
//! warns of each of the hive's dispatcher and tools units whose process still runs another
//! release than the installed one, naming the restart; each connector of the
//! registry gets the line of its live check by `paseka-tg connector NAME` (ADR-0159), and one
//! that is not connected also what it adds and how the owner connects it. The update check asks
//! the release API with `curl` for the newest release of the channel `deploy/bootstrap.sh`
//! recorded beside the config (ADR-0153, amended 2026-12-08) and says when it is newer than these
//! binaries; it is always `ok`, so neither an update nor an offline host fails doctor. Each
//! package of `plugins.dir` that fails to load gets an `ok plugins` line with its refusal: the
//! plugin host keeps it off and runs the others. Without the web helper, in `engine.web_helper` or
//! the environment variable `PASEKA_ENGINE_WEB_HELPER` that wins over it in the engine, an `ok web`
//! line names the setting: the engine then offers no web tools. With it, an `ok web` line names a
//! helper that is not an executable file and an unset `engine.web_base_url` or `engine.web_store`,
//! on which the engine fails.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read, Write as _};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use paseka_contracts::config::Config;
use paseka_contracts::generated::c4g::{Health as GatewayHealth, RouteState, RoutesAnswer};
use paseka_contracts::generated::c9;
use paseka_stash::connectors::{
    CONFIG_EXIT, CONNECTORS, Check, Connector, NOT_CONNECTED_EXIT, UNAVAILABLE_EXIT, UNGRANTED_EXIT,
};
use paseka_toml_subset::{Table, Value};

use crate::c6;
use crate::config::string;
use crate::plugins::{manifest, packages_dir};
use crate::status::{gateway_health, gateway_routes, io_text, utc};

/// The oldest kernel release, as (major, minor), the deployment runs on.
pub const MIN_KERNEL: (u32, u32) = (6, 2);
/// The oldest systemd version the deployment runs on.
pub const MIN_SYSTEMD: u32 = 253;

/// Bound of `uname` and of each `systemctl` call.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
/// Bound of `paseka-tg getme`: above its default connect and read limits, so its own reason
/// comes first.
pub const BOT_TIMEOUT: Duration = Duration::from_secs(35);
/// Bound of `paseka-tg connector NAME`: above its own call limit of 20 s and below the 30 s
/// deadline of the plugin host's client socket, whose `connectors` runs it too.
pub const CONNECTOR_TIMEOUT: Duration = Duration::from_secs(25);
/// How often a running command is looked at.
const POLL: Duration = Duration::from_millis(10);

/// The socket keys every deployment names: those `paseka status` probes.
const REQUIRED_SOCKETS: [&str; 3] = ["inbox.socket", "engine.c6_socket", "qb.socket"];
const SYSTEMCTL: &str = "systemctl";
/// Where systemd-logind puts each account's runtime directory, named by its uid.
const USER_RUNTIME_BASE: &str = "/run/user";

/// The verdict of one check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// The check passed.
    pub ok: bool,
    /// The line without its newline.
    pub text: String,
}

impl Line {
    fn ok(check: &str, observed: &str) -> Self {
        Self {
            ok: true,
            text: format!("ok {check}: {observed}"),
        }
    }

    fn fail(check: &str, observed: &str, todo: &str) -> Self {
        Self {
            ok: false,
            text: format!("FAIL {check}: {observed}, {todo}"),
        }
    }
}

/// The checks against the config `flag` names, else the one [`Config::read`] finds: kernel,
/// systemd, units, sockets, qb, hive, one per hive unit still running another release, bot and
/// update, one per refused plugin package, web when it warns, then one per connector of the
/// registry, in that order.
#[must_use]
pub fn run(flag: Option<&Path>) -> Vec<Line> {
    let config = Config::read(flag).map_err(|e| e.to_string());
    let tg_config = config.as_ref().map_or(flag, |c| Some(c.path.as_path()));
    let mut lines = vec![
        match command(Path::new("uname"), &["-r"], None, None, COMMAND_TIMEOUT).and_then(success) {
            Ok(release) => kernel(&release),
            Err(reason) => Line::fail(
                "kernel",
                &format!("uname -r: {reason}"),
                "put uname on PATH",
            ),
        },
        match command(
            Path::new(SYSTEMCTL),
            &["--version"],
            None,
            None,
            COMMAND_TIMEOUT,
        )
        .and_then(success)
        {
            Ok(version) => systemd(&version),
            Err(reason) => Line::fail(
                "systemd",
                &format!("systemctl --version: {reason}"),
                "install systemd or put systemctl on PATH",
            ),
        },
        units_check(config.as_ref().ok().map(|c| c.path.as_path())),
        match &config {
            Ok(config) => sockets(config),
            Err(reason) => Line::fail("sockets", reason, "fix paseka.toml or pass --config"),
        },
        match &config {
            Ok(config) => qb(config),
            Err(reason) => Line::fail("qb", reason, "fix paseka.toml or pass --config"),
        },
        hive_check(config.as_ref().ok()),
    ];
    lines.extend(rollout_check());
    lines.push(bot(tg_config));
    lines.push(update_check(tg_config));
    if let Ok(config) = &config {
        match packages_dir(config, &|name| std::env::var_os(name)) {
            Ok(dir) => lines.extend(plugins(&dir)),
            Err(reason) => lines.push(Line::fail("plugins", &reason, "fix paseka.toml")),
        }
        lines.extend(web(config, &|name| std::env::var_os(name)));
    }
    lines.extend(
        CONNECTORS
            .iter()
            .map(|c| connector(c, &check(c, tg_config))),
    );
    lines
}

/// One `ok plugins` line per package of `dir` that fails to load, naming it and its line: the
/// host keeps it off and runs the others, so it fails no check.
#[must_use]
pub fn plugins(dir: &Path) -> Vec<Line> {
    manifest::discover(dir)
        .1
        .into_iter()
        .map(|(name, line)| Line::ok("plugins", &format!("{name} is off, refused: {line}")))
        .collect()
}

/// The engine's web helper: the key of `paseka.toml` and the environment variable that wins
/// over it in the engine (`WEB_HELPER` of `paseka-engine`'s config).
const WEB_HELPER: (&str, &str) = ("engine.web_helper", "PASEKA_ENGINE_WEB_HELPER");
/// The settings the engine requires together with the web helper, as [`WEB_HELPER`].
const WEB_REQUIRED: [(&str, &str); 2] = [
    ("engine.web_base_url", "PASEKA_ENGINE_WEB_BASE_URL"),
    ("engine.web_store", "PASEKA_ENGINE_WEB_STORE"),
];

/// An `ok web` warning when neither `config` nor `env` sets the web helper, without which the
/// engine offers no `web_search` and `web_extract`. When it is set, a warning naming each fault the
/// engine fails on at start or at its first web call: a helper that is not an executable file, and
/// an unset or empty `engine.web_base_url` or `engine.web_store`; none without a fault. The
/// environment variable of a setting wins over its key, as in the engine.
#[must_use]
pub fn web(config: &Config, env: &dyn Fn(&str) -> Option<OsString>) -> Option<Line> {
    let Some(helper) = setting(config, WEB_HELPER, env) else {
        return Some(Line::ok(
            "web",
            "engine.web_helper is unset, so the agent has no web_search and web_extract; run \
             deploy/bootstrap.sh again, which sets it, or set engine.web_helper to the installed \
             paseka-web",
        ));
    };
    let mut faults = Vec::new();
    if helper.is_empty() {
        faults.push(format!("{} is empty", WEB_HELPER.0));
    } else if let Err(reason) = executable(Path::new(&helper)) {
        faults.push(format!(
            "the web helper {} {reason}",
            Path::new(&helper).display()
        ));
    }
    for required in WEB_REQUIRED {
        match setting(config, required, env) {
            None => faults.push(format!("{} is unset", required.0)),
            Some(value) if value.is_empty() => faults.push(format!("{} is empty", required.0)),
            Some(_) => {}
        }
    }
    (!faults.is_empty()).then(|| {
        Line::ok(
            "web",
            &format!(
                "{}, so the engine fails at start or at the first web call; run \
                 deploy/bootstrap.sh again, which sets them, or fix them in paseka.toml",
                faults.join(", ")
            ),
        )
    })
}

/// The value of `(key, var)`: the environment variable when set, else the key's string, else none.
fn setting(
    config: &Config,
    (key, var): (&str, &str),
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Option<OsString> {
    env(var).or_else(|| match config.get(key).map(|e| &e.value) {
        Some(paseka_contracts::config::Value::String(text)) => Some(OsString::from(text)),
        _ => None,
    })
}

/// Whether `path` is a file with an execute bit; the reason when it is not.
fn executable(path: &Path) -> Result<(), String> {
    let meta = fs::metadata(path).map_err(|e| format!("cannot be read: {}", io_text(&e)))?;
    if !meta.is_file() {
        return Err("is not a file".to_owned());
    }
    if meta.mode() & 0o111 == 0 {
        return Err("is not executable".to_owned());
    }
    Ok(())
}

/// Where `deploy/install.sh` keeps the hive's releases under the data directory (ADR-0158).
const HIVE_DIR: &str = "paseka/hive";
/// The hive's config, under the config directory, that its units and the installer read.
const HIVE_CONFIG: &str = "paseka/hive.toml";

/// The key of `paseka.toml` after which the engine detaches a long owner turn (ADR-0140).
const DETACH_AFTER: &str = "engine.detach_after";
/// The tail of a hive line when long owner turns stay attached for want of a hive.
const NO_DETACH: &str = "so a long owner turn never moves to the background though \
    engine.detach_after is on; set the hive up with profile full of deploy/bootstrap.sh, or set \
    engine.detach_after = 0 in paseka.toml";

/// The engine's detaching of long owner turns onto hive cards (ADR-0140), for [`hive`]: present
/// while `engine.detach_after` of `paseka.toml` is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Detaching<'a> {
    /// The hive's config holds the table `[executors.engine]` by which the dispatcher takes a
    /// detached turn's card; read only when the config exists.
    pub executor: bool,
    /// The installed `paseka-engine`, the table's command.
    pub engine: &'a Path,
    /// `paseka.toml`, which the table's command passes the engine.
    pub paseka_toml: &'a Path,
}

/// The hive check (ADR-0158): `installed` is the build identity in `VERSION` of the hive release
/// `deploy/install.sh` made current, `None` without one, or why it cannot be read; `own` is the
/// build identity of these binaries; `config` is the hive's config when it exists; `detaching` is
/// present while the engine detaches long owner turns (ADR-0140). No hive and no config passes,
/// as does a hive of the binaries' own release; a hive of another release, or a config without a
/// hive, fails. While the engine detaches, a passing line without a config warns that no turn
/// detaches, and a config without `[executors.engine]` fails with the table to add.
#[must_use]
pub fn hive(
    installed: Result<Option<&str>, &str>,
    own: &str,
    config: Option<&Path>,
    detaching: Option<Detaching<'_>>,
) -> Line {
    match (installed, config) {
        (Err(reason), _) => {
            Line::fail("hive", reason, "run deploy/install.sh of the release again")
        }
        (Ok(None), None) if detaching.is_some() => {
            Line::ok("hive", &format!("not installed, no hive.toml, {NO_DETACH}"))
        }
        (Ok(None), None) => Line::ok("hive", "not installed, no hive.toml"),
        (Ok(None), Some(config)) => Line::fail(
            "hive",
            &format!("not installed, but {} exists", config.display()),
            "install the release with deploy/bootstrap.sh or deploy/install.sh, which need \
             python3 3.12 or newer for the hive",
        ),
        (Ok(Some(version)), _) if version != own => Line::fail(
            "hive",
            &format!("{version}, but these binaries are {own}"),
            "install one release with deploy/bootstrap.sh or deploy/install.sh",
        ),
        (Ok(Some(version)), config) => match (config, detaching) {
            (None, Some(_)) => Line::ok(
                "hive",
                &format!("{version}, the release of these binaries, no hive.toml, {NO_DETACH}"),
            ),
            (Some(config), Some(detaching)) if !detaching.executor => Line::fail(
                "hive",
                &format!(
                    "{} has no [executors.engine], so the hive takes no detached owner turn and \
                     a long one never moves to the background (ADR-0140)",
                    config.display()
                ),
                &format!(
                    "add the table of deploy/hive.toml.in to it, one key a line: \
                     [executors.engine], command = [\"{}\", \"turn\", \"--config\", \"{}\"], \
                     poll_s = 15, call_timeout_s = 30, timeout_s = 86400, cooldown_s = 300; then \
                     systemctl --user restart paseka-hive.service",
                    detaching.engine.display(),
                    detaching.paseka_toml.display()
                ),
            ),
            _ => Line::ok("hive", &format!("{version}, the release of these binaries")),
        },
    }
}

/// Whether `config` keeps `engine.detach_after` on, as its default does: unset, a number of
/// seconds above 0, or a text that is no number, which the engine refuses at its start.
/// The engine's environment variable is not seen here.
#[must_use]
pub fn detaches(config: &Config) -> bool {
    use paseka_contracts::config::Value as Setting;
    match config.get(DETACH_AFTER).map(|entry| &entry.value) {
        Some(Setting::Integer(seconds)) => *seconds > 0,
        Some(Setting::String(seconds)) => seconds
            .trim()
            .parse::<f64>()
            .ok()
            .is_none_or(|seconds| seconds > 0.0),
        _ => true,
    }
}

/// Whether the hive's config `text` has the table `[executors.engine]` on a header line.
#[must_use]
pub fn engine_executor(text: &str) -> bool {
    text.lines().any(|line| {
        let header = line.split('#').next().unwrap_or_default();
        header
            .chars()
            .filter(|c| !c.is_whitespace())
            .eq("[executors.engine]".chars())
    })
}

/// The base directory of the XDG variable `var`, else `$HOME/<fallback>`; `None` without either.
fn xdg_dir(var: &str, fallback: &str) -> Option<PathBuf> {
    match std::env::var_os(var).map(PathBuf::from) {
        Some(dir) if dir.is_absolute() => Some(dir),
        _ => std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
            .map(|home| home.join(fallback)),
    }
}

/// The hive check of this account: `current/VERSION` of the hive's releases and `hive.toml`, with
/// the engine's detaching of `paseka`, the config read when it could be.
fn hive_check(paseka: Option<&Config>) -> Line {
    let (Some(data), Some(config)) = (
        xdg_dir("XDG_DATA_HOME", ".local/share"),
        xdg_dir("XDG_CONFIG_HOME", ".config"),
    ) else {
        return Line::fail("hive", "HOME is not an absolute path", "run as the account");
    };
    let version_file = data.join(HIVE_DIR).join("current/VERSION");
    let config = config.join(HIVE_CONFIG);
    let config = config.exists().then_some(config.as_path());
    // An unreadable hive.toml is the hive's own failure, not a missing table.
    let executor = match config.map(fs::read_to_string) {
        Some(Ok(text)) => engine_executor(&text),
        _ => true,
    };
    let engine = std::env::current_exe().map_or_else(
        |_| PathBuf::from("paseka-engine"),
        |exe| exe.with_file_name("paseka-engine"),
    );
    let detaching = paseka.filter(|c| detaches(c)).map(|c| Detaching {
        executor,
        engine: &engine,
        paseka_toml: &c.path,
    });
    match fs::read_to_string(&version_file) {
        Ok(text) => hive(
            Ok(Some(text.lines().next().unwrap_or_default().trim())),
            paseka_contracts::BUILD_VERSION,
            config,
            detaching,
        ),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            hive(Ok(None), paseka_contracts::BUILD_VERSION, config, detaching)
        }
        Err(e) => hive(
            Err(&format!("{}: {}", version_file.display(), io_text(&e))),
            paseka_contracts::BUILD_VERSION,
            config,
            detaching,
        ),
    }
}

/// The hive's dispatcher, which runs from a hive release directory.
const HIVE_UNIT: &str = "paseka-hive.service";
/// The hive's tools, which run the installed `paseka-hive-mcp`.
const HIVE_MCP_UNIT: &str = "paseka-hive-mcp.service";
/// What the kernel appends to the executable link of a process whose binary was replaced.
const DELETED: &str = " (deleted)";

/// One `ok rollout` line per hive unit of the account `uid` that still runs another release, read
/// from the process tree `proc` laid out as `/proc`: `paseka-hive.service` with a process whose
/// executable or command line names a directory under `<hive>/releases` other than the one
/// `<hive>/current` points at, and `paseka-hive-mcp.service` with a process whose executable is
/// no longer installed; `own` is the installed release. A gate of the hive (`-m hive.gate`) does
/// not count: the unit's `KillMode=process` keeps one started before a restart on its release
/// until it ends. A warning: the line is always `ok`.
#[must_use]
pub fn rollout(proc: &Path, uid: u32, hive: &Path, own: &str) -> Vec<Line> {
    rollout_of(proc, uid, hive, own)
        .unwrap_or_else(|reason| vec![Line::ok("rollout", &format!("not checked: {reason}"))])
}

fn rollout_of(proc: &Path, uid: u32, hive: &Path, own: &str) -> Result<Vec<Line>, String> {
    let shown = |path: &Path, e: &io::Error| format!("{}: {}", path.display(), io_text(e));
    let current_link = hive.join("current");
    let current = match fs::canonicalize(&current_link) {
        Ok(path) => path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(shown(current_link.as_path(), &e)),
    };
    let mut releases = vec![hive.join("releases")];
    if let Ok(real) = fs::canonicalize(hive) {
        releases.push(real.join("releases"));
    }
    let release_of = |path: &str| {
        releases.iter().find_map(|dir| {
            Path::new(path)
                .strip_prefix(dir)
                .ok()
                .and_then(|rest| rest.iter().next())
                .map(|name| name.to_string_lossy().into_owned())
        })
    };
    let mut dispatcher = None;
    let mut tools = None;
    let entries = fs::read_dir(proc).map_err(|e| shown(proc, &e))?;
    for entry in entries {
        let entry = entry.map_err(|e| shown(proc, &e))?;
        let name = entry.file_name();
        let Some(pid) = name.to_str().filter(|n| all_digits(n)) else {
            continue;
        };
        let dir = entry.path();
        let Some(seen) = hive_process(&dir, uid).map_err(|e| shown(dir.as_path(), &e))? else {
            continue;
        };
        if seen.unit == HIVE_UNIT && dispatcher.is_none() {
            let Some(current) = &current else {
                continue;
            };
            if is_gate(&seen.paths) {
                continue;
            }
            dispatcher = seen
                .paths
                .iter()
                .map(String::as_str)
                .filter_map(&release_of)
                .find(|release| release != current)
                .map(|release| {
                    format!(
                        "{HIVE_UNIT} runs the hive release {release} (pid {pid}), but current is \
                         {current}; restart it: systemctl --user restart {HIVE_UNIT}"
                    )
                });
        } else if seen.unit == HIVE_MCP_UNIT && tools.is_none() {
            tools = seen
                .paths
                .first()
                .filter(|exe| exe.ends_with(DELETED))
                .map(|exe| {
                    format!(
                        "{HIVE_MCP_UNIT} runs {exe} (pid {pid}), a binary no longer installed, \
                         but the installed release is {own}; restart it: systemctl --user \
                         restart {HIVE_MCP_UNIT}"
                    )
                });
        }
    }
    Ok([dispatcher, tools]
        .into_iter()
        .flatten()
        .map(|text| Line::ok("rollout", &text))
        .collect())
}

/// Whether the executable link and arguments `paths` are those of a gate of the hive, which the
/// dispatcher starts as `python -m hive.gate ...` in its own unit.
fn is_gate(paths: &[String]) -> bool {
    paths
        .windows(2)
        .any(|pair| pair[0] == "-m" && pair[1] == "hive.gate")
}

/// A process of one of the hive's units: the unit, then its executable link and its arguments.
struct Seen {
    unit: &'static str,
    paths: Vec<String>,
}

/// The process of the directory `dir` of the process tree when `uid` owns it and it runs in the
/// cgroup of one of the hive's units; `None` for another owner, another cgroup, or an ended one.
fn hive_process(dir: &Path, uid: u32) -> io::Result<Option<Seen>> {
    let ended = |e: &io::Error| {
        e.kind() == io::ErrorKind::NotFound
            || e.raw_os_error() == Some(rustix::io::Errno::SRCH.raw_os_error())
    };
    let read = |result: io::Result<Vec<u8>>| match result {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if ended(&e) => Ok(None),
        Err(e) => Err(e),
    };
    match fs::metadata(dir) {
        Ok(meta) if meta.uid() == uid => {}
        Ok(_) => return Ok(None),
        Err(e) if ended(&e) => return Ok(None),
        Err(e) => return Err(e),
    }
    let Some(cgroup) = read(fs::read(dir.join("cgroup")))? else {
        return Ok(None);
    };
    let cgroup = String::from_utf8_lossy(&cgroup);
    let Some(unit) = cgroup
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
        .and_then(|path| path.rsplit('/').next())
        .and_then(|unit| {
            [HIVE_UNIT, HIVE_MCP_UNIT]
                .into_iter()
                .find(|hive| *hive == unit)
        })
    else {
        return Ok(None);
    };
    let exe = match fs::read_link(dir.join("exe")) {
        Ok(target) => target.to_string_lossy().into_owned(),
        Err(e) if ended(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    let Some(cmdline) = read(fs::read(dir.join("cmdline")))? else {
        return Ok(None);
    };
    let mut paths = vec![exe];
    paths.extend(
        cmdline
            .split(|b| *b == 0)
            .filter(|arg| !arg.is_empty())
            .map(|arg| String::from_utf8_lossy(arg).into_owned()),
    );
    Ok(Some(Seen { unit, paths }))
}

/// The rollout lines of this account's hive units, from `/proc` and the hive's releases.
fn rollout_check() -> Vec<Line> {
    let Some(data) = xdg_dir("XDG_DATA_HOME", ".local/share") else {
        return vec![Line::ok(
            "rollout",
            "not checked: HOME is not an absolute path",
        )];
    };
    rollout(
        Path::new("/proc"),
        rustix::process::getuid().as_raw(),
        &data.join(HIVE_DIR),
        paseka_contracts::BUILD_VERSION,
    )
}

/// The kernel check of a `uname -r` release: at least [`MIN_KERNEL`]; a release without a
/// readable major and minor fails.
#[must_use]
pub fn kernel(release: &str) -> Line {
    let release = release.trim();
    let (major, minor) = MIN_KERNEL;
    let todo = format!("boot a kernel {major}.{minor} or later");
    match kernel_version(release) {
        Some(found) if found >= MIN_KERNEL => Line::ok("kernel", release),
        Some(_) => Line::fail(
            "kernel",
            &format!("{release} is older than {major}.{minor}"),
            &todo,
        ),
        None => Line::fail("kernel", &format!("no version in {release:?}"), &todo),
    }
}

/// `(major, minor)` of a release such as `6.8.0-49-generic`.
fn kernel_version(release: &str) -> Option<(u32, u32)> {
    let mut parts = release.split('.');
    let major = parts.next().filter(|p| all_digits(p))?.parse().ok()?;
    let minor = parts.next()?;
    let digits = &minor[..minor
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(minor.len())];
    Some((major, digits.parse().ok()?))
}

/// The systemd check of `systemctl --version`: its first line, with or without the leading
/// `systemd `, starts with a version of at least [`MIN_SYSTEMD`]; any other line fails.
#[must_use]
pub fn systemd(version: &str) -> Line {
    let first = version.lines().next().unwrap_or_default().trim();
    let todo = format!("upgrade systemd to {MIN_SYSTEMD} or later");
    let found = first
        .strip_prefix("systemd ")
        .unwrap_or(first)
        .split_whitespace()
        .next()
        .filter(|word| all_digits(word))
        .and_then(|word| word.parse::<u32>().ok());
    match found {
        Some(found) if found >= MIN_SYSTEMD => Line::ok("systemd", first),
        Some(found) => Line::fail(
            "systemd",
            &format!("{found} is older than {MIN_SYSTEMD}"),
            &todo,
        ),
        None => Line::fail("systemd", &format!("no version in {first:?}"), &todo),
    }
}

fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// The paseka units a `systemctl list-unit-files --no-legend` listing marks `enabled`.
#[must_use]
pub fn enabled_units(listing: &str) -> Vec<&str> {
    listing
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            match (words.next(), words.next()) {
                (Some(unit), Some("enabled")) if unit.starts_with("paseka") => Some(unit),
                _ => None,
            }
        })
        .collect()
}

/// The units check of the enabled user `units` and the `systemctl --user is-active` lines of
/// them, one per unit in that order: every unit `active`, else a failure naming the others with
/// their state.
#[must_use]
pub fn units(units: &[&str], states: &str) -> Line {
    units_of(&[Enabled {
        system: false,
        units,
        states,
    }])
}

/// The enabled paseka units of one manager and its `is-active` lines of them.
#[derive(Debug, Clone, Copy)]
pub struct Enabled<'a> {
    /// The system manager's units (`systemctl` without `--user`), else the user manager's.
    pub system: bool,
    /// The enabled units, in the order they were asked.
    pub units: &'a [&'a str],
    /// The `is-active` output: one line per unit in that order.
    pub states: &'a str,
}

/// The units check of the enabled units of each manager: every unit `active`, else a failure
/// naming the others with their state, a system unit as `system <unit>`, and the `systemctl
/// status` and `journalctl -u` commands of its manager.
#[must_use]
pub fn units_of(managers: &[Enabled<'_>]) -> Line {
    const USER_TODO: &str = "see systemctl --user status UNIT and journalctl --user -u UNIT";
    let any_system = managers.iter().any(|m| m.system);
    if managers.iter().all(|m| m.units.is_empty()) {
        let which = if any_system {
            "no paseka user or system unit of this install is enabled"
        } else {
            "no paseka user unit is enabled"
        };
        return Line::ok("units", which);
    }
    let mut active = Vec::new();
    let mut inactive = Vec::new();
    let mut todo = Vec::new();
    for manager in managers.iter().filter(|m| !m.units.is_empty()) {
        let name = |unit: &str| {
            if manager.system {
                format!("system {unit}")
            } else {
                unit.to_owned()
            }
        };
        let states: Vec<&str> = manager.states.lines().map(str::trim).collect();
        if states.len() != manager.units.len() {
            let asked = if manager.system {
                "systemctl is-active"
            } else {
                "systemctl --user is-active"
            };
            return Line::fail(
                "units",
                &format!(
                    "{asked} gave {} lines for {} units",
                    states.len(),
                    manager.units.len()
                ),
                if manager.system {
                    "see systemctl status and journalctl -u of the paseka system units"
                } else {
                    USER_TODO
                },
            );
        }
        for (&unit, state) in manager.units.iter().zip(&states) {
            if *state == "active" {
                active.push(name(unit));
                continue;
            }
            inactive.push(format!("{} ({state})", name(unit)));
            if manager.system {
                todo.push(format!(
                    "see systemctl status {unit} and journalctl -u {unit}"
                ));
            } else if !todo.iter().any(|t| t == USER_TODO) {
                todo.insert(0, USER_TODO.to_owned());
            }
        }
    }
    if inactive.is_empty() {
        Line::ok(
            "units",
            &format!(
                "{} enabled, all active: {}",
                active.len(),
                active.join(", ")
            ),
        )
    } else {
        Line::fail(
            "units",
            &format!("enabled but not active: {}", inactive.join(", ")),
            &todo.join("; "),
        )
    }
}

/// The paseka units of a `systemctl show --property=Id --property=User --property=SocketUser
/// --property=Environment` listing of the system manager that belong to the install of the
/// config at `config`: a root unit (neither `User=` nor `SocketUser=`, such as `paseka-priv`),
/// and a unit of the account whose unit's `Environment=` names `PASEKA_CONFIG=<config>`, as
/// `deploy/install.sh --system` writes the engine's, in listing order. Without such a unit, or
/// without a config, only the root units.
#[must_use]
pub fn system_units<'a>(shown: &'a str, config: Option<&Path>) -> Vec<&'a str> {
    let blocks: Vec<Shown<'a>> = shown
        .split("\n\n")
        .map(Shown::parse)
        .filter(|b| !b.id.is_empty())
        .collect();
    let owner = config.and_then(|config| {
        blocks
            .iter()
            .find(|b| b.names_config(config))
            .map(|b| b.user)
            .filter(|user| !user.is_empty())
    });
    blocks
        .iter()
        .filter(|b| match (b.user, b.socket_user) {
            ("", "") => true,
            (user, socket_user) => owner.is_some_and(|o| o == user || o == socket_user),
        })
        .map(|b| b.id)
        .collect()
}

/// One unit of a `systemctl show` listing; an absent property is empty.
#[derive(Default)]
struct Shown<'a> {
    id: &'a str,
    user: &'a str,
    socket_user: &'a str,
    environment: &'a str,
}

impl<'a> Shown<'a> {
    fn parse(block: &'a str) -> Self {
        let mut shown = Self::default();
        for line in block.lines() {
            match line.trim().split_once('=') {
                Some(("Id", value)) => shown.id = value,
                Some(("User", value)) => shown.user = value,
                Some(("SocketUser", value)) => shown.socket_user = value,
                Some(("Environment", value)) => shown.environment = value,
                _ => {}
            }
        }
        shown
    }

    /// `Environment=` holds `PASEKA_CONFIG=<config>`, by its path or the canonical one.
    fn names_config(&self, config: &Path) -> bool {
        self.environment
            .split_whitespace()
            .filter_map(|word| word.trim_matches('"').strip_prefix("PASEKA_CONFIG="))
            .any(|path| same_path(Path::new(path), config))
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (fs::canonicalize(a), fs::canonicalize(b)),
            (Ok(a), Ok(b)) if a == b
        )
}

/// The `systemctl show` listing of the owner and environment of the system manager's `units`.
fn show(units: &[&str]) -> Result<String, String> {
    if units.is_empty() {
        return Ok(String::new());
    }
    let mut args = vec![
        "show",
        "--property=Id",
        "--property=User",
        "--property=SocketUser",
        "--property=Environment",
        "--no-pager",
    ];
    args.extend(units);
    command(Path::new(SYSTEMCTL), &args, None, None, COMMAND_TIMEOUT).and_then(success)
}

/// The `XDG_RUNTIME_DIR` of the `systemctl --user` calls of the account `uid`: `set` when it is
/// not empty, else `<base>/<uid>` when that is a directory `uid` owns; else the units failure
/// naming the missing user runtime directory.
///
/// # Errors
/// `set` is unset or empty and `<base>/<uid>` is missing, unreadable or not a directory of `uid`.
pub fn user_runtime(set: Option<&OsStr>, base: &Path, uid: u32) -> Result<PathBuf, Line> {
    if let Some(set) = set.filter(|set| !set.is_empty()) {
        return Ok(PathBuf::from(set));
    }
    let dir = base.join(uid.to_string());
    let shown = dir.display();
    let todo = format!(
        "start this account's user manager: as root run loginctl enable-linger {uid} && \
         systemctl start user@{uid}.service, or log in as this account over ssh"
    );
    let observed = match fs::metadata(&dir) {
        Ok(meta) if meta.is_dir() && meta.uid() == uid => return Ok(dir),
        Ok(_) => format!("{shown} is not a directory of uid {uid}"),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            format!("{shown} does not exist: the user manager of uid {uid} is not running")
        }
        Err(e) => format!("{shown}: {}", io_text(&e)),
    };
    Err(Line::fail(
        "units",
        &format!("XDG_RUNTIME_DIR is not set and the user runtime directory {observed}"),
        &todo,
    ))
}

/// Lists the unit files of the user manager, reached through [`user_runtime`], and of the system
/// manager, picks the enabled paseka units, those of the system manager by [`system_units`] for
/// `config`, then asks `is-active` of them.
fn units_check(config: Option<&Path>) -> Line {
    let todo = "run paseka doctor as the account that runs paseka, with its user manager";
    let runtime = match user_runtime(
        std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
        Path::new(USER_RUNTIME_BASE),
        rustix::process::getuid().as_raw(),
    ) {
        Ok(runtime) => runtime,
        Err(line) => return line,
    };
    let user_listing = match unit_files(Some(&runtime)) {
        Ok(listing) => listing,
        Err(reason) => {
            return Line::fail(
                "units",
                &format!("systemctl --user list-unit-files: {reason}"),
                todo,
            );
        }
    };
    let system_listing = match unit_files(None) {
        Ok(listing) => listing,
        Err(reason) => {
            return Line::fail(
                "units",
                &format!("systemctl list-unit-files: {reason}"),
                "run paseka doctor on a host whose system manager is systemd",
            );
        }
    };
    let user = enabled_units(&user_listing);
    let shown = match show(&enabled_units(&system_listing)) {
        Ok(shown) => shown,
        Err(reason) => {
            return Line::fail(
                "units",
                &format!("systemctl show: {reason}"),
                "see systemctl status of the paseka system units",
            );
        }
    };
    let system = system_units(&shown, config);
    let user_states = match is_active(Some(&runtime), &user) {
        Ok(states) => states,
        Err(reason) => {
            return Line::fail(
                "units",
                &format!("systemctl --user is-active: {reason}"),
                todo,
            );
        }
    };
    let system_states = match is_active(None, &system) {
        Ok(states) => states,
        Err(reason) => {
            return Line::fail(
                "units",
                &format!("systemctl is-active: {reason}"),
                "see systemctl status of the paseka system units",
            );
        }
    };
    units_of(&[
        Enabled {
            system: false,
            units: &user,
            states: &user_states,
        },
        Enabled {
            system: true,
            units: &system,
            states: &system_states,
        },
    ])
}

/// `systemctl list-unit-files` of the user manager of the runtime directory `user`, else of the
/// system manager.
fn unit_files(user: Option<&Path>) -> Result<String, String> {
    systemctl(user, &["list-unit-files", "--no-legend", "--no-pager"]).and_then(success)
}

/// The `systemctl is-active` lines of `units` of the user manager of the runtime directory
/// `user`, else of the system manager; none without units.
fn is_active(user: Option<&Path>, units: &[&str]) -> Result<String, String> {
    if units.is_empty() {
        return Ok(String::new());
    }
    let mut args = vec!["is-active"];
    args.extend(units);
    // `is-active` exits non-zero when a unit is not active; its lines say which.
    systemctl(user, &args).map(|done| done.stdout)
}

/// `systemctl args` of the system manager, or with `--user` and `XDG_RUNTIME_DIR` the runtime
/// directory `user`.
fn systemctl(user: Option<&Path>, args: &[&str]) -> Result<Done, String> {
    let mut all = Vec::with_capacity(args.len() + 1);
    if user.is_some() {
        all.push("--user");
    }
    all.extend(args);
    command(Path::new(SYSTEMCTL), &all, user, None, COMMAND_TIMEOUT)
}

/// The sockets check: each socket key of C9 the config names, and always those of
/// `paseka status`, is a path to a socket a daemon listens on: a connect within
/// [`c6::CONNECT_TIMEOUT`], closed at once without a byte sent, so a socket file left by a dead
/// daemon fails.
#[must_use]
pub fn sockets(config: &Config) -> Line {
    let mut found = Vec::new();
    let mut wrong = Vec::new();
    for (key, _) in c9::KEYS.iter().filter(|(key, _)| key.ends_with("socket")) {
        if config.get(key).is_none() && !REQUIRED_SOCKETS.contains(key) {
            continue;
        }
        match string(config, key) {
            Ok(path) => match fs::metadata(&path) {
                Ok(meta) if meta.file_type().is_socket() => match listening(Path::new(&path)) {
                    Ok(()) => found.push(*key),
                    Err(reason) => wrong.push(format!("{key} {path}: {reason}")),
                },
                Ok(_) => wrong.push(format!("{key} {path} is not a socket")),
                Err(e) => wrong.push(format!("{key} {path}: {}", io_text(&e))),
            },
            Err(reason) => wrong.push(reason),
        }
    }
    if wrong.is_empty() {
        Line::ok(
            "sockets",
            &format!("{} are sockets with a listener", found.join(", ")),
        )
    } else {
        Line::fail(
            "sockets",
            &wrong.join("; "),
            &format!(
                "start the daemon that binds each or fix the key in {}",
                config.path.display()
            ),
        )
    }
}

/// Connects to the socket at `path` and closes the connection; the failure is its reason.
fn listening(path: &Path) -> Result<(), String> {
    match c6::connect(path, Instant::now() + c6::CONNECT_TIMEOUT) {
        Ok(stream) => {
            drop(stream);
            Ok(())
        }
        Err(c6::Error::Io { error, .. }) => Err(format!("connect: {}", io_text(&error))),
        Err(c6::Error::Timeout) => Err(format!(
            "connect: no listener took it within {} s",
            c6::CONNECT_TIMEOUT.as_secs()
        )),
        Err(other) => Err(format!("connect: {other}")),
    }
}

/// The login `deploy/bootstrap.sh` sets up for the Claude subscription, and its kind.
const BOOTSTRAP_LOGIN: (&str, &str) = ("anthropic-1", "oauth_anthropic");

/// The todo that signs in the gateway's login `name` of kind `kind` and reloads the gateway: by
/// URL and the paste C4G names for the kind (`redirect_url` for `chatgpt_oauth`, else
/// `code_state`; ADR-0114), then the terminal command that ends it after `run as this account: `.
#[must_use]
pub fn qb_login(name: &str, kind: Option<&str>) -> String {
    let (account, paste) = if kind == Some("chatgpt_oauth") {
        (
            "ChatGPT account",
            "full address of the localhost page the browser then fails to load \
             (http://localhost:1455/auth/callback?code=...)",
        )
    } else {
        (
            "Claude account of the subscription",
            "code#state the page shows",
        )
    };
    format!(
        "sign the gateway in by URL and code: run the install again as root, sudo sh \
         /var/lib/paseka/bootstrap.<account>.sh --user <account>, <account> being this account \
         (it signs in only a login without a credential file, so move a rejected one away \
         first); without a terminal it prints a URL: open it in a browser on any device, sign \
         in with the {account} and within 30 minutes pipe the {paste} into this command as \
         root: sudo sh /var/lib/paseka/bootstrap.<account>.sh --user <account> --qb-code-file \
         -; or, at a terminal (another login of gateway.toml by its name in place of {name}), \
         run as this account: stty -echo; qb login --config $HOME/.config/qb/gateway.toml \
         {name} && XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user reload \
         qb-gateway.service; stty echo"
    )
}

/// The [`qb_login`] todo of the first of `logins`, or of the login `deploy/bootstrap.sh` sets
/// up when `logins` is empty.
#[must_use]
pub fn sign_in(logins: &[Login]) -> String {
    logins.first().map_or_else(
        || qb_login(BOOTSTRAP_LOGIN.0, Some(BOOTSTRAP_LOGIN.1)),
        |login| qb_login(&login.name, login.kind.as_deref()),
    )
}

/// The route aliases the config's turns run on: `engine.default_route`, then
/// `engine.compression.route` and `engine.no_ask_guard.route` when the config sets them, each
/// once; the failure is the reason `engine.default_route` cannot be read.
///
/// # Errors
/// `engine.default_route` is missing, empty or not a string.
pub fn turn_routes(config: &Config) -> Result<Vec<String>, String> {
    let mut routes = vec![string(config, "engine.default_route")?];
    let set = ["engine.compression.route", "engine.no_ask_guard.route"]
        .iter()
        .filter_map(|key| string(config, key).ok());
    for alias in set {
        if !routes.contains(&alias) {
            routes.push(alias);
        }
    }
    Ok(routes)
}

/// The qb check of the gateway at `socket` from its `health` answer and its C4G `GET
/// /v1/model/routes` answer: each alias of `wanted` is a route of the gateway in state `ready`
/// (or `degraded`), so a turn can run on it. A route that is not the gateway's, or `unavailable`
/// (no login of it is usable: never signed in, its credential missing or rejected, so qbd marks
/// it `auth_dead` at the first turn; or qbd unreachable), fails with the `qb login` todo
/// `sign_in` ([`qb_login`]); an `exhausted` one fails with its reset.
#[must_use]
pub fn qb_routes(
    socket: &str,
    health: &GatewayHealth,
    wanted: &[String],
    answer: &RoutesAnswer,
    sign_in: &str,
) -> Line {
    let head = format!(
        "health {} at {socket} ({})",
        health.status.as_str(),
        health.version
    );
    let mut ready = Vec::new();
    let mut broken = Vec::new();
    let mut login = false;
    let mut waits = false;
    for alias in wanted {
        match answer.routes.iter().find(|r| &r.alias == alias) {
            None => {
                login = true;
                broken.push(format!("route {alias} is not a route of the gateway"));
            }
            Some(route) => match route.state {
                RouteState::Ready | RouteState::Degraded => {
                    let pinned = match (&route.vendor, &route.model) {
                        (Some(vendor), Some(model)) => format!(" {vendor}/{model}"),
                        _ => String::new(),
                    };
                    ready.push(format!("route {alias} {}{pinned}", route.state.as_str()));
                }
                RouteState::Exhausted => {
                    waits = true;
                    let until = route
                        .resets_at
                        .map_or_else(String::new, |at| format!(" until {}", utc(at)));
                    broken.push(format!(
                        "route {alias} is exhausted{until}: every login of it waits"
                    ));
                }
                RouteState::Unavailable => {
                    login = true;
                    broken.push(format!(
                        "route {alias} is unavailable: no login of the gateway can serve it \
                         (not signed in, credential missing or rejected, or qbd down)"
                    ));
                }
            },
        }
    }
    if broken.is_empty() {
        return Line::ok("qb", &format!("{head}, {}", ready.join(", ")));
    }
    let mut todo = Vec::new();
    if waits {
        todo.push("wait for the reset or add a login to the gateway".to_owned());
    }
    if login {
        todo.push(format!(
            "check the route names in gateway.toml and systemctl status qbd.socket; {sign_in}"
        ));
    }
    Line::fail(
        "qb",
        &format!("{head}, but {}", broken.join("; ")),
        &todo.join("; "),
    )
}

/// Where `deploy/bootstrap.sh` writes the account's qb gateway config, below `$HOME`.
pub const GATEWAY_CONFIG: &str = ".config/qb/gateway.toml";

/// What a gateway config says of the credential files of the logins that can serve the turn
/// routes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Credentials {
    /// No file at the path: a gateway the installer did not set up, not checked.
    NoConfig,
    /// Each turn route has a login whose credential file exists: those logins, each once.
    Present(Vec<String>),
    /// A turn route has no login whose credential file exists: its logins.
    Missing(Vec<Login>),
    /// The file cannot be read, is not TOML, or names no usable login: why.
    Broken(String),
}

/// A `[[logins]]` entry of a gateway config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    /// Its `name`.
    pub name: String,
    /// Its `kind`, such as `oauth_anthropic` or `chatgpt_oauth`, when it sets one.
    pub kind: Option<String>,
    /// Its `credentials` (or `credential`) path.
    pub credential: PathBuf,
}

/// The credentials of the gateway config at `path` for the turn routes `wanted` (ADR-0121): the
/// logins a route's `[[routes]]` entry lists in `logins`, else every `[[logins]]` entry, each
/// with its `credentials` (or `credential`) path, relative ones from the file's directory. The
/// file is read with `parse_lenient`, so every TOML form qb accepts passes and only the keys
/// read here count (ADR-0136 section 5). A credential file is only looked up, as `test -e`
/// does; it is never opened.
#[must_use]
pub fn gateway_credentials(path: &Path, wanted: &[String]) -> Credentials {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Credentials::NoConfig,
        Err(e) => return Credentials::Broken(io_text(&e)),
    };
    let doc = match paseka_toml_subset::parse_lenient(&text) {
        Ok(doc) => doc,
        Err(e) => return Credentials::Broken(format!("line {}: {}", e.line, e.reason)),
    };
    let dir = path.parent().unwrap_or_else(|| Path::new("/"));
    let mut logins: Vec<Login> = Vec::new();
    for table in doc.tables.iter().filter(|t| t.array && t.name == "logins") {
        let Some(name) = text_of(table, "name") else {
            return Credentials::Broken(format!(
                "the [[logins]] of line {} has no name",
                table.line
            ));
        };
        let Some(credential) =
            text_of(table, "credentials").or_else(|| text_of(table, "credential"))
        else {
            return Credentials::Broken(format!(
                "login {name} (line {}) has no credentials path",
                table.line
            ));
        };
        logins.push(Login {
            name,
            kind: text_of(table, "kind"),
            credential: dir.join(credential),
        });
    }
    if logins.is_empty() {
        return Credentials::Broken("it names no [[logins]]".to_owned());
    }
    let mut present: Vec<String> = Vec::new();
    let mut missing: Vec<Login> = Vec::new();
    for alias in wanted {
        let route = doc.tables.iter().find(|t| {
            t.array && t.name == "routes" && text_of(t, "alias").as_deref() == Some(alias.as_str())
        });
        let listed = route.and_then(|t| match value_of(t, "logins") {
            Some(Value::Strs(names)) => Some(names),
            _ => None,
        });
        let serving: Vec<&Login> = logins
            .iter()
            .filter(|login| listed.is_none_or(|l| l.contains(&login.name)))
            .collect();
        if serving.is_empty() {
            return Credentials::Broken(format!("route {alias} lists no login of its [[logins]]"));
        }
        let signed: Vec<&String> = serving
            .iter()
            .copied()
            .filter(|login| fs::metadata(&login.credential).is_ok())
            .map(|login| &login.name)
            .collect();
        if signed.is_empty() {
            for &login in &serving {
                if !missing.contains(login) {
                    missing.push(login.clone());
                }
            }
        }
        for name in signed {
            if !present.contains(name) {
                present.push(name.clone());
            }
        }
    }
    if missing.is_empty() {
        Credentials::Present(present)
    } else {
        Credentials::Missing(missing)
    }
}

/// The value of `key` in `table`.
fn value_of<'a>(table: &'a Table, key: &str) -> Option<&'a Value> {
    table
        .entries
        .iter()
        .find(|e| e.key == key)
        .map(|e| &e.value)
}

/// The non-empty string of `key` in `table`.
fn text_of(table: &Table, key: &str) -> Option<String> {
    match value_of(table, key) {
        Some(Value::Str(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// The qb check of a routes line `routes` ([`qb_routes`]) and the gateway config at `gateway`
/// for the turn routes `wanted` ([`gateway_credentials`]): a turn route without a login whose
/// credential file exists fails, naming the logins and ending in the `qb login` todo of the first
/// of them ([`sign_in`]), also when `routes` already fails; any other failing `routes` stands as
/// it is.
#[must_use]
pub fn qb_signed_in(routes: Line, gateway: &Path, wanted: &[String]) -> Line {
    if !routes.ok {
        let Credentials::Missing(logins) = gateway_credentials(gateway, wanted) else {
            return routes;
        };
        let failed = routes
            .text
            .strip_prefix("FAIL qb: ")
            .unwrap_or(&routes.text);
        let todo = sign_in(&logins);
        let login = if failed.ends_with(&todo) {
            String::new()
        } else {
            format!("; {todo}")
        };
        return Line {
            ok: false,
            text: format!(
                "FAIL qb: the model is not connected: {} (qb login not done); {failed}{login}",
                no_credentials(&logins)
            ),
        };
    }
    let observed = routes
        .text
        .strip_prefix("ok qb: ")
        .unwrap_or(&routes.text)
        .to_owned();
    let path = gateway.display();
    match gateway_credentials(gateway, wanted) {
        Credentials::NoConfig => Line::ok(
            "qb",
            &format!("{observed}; credential not checked: no gateway config at {path}"),
        ),
        Credentials::Present(names) => {
            let which = if names.len() == 1 {
                "credential of login"
            } else {
                "credentials of logins"
            };
            Line::ok(
                "qb",
                &format!("{observed}, {which} {} present", names.join(", ")),
            )
        }
        Credentials::Missing(logins) => Line::fail(
            "qb",
            &format!(
                "{observed}, but the model is not connected: {} (qb login not done)",
                no_credentials(&logins)
            ),
            &sign_in(&logins),
        ),
        Credentials::Broken(reason) => Line::fail(
            "qb",
            &format!("{observed}, but gateway config {path}: {reason}"),
            &format!(
                "fix {path}: TOML with a name and a credentials path in each [[logins]], as qb's \
                 gateway config (ADR-0121, ADR-0136)"
            ),
        ),
    }
}

/// The logins `logins` of [`Credentials::Missing`] with the credential path each lacks.
fn no_credentials(logins: &[Login]) -> String {
    let each: Vec<String> = logins
        .iter()
        .map(|login| {
            format!(
                "login {} has no credential at {}",
                login.name,
                login.credential.display()
            )
        })
        .collect();
    each.join(", ")
}

/// The gateway config of the account doctor runs as: [`GATEWAY_CONFIG`] below an absolute
/// `HOME`.
fn gateway_config() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .map(|home| home.join(GATEWAY_CONFIG))
}

/// The qb check: the gateway at `qb.socket` answers C4G `health`, the routes of the config's
/// turns can run ([`qb_routes`]), and a login of the account's gateway config that can serve
/// them has its credential file ([`qb_signed_in`]); both name the same login to sign in.
fn qb(config: &Config) -> Line {
    let socket = match string(config, "qb.socket") {
        Ok(socket) => socket,
        Err(reason) => {
            return Line::fail(
                "qb",
                &reason,
                &format!("set it in {}", config.path.display()),
            );
        }
    };
    let health = match gateway_health(Path::new(&socket)) {
        Ok(health) => health,
        Err(reason) => {
            return Line::fail(
                "qb",
                &format!("health at {socket}: {reason}"),
                "start the qb gateway or fix qb.socket",
            );
        }
    };
    let wanted = match turn_routes(config) {
        Ok(wanted) => wanted,
        Err(reason) => {
            return Line::fail(
                "qb",
                &reason,
                &format!("set it in {}", config.path.display()),
            );
        }
    };
    match gateway_routes(Path::new(&socket)) {
        Ok(answer) => {
            let gateway = gateway_config();
            let missing = if let Some(Credentials::Missing(logins)) =
                gateway.as_deref().map(|g| gateway_credentials(g, &wanted))
            {
                logins
            } else {
                Vec::new()
            };
            let routes = qb_routes(&socket, &health, &wanted, &answer, &sign_in(&missing));
            match gateway {
                Some(gateway) => qb_signed_in(routes, &gateway, &wanted),
                None if routes.ok => Line::ok(
                    "qb",
                    &format!(
                        "{}; credential not checked: HOME is not an absolute path",
                        routes.text.strip_prefix("ok qb: ").unwrap_or(&routes.text)
                    ),
                ),
                None => routes,
            }
        }
        Err(reason) => Line::fail(
            "qb",
            &format!("routes at {socket}: {reason}"),
            "see journalctl --user -u qb-gateway.service",
        ),
    }
}

/// `paseka-tg` in the directory of this executable, never from `PATH`, and its arguments
/// `sub` then `--config <config>` when given; the failure is the reason.
fn tg(sub: &[&OsStr], config: Option<&Path>) -> Result<(PathBuf, Vec<OsString>), String> {
    let exe =
        std::env::current_exe().map_err(|e| format!("own executable path: {}", io_text(&e)))?;
    let mut args: Vec<OsString> = sub.iter().map(|&a| a.to_owned()).collect();
    if let Some(path) = config {
        args.extend([OsString::from("--config"), path.as_os_str().to_owned()]);
    }
    Ok((exe.with_file_name("paseka-tg"), args))
}

/// The bot check: `paseka-tg getme`.
fn bot(config: Option<&Path>) -> Line {
    let (tg, args) = match tg(&[OsStr::new("getme")], config) {
        Ok(found) => found,
        Err(reason) => return Line::fail("bot", &reason, "run the installed paseka"),
    };
    match command(&tg, &args, None, None, BOT_TIMEOUT).and_then(success) {
        Ok(name) => Line::ok("bot", &format!("getMe {}", name.trim())),
        Err(reason) => Line::fail(
            "bot",
            &reason,
            "check the token in telegram.token_file and telegram.base_url",
        ),
    }
}

/// The repository whose GitHub releases are paseka's (ADR-0112).
const RELEASE_REPO: &str = "pasekahq/paseka";
/// The release API's base without `PASEKA_GITHUB_API`, as `deploy/bootstrap.sh` takes it.
const GITHUB_API: &str = "https://api.github.com";
/// The file beside `paseka.toml` in which `deploy/bootstrap.sh` records the install's channel.
const CHANNEL_FILE: &str = "bootstrap.channel";
/// The size of the page of releases that nightly takes the highest of, as `deploy/bootstrap.sh` asks.
const RELEASE_PAGE: u32 = 30;
/// Bound of curl's own transfer, below [`COMMAND_TIMEOUT`] so its reason comes first.
const RELEASE_FETCH_SECONDS: &str = "8";

/// The release channel an install follows (ADR-0153, amended 2026-12-08).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// The Saturday release: the release GitHub marks latest.
    Stable,
    /// The build of `main`: the newest release GitHub lists, pre-releases included.
    Nightly,
}

impl Channel {
    /// The channel of the first line of a `bootstrap.channel` record: `nightly`, else stable
    /// (no record, an unreadable one or another word).
    #[must_use]
    pub fn of_record(text: Option<&str>) -> Self {
        match text.and_then(|t| t.lines().next()).map(str::trim) {
            Some("nightly") => Self::Nightly,
            _ => Self::Stable,
        }
    }

    /// Its name as the record and `--channel` spell it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Nightly => "nightly",
        }
    }
}

/// The newest release of a channel as the release API answered it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Newest {
    /// Its tag.
    pub tag: String,
    /// The stable channel has no release yet, so this is the newest release of any channel.
    pub fallback: bool,
}

/// One identifier of a semver pre-release.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Ident {
    // Declared first: a numeric identifier sorts before an alphanumeric one.
    Num(u64),
    Alpha(String),
}

/// A release tag `v<major>.<minor>.<patch>[-<pre-release>][+<build>]` in semver 2.0 order.
#[derive(Debug, PartialEq, Eq)]
struct Semver {
    core: (u64, u64, u64),
    pre: Vec<Ident>,
}

impl Semver {
    fn parse(tag: &str) -> Option<Self> {
        let text = tag.strip_prefix('v').unwrap_or(tag);
        let text = text.split_once('+').map_or(text, |(text, _)| text);
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let mut parts = core.split('.');
        let mut number = || {
            parts
                .next()
                .filter(|p| all_digits(p))
                .and_then(|p| p.parse::<u64>().ok())
        };
        let core = (number()?, number()?, number()?);
        if parts.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(pre) => pre
                .split('.')
                .map(|id| {
                    if all_digits(id) {
                        id.parse().ok().map(Ident::Num)
                    } else if !id.is_empty()
                        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    {
                        Some(Ident::Alpha(id.to_owned()))
                    } else {
                        None
                    }
                })
                .collect::<Option<Vec<_>>>()?,
        };
        Some(Self { core, pre })
    }
}

impl PartialOrd for Semver {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Semver {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        self.core
            .cmp(&other.core)
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // A release sorts after any pre-release of its version.
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                // Identifier by identifier; with an equal prefix the longer one sorts after.
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

/// Whether the release tag `a` is newer than the release tag `b` in semver 2.0 order; `None`
/// when either is not a tag `v<major>.<minor>.<patch>[-<pre-release>]`.
#[must_use]
pub fn semver_newer(a: &str, b: &str) -> Option<bool> {
    Some(Semver::parse(a)? > Semver::parse(b)?)
}

/// The release tag of a build identity `<tag>-<commits>-g<sha>[-dirty]` (`git describe --tags
/// --long --dirty`, ADR-0109); `None` for another identity, such as `unreleased` or
/// `untagged-<commits>-g<sha>`, or a tag that is not semver. A build ahead of its tag is not
/// older than that tag, so the tag alone decides whether a release is newer.
#[must_use]
pub fn installed_tag(identity: &str) -> Option<&str> {
    let rest = identity.strip_suffix("-dirty").unwrap_or(identity);
    let (rest, sha) = rest.rsplit_once('-')?;
    let sha = sha.strip_prefix('g')?;
    if sha.is_empty() || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (tag, commits) = rest.rsplit_once('-')?;
    (all_digits(commits) && Semver::parse(tag).is_some()).then_some(tag)
}

/// The update check (ADR-0153, amended 2026-12-08) of the build `identity` on `channel`, with
/// `newest` asked for the newest release of that channel only when the line needs it. It never
/// fails: an available release, an unreachable API or a build that is not a release is an `ok`
/// line that says so, so neither an update nor an offline host turns doctor red.
#[must_use]
pub fn update(
    identity: &str,
    channel: Channel,
    newest: impl FnOnce(Channel) -> Result<Newest, String>,
) -> Line {
    let newest = match newest(channel) {
        Ok(newest) => newest,
        Err(reason) => return Line::ok("update", &format!("not checked: {reason}")),
    };
    let on = if newest.fallback {
        format!(
            "channel {} (no stable release yet, so the newest release of any channel)",
            channel.name()
        )
    } else {
        format!("channel {}", channel.name())
    };
    let tag = &newest.tag;
    let Some(installed) = installed_tag(identity) else {
        return Line::ok(
            "update",
            &format!("this build {identity} is not a release; the newest release on {on} is {tag}"),
        );
    };
    // A build of the tag's own commit shows as the tag, one ahead of it or dirty by its identity.
    let shown = if installed_is_exact(identity, installed) {
        installed
    } else {
        identity
    };
    match semver_newer(tag, installed) {
        None => Line::ok(
            "update",
            &format!("not checked: the newest release {tag} on {on} is not a semver tag"),
        ),
        Some(true) => Line::ok(
            "update",
            &format!(
                "{tag} is out on {on}, newer than the installed {shown}; rerun the install \
                 command to upgrade (docs/install.md, Upgrade)"
            ),
        ),
        Some(false) if semver_newer(installed, tag) == Some(true) => Line::ok(
            "update",
            &format!("{shown} on {on}, newer than its newest release {tag}"),
        ),
        Some(false) => Line::ok("update", &format!("{shown} on {on}, the newest release")),
    }
}

/// The identity is its tag's own commit of a clean checkout: `<tag>-0-g<sha>`.
fn installed_is_exact(identity: &str, tag: &str) -> bool {
    identity
        .strip_prefix(tag)
        .is_some_and(|rest| rest.starts_with("-0-g") && !rest.ends_with("-dirty"))
}

/// The `tag_name` of a release object of the release API.
fn tag_name(release: &serde_json::Value) -> Option<String> {
    release
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .filter(|tag| !tag.is_empty())
        .map(str::to_owned)
}

/// The highest by semver of the releases of `list`, as the API lists them: the first of those on
/// a tie. Tags that are not `v<major>.<minor>.<patch>[-<pre-release>]` are passed over; when there
/// is none of that shape, the first tag listed, as `deploy/bootstrap.sh` takes it.
#[must_use]
pub fn highest_release(list: &[serde_json::Value]) -> Option<String> {
    let tags: Vec<String> = list.iter().filter_map(tag_name).collect();
    let mut best: Option<(&String, Semver)> = None;
    for tag in &tags {
        let Some(version) = Semver::parse(tag) else {
            continue;
        };
        if best.as_ref().is_none_or(|(_, top)| version > *top) {
            best = Some((tag, version));
        }
    }
    best.map(|(tag, _)| tag.clone())
        .or_else(|| tags.into_iter().next())
}

/// The newest release of `channel` from the release API at `api`, asked with `curl`: stable is
/// `releases/latest`, the release GitHub marks latest; while there is none (HTTP 404) the newest
/// release of any channel, marked a fallback, as `deploy/bootstrap.sh` takes it; nightly is the
/// highest by semver of the first page, `releases?per_page=30`, pre-releases included: the API
/// lists by creation, and on a Saturday the day's release `v0.M.P` is created after the night's
/// `v0.M.(P+1)-nightly` and listed first, though it is the lower version.
///
/// # Errors
/// curl cannot run or fails, the API answers another status, or its answer names no tag.
pub fn newest_release(api: &str, channel: Channel) -> Result<Newest, String> {
    let base = format!(
        "{}/repos/{RELEASE_REPO}/releases",
        api.trim_end_matches('/')
    );
    if channel == Channel::Stable {
        let url = format!("{base}/latest");
        match release_api(&url)? {
            (200, body) => {
                return serde_json::from_slice(body.as_bytes())
                    .ok()
                    .as_ref()
                    .and_then(tag_name)
                    .map(|tag| Newest {
                        tag,
                        fallback: false,
                    })
                    .ok_or_else(|| format!("{url} names no tag_name"));
            }
            (404, _) => {}
            (code, _) => return Err(format!("{url}: HTTP {code}")),
        }
    }
    let url = format!("{base}?per_page={RELEASE_PAGE}");
    match release_api(&url)? {
        (200, body) => match serde_json::from_slice::<serde_json::Value>(body.as_bytes()) {
            Ok(serde_json::Value::Array(list)) if list.is_empty() => {
                Err(format!("{RELEASE_REPO} has no release yet"))
            }
            Ok(serde_json::Value::Array(list)) => highest_release(&list)
                .map(|tag| Newest {
                    tag,
                    fallback: channel == Channel::Stable,
                })
                .ok_or_else(|| format!("{url} names no tag_name")),
            _ => Err(format!("{url} answers no list of releases")),
        },
        (code, _) => Err(format!("{url}: HTTP {code}")),
    }
}

/// The HTTP status and body of a GET of `url` by `curl`.
fn release_api(url: &str) -> Result<(u16, String), String> {
    let args = [
        "-sSL",
        "--max-time",
        RELEASE_FETCH_SECONDS,
        "-H",
        "Accept: application/vnd.github+json",
        "-w",
        "\n%{http_code}",
        url,
    ];
    let out = command(Path::new("curl"), &args, None, None, COMMAND_TIMEOUT).and_then(success)?;
    let (body, code) = out
        .rsplit_once('\n')
        .ok_or_else(|| format!("curl {url}: no HTTP status"))?;
    let code = code
        .trim()
        .parse()
        .map_err(|_| format!("curl {url}: no HTTP status in {code:?}"))?;
    Ok((code, body.to_owned()))
}

/// The update check of this install: the channel `bootstrap.channel` beside the config records,
/// asked of the release API at `PASEKA_GITHUB_API`, else GitHub's.
fn update_check(config: Option<&Path>) -> Line {
    let record = config
        .and_then(Path::parent)
        .and_then(|dir| fs::read_to_string(dir.join(CHANNEL_FILE)).ok());
    let api = std::env::var("PASEKA_GITHUB_API")
        .ok()
        .filter(|api| !api.is_empty())
        .unwrap_or_else(|| GITHUB_API.to_owned());
    update(
        paseka_contracts::BUILD_VERSION,
        Channel::of_record(record.as_deref()),
        |channel| newest_release(&api, channel),
    )
}

/// What `paseka-tg connector NAME` found, by its exit status, with its line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    /// Exit 0: the check passed.
    Passed(String),
    /// `NOT_CONNECTED_EXIT`: the stash lacks the connector's secret.
    NotConnected(String),
    /// `UNAVAILABLE_EXIT`: the service answered HTTP 429 or a 5xx, or could not be reached.
    Unavailable(String),
    /// `CONFIG_EXIT`: the subcommand could not use the config's stash settings.
    Config(String),
    /// Exit 1: the service refused the key (HTTP 401 or 403), answered another status, or the
    /// stash could not be read.
    Failed(String),
    /// `UNGRANTED_EXIT`: the service refused an OAuth connector's stored grant.
    Ungranted(String),
    /// The subcommand is missing, could not run, gave no answer in time or ended otherwise.
    Unrunnable(String),
}

impl Checked {
    /// The check's line, or why it could not run.
    #[must_use]
    pub fn line(&self) -> &str {
        match self {
            Self::Passed(line)
            | Self::NotConnected(line)
            | Self::Unavailable(line)
            | Self::Config(line)
            | Self::Failed(line)
            | Self::Ungranted(line)
            | Self::Unrunnable(line) => line,
        }
    }
}

/// What a connector's check means for the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The stash lacks its secret.
    NotConnected,
    /// Its check passed.
    Connected,
    /// Its check failed or could not run: what to do.
    Failing(String),
}

/// The verdict on `connector` whose check found `checked`; the doctor and the plugin host both
/// judge a check by it.
#[must_use]
pub fn classify(connector: &Connector, checked: &Checked) -> Verdict {
    let todo = match checked {
        Checked::Passed(_) => return Verdict::Connected,
        Checked::NotConnected(_) => return Verdict::NotConnected,
        Checked::Unavailable(_) => {
            "check again later: the service is limiting calls, failing or unreachable".to_owned()
        }
        Checked::Config(_) => "fix the stash settings in paseka.toml".to_owned(),
        Checked::Failed(_) => send_todo(connector),
        Checked::Ungranted(_) => format!(
            "consent again: tick its services on Settings -> Connectors and allow them on {}'s \
             screen",
            connector.title_en
        ),
        Checked::Unrunnable(_) => {
            "install the release with deploy/install.sh, which puts paseka-tg beside paseka"
                .to_owned()
        }
    };
    Verdict::Failing(todo)
}

/// What the owner sends to connect `connector` anew: its first secret with /secret.
#[must_use]
pub fn send_todo(connector: &Connector) -> String {
    let credential = match &connector.check {
        Check::OAuth(oauth) => oauth.credential,
        Check::Header(_) => "a key that works",
    };
    format!(
        "send the bot /secret with the name {} and {credential}",
        connector.secret()
    )
}

/// The line of `connector` named by its name: `ok` when it passed, `ok` with what it adds and how
/// the owner connects it (`offer`) when it is not connected, else a failure with the todo of
/// [`classify`].
#[must_use]
pub fn connector(connector: &Connector, checked: &Checked) -> Line {
    match classify(connector, checked) {
        Verdict::Connected => Line::ok(connector.name, checked.line()),
        Verdict::NotConnected => Line::ok(
            connector.name,
            &format!("{}; {}", checked.line(), offer(connector)),
        ),
        Verdict::Failing(todo) => Line::fail(connector.name, checked.line(), &todo),
    }
}

/// What a header connector of the registry adds, for its line while it is not connected.
struct Offer {
    /// The connector's name.
    name: &'static str,
    /// What it adds, in the owner's words.
    adds: &'static str,
    /// The step before the /secret, with its trailing " and "; empty for none.
    first: &'static str,
    /// The credential the owner sends with /secret.
    credential: &'static str,
}

/// The offer of each header connector of the registry; one missing here adds its title and takes
/// its key.
const OFFERS: [Offer; 5] = [
    Offer {
        name: "garmin",
        adds: "steps, workouts, weigh-ins and nights from Garmin Connect",
        first: "turn the plugin on with paseka plugin enable garmin and ",
        credential: "a Personal API key from Garmin Connect (Settings -> Personal API)",
    },
    Offer {
        name: "exa",
        adds: "web search and page reading for the agent (web_search, web_extract)",
        first: "",
        credential: "a key from https://exa.ai",
    },
    Offer {
        name: "groq",
        adds: "speech to text of voice messages",
        first: "",
        credential: "a Groq API key",
    },
    Offer {
        name: "github",
        adds: "GitHub for the agent, within the token's rights",
        first: "",
        credential: "a personal access token",
    },
    Offer {
        name: "cloudflare",
        adds: "Cloudflare for the agent, within the token's rights, and R2 backups",
        first: "",
        credential: "an API token",
    },
];

/// What `connector` adds and how the owner connects it, for its line while it is not connected:
/// a header connector's /secret with the credential to send, an OAuth connector's services (the
/// line of its check already says what to send or where to consent), and for an entry with a
/// guide where its steps are.
fn offer(connector: &Connector) -> String {
    let steps = if connector.guide.is_some() {
        " (the steps are on the dashboard's Settings -> Connectors)"
    } else {
        ""
    };
    match &connector.check {
        Check::OAuth(oauth) => {
            let services: Vec<&str> = oauth.services.iter().map(|s| s.title_en).collect();
            format!("adds {} for the agent{steps}", listing(&services))
        }
        Check::Header(_) => {
            let (adds, first, credential) = OFFERS
                .iter()
                .find(|o| o.name == connector.name)
                .map_or((connector.title_en, "", "its key"), |o| {
                    (o.adds, o.first, o.credential)
                });
            format!(
                "adds {adds}: {first}send the bot /secret with the name {} and {credential}{steps}",
                connector.secret()
            )
        }
    }
}

/// `items` as an English list: `a`, `a and b`, `a, b and c`.
fn listing(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The live check of `found`: `paseka-tg connector NAME` beside this executable with `config`,
/// bounded by [`CONNECTOR_TIMEOUT`].
#[must_use]
pub fn check(found: &Connector, config: Option<&Path>) -> Checked {
    connector_run("connector", found, config, None)
}

/// The exchange of an OAuth connector's consent: `paseka-tg connector-grant NAME` beside this
/// executable with `config` and `input`, the redirect URI, a line feed and the code, on its stdin,
/// bounded by [`CONNECTOR_TIMEOUT`].
#[must_use]
pub fn grant(found: &Connector, config: Option<&Path>, input: &[u8]) -> Checked {
    connector_run("connector-grant", found, config, Some(input))
}

/// What `paseka-tg <sub> NAME` found for `found` with `config` and `input` on its stdin.
fn connector_run(
    sub: &str,
    found: &Connector,
    config: Option<&Path>,
    input: Option<&[u8]>,
) -> Checked {
    let sub = [OsStr::new(sub), OsStr::new(found.name)];
    let (tg, args) = match tg(&sub, config) {
        Ok(found) => found,
        Err(reason) => return Checked::Unrunnable(reason),
    };
    let done = match command(&tg, &args, None, input, CONNECTOR_TIMEOUT) {
        Ok(done) => done,
        Err(reason) => return Checked::Unrunnable(reason),
    };
    match done.status.code().and_then(|c| u8::try_from(c).ok()) {
        Some(0) => Checked::Passed(done.stdout.trim().to_owned()),
        Some(NOT_CONNECTED_EXIT) => Checked::NotConnected(done.stdout.trim().to_owned()),
        Some(UNAVAILABLE_EXIT) => Checked::Unavailable(failure(&done)),
        Some(CONFIG_EXIT) => Checked::Config(failure(&done)),
        Some(UNGRANTED_EXIT) => Checked::Ungranted(failure(&done)),
        Some(1) => Checked::Failed(failure(&done)),
        _ => Checked::Unrunnable(failure(&done)),
    }
}

/// What a finished command left.
pub(crate) struct Done {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

/// The stdout of a command that exited 0; else its [`failure`].
pub(crate) fn success(done: Done) -> Result<String, String> {
    if done.status.success() {
        Ok(done.stdout)
    } else {
        Err(failure(&done))
    }
}

/// The last stderr line of a command, or its exit status.
fn failure(done: &Done) -> String {
    match done
        .stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
    {
        Some(line) => line.to_owned(),
        None => format!("exited with {}", done.status),
    }
}

/// Runs `program args` with `input` on its stdin, else without stdin, with `XDG_RUNTIME_DIR` set
/// to `runtime` when given, killing it at `timeout`; the failure is its reason.
pub(crate) fn command<S: AsRef<OsStr>>(
    program: &Path,
    args: &[S],
    runtime: Option<&Path>,
    input: Option<&[u8]>,
    timeout: Duration,
) -> Result<Done, String> {
    let name = program.display();
    let mut builder = Command::new(program);
    if let Some(runtime) = runtime {
        builder.env("XDG_RUNTIME_DIR", runtime);
    }
    let mut child = builder
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{name}: {}", io_text(&e)))?;
    // The input is a few KiB, within a pipe's buffer, so the write never waits on the child.
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take())
        && let Err(e) = stdin.write_all(input)
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("{name}: input: {}", io_text(&e)));
    }
    let readers = (child.stdout.take(), child.stderr.take());
    let readers = match readers {
        (Some(out), Some(err)) => drain(out).and_then(|out| Ok((out, drain(err)?))),
        _ => Err(io::Error::other("no pipe")),
    };
    let (out, err) = match readers {
        Ok(readers) => readers,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{name}: output: {}", io_text(&e)));
        }
    };
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{name}: no answer within {} s", timeout.as_secs()));
            }
            Err(e) => return Err(format!("{name}: wait: {}", io_text(&e))),
        }
    };
    let text = |reader: JoinHandle<io::Result<Vec<u8>>>| match reader.join() {
        Ok(Ok(bytes)) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Ok(Err(e)) => Err(format!("{name}: output: {}", io_text(&e))),
        Err(_) => Err(format!("{name}: output reader panicked")),
    };
    Ok(Done {
        status,
        stdout: text(out)?,
        stderr: text(err)?,
    })
}

/// A thread reading `pipe` to its end.
fn drain(mut pipe: impl Read + Send + 'static) -> io::Result<JoinHandle<io::Result<Vec<u8>>>> {
    thread::Builder::new()
        .name("pipe".to_owned())
        .spawn(move || {
            let mut bytes = Vec::new();
            pipe.read_to_end(&mut bytes).map(|_| bytes)
        })
}
