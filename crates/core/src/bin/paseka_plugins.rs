//! `paseka-plugins`: the product plugins' host (ADR-0126, ADR-0129). `serve` is the daemon: the
//! MCP face on `plugins.listen`, the client socket on `plugins.socket`, the event deliveries,
//! the day's end, the one evening summary (ADR-0139) and the lone goal nudge (ADR-0143);
//! `list`, `enable NAME` and `disable NAME` are the console's operations, sent to the daemon when
//! it runs and done here under its lock when it does not; `check DIR` loads a package folder as
//! the host would, with no config, daemon or install; `install SOURCE` puts an own plugin's
//! package folder or archive into `plugins.dir` and `remove NAME` takes it away again
//! (ADR-0177 section 12); `skills-curate` runs the skills' curator by hand and prints its report
//! (ADR-0195 section 3); `exec` is the launcher of one program run.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), warn(clippy::disallowed_methods))]

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::net::TcpListener;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use paseka_contracts::config::Config;
use paseka_contracts::plugin_client::{ClientOp, ClientRequest, PluginEntry, PluginRemoval};
use paseka_core::cli::{flags, version};
use paseka_core::connectors::Launch;
use paseka_core::plugins::host::now;
use paseka_core::plugins::manifest::{self, Package};
use paseka_core::plugins::skill_curator::{self, Pass, State, Trigger};
use paseka_core::plugins::{Host, Settings, client, core_skills, install, mcp, run};

const USAGE: &str = "usage: paseka-plugins --version
       paseka-plugins serve [--config PATH]
       paseka-plugins list [--config PATH]
       paseka-plugins enable NAME [--config PATH]
       paseka-plugins disable NAME [--config PATH]
       paseka-plugins check DIR
       paseka-plugins skills-curate [--dry-run] [--config PATH]
       paseka-plugins install DIR|ARCHIVE [--config PATH]
       paseka-plugins remove NAME [--yes] [--config PATH]
       paseka-plugins exec NAME STORE PROGRAM --read PACKAGE --direct -- PROGRAM
";
/// Exit status of a usage error or an unusable config.
const USAGE_ERROR: u8 = 2;
/// The registry's lock file in `plugins.state`.
const LOCK: &str = "host.lock";
/// The longest sleep of the daemon's loop.
const MAX_SLEEP: i64 = 3_600;
/// How soon a failed sync of the hive series is tried again, seconds.
const SERIES_RETRY: i64 = 60;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    match args.next().as_deref().and_then(OsStr::to_str) {
        Some("serve") => match flags(args, ["--config"]) {
            Some([config]) => serve(config.as_deref()),
            None => usage(),
        },
        Some("list") => match flags(args, ["--config"]) {
            Some([config]) => list(config.as_deref()),
            None => usage(),
        },
        Some(command @ ("enable" | "disable")) => {
            let Some(name) = args.next().and_then(|n| n.into_string().ok()) else {
                return usage();
            };
            match flags(args, ["--config"]) {
                Some([config]) => toggle(config.as_deref(), &name, command == "enable"),
                None => usage(),
            }
        }
        Some("install") => {
            let Some(source) = args.next() else {
                return usage();
            };
            match flags(args, ["--config"]) {
                Some([config]) => install_package(config.as_deref(), Path::new(&source)),
                None => usage(),
            }
        }
        Some("remove") => {
            let Some(name) = args.next().and_then(|n| n.into_string().ok()) else {
                return usage();
            };
            let mut yes = false;
            let rest: Vec<OsString> = args
                .filter(|a| {
                    let flag = a == "--yes";
                    yes |= flag;
                    !flag
                })
                .collect();
            match flags(rest.into_iter(), ["--config"]) {
                Some([config]) => remove_package(config.as_deref(), &name, yes),
                None => usage(),
            }
        }
        Some("skills-curate") => {
            let mut dry_run = false;
            let rest: Vec<OsString> = args
                .filter(|a| {
                    let flag = a == "--dry-run";
                    dry_run |= flag;
                    !flag
                })
                .collect();
            match flags(rest.into_iter(), ["--config"]) {
                Some([config]) => skills_curate(config.as_deref(), dry_run),
                None => usage(),
            }
        }
        Some("check") => match (args.next(), args.next()) {
            (Some(dir), None) => check(Path::new(&dir)),
            _ => usage(),
        },
        Some("exec") => exec(&args.collect::<Vec<_>>()),
        Some("--version") if args.len() == 0 => version("paseka-plugins"),
        Some("--help" | "-h") => match io::stdout().lock().write_all(USAGE.as_bytes()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::from(1),
        },
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    let _ = io::stderr().write_all(USAGE.as_bytes());
    ExitCode::from(USAGE_ERROR)
}

fn say(line: &str) {
    let _ = writeln!(io::stderr(), "paseka-plugins: {line}");
}

fn refuse(line: &str) -> ExitCode {
    say(line);
    ExitCode::from(USAGE_ERROR)
}

fn fail(line: &str) -> ExitCode {
    say(line);
    ExitCode::from(1)
}

fn settings(flag: Option<&Path>) -> Result<Settings, String> {
    let config = Config::read(flag).map_err(|e| e.to_string())?;
    let launcher = std::env::current_exe().map_err(|e| format!("own executable path: {e}"))?;
    Settings::from_config(&config, &|name| std::env::var_os(name), &launcher)
}

/// The registry's lock, taken without waiting; none when another process holds it.
fn take_lock(state: &Path) -> Result<Option<File>, String> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .create(state)
        .map_err(|e| format!("{}: {e}", state.display()))?;
    let path = state.join(LOCK);
    let file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(format!("{}: {e}", path.display())),
    }
}

fn serve(flag: Option<&Path>) -> ExitCode {
    let settings = match settings(flag) {
        Ok(settings) => settings,
        Err(e) => return refuse(&e),
    };
    let lock = match take_lock(&settings.state) {
        Ok(Some(lock)) => lock,
        Ok(None) => return fail("another paseka-plugins serve holds the registry"),
        Err(e) => return fail(&e),
    };
    let token = match mcp::bearer(&settings.env_file) {
        Ok(token) => token,
        Err(e) => return fail(&e),
    };
    let tcp = match TcpListener::bind(settings.listen) {
        Ok(tcp) => tcp,
        Err(e) => return fail(&format!("bind {}: {e}", settings.listen)),
    };
    // The ready line names the bound address, so `plugins.listen` may ask for port 0.
    let mcp_addr = tcp.local_addr().unwrap_or(settings.listen);
    let socket = match client::bind(&settings.socket) {
        Ok(socket) => socket,
        Err(e) => return fail(&e),
    };
    let host = match Host::open(settings) {
        Ok(host) => Arc::new(host),
        Err(e) => return fail(&e),
    };
    // The core's skills, read-only in their own layer, before the engine may list them (ADR-0195
    // section 1); a failure is said and the host serves on.
    if let Some(dir) = &host.settings().skills_dir {
        match core_skills::sync(dir) {
            Ok(synced) if synced != core_skills::Synced::default() => say(&format!(
                "core skills: {} written, {} removed in {}",
                synced.written,
                synced.removed,
                dir.join(core_skills::LAYER).display()
            )),
            Ok(_) => {}
            Err(e) => say(&format!("core skills: {e}")),
        }
    }
    let server = Arc::new(mcp::Server::new(Arc::clone(&host), token));
    let spawned = thread::Builder::new()
        .name("mcp".into())
        .spawn(move || server.serve(&tcp))
        .and_then(|_| {
            let host = Arc::clone(&host);
            thread::Builder::new()
                .name("client".into())
                .spawn(move || client::serve(&host, &socket))
        })
        .and_then(|_| {
            // Home's "Waiting for you" answered from a kept list, asked again behind it.
            let host = Arc::clone(&host);
            thread::Builder::new()
                .name("waiting".into())
                .spawn(move || host.refresh_waiting())
        });
    if let Err(e) = spawned {
        return fail(&format!("threads: {e}"));
    }
    let names: Vec<String> = host
        .packages()
        .iter()
        .map(|p| p.name().to_owned())
        .collect();
    say(&format!(
        "ready: mcp {} socket {} plugins [{}]",
        mcp_addr,
        host.settings().socket.display(),
        names.join(", ")
    ));
    if host.settings().inbox.is_none() {
        say(
            "no inbox.root and inbox.socket: the evening summary is not sent and plugin notifications are dropped",
        );
    }
    // The goal states may be stale after a stop (a new package, a missed write): fetch them once.
    host.refresh_all_goals();
    run_loop(&host);
    drop(lock);
    ExitCode::FAILURE
}

/// Closes ended days, runs due deliveries, brings the hive series in line, sends the evening
/// summary when its time has come (ADR-0139), runs the plugins' due jobs (ADR-0151), sends the
/// core goals' morning summary, their due-day message and the lone goal nudge when they are due
/// (ADR-0143) and sleeps until the next boundary, the next due delivery, a retry, the summary's
/// time, the next job, the messages' time, the skills' curator's night (ADR-0195 section 3) or a
/// wake-up, for ever.
fn run_loop(host: &Host) {
    loop {
        let now = now();
        if let Err(e) = host.close_days(now) {
            say(&e);
        }
        host.deliver_due(now);
        // The plugins' schedules as hive series (ADR-0129 section 9); a failure is retried soon.
        let retry = match host.sync_series() {
            Ok(_) => None,
            Err(e) => {
                say(&format!("series: {e}"));
                Some(now + SERIES_RETRY)
            }
        };
        let evening = host.evening(now);
        // The source plugins' periodic jobs (ADR-0151): a sync, never a message to the owner.
        let job = host.run_jobs(now);
        // The morning summary, the due-day message, then the lone evening goal nudge (ADR-0143),
        // after the summary of the same pass: a published one counts as the day's used nudge and
        // spends the lines it carried, so a later one of the same pass does not repeat them.
        let morning = host.morning_summary(now);
        let due = host.due_message(now);
        let lone = host.lone_message(now);
        // The fold events of the plugins' notifies over their hourly limit (ADR-0177 section 14).
        let folds = host.notify_folds(now);
        // The skills' curator, once a logical day after the night gardener (ADR-0195 section 3).
        let curator = skill_curator::nightly(host, now);
        let now = paseka_core::plugins::host::now();
        let mut next = host.next_boundary(now).min(now + MAX_SLEEP);
        if let Some(retry) = retry {
            next = next.min(retry.max(now));
        }
        if let Some(due) = host.next_due() {
            next = next.min(due.max(now));
        }
        if let Some(at) = evening {
            next = next.min(at.max(now));
        }
        if let Some(at) = job {
            next = next.min(at.max(now));
        }
        if let Some(at) = morning {
            next = next.min(at.max(now));
        }
        if let Some(at) = due {
            next = next.min(at.max(now));
        }
        if let Some(at) = lone {
            next = next.min(at.max(now));
        }
        if let Some(at) = folds {
            next = next.min(at.max(now));
        }
        if let Some(at) = curator {
            next = next.min(at.max(now));
        }
        let wait = u64::try_from(next - now).unwrap_or(0);
        host.wait(Duration::from_secs(wait.max(1)));
    }
}

/// The request of the console's `op` for `plugin`.
fn console_request(op: ClientOp, plugin: Option<&str>, enabled: Option<bool>) -> ClientRequest {
    ClientRequest {
        op,
        lang: None,
        plugin: plugin.map(str::to_owned),
        enabled,
        view: None,
        tool: None,
        args: None,
        key: None,
        value: None,
        valid_from: None,
        offer_id: None,
        used: None,
        connector: None,
        kind: None,
        command: None,
        dashboard: None,
        session: None,
        state: None,
        code: None,
        confirm: None,
        from: None,
        to: None,
        aim: None,
        cause: None,
        goal: None,
        edit: None,
        entry: None,
        people: None,
    }
}

/// Runs `request` through the daemon when it listens, else here under the registry's lock.
fn console(settings: Settings, request: &ClientRequest) -> Result<serde_json::Value, String> {
    let answer = match client::send(&settings.socket, request) {
        Ok(answer) => answer,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            let Some(_lock) = take_lock(&settings.state)? else {
                return Err(format!(
                    "the host holds the registry but its socket {} does not answer",
                    settings.socket.display()
                ));
            };
            let host = Host::open(settings)?;
            client::handle(&host, request)
        }
        Err(e) => return Err(format!("{}: {e}", settings.socket.display())),
    };
    match (answer.ok, answer.result, answer.refusal) {
        (true, Some(result), _) => Ok(result),
        (true, None, _) => Ok(serde_json::Value::Null),
        (false, _, Some(refusal)) => Err(format!("{}: {}", refusal.code.as_str(), refusal.message)),
        (false, _, None) => Err("refused without a reason".to_owned()),
    }
}

fn entry_line(entry: &PluginEntry) -> String {
    if let Some(line) = &entry.refused {
        return format!("{} off refused: {line}", entry.name);
    }
    format!(
        "{} {} {} {}",
        entry.name,
        entry.version,
        if entry.enabled { "on" } else { "off" },
        entry.title
    )
}

fn list(flag: Option<&Path>) -> ExitCode {
    let settings = match settings(flag) {
        Ok(settings) => settings,
        Err(e) => return refuse(&e),
    };
    let request = console_request(ClientOp::Plugins, None, None);
    let entries: Vec<PluginEntry> = match console(settings, &request)
        .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
    {
        Ok(entries) => entries,
        Err(e) => return fail(&e),
    };
    let mut text = String::new();
    for entry in &entries {
        let _ = writeln!(text, "{}", entry_line(entry));
    }
    if entries.is_empty() {
        text.push_str("no plugins installed\n");
    }
    match io::stdout().lock().write_all(text.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(1),
    }
}

fn toggle(flag: Option<&Path>, name: &str, on: bool) -> ExitCode {
    let settings = match settings(flag) {
        Ok(settings) => settings,
        Err(e) => return refuse(&e),
    };
    let request = console_request(ClientOp::Toggle, Some(name), Some(on));
    let entry: PluginEntry = match console(settings, &request)
        .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
    {
        Ok(entry) => entry,
        Err(e) => return fail(&e),
    };
    let line = format!("{}\n", entry_line(&entry));
    match io::stdout().lock().write_all(line.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(1),
    }
}

/// Writes `text` to stdout: 0, else 1.
fn print(text: &str) -> ExitCode {
    match io::stdout().lock().write_all(text.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(1),
    }
}

/// Installs the own plugin of `source` (ADR-0177 section 12) and prints what it did, the rights
/// the package asks for and how to turn it on; a plugin that was on stays on, and when its
/// package changed it is turned on again, which runs its migrations.
fn install_package(flag: Option<&Path>, source: &Path) -> ExitCode {
    let settings = match settings(flag) {
        Ok(settings) => settings,
        Err(e) => return refuse(&e),
    };
    let installed = match install::install(&settings, source) {
        Ok(installed) => installed,
        Err(e) => return fail(&e),
    };
    let package = &installed.package;
    let name = package.name();
    let mut text = format!(
        "{} {} {} sha256 {} in {}\n",
        if !installed.changed {
            "unchanged"
        } else if installed.replaced {
            "updated"
        } else {
            "installed"
        },
        name,
        package.manifest.version,
        installed.sha256,
        package.dir.display()
    );
    text.push_str("it asks for:\n");
    for line in install::rights_lines(&package.manifest) {
        let _ = writeln!(text, "  {line}");
    }
    let request = console_request(ClientOp::Plugins, None, None);
    let on = console(settings.clone(), &request)
        .and_then(|v| serde_json::from_value::<Vec<PluginEntry>>(v).map_err(|e| e.to_string()))
        .map(|entries| entries.iter().any(|e| e.name == name && e.enabled));
    match on {
        Ok(true) if installed.changed => {
            let request = console_request(ClientOp::Toggle, Some(name), Some(true));
            match console(settings, &request) {
                Ok(_) => text.push_str("it is on and runs this package now\n"),
                Err(e) => {
                    let _ = writeln!(
                        text,
                        "it was on, and turning it on again failed: {e}; fix the package and \
                         install it again"
                    );
                }
            }
        }
        Ok(true) => text.push_str("it is on\n"),
        Ok(false) | Err(_) => {
            let _ = writeln!(
                text,
                "it is off; turn it on with: paseka plugin enable {name}"
            );
        }
    }
    print(&text)
}

/// The line of a removal's answer.
fn removal_line(removal: &PluginRemoval) -> String {
    let types: Vec<String> = removal
        .types
        .iter()
        .map(|t| format!("{} {}", t.records, t.r#type))
        .collect();
    format!(
        "{} {}: records [{}], store {}, registry rows {}",
        removal.plugin,
        removal.version,
        types.join(", "),
        if removal.store { "yes" } else { "no" },
        removal.registry.plugin
            + removal.registry.setting
            + removal.registry.prompt_override
            + removal.registry.goal_state
            + removal.registry.core_state
            + removal.registry.delivery
    )
}

/// Removes the own plugin `name` through the host's `plugin_remove` (ADR-0167 section 9): without
/// `yes` it prints what would go and removes nothing; with it, it removes the package, its program,
/// its store and its rows, and forgets the plugin.
fn remove_package(flag: Option<&Path>, name: &str, yes: bool) -> ExitCode {
    let settings = match settings(flag) {
        Ok(settings) => settings,
        Err(e) => return refuse(&e),
    };
    match install::recorded(&settings, name) {
        Ok(Some(_)) => {}
        Ok(None) => {
            return fail(&format!(
                "{name} is not an own plugin installed with paseka plugin install; a plugin of \
                 paseka is turned off with paseka plugin disable {name}"
            ));
        }
        Err(e) => return fail(&e),
    }
    let mut request = console_request(ClientOp::PluginRemove, Some(name), None);
    let asked: PluginRemoval = match console(settings.clone(), &request)
        .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
    {
        Ok(asked) => asked,
        Err(e) => return fail(&e),
    };
    if !yes {
        return print(&format!(
            "would remove {}\nnothing removed; run paseka plugin remove {name} --yes to remove it\n",
            removal_line(&asked)
        ));
    }
    request.confirm = asked.confirm;
    let removed: PluginRemoval = match console(settings.clone(), &request)
        .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
    {
        Ok(removed) => removed,
        Err(e) => return fail(&e),
    };
    if let Err(e) = install::forget(&settings, name) {
        return fail(&e);
    }
    print(&format!("removed {}\n", removal_line(&removed)))
}

/// Runs one pass of the skills' curator over `engine.skills_dir` and prints its report; with
/// `dry_run` it moves and writes nothing (ADR-0195 section 3). A pass by hand runs whatever the
/// day and leaves the nightly pass's day as it is.
fn skills_curate(flag: Option<&Path>, dry_run: bool) -> ExitCode {
    let settings = match settings(flag) {
        Ok(settings) => settings,
        Err(e) => return refuse(&e),
    };
    let Some(skills_dir) = settings.skills_dir.clone() else {
        return fail("engine.skills_dir is not set: there are no skills to curate");
    };
    let now = now();
    let mut state = State::read(&settings.state);
    let since = state.since.unwrap_or(now);
    let (packages, _) = manifest::discover(&settings.dir);
    let tools = skill_curator::known_tools(&packages);
    let pass = Pass {
        skills_dir: &skills_dir,
        state_dir: &settings.state,
        tools: &tools,
        now,
        since,
        dry_run,
        trigger: Trigger::Manual,
    };
    let report = match skill_curator::curate(&pass) {
        Ok(report) => report,
        Err(e) => return fail(&e),
    };
    if !dry_run && state.since.is_none() {
        state.since = Some(now);
        if let Err(e) = state.write(&settings.state) {
            say(&e);
        }
    }
    print(&report.text())
}

/// Loads the package folder `dir` as the host does, its name checked only by the grammar:
/// `ok <name> <version>` and 0, else the one line of the problem and 1, both on stdout.
fn check(dir: &Path) -> ExitCode {
    let (line, code) = match Package::check(dir) {
        Ok(package) => (
            format!("ok {} {}\n", package.name(), package.manifest.version),
            ExitCode::SUCCESS,
        ),
        Err(problem) => (format!("{problem}\n"), ExitCode::from(1)),
    };
    match io::stdout().lock().write_all(line.as_bytes()) {
        Ok(()) => code,
        Err(_) => ExitCode::from(1),
    }
}

fn exec(args: &[OsString]) -> ExitCode {
    let Some(launch) = Launch::parse(args) else {
        return usage();
    };
    let reason = run::exec(&launch);
    let shown = PathBuf::from(&launch.program);
    fail(&format!("exec {}: {reason}", shown.display()))
}
