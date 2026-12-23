//! `paseka-aims`: the core's goals' run (ADR-0189 section 11). With no argument, as the hive's
//! series starts it, or with `run`, it runs once and prints its outcome on stdout, a failed one
//! also on stderr, so the card's report says why it failed; `register` makes that
//! series through the hive's CLI and `unregister` stops it; `--version` prints the build identity.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), warn(clippy::disallowed_methods))]

use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use paseka_engine::aim_run::{self, HiveCli, Run, Settings};
use paseka_engine::config::Config;
use paseka_engine::gateway::Client;
use paseka_engine::journal;
use paseka_engine::night::extract::Gateway;

const USAGE: &str = "usage: paseka-aims --version | paseka-aims [run] [--config PATH] | \
paseka-aims register [--config PATH] [--cron EXPR] | paseka-aims unregister [--config PATH]\n";
/// The gateway's connect deadline.
const CONNECT: Duration = Duration::from_secs(5);
const EXIT_FAILURE: u8 = 1;
/// A usage error or a refused config.
const EXIT_USAGE: u8 = 2;

/// What the command line asks for.
enum Command {
    Version,
    Run,
    Register(String),
    Unregister,
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let Some((command, config)) = parse(&args) else {
        let _ = std::io::stderr().write_all(USAGE.as_bytes());
        return ExitCode::from(EXIT_USAGE);
    };
    let config = config.as_deref();
    let (code, line) = match command {
        Command::Version => (
            0,
            format!("paseka-aims {}", paseka_contracts::BUILD_VERSION),
        ),
        Command::Run => run(config),
        Command::Register(cron) => register(config, &cron),
        Command::Unregister => unregister(config),
    };
    let to_stdout = if code == EXIT_USAGE {
        Ok(())
    } else {
        writeln!(std::io::stdout(), "{line}")
    };
    let to_stderr = if code == 0 {
        Ok(())
    } else {
        writeln!(std::io::stderr(), "{line}")
    };
    let written = to_stdout.and(to_stderr);
    if written.is_err() {
        return ExitCode::FAILURE;
    }
    ExitCode::from(code)
}

/// The command of `args` and its `--config`; none for a usage error.
fn parse(args: &[OsString]) -> Option<(Command, Option<PathBuf>)> {
    if let [flag] = args
        && flag == "--version"
    {
        return Some((Command::Version, None));
    }
    let (verb, mut rest) = match args.first().and_then(|a| a.to_str()) {
        Some(verb @ ("run" | "register" | "unregister")) => (verb, &args[1..]),
        _ => ("run", args),
    };
    let mut config = None;
    let mut cron = None;
    while let [flag, value, tail @ ..] = rest {
        match flag.to_str()? {
            "--config" if config.is_none() => config = Some(PathBuf::from(value)),
            "--cron" if verb == "register" && cron.is_none() => {
                cron = Some(value.to_str()?.to_owned());
            }
            _ => return None,
        }
        rest = tail;
    }
    if !rest.is_empty() {
        return None;
    }
    let command = match verb {
        "register" => Command::Register(cron.unwrap_or_else(|| aim_run::DEFAULT_CRON.to_owned())),
        "unregister" => Command::Unregister,
        _ => Command::Run,
    };
    Some((command, config))
}

/// The settings of the config at `path`, else the one the environment names.
fn settings(path: Option<&Path>) -> Result<(Config, Settings), String> {
    let config = Config::read(path, &|name| std::env::var_os(name)).map_err(|e| e.to_string())?;
    let settings =
        Settings::read(&config, &|name| std::env::var_os(name)).map_err(|e| e.to_string())?;
    Ok((config, settings))
}

/// The settings of the config at `path` with its hive's CLI.
fn with_hive(path: Option<&Path>) -> Result<(Settings, HiveCli), String> {
    let (config, settings) = settings(path)?;
    Ok((
        settings,
        HiveCli::read(&config, &|name| std::env::var_os(name))?,
    ))
}

/// One run; the exit status and the outcome's line.
fn run(path: Option<&Path>) -> (u8, String) {
    let settings = match settings(path) {
        Ok((_, settings)) => settings,
        Err(e) => return (EXIT_USAGE, format!("paseka-aims: {e}")),
    };
    let mut model = Gateway::new(
        Client::new(&settings.gateway, CONNECT, aim_run::TIMEOUT),
        settings.route.clone(),
        aim_run::MAX_TOKENS,
        aim_run::TIMEOUT,
        format!("aims-{}-{}", journal::unix_now(), std::process::id()),
    );
    let outcome = Run::new(&settings).run(&mut model);
    let code = if outcome.failed.is_some() {
        EXIT_FAILURE
    } else {
        0
    };
    (code, outcome.line())
}

/// Makes the run's series on `cron` with this binary as its script.
fn register(path: Option<&Path>, cron: &str) -> (u8, String) {
    let (settings, cli) = match with_hive(path) {
        Ok(read) => read,
        Err(e) => return (EXIT_USAGE, format!("paseka-aims register: {e}")),
    };
    let script = match std::env::current_exe() {
        Ok(script) => script,
        Err(e) => {
            return (
                EXIT_FAILURE,
                format!("paseka-aims register: this binary: {e}"),
            );
        }
    };
    match aim_run::register(&cli, &settings.dir(), &script, cron) {
        Ok(card) => (0, format!("the goals' run is the hive's series {card}")),
        Err(e) => (EXIT_FAILURE, format!("paseka-aims register: {e}")),
    }
}

/// Stops the run's series.
fn unregister(path: Option<&Path>) -> (u8, String) {
    let (settings, cli) = match with_hive(path) {
        Ok(read) => read,
        Err(e) => return (EXIT_USAGE, format!("paseka-aims unregister: {e}")),
    };
    match aim_run::unregister(&cli, &settings.dir()) {
        Ok(Some(card)) => (
            0,
            format!("stopped the goals' run, the hive's series {card}"),
        ),
        Ok(None) => (0, "the goals' run has no series".to_owned()),
        Err(e) => (EXIT_FAILURE, format!("paseka-aims unregister: {e}")),
    }
}
