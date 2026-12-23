// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! `paseka-engine`: the ecosystem's own agent loop.
//!
//! `run` runs one turn of a journaled session on the qb gateway and prints the answer, and
//! SIGINT, SIGTERM or SIGHUP interrupts that turn; `serve` runs such turns for the C6 callers
//! of its socket, and SIGTERM or SIGINT drains it and exits 0 (ADR-0170); `night` runs the
//! night gardener once (ADR-0078) and `merge-pass` its stage e alone with a report of every pair
//! (ADR-0178); `turn` is the client of the hive's executor `engine` for a
//! detached turn (ADR-0140); `--version` prints the version; anything else is a usage error.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), warn(clippy::disallowed_methods))]

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use paseka_civil::{self as civil, ZONEINFO_DIRS, Zone};
use paseka_contracts::generated::c4g::{CacheMode, Message, Role, RoutesAnswer};
use paseka_engine::agent::{
    Agent, DEFAULT_CONCURRENT_TOOL_TIMEOUT, DEFAULT_MAX_STEPS, Ended, Outcome, Template,
    ThreadSleeper, text, text_message,
};
use paseka_engine::compress::{self, Compaction, Compression, Compressor, Superseded, Window};
use paseka_engine::config::{self, Config};
use paseka_engine::gateway::{self, Client};
use paseka_engine::jobs::{DEFAULT_OWNER_CALL_BUDGET, Jobs, OwnerBudget};
use paseka_engine::journal::{self, Home, Journal, Writer, unix_now};
use paseka_engine::mcp::{self, Server};
use paseka_engine::owner_turn::{self, TurnRun};
use paseka_engine::policy::{
    Chain, Classifier, DEFAULT_TIMEOUT, GuardrailConfig, Hardline, INSTRUCTION_FIELDS, NOTE_FIELDS,
    NoAskGuard, Origin, OwnerUrgent, Policy, Sender, StateDbGuard, TextTemplate, ToolGuardrails,
    TurnReminder,
};
use paseka_engine::prompt::core::Core;
use paseka_engine::prompt::garden::{self as garden_prompt, CoreProfile, DEFAULT_CORE_CHAR_LIMIT};
use paseka_engine::prompt::plugins as plugins_prompt;
use paseka_engine::prompt::store::{self as prompt_store, Seed};
use paseka_engine::prompt::{self, Brain, Host};
use paseka_engine::serve::{
    self, Detach, Drain, Ending, IdleCompaction, Input, Progress, PromptAnswer, PromptCall,
    READ_TIMEOUT, Runner, Stopper, TurnCard,
};
use paseka_engine::tools::plugins::{self, PluginHost};
use paseka_engine::tools::redact::Redactor;
use paseka_engine::tools::{Interrupt, Reactions, Registry, ServiceUnit};
use paseka_engine::trace::{self, Trace};
use paseka_engine::wire::c6::{ProviderSignals, TurnOutcome};
use paseka_engine::wire::c8::Session;
use paseka_engine::{
    day_summary, events, executor, garden, goals, hive, night, provider_signals, window,
};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

const USAGE: &str = "usage: paseka-engine --version | paseka-engine run --session S --route ALIAS --prompt TEXT [--new] [--channel NAME] [--event] [--config PATH] | paseka-engine serve [--config PATH] | paseka-engine night [--config PATH] [--dry-run] [--stage a|b|c|d|e|f[,...]] [--limit-sessions N] | paseka-engine merge-pass [--config PATH] --out PATH [--apply] | paseka-engine report export [--config PATH] [--out PATH] | paseka-engine turn [--config PATH] get|status|cancel|rerun|steer|answer JOB [--json]\n";

/// The zone file of the host's local time.
const LOCALTIME: &str = "/etc/localtime";
/// Upper bound of output tokens per model step of a route that sets none, and of side turns.
const MAX_TOKENS: u64 = 16_384;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// A model may think for minutes before its first event.
const IDLE_TIMEOUT: Duration = Duration::from_secs(600);

/// How long a turn waits for the journal lock another connection holds to read the default route.
const JOURNAL_WAIT: Duration = Duration::from_secs(10);
const EXIT_FAILURE: u8 = 1;
const EXIT_USAGE: u8 = 2;
/// `serve` refused its config: the status of a usage error, which the unit's
/// `RestartPreventExitStatus=2` does not restart (ADR-0042 section 7), since no restart fixes it.
const EXIT_CONFIG: u8 = 2;
const EXIT_QUOTA: u8 = 3;
/// An interrupted turn: 128 plus the number of SIGINT, as a shell reports a command SIGINT
/// ended.
const EXIT_INTERRUPTED: u8 = 130;

/// One turn to run.
struct Run {
    session: String,
    route: Route,
    prompt: String,
    new: bool,
    /// The channel the input came on.
    channel: Option<String>,
    /// The context the caller sent with the prompt for this turn only.
    context: Option<String>,
    /// Paths of the images the caller attached to the prompt for this turn only.
    images: Vec<String>,
    sender: Sender,
    /// The channel's id of the owner message the prompt answers (C6 `message_id`).
    message_id: Option<u64>,
    /// Where `react_to_message` records the turn's reactions; none outside `serve`, which has
    /// no channel to hand them to.
    reactions: Option<Reactions>,
    /// Unix milliseconds when the channel got the owner's message (C6 `received_at`).
    received_at: Option<u64>,
    /// Speech to text of its voice note, in milliseconds (C6 `stt_ms`).
    stt_ms: Option<u64>,
    /// The journal session a run again of a detached turn writes; none writes the current
    /// session of `session`.
    background: Option<u64>,
}

/// The route alias a turn runs on.
enum Route {
    /// This alias, whatever the session stores (`run --route`).
    Given(String),
    /// The alias the session stores, else the default route the journal stores (a global C6
    /// `set_route`), else this configured default (`serve`).
    Stored(String),
}

/// How a turn ended: its C6 outcome, and its answer or an exit code and one stderr line.
type Finish = (TurnOutcome, Result<String, (u8, String)>);

/// The gateway's routes as its last answer that could be read listed them; `None` before one.
type Pins = Mutex<Option<RoutesAnswer>>;

/// A turn [`journaled`] ran and appended to the journal.
struct Ran {
    /// How its loop ended.
    outcome: Outcome,
    /// The journal session it ran in, when the turn stayed attached and its last step's prompt
    /// reached the compaction threshold.
    full: Option<u64>,
    /// What the model provider did instead of a normal answer.
    signals: Option<ProviderSignals>,
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--version" {
        return match writeln!(
            std::io::stdout().lock(),
            "paseka-engine {}",
            paseka_contracts::BUILD_VERSION
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::from(EXIT_FAILURE),
        };
    }
    // `get` of the hive's executor reads status 2 as a turn still running.
    let usage = if args.first().is_some_and(|a| a == "turn") {
        EXIT_FAILURE
    } else {
        EXIT_USAGE
    };
    let (run, config) = match parse(args) {
        Some(Command::Run(run, config)) => (run, config),
        Some(Command::Serve(config)) => {
            let (code, line) = serve(config.as_deref());
            let _ = writeln!(std::io::stderr().lock(), "{}", line.replace('\n', " "));
            return ExitCode::from(code);
        }
        Some(Command::Night(options, config)) => {
            let (code, line) = night(&options, config.as_deref());
            let _ = writeln!(std::io::stderr().lock(), "{}", line.replace('\n', " "));
            return ExitCode::from(code);
        }
        Some(Command::MergePass(pass, config)) => {
            let (code, failure) = merge_pass(&pass, config.as_deref());
            if let Some(line) = failure {
                let _ = writeln!(std::io::stderr().lock(), "{}", line.replace('\n', " "));
            }
            return ExitCode::from(code);
        }
        Some(Command::Turn { config, verb, job }) => {
            let answer = match Config::read(config.as_deref(), &env)
                .and_then(|config| config.path(config::C6_SOCKET, env(config::C6_SOCKET.env)))
            {
                Ok(socket) => executor::run(&socket, &verb, &job, &mut io::stdin().lock()),
                Err(e) => executor::Answer {
                    code: executor::FAILED,
                    stdout: None,
                    stderr: Some(format!("paseka-engine turn: {e}")),
                },
            };
            if let Some(text) = answer.stdout.filter(|t| !t.is_empty()) {
                let _ = writeln!(std::io::stdout().lock(), "{text}");
            }
            if let Some(line) = answer.stderr {
                let _ = writeln!(std::io::stderr().lock(), "{}", line.replace('\n', " "));
            }
            return ExitCode::from(answer.code);
        }
        Some(Command::Report { config, out }) => {
            return match report(config.as_deref(), out) {
                Ok(line) => match writeln!(std::io::stdout().lock(), "{line}") {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(_) => ExitCode::from(EXIT_FAILURE),
                },
                Err(line) => {
                    let _ = writeln!(std::io::stderr().lock(), "{}", line.replace('\n', " "));
                    ExitCode::from(EXIT_FAILURE)
                }
            };
        }
        None => {
            let _ = std::io::stderr().write_all(USAGE.as_bytes());
            return ExitCode::from(usage);
        }
    };
    let interrupt = Interrupt::new();
    for warning in config::removed_variables(&env) {
        let _ = writeln!(std::io::stderr().lock(), "paseka-engine: {warning}");
    }
    let result = match Config::read(config.as_deref(), &env).and_then(|config| {
        let cache = prompt_cache(&config)?;
        Ok((config, cache))
    }) {
        Ok((config, cache)) => match interrupt_on_signals(&interrupt) {
            Ok(()) => turn(&config, cache, &run, &interrupt, &Mutex::new(None)).1,
            Err(e) => Err((EXIT_FAILURE, format!("paseka-engine: signal handler: {e}"))),
        },
        Err(e) => Err((EXIT_FAILURE, format!("paseka-engine: {e}"))),
    };
    match result {
        Ok(answer) => match writeln!(std::io::stdout().lock(), "{answer}") {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::from(EXIT_FAILURE),
        },
        Err((code, line)) => {
            let _ = writeln!(std::io::stderr().lock(), "{}", line.replace('\n', " "));
            ExitCode::from(code)
        }
    }
}

/// Makes the first SIGINT, SIGTERM or SIGHUP fire `interrupt` (`_signal_handler_q`): the
/// signal handler writes to a socket pair whose reader thread sleeps in `read` until then.
/// Later signals change nothing.
fn interrupt_on_signals(interrupt: &Interrupt) -> io::Result<()> {
    let (mut reader, writer) = UnixStream::pair()?;
    for signal in [SIGTERM, SIGHUP] {
        signal_hook::low_level::pipe::register(signal, writer.try_clone()?)?;
    }
    signal_hook::low_level::pipe::register(SIGINT, writer)?;
    let interrupt = interrupt.clone();
    std::thread::Builder::new()
        .name("signals".into())
        .spawn(move || {
            let mut byte = [0; 1];
            loop {
                match reader.read(&mut byte) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Ok(0) | Err(_) => return,
                    Ok(_) => {
                        interrupt.interrupt();
                        return;
                    }
                }
            }
        })?;
    Ok(())
}

/// A command with the config path it names.
enum Command {
    Run(Run, Option<PathBuf>),
    Serve(Option<PathBuf>),
    Night(night::Options, Option<PathBuf>),
    MergePass(night::Pass, Option<PathBuf>),
    Report {
        config: Option<PathBuf>,
        out: Option<PathBuf>,
    },
    Turn {
        config: Option<PathBuf>,
        verb: String,
        job: String,
    },
}

/// `serve [--config PATH]`, or `run` with each flag at most once and the required ones
/// present; `None` is a usage error.
fn parse(args: Vec<OsString>) -> Option<Command> {
    match args.as_slice() {
        [serve] if serve == "serve" => return Some(Command::Serve(None)),
        [serve, flag, path] if serve == "serve" && flag == "--config" => {
            return Some(Command::Serve(Some(PathBuf::from(path))));
        }
        _ => {}
    }
    if args.first().is_some_and(|a| a == "night") {
        return parse_night(&args[1..]);
    }
    if args.first().is_some_and(|a| a == "merge-pass") {
        return parse_merge_pass(&args[1..]);
    }
    if args.first().is_some_and(|a| a == "report") {
        return parse_report(&args[1..]);
    }
    if args.first().is_some_and(|a| a == "turn") {
        return parse_turn(&args[1..]);
    }
    let mut args = args.into_iter();
    if args.next()? != "run" {
        return None;
    }
    let (mut session, mut route, mut prompt, mut config) = (None, None, None, None);
    let (mut channel, mut new, mut event) = (None, false, false);
    while let Some(flag) = args.next() {
        let slot = match flag.to_str()? {
            "--new" if !new => {
                new = true;
                continue;
            }
            "--event" if !event => {
                event = true;
                continue;
            }
            "--session" => &mut session,
            "--route" => &mut route,
            "--prompt" => &mut prompt,
            "--channel" => &mut channel,
            "--config" => &mut config,
            _ => return None,
        };
        if slot.is_some() {
            return None;
        }
        *slot = Some(args.next()?);
    }
    let run = Run {
        session: session?.into_string().ok()?,
        route: Route::Given(route?.into_string().ok()?),
        prompt: prompt?.into_string().ok()?,
        new,
        channel: channel.map(OsString::into_string).transpose().ok()?,
        context: None,
        images: Vec::new(),
        sender: if event { Sender::Event } else { Sender::Owner },
        message_id: None,
        reactions: None,
        received_at: None,
        stt_ms: None,
        background: None,
    };
    Some(Command::Run(run, config.map(PathBuf::from)))
}

/// `turn [--config PATH] VERB JOB [--json]`; `None` is a usage error. Any verb parses: the
/// client refuses an unknown one with its own status.
fn parse_turn(args: &[OsString]) -> Option<Command> {
    let (config, rest) = match args {
        [flag, path, rest @ ..] if flag == "--config" => (Some(PathBuf::from(path)), rest),
        rest => (None, rest),
    };
    let (verb, job) = match rest {
        [verb, job] => (verb, job),
        [verb, job, json] if json == "--json" => (verb, job),
        _ => return None,
    };
    Some(Command::Turn {
        config,
        verb: verb.to_str()?.to_owned(),
        job: job.to_str()?.to_owned(),
    })
}

/// `night [--config PATH] [--dry-run] [--stage a|b|c|d|e|f[,...]] [--limit-sessions N]`, each flag at
/// most once; `None` is a usage error.
fn parse_night(args: &[OsString]) -> Option<Command> {
    let (mut config, mut dry_run, mut stages, mut limit) = (None, false, None, None);
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        match flag.to_str()? {
            "--dry-run" if !dry_run => dry_run = true,
            "--config" if config.is_none() => config = Some(PathBuf::from(args.next()?)),
            "--stage" if stages.is_none() => {
                let mut list = Vec::new();
                for letter in args.next()?.to_str()?.split(',') {
                    let stage = night::Stage::parse(letter.trim())?;
                    if !list.contains(&stage) {
                        list.push(stage);
                    }
                }
                stages = Some(list);
            }
            "--limit-sessions" if limit.is_none() => {
                limit = Some(args.next()?.to_str()?.parse::<u64>().ok()?);
            }
            _ => return None,
        }
    }
    let stages = stages.unwrap_or_else(|| {
        vec![
            night::Stage::Forget,
            night::Stage::Seedbed,
            night::Stage::History,
            night::Stage::Judge,
            night::Stage::Merge,
            night::Stage::DaySummary,
        ]
    });
    Some(Command::Night(
        night::Options {
            dry_run,
            stages,
            limit_sessions: limit,
        },
        config,
    ))
}

/// `merge-pass [--config PATH] --out PATH [--apply]`, each flag at most once; `None` is a usage
/// error.
fn parse_merge_pass(args: &[OsString]) -> Option<Command> {
    let (mut config, mut out, mut apply) = (None, None, false);
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        match flag.to_str()? {
            "--apply" if !apply => apply = true,
            "--config" if config.is_none() => config = Some(PathBuf::from(args.next()?)),
            "--out" if out.is_none() => out = Some(PathBuf::from(args.next()?)),
            _ => return None,
        }
    }
    Some(Command::MergePass(night::Pass { out: out?, apply }, config))
}

/// `report export [--config PATH] [--out PATH]`, each flag at most once; `None` is a usage error.
fn parse_report(args: &[OsString]) -> Option<Command> {
    let (export, flags) = args.split_first()?;
    if export != "export" {
        return None;
    }
    let (mut config, mut out) = (None, None);
    let mut flags = flags.iter();
    while let Some(flag) = flags.next() {
        let slot = match flag.to_str()? {
            "--config" => &mut config,
            "--out" => &mut out,
            _ => return None,
        };
        if slot.is_some() {
            return None;
        }
        *slot = Some(PathBuf::from(flags.next()?));
    }
    Some(Command::Report { config, out })
}

/// Exports the event journal `engine.events_file` names to `out`, by default
/// `paseka-report-<unix seconds>.ndjson` in the working directory (ADR-0116); the line naming
/// the file written, or the one line of the failure.
fn report(config: Option<&Path>, out: Option<PathBuf>) -> Result<String, String> {
    let failed = |e: &dyn std::fmt::Display| format!("paseka-engine report export: {e}");
    let setting = config::EVENTS_FILE;
    let events = Config::read(config, &env)
        .and_then(|config| config.path(setting, env(setting.env)))
        .map_err(|e| failed(&e))?;
    let out = match out {
        Some(out) => out,
        None => std::path::absolute(format!("paseka-report-{}.ndjson", unix_now()))
            .map_err(|e| failed(&e))?,
    };
    match events::export(&events, &out) {
        Ok(done) => Ok(format!(
            "paseka-engine report export: {} lines to {} ({} dropped)",
            done.kept,
            out.display(),
            done.dropped
        )),
        Err(e @ events::ExportError::NoJournal(_)) => {
            Err(failed(&format_args!("{e} ({})", setting.key)))
        }
        Err(e) => Err(failed(&e)),
    }
}

/// Runs the night gardener once; the exit status and its summary line: 0 when it ran to its end
/// or to a limit, [`EXIT_CONFIG`] when the config is refused, else [`EXIT_FAILURE`]. Stage f asks
/// `serve` for the previous day's summary first and never changes the status (ADR-0188).
fn night(options: &night::Options, path: Option<&Path>) -> (u8, String) {
    let refused = |e: &dyn std::fmt::Display| (EXIT_CONFIG, format!("paseka-engine night: {e}"));
    let (config, settings) = match Config::read(path, &env).and_then(|config| {
        let settings = night::Settings::read(&config, &env)?;
        Ok((config, settings))
    }) {
        Ok(read) => read,
        Err(e) => return refused(&e),
    };
    let summary = (!options.dry_run && options.stages.contains(&night::Stage::DaySummary))
        .then(|| previous_day_summary(&config));
    let gardening = options
        .stages
        .iter()
        .any(|s| !matches!(s, night::Stage::DaySummary));
    if !gardening {
        return (0, summary.unwrap_or_default());
    }
    let needs_model = !options.dry_run
        && options
            .stages
            .iter()
            .any(|s| !matches!(s, night::Stage::Forget | night::Stage::DaySummary));
    let mut model = match (needs_model, &settings.gateway) {
        (false, _) => None,
        (true, Some(socket)) => Some(night_model(&settings, socket)),
        (true, None) => return refused(&config::Error::Missing(config::QB_SOCKET)),
    };
    let clock = std::time::Instant::now();
    let mut out = std::io::stdout().lock();
    let (stop, totals, report) = night::run(
        &settings,
        options,
        model.as_mut().map(|m| m as &mut dyn night::extract::Model),
        &mut out,
    );
    drop(out);
    let mut line = totals.line(&stop, clock.elapsed().as_secs_f64());
    if let Some(report) = report {
        line.push_str("; report ");
        line.push_str(&report.display().to_string());
    }
    if let Some(summary) = summary {
        line.push_str("; ");
        line.push_str(&summary);
    }
    let code = match stop {
        night::Stop::Failed(_) => EXIT_FAILURE,
        _ => 0,
    };
    (code, line)
}

/// Stage f of the night (ADR-0188 section 6): asks `serve` at `engine.c6_socket` for the summary
/// of the previous logical day with `generate` true; the part of the night's line saying what it
/// answered.
fn previous_day_summary(config: &Config) -> String {
    let socket = match config.path(config::C6_SOCKET, env(config::C6_SOCKET.env)) {
        Ok(socket) => socket,
        Err(e) => return format!("day summary skipped: {e}"),
    };
    let day = match summary_clock(config) {
        Ok((zone, day_start)) => day_summary::previous_day(&zone, day_start, journal::unix_now()),
        Err(e) => return format!("day summary skipped: {e}"),
    };
    match day_summary::ask_engine(&socket, &day) {
        Ok(answer) => match answer.reason {
            Some(reason) => format!("day summary {day}: {} ({reason})", answer.state.as_str()),
            None => format!("day summary {day}: {}", answer.state.as_str()),
        },
        Err(e) => format!("day summary {day}: {e}"),
    }
}

/// The owner's zone (`engine.timezone`, else the host's) and day start in seconds
/// (`engine.day_start`) of the day summaries.
fn summary_clock(config: &Config) -> Result<(Zone, i64), Box<dyn std::error::Error>> {
    let timezone = config.text(config::TIMEZONE, env(config::TIMEZONE.env))?;
    let day_start = config
        .text(day_summary::DAY_START, env(day_summary::DAY_START.env))?
        .as_deref()
        .map_or(0, day_summary::day_start_seconds);
    Ok((zone(timezone.as_deref())?, day_start))
}

/// The night's judge and extraction model on the gateway at `socket`.
fn night_model(settings: &night::Settings, socket: &Path) -> night::extract::Gateway {
    night::extract::Gateway::new(
        Client::new(socket, CONNECT_TIMEOUT, IDLE_TIMEOUT),
        settings.route.clone(),
        settings.max_tokens,
        settings.timeout,
        format!("{}-{}", journal::unix_now(), std::process::id()),
    )
}

/// Runs stage e once as a merge pass under the night's settings, its summary line on stdout;
/// the exit status and the stderr line of a failure: 0 when it ran to its end or to its spend
/// limit, [`EXIT_CONFIG`] when the config is refused, [`EXIT_USAGE`] when the report cannot be
/// created, else [`EXIT_FAILURE`].
fn merge_pass(pass: &night::Pass, path: Option<&Path>) -> (u8, Option<String>) {
    let failed =
        |code, e: &dyn std::fmt::Display| (code, Some(format!("paseka-engine merge-pass: {e}")));
    let settings =
        match Config::read(path, &env).and_then(|config| night::Settings::read(&config, &env)) {
            Ok(settings) => settings,
            Err(e) => return failed(EXIT_CONFIG, &e),
        };
    let Some(socket) = &settings.gateway else {
        return failed(EXIT_CONFIG, &config::Error::Missing(config::QB_SOCKET));
    };
    let mut model = night_model(&settings, socket);
    let mut out = std::io::stdout().lock();
    match night::merge_pass(&settings, pass, Some(&mut model), &mut out) {
        Ok((night::Stop::Failed(_), _)) => (EXIT_FAILURE, None),
        Ok(_) => (0, None),
        Err(e) => failed(EXIT_USAGE, &e),
    }
}

/// Serves C6 on the configured socket until `accept` fails or a signal drains it
/// ([`stop_on_signals`], which exits); the exit status and the line saying why it stopped:
/// [`EXIT_CONFIG`] when the config is refused, else [`EXIT_FAILURE`].
#[allow(
    clippy::too_many_lines,
    reason = "the server's settings, journal, jobs and socket in start order"
)]
fn serve(path: Option<&Path>) -> (u8, String) {
    let fail = |e: &dyn std::fmt::Display| (EXIT_FAILURE, format!("paseka-engine: {e}"));
    let refused = |e: &dyn std::fmt::Display| (EXIT_CONFIG, format!("paseka-engine: {e}"));
    let invalid = |setting: config::Setting, rule| config::Error::Item {
        key: setting.key.to_owned(),
        env: setting.env.to_owned(),
        fault: config::Fault::Invalid(rule),
    };
    let required = |config: &Config, setting: config::Setting| {
        config
            .text(setting, env(setting.env))?
            .ok_or(config::Error::Missing(setting))
    };
    let config = match Config::read(path, &env) {
        Ok(config) => config,
        Err(e) => return refused(&e),
    };
    for warning in config::removed_variables(&env) {
        eprintln!("paseka-engine: {warning}");
    }
    let settings = (|| {
        let socket = config.path(config::C6_SOCKET, env(config::C6_SOCKET.env))?;
        let owner = required(&config, config::OWNER_SESSION)?;
        if journal::check_key(&owner).is_err() {
            return Err(invalid(config::OWNER_SESSION, "must have 1 to 128 chars"));
        }
        let route = required(&config, config::DEFAULT_ROUTE)?;
        if !serve::is_route_alias(&route) {
            return Err(invalid(config::DEFAULT_ROUTE, "must be a qb route alias"));
        }
        let compression = config
            .text(
                config::COMPRESSION_ROUTE,
                env(config::COMPRESSION_ROUTE.env),
            )?
            .unwrap_or_else(|| compress::DEFAULT_ROUTE.to_owned());
        let night = config
            .text(night::ROUTE, env(night::ROUTE.env))?
            .unwrap_or_else(|| night::DEFAULT_ROUTE.to_owned());
        let db = config.path(config::JOURNAL, env(config::JOURNAL.env))?;
        // Each turn reads the core again; a fault found here refuses the start, not every turn.
        Core::from_settings(&config, &env)?;
        let budget = config.timeout(
            config::OWNER_CALL_BUDGET,
            env(config::OWNER_CALL_BUDGET.env),
            DEFAULT_OWNER_CALL_BUDGET,
        )?;
        let detaching = serve::detaching(&config, env(config::DETACH_AFTER.env))?;
        let language = config.language()?;
        let inbox = match config.path(config::INBOX_SOCKET, env(config::INBOX_SOCKET.env)) {
            Ok(inbox) => Some(inbox),
            Err(config::Error::Missing(_)) => None,
            Err(e) => return Err(e),
        };
        Ok((
            socket,
            owner,
            (route, compression, night),
            db,
            (prompt_cache(&config)?, budget, inbox),
            (detaching, language),
        ))
    })();
    let (
        socket,
        owner,
        (route, compression, night),
        db,
        (cache, budget, inbox),
        (detaching, language),
    ) = match settings {
        Ok(settings) => settings,
        Err(e) => return refused(&e),
    };
    // The process's one writer: created and switched to WAL once, here (ADR-0108).
    let journal = match Writer::open(&db).and_then(|writer| {
        let reader = Journal::open_read_only(&db)?;
        Ok((writer, reader))
    }) {
        Ok(journal) => journal,
        Err(e) => return fail(&e),
    };
    let lost = match serve::lose_detached(&journal.0, language) {
        Ok(lost) => lost,
        Err(e) => return fail(&e),
    };
    let jobs = match inbox.map(|inbox| Jobs::start(&db, inbox)).transpose() {
        Ok(jobs) => jobs,
        Err(e) => return fail(&e),
    };
    let uid = rustix::process::geteuid().as_raw();
    let listener = match serve::bind(&socket, uid) {
        Ok(listener) => listener,
        Err(e) => return fail(&format!("{}: {e}", socket.display())),
    };
    let pins = windows(&config, &[&route, &compression, &night]);
    let summaries = day_summaries(&config);
    let turns: Arc<dyn Runner> = Arc::new(Turns {
        config,
        route: route.clone(),
        cache,
        budget,
        jobs: jobs.clone(),
        pins,
        summaries,
    });
    serve::tell_lost(Arc::clone(&turns), lost);
    let writer = journal.0.clone();
    let server = serve::Server::new(journal, turns, (owner, route), uid, READ_TIMEOUT)
        .with_jobs(jobs)
        .with_detach(detaching);
    // Before the ready line, so that a caller that saw it may stop the engine with a signal.
    if let Err(e) = stop_on_signals(server.stopper(), writer) {
        return fail(&format!("signal handler: {e}"));
    }
    let mut out = std::io::stdout().lock();
    if let Err(e) =
        writeln!(out, "paseka-engine ready {}", socket.display()).and_then(|()| out.flush())
    {
        return fail(&format!("stdout: {e}"));
    }
    drop(out);
    let e = server.run(&listener);
    fail(&format!("accept: {e}"))
}

/// The day summaries of `serve` under `config` (ADR-0188), or why there are none; a zone that
/// cannot be read is UTC, with one stderr line.
fn day_summaries(config: &Config) -> Result<day_summary::Summaries, String> {
    let timezone = config
        .text(config::TIMEZONE, env(config::TIMEZONE.env))
        .map_err(|e| e.to_string())?;
    let zone = zone(timezone.as_deref()).unwrap_or_else(|e| {
        eprintln!("paseka-engine: day summaries: time zone: {e}; using UTC");
        Zone::utc()
    });
    day_summary::Settings::read(config, &env, zone)
        .map(day_summary::Summaries::new)
        .map_err(|e| {
            let e = e.to_string();
            eprintln!("paseka-engine: day summaries: {e}");
            e
        })
}

/// Makes the first SIGTERM or SIGINT drain `serve` through `stopper` (ADR-0170): the signal
/// handler writes to a socket pair whose reader thread `signals` sleeps in `read` until then,
/// drains with [`Drain::DEFAULT`] and exits 0 with one stderr line, holding the journal's
/// `writer` so that no write is cut. Later signals change nothing; one before this call has its
/// default action.
fn stop_on_signals(stopper: Stopper, writer: Writer) -> io::Result<()> {
    let (mut reader, handler) = UnixStream::pair()?;
    signal_hook::low_level::pipe::register(SIGTERM, handler.try_clone()?)?;
    signal_hook::low_level::pipe::register(SIGINT, handler)?;
    std::thread::Builder::new()
        .name("signals".into())
        .spawn(move || {
            let mut byte = [0; 1];
            loop {
                match reader.read(&mut byte) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Ok(0) | Err(_) => return,
                    Ok(_) => break,
                }
            }
            let drained = stopper.drain(&Drain::DEFAULT);
            let line = match drained.cut {
                0 => "paseka-engine: stopped".to_owned(),
                cut => format!("paseka-engine: stopped; {cut} turns still running were cut"),
            };
            // The writer's lock is taken even when a panic poisoned it, and `exit` never returns.
            let _ = writer.write(format_args!("stop"), |_| -> Result<(), journal::Error> {
                let _ = writeln!(std::io::stderr().lock(), "{line}");
                std::process::exit(0)
            });
        })?;
    Ok(())
}

/// Writes the line of [`window::line`] for `configured` under the settings of `config` and the
/// routes the gateway lists to stderr, and returns those routes, `None` when they could not be
/// read.
fn windows(config: &Config, configured: &[&str]) -> Pins {
    let routes = config
        .path(config::QB_SOCKET, env(config::QB_SOCKET.env))
        .map_err(|e| e.to_string())
        .and_then(|socket| gateway_routes(&socket).map_err(|e| e.to_string()));
    let line = window::line(
        config,
        &env,
        configured,
        routes.as_ref().map_err(String::as_str),
    );
    let _ = writeln!(std::io::stderr().lock(), "{line}");
    Mutex::new(routes.ok())
}

/// The turns of `serve` on the route their session stores, else the default route, under the
/// settings read at start; a top-level owner turn's calls run under `budget`, offloaded into
/// `jobs` when there are jobs; a detached turn's card is registered on the MCP server `hive`; the
/// day summaries are written by `summaries`, or refused for the reason it holds.
struct Turns {
    config: Config,
    route: String,
    cache: Option<CacheMode>,
    budget: Option<Duration>,
    jobs: Option<Jobs>,
    pins: Pins,
    summaries: Result<day_summary::Summaries, String>,
}

impl Turns {
    /// The MCP server of the hive's typed tools.
    fn hive(&self) -> Result<Server, String> {
        Server::from_settings(&self.config, &env)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|server| server.name == hive::SERVER)
            .ok_or_else(|| format!("no MCP server `{}`", hive::SERVER))
    }
}

impl Runner for Turns {
    fn run(
        &self,
        input: &Input,
        interrupt: &Interrupt,
        detach: &Detach,
        interim: &mut dyn FnMut(&str),
    ) -> Ending {
        let submitted = &input.request;
        let run = Run {
            session: submitted.session.clone(),
            route: Route::Stored(self.route.clone()),
            prompt: submitted.prompt.clone(),
            new: submitted.new.unwrap_or(false),
            channel: submitted.channel.clone(),
            context: submitted.context.clone(),
            images: submitted.images.clone().unwrap_or_default(),
            sender: input.sender,
            message_id: submitted.message_id,
            reactions: Some(Reactions::default()),
            received_at: submitted.received_at,
            stt_ms: submitted.stt_ms,
            background: input.background,
        };
        let owner = self.budget.map(|limit| OwnerBudget {
            limit,
            jobs: self.jobs.as_ref(),
            detached: detach.detached(),
        });
        let (outcome, result, resets_at, tools_ran, (full, signals)) = match journaled(
            &self.config,
            (self.cache, owner),
            (&run, Some(detach)),
            interrupt,
            Some(interim),
            &self.pins,
        ) {
            Ok(Ran {
                outcome: ran,
                full,
                signals,
            }) => {
                let resets_at = match &ran.ended {
                    Ended::QuotaExhausted { error, .. } => error.resets_at,
                    _ => None,
                };
                let tools_ran = ran.tools_ran();
                let (outcome, result) = answer(&ran);
                (outcome, result, resets_at, Some(tools_ran), (full, signals))
            }
            Err(failure) => (TurnOutcome::Failed, Err(failure), None, None, (None, None)),
        };
        let reactions = run
            .reactions
            .as_ref()
            .map(Reactions::take)
            .unwrap_or_default();
        let (line, answer) = match (outcome, result) {
            (TurnOutcome::Interrupted, _) => (None, None),
            (_, Ok(answer)) => (None, Some(answer)),
            (_, Err((_, line))) => (Some(line.replace('\n', " ")), None),
        };
        Ending {
            outcome,
            line,
            answer,
            reactions,
            resets_at,
            tools_ran,
            signals,
            idle_compaction: full.map(|session| IdleCompaction {
                session,
                after: compress::idle_compaction_delay(self.cache),
            }),
        }
    }

    fn compact_idle(
        &self,
        session: u64,
        interrupt: &Interrupt,
    ) -> Result<Option<Vec<Message>>, String> {
        idle_compaction(
            &self.config,
            (self.route.as_str(), self.cache, &self.pins),
            session,
            interrupt,
        )
        .map_err(|e| e.to_string())
    }

    fn draft_bug_report(
        &self,
        request: &paseka_engine::wire::c6::DraftBugReportRequest,
    ) -> paseka_engine::wire::c6::DraftBugReport {
        let paths = self
            .config
            .path(config::JOURNAL, env(config::JOURNAL.env))
            .and_then(|db| {
                self.config
                    .path(config::QB_SOCKET, env(config::QB_SOCKET.env))
                    .map(|socket| (db, socket))
            });
        match paths {
            Ok((db, socket)) => paseka_engine::feedback::draft_bug_report(&db, &socket, request),
            Err(e) => paseka_engine::wire::c6::DraftBugReport {
                story: None,
                drafted_by: None,
                window: Vec::new(),
                exact: Vec::new(),
                error: Some(e.to_string()),
            },
        }
    }

    fn day_summary(
        &self,
        request: &paseka_engine::wire::c6::DaySummaryRequest,
    ) -> Result<
        paseka_engine::wire::c6::DaySummaryAnswer,
        (paseka_engine::wire::c6::ErrorCode, String),
    > {
        match &self.summaries {
            Ok(summaries) => summaries.answer(request, unix_now()),
            Err(e) => Err((
                paseka_engine::wire::c6::ErrorCode::Internal,
                format!("day summaries: {e}"),
            )),
        }
    }

    fn core_prompts(
        &self,
        call: &PromptCall,
    ) -> Result<PromptAnswer, (paseka_engine::wire::c6::ErrorCode, String)> {
        use paseka_engine::wire::c6::{CorePrompts, ErrorCode};
        let internal = |e: &dyn std::fmt::Display| (ErrorCode::Internal, e.to_string());
        let db = self
            .config
            .path(config::JOURNAL, env(config::JOURNAL.env))
            .map_err(|e| internal(&e))?;
        let seeds = Seed::of(Core::seeds(&self.config, &env).map_err(|e| internal(&e))?);
        let now = unix_now();
        let mut store =
            prompt_store::Store::open(&prompt_store::beside(&db)).map_err(|e| internal(&e))?;
        let (answer, done) = match call {
            PromptCall::List => (
                store
                    .list(&seeds, now)
                    .map(|prompts| PromptAnswer::List(CorePrompts { prompts })),
                None,
            ),
            PromptCall::History(r) => (
                store.history(&seeds, &r.id, now).map(PromptAnswer::History),
                None,
            ),
            PromptCall::Set(r) => (
                store
                    .set(&seeds, &r.id, &r.text, now)
                    .map(PromptAnswer::History),
                Some((r.id.as_str(), "edited by the owner")),
            ),
            PromptCall::Restore(r) => (
                store
                    .restore(&seeds, &r.id, r.version, now)
                    .map(PromptAnswer::History),
                Some((r.id.as_str(), "restored by the owner")),
            ),
            PromptCall::Decide(r) => (
                store
                    .decide(&seeds, &r.id, r.version, r.confirm, now)
                    .map(PromptAnswer::History),
                Some((
                    r.id.as_str(),
                    if r.confirm {
                        "proposal confirmed by the owner"
                    } else {
                        "proposal rejected by the owner"
                    },
                )),
            ),
        };
        match answer {
            Ok(answer) => {
                if let (Some((id, what)), PromptAnswer::History(h)) = (done, &answer) {
                    eprintln!(
                        "paseka-engine: core prompt {id} {what}; version {} in force",
                        h.prompt.version
                    );
                }
                Ok(answer)
            }
            Err(e @ prompt_store::Error::UnknownId(_)) => Err((ErrorCode::NotFound, e.to_string())),
            Err(e @ prompt_store::Error::Invalid(_)) => Err((ErrorCode::BadRequest, e.to_string())),
            Err(e) => Err(internal(&e)),
        }
    }

    fn register_card(&self, card: &TurnCard) -> Result<String, String> {
        hive::register(&self.hive()?, card)
    }

    fn withdraw_card(&self, card: &str) -> Result<(), String> {
        hive::withdraw(&self.hive()?, card)
    }

    fn turn_ended(&self, turn: &str) -> Result<(), String> {
        hive::turn_ended(&self.hive()?, turn)
    }

    fn title_card(&self, card: &TurnCard, steps: &[String]) -> Result<(String, String), String> {
        let listed = self
            .pins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|pins| pins.routes.iter().any(|r| r.alias == hive::TITLE_ROUTE));
        if !listed {
            return Err(format!(
                "the gateway lists no route `{}`",
                hive::TITLE_ROUTE
            ));
        }
        let socket = self
            .config
            .path(config::QB_SOCKET, env(config::QB_SOCKET.env))
            .map_err(|e| e.to_string())?;
        hive::title(
            &Client::new(socket, CONNECT_TIMEOUT, IDLE_TIMEOUT),
            card,
            steps,
        )
    }

    fn lists_route(&self, alias: &str) -> Result<bool, String> {
        let socket = self
            .config
            .path(config::QB_SOCKET, env(config::QB_SOCKET.env))
            .map_err(|e| e.to_string())?;
        let routes = gateway_routes(&socket).map_err(|e| e.to_string())?;
        let listed = routes.routes.iter().any(|r| r.alias == alias);
        *self.pins.lock().unwrap_or_else(PoisonError::into_inner) = Some(routes);
        Ok(listed)
    }
}

/// Runs and journals one turn under the settings of `config` and the prompt cache mode `cache`
/// until `interrupt` fires; the gateway's routes come from `pins`.
fn turn(
    config: &Config,
    cache: Option<CacheMode>,
    run: &Run,
    interrupt: &Interrupt,
    pins: &Pins,
) -> Finish {
    match journaled(config, (cache, None), (run, None), interrupt, None, pins) {
        Ok(ran) => answer(&ran.outcome),
        Err(failure) => (TurnOutcome::Failed, Err(failure)),
    }
}

/// Runs one turn until `interrupt` fires, handing `interim` its interim texts, and appends it to
/// the journal; the turn with its provider signals against the routes of `pins`, or an exit code
/// and one stderr line for a failure before or after the loop. Every request of the turn, its
/// compactions and its classifier calls carry `cache`; a top-level owner turn's tool calls run
/// under `owner` and its journal home is seated in `detach`; the route's window comes from `pins`.
#[allow(
    clippy::too_many_lines,
    reason = "one turn from its settings to its journal line, in order"
)]
fn journaled(
    config: &Config,
    (cache, owner): (Option<CacheMode>, Option<OwnerBudget<'_>>),
    (run, detach): (&Run, Option<&Detach>),
    interrupt: &Interrupt,
    interim: Option<&mut dyn FnMut(&str)>,
    pins: &Pins,
) -> Result<Ran, (u8, String)> {
    let fail = |e: &dyn std::fmt::Display| (EXIT_FAILURE, format!("paseka-engine: {e}"));
    let socket = config
        .path(config::QB_SOCKET, env(config::QB_SOCKET.env))
        .map_err(|e| fail(&e))?;
    let db = config
        .path(config::JOURNAL, env(config::JOURNAL.env))
        .map_err(|e| fail(&e))?;
    let terminal_output = config
        .path(config::TERMINAL_OUTPUT, env(config::TERMINAL_OUTPUT.env))
        .map_err(|e| fail(&e))?;
    let (batch_timeout, max_steps, empty_guard) = loop_settings(config).map_err(|e| fail(&e))?;
    let service = service(config).map_err(|e| fail(&*e))?;
    let (brain, timezone) = owner_turn::brain(config, &env).map_err(|e| fail(&e))?;
    let redactor = owner_turn::redactor(config, &env);
    let (mut tools, servers) =
        owner_turn::tools(config, &env, &terminal_output, service, &brain, redactor)
            .map_err(|e| fail(&*e))?;
    let progress = detach.map(|detach| Arc::clone(detach.progress()));
    let (mut chain, origin) = policies(
        config,
        run,
        (&db, &terminal_output, &socket),
        cache,
        progress.clone(),
    )
    .map_err(|e| fail(&*e))?;
    let cwd = std::env::current_dir().map_err(|e| fail(&format!("working directory: {e}")))?;

    let (writer, journal, (session, base)) = open_journal(&db, run).map_err(|e| fail(&e))?;
    let route = route_of(run, &session, &base);
    let next = journal.next_turn(session.id).map_err(|e| fail(&e))?;
    let home = Home::new(next);
    let stores = owner_turn::stores(config, &env).map_err(|e| fail(&e))?;
    let (context, trace) = turn_context(config, stores.garden.as_ref(), run, (next, route));
    let seeds = Core::seeds(config, &env)
        .map(Seed::of)
        .map_err(|e| fail(&e))?;
    let (offer, aims) = goal_offer(config, origin, trace.as_ref());
    let context = with_goals(context, offer.as_ref(), (&db, &seeds, &brain));
    let context = with_block(context, aims);
    let background = detach
        .filter(|_| origin == Origin::TopLevelOwner)
        .map_or(&[][..], Detach::background);
    let language = config.language().map_err(|e| fail(&e))?;
    let context = with_background(context, background, language);
    let superseded = Superseded::default();
    let (Route::Given(configured) | Route::Stored(configured)) = &run.route;
    owner_turn::journal_tools(
        &mut tools,
        (&db, &superseded),
        Client::new(&socket, CONNECT_TIMEOUT, IDLE_TIMEOUT),
        stores,
        &TurnRun {
            turn: next,
            key: &run.session,
            default: &base,
            configured,
            origin,
            message_id: run.message_id,
            reactions: run.reactions.as_ref(),
        },
        seeds,
    )
    .map_err(|e| fail(&e))?;
    let plugin_host = plugin_host(config, &servers);
    if let Some(host) = &plugin_host {
        plugins::register(&mut tools, host, origin).map_err(|e| fail(&e))?;
    }
    let ids = next
        .request_ids()
        .map_err(|e| fail(&format!("request ids: {e}")))?;
    let zone = zone(timezone.as_deref()).map_err(|e| fail(&e))?;
    let max_tokens = config
        .route_positive(config::ROUTE_MAX_TOKENS, route, &env)
        .map_err(|e| fail(&e))?
        .unwrap_or(MAX_TOKENS);
    let context_length = context_length(config, &socket, route, pins).map_err(|e| fail(&e))?;
    let (compressor, window) = compressor(
        config,
        &socket,
        (owner_turn::redactor(config, &env), zone.clone()),
        (context_length, max_tokens, cache),
        (&journal, session.id),
    )
    .map_err(|e| fail(&*e))?;
    let mut compressor = compressor.with_journal(db.clone(), superseded);
    let mut history = journal.messages(session.id).map_err(|e| fail(&e))?;
    // Its last read: the memory of the connection is free before the turn's requests are built.
    drop(journal);
    // The hint to save the previous turn's way as a skill (ADR-0195 section 2).
    let nudge = if origin == Origin::TopLevelOwner && brain.skill_manage {
        paseka_engine::skills::nudge(&history)
    } else {
        None
    };
    let context = with_block(context, nudge);
    let catalog = plugin_catalog(plugin_host.as_ref(), origin);
    let system = system_prompt(
        &writer,
        &session,
        !history.is_empty(),
        (&brain, &zone, config),
        (&cwd, &db),
        catalog.as_deref(),
    )
    .map_err(|e| fail(&e))?;
    let input = [text_message(Role::User, &journaled_prompt(run))];
    history.extend_from_slice(&input);
    let _seated = detach
        .filter(|_| origin == Origin::TopLevelOwner)
        .map(|detach| detach.seat(home.clone(), input.to_vec()));

    let first_visible = std::cell::Cell::new(None::<f64>);
    let mut interim = interim;
    let shown = std::cell::Cell::new(goals::Nudge::new(offer.is_some()));
    let mut seen = |text: &str| {
        let mut nudge = shown.get();
        let text = nudge.strip(text);
        shown.set(nudge);
        if text.trim().is_empty() {
            return;
        }
        if first_visible.get().is_none() {
            first_visible.set(Some(trace::now()));
        }
        if let Some(f) = interim.as_mut() {
            (*f)(&text);
        }
    };
    let sessions = connect_mcp(&servers, &mut tools, interrupt);
    if let Some(detach) = detach {
        let card = Arc::clone(detach.card());
        tools.wrap(&mcp::prefixed_tool_name(hive::SERVER, hive::ASK), |inner| {
            Box::new(hive::OwnCardAsk { inner, card })
        });
    }
    let client = Client::new(socket, CONNECT_TIMEOUT, IDLE_TIMEOUT);
    let template = Template {
        route: route.clone(),
        system: Some(system),
        max_tokens,
        effort: None,
        session_key: Some(run.session.clone()),
        cache,
    };
    let mut outcome = Agent {
        client: &client,
        tools: &tools,
        chain: &mut chain,
        cwd: &cwd,
        template: &template,
        batch_timeout,
        owner_budget: owner.filter(|_| origin == Origin::TopLevelOwner),
        empty_guard,
        origin,
        compaction: Some(Compaction {
            compressor: &mut compressor,
            window,
            clock: &unix_now,
            detached: detach.map(Detach::detached),
        }),
        context: context.as_deref(),
        images: &paseka_engine::images::blocks(&run.images),
        interim: Some(&mut seen as &mut dyn FnMut(&str)),
        trace: trace.as_ref(),
        steers: detach.map(Detach::steers),
    }
    .run(
        &history,
        &|step| {
            if let Some(progress) = &progress {
                progress.stepped(step as u64 + 1);
            }
            ids.step(step)
        },
        interrupt,
        max_steps,
        &mut ThreadSleeper,
    );
    sessions.close();
    let used = strip_goal_marker(&mut outcome, offer.is_some());
    timing(trace.as_ref(), run, &outcome, first_visible.get());
    writer
        .write(format_args!("append {home}"), |journal| {
            home.append(journal, &input, &outcome, unix_now())
        })
        .map_err(|e| fail(&e))?;
    if let Some((client, offer)) = &offer {
        report_nudge(client, &offer.id, used, trace.as_ref());
    }
    let attached = !detach.is_some_and(|detach| detach.detached().load(Ordering::SeqCst));
    let full = window
        .filter(|window| attached && compressor.reached(window.threshold_tokens))
        .map(|_| session.id);
    let signals = provider_signals::of(
        &outcome,
        route,
        pins.lock().unwrap_or_else(PoisonError::into_inner).as_ref(),
    );
    Ok(Ran {
        outcome,
        full,
        signals,
    })
}

/// The compacted live set of journal session `session` under the settings of `config`, when the
/// last step's prompt it stores reached the compaction threshold of the route the session runs
/// on (its own, else the journal's default, else `configured`); the summary turn carries `cache`
/// and stops at `interrupt`, and the route's window comes from `pins`. None when nothing is
/// due, the route has no window, the compaction was skipped or the interrupt fired.
fn idle_compaction(
    config: &Config,
    (configured, cache, pins): (&str, Option<CacheMode>, &Pins),
    session: u64,
    interrupt: &Interrupt,
) -> Result<Option<Vec<Message>>, Box<dyn std::error::Error>> {
    let socket = config.path(config::QB_SOCKET, env(config::QB_SOCKET.env))?;
    let db = config.path(config::JOURNAL, env(config::JOURNAL.env))?;
    let journal = Journal::open_read_only(&db)?;
    let stored = journal.session_by_id(session)?;
    let default = journal
        .default_route(JOURNAL_WAIT)?
        .unwrap_or_else(|| configured.to_owned());
    let route = stored.route.as_ref().unwrap_or(&default);
    let max_tokens = config
        .route_positive(config::ROUTE_MAX_TOKENS, route, &env)?
        .unwrap_or(MAX_TOKENS);
    let context_length = context_length(config, &socket, route, pins)?;
    let timezone = config.text(config::TIMEZONE, env(config::TIMEZONE.env))?;
    let (compressor, window) = compressor(
        config,
        &socket,
        (
            owner_turn::redactor(config, &env),
            zone(timezone.as_deref())?,
        ),
        (context_length, max_tokens, cache),
        (&journal, session),
    )?;
    let Some(window) = window.filter(|window| compressor.reached(window.threshold_tokens)) else {
        return Ok(None);
    };
    let mut compressor = compressor.with_journal(db, Superseded::default());
    let live = journal.messages(session)?;
    drop(journal);
    match compressor.compress(&live, window, unix_now(), interrupt) {
        Some(Compression::Compacted { messages, .. }) => Ok(Some(messages)),
        Some(Compression::Aborted { reason }) => Err(format!(
            "the summary turn failed: {}",
            reason.as_deref().unwrap_or("cooling down after a failure")
        )
        .into()),
        Some(Compression::Skipped(_)) | None => Ok(None),
    }
}

/// The plugin host the agent turns plugins on and off through (ADR-0129, amendment of
/// 2026-12-06): `plugins.socket`, only when the turn also reaches the host's MCP server
/// [`plugins::SERVER`], so that a plugin turned on brings its tools; none otherwise. A setting
/// that cannot be used is one stderr line and none.
fn plugin_host(config: &Config, servers: &[Server]) -> Option<PluginHost> {
    if !servers.iter().any(|server| server.name == plugins::SERVER) {
        return None;
    }
    match config.path(config::PLUGINS_SOCKET, env(config::PLUGINS_SOCKET.env)) {
        Ok(socket) => Some(PluginHost::new(socket)),
        Err(config::Error::Missing(_)) => None,
        Err(e) => {
            let _ = writeln!(std::io::stderr().lock(), "paseka-engine: plugins: {e}");
            None
        }
    }
}

/// The catalog of the plugins to offer for the system prompt (ADR-0129, amendment of
/// 2026-12-06): read from `host` within [`plugins::CATALOG_DEADLINE`] for a top-level owner
/// turn, empty without a host; `None` keeps the catalog the prompt has, for any other turn and
/// when the host failed or was late (one stderr line).
fn plugin_catalog(host: Option<&PluginHost>, origin: Origin) -> Option<String> {
    let Some(host) = host else {
        return Some(String::new());
    };
    if origin != Origin::TopLevelOwner {
        return None;
    }
    match host.entries(plugins::CATALOG_DEADLINE) {
        Ok(entries) => Some(plugins_prompt::catalog(&entries)),
        Err(e) => {
            let text = format!("paseka-engine: plugins catalog: {e}; the prompt keeps its catalog");
            let _ = writeln!(std::io::stderr().lock(), "{}", text.replace('\n', " "));
            None
        }
    }
}

/// The goal-nudge offer of a top-level owner turn (ADR-0143 section 5): C12 `goals_context` on
/// `plugins.socket` within [`goals::DEADLINE`], with the client to report it to; none for any
/// other turn, without the socket, or when the host gives none. Beside it, the answer's
/// `<goals-live>` block of the core's live goals (ADR-0189, amendment of 2026-12-19). A failed or
/// late call is one stderr line, no offer and no block. With a trace, one `goals` line.
#[allow(
    clippy::cast_possible_truncation,
    reason = "milliseconds of a clock reading"
)]
fn goal_offer(
    config: &Config,
    origin: Origin,
    trace: Option<&Trace>,
) -> (
    Option<(goals::Client, paseka_contracts::plugin_client::GoalOffer)>,
    Option<String>,
) {
    if origin != Origin::TopLevelOwner {
        return (None, None);
    }
    let socket = match config.path(config::PLUGINS_SOCKET, env(config::PLUGINS_SOCKET.env)) {
        Ok(socket) => socket,
        Err(config::Error::Missing(_)) => return (None, None),
        Err(e) => {
            let _ = writeln!(std::io::stderr().lock(), "paseka-engine: goals: {e}");
            return (None, None);
        }
    };
    let client = goals::Client::new(socket);
    let start = trace::now();
    let answer = client.context();
    let ms = trace::millis(start, trace::now());
    let (line, offer, aims) = match answer {
        Ok(context) => (
            serde_json::json!({
                "ms": ms,
                "offer": context.offer.as_ref().map(|o| o.id.clone()),
                "items": context.offer.as_ref().map_or(0, |o| o.items.len()),
                "none": context.none,
                "aims": context.aims.is_some(),
            }),
            context.offer.filter(|o| !o.items.is_empty()),
            context.aims,
        ),
        Err(e) => {
            let text = format!("paseka-engine: goals context: {e}; the turn runs without it");
            let _ = writeln!(std::io::stderr().lock(), "{}", text.replace('\n', " "));
            (
                serde_json::json!({"ms": ms, "error": e.to_string()}),
                None,
                None,
            )
        }
    };
    if let Some(trace) = trace {
        trace.record("goals", line);
    }
    (offer.map(|offer| (client, offer)), aims)
}

/// `context` with the `<goals-today>` block of `offer` after it, framed by the core prompts in
/// force in the store beside the journal `db` under `seeds` (ADR-0138); a store that cannot be
/// read is one stderr line and the seeds.
fn with_goals(
    context: Option<String>,
    offer: Option<&(goals::Client, paseka_contracts::plugin_client::GoalOffer)>,
    (db, seeds, brain): (&Path, &[Seed], &Brain),
) -> Option<String> {
    let Some((_, offer)) = offer else {
        return context;
    };
    let (core, failed) = prompt_store::in_force(db, seeds, &brain.core, unix_now());
    if let Some(e) = failed {
        eprintln!("paseka-engine: {e}; the goals block has the seed texts");
    }
    let text = |id: &str| core.text(id).unwrap_or_default().to_owned();
    let block = goals::block(offer, &text(goals::PROMPT_RULES));
    Some(match context {
        Some(context) => format!("{context}\n\n{block}"),
        None => block,
    })
}

/// `context` with `block` after it.
fn with_block(context: Option<String>, block: Option<String>) -> Option<String> {
    let Some(block) = block else {
        return context;
    };
    Some(match context {
        Some(context) => format!("{context}\n\n{block}"),
        None => block,
    })
}

/// `context` with the "now in the background" block of `background` in `language` after it.
fn with_background(
    context: Option<String>,
    background: &[serve::Background],
    language: paseka_contracts::config::Language,
) -> Option<String> {
    with_block(context, serve::background_block(background, language))
}

/// Removes the goal marker from every assistant text of `outcome`, keeping the first marked line
/// of a turn with an offer (`offered`) and dropping every other one (ADR-0143 section 5);
/// whether a goal line was kept.
fn strip_goal_marker(outcome: &mut Outcome, offered: bool) -> bool {
    let mut nudge = goals::Nudge::new(offered);
    strip_messages(&mut outcome.messages, &mut nudge);
    if let Some(compacted) = outcome.compacted.as_mut() {
        strip_messages(&mut compacted.live, &mut goals::Nudge::new(offered));
    }
    nudge.used()
}

/// The texts of the assistant messages of `messages` through `nudge`, in order.
fn strip_messages(
    messages: &mut [paseka_contracts::generated::c4g::Message],
    nudge: &mut goals::Nudge,
) {
    for message in messages.iter_mut().filter(|m| m.role == Role::Assistant) {
        for block in &mut message.content {
            if let Some(text) = block.text.as_mut()
                && text.contains(goals::MARKER)
            {
                *text = nudge.strip(text);
            }
        }
    }
}

/// C12 `goals_nudged` for the offer `offer_id`: `used` when the reply kept a goal line. A failed
/// report is one stderr line; the host counts an offer without a report as skipped after 10
/// minutes. With a trace, one `goals_nudged` line.
fn report_nudge(client: &goals::Client, offer_id: &str, used: bool, trace: Option<&Trace>) {
    let outcome = match client.nudged(offer_id, used) {
        Ok(nudged) => Some(nudged.outcome),
        Err(e) => {
            let text = format!("paseka-engine: goals nudged: {e}");
            let _ = writeln!(std::io::stderr().lock(), "{}", text.replace('\n', " "));
            None
        }
    };
    if let Some(trace) = trace {
        trace.record(
            "goals_nudged",
            serde_json::json!({"offer": offer_id, "used": used, "outcome": outcome}),
        );
    }
}

/// The `timing` line of an owner turn the channel timed (C6 `received_at`, ADR-0134): from the
/// receipt to the first event the owner saw (the first interim, else the reply) and to the
/// reply, and the reply's length; it also remembers the reply's end for the next turn's `gap_s`.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "milliseconds of clock readings"
)]
fn timing(trace: Option<&Trace>, run: &Run, outcome: &Outcome, first: Option<f64>) {
    let end = trace::now();
    if run.sender == Sender::Owner {
        paseka_engine::feedback::replied(&run.session, end);
    }
    let (Some(trace), Some(received)) = (trace, run.received_at) else {
        return;
    };
    let ms = |at: f64| ((at * 1000.0).round() as i64 - received as i64).max(0);
    let reply_chars = outcome
        .messages
        .last()
        .filter(|m| m.role == Role::Assistant)
        .map_or(0, |m| text(m).chars().count());
    trace.record(
        "timing",
        serde_json::json!({
            "first_visible_ms": ms(first.unwrap_or(end)),
            "total_ms": ms(end),
            "reply_chars": reply_chars,
        }),
    );
}

/// The service unit of the engine under the settings of `config`, when it runs in one.
fn service(config: &Config) -> Result<Option<ServiceUnit>, Box<dyn std::error::Error>> {
    let unit = config.text(config::SERVICE_UNIT, env(config::SERVICE_UNIT.env))?;
    let under_systemd = env("INVOCATION_ID").is_some_and(|id| !id.is_empty());
    Ok(ServiceUnit::discover(
        unit.as_deref(),
        under_systemd,
        || std::fs::read_to_string("/proc/self/cgroup"),
    )?)
}

/// The prompt cache mode of every request under the settings of `config`.
fn prompt_cache(config: &Config) -> Result<Option<CacheMode>, config::Error> {
    config.cache_mode(config::PROMPT_CACHE, env(config::PROMPT_CACHE.env))
}

/// The tool batch deadline, the step limit and the empty-reply guard under the settings of
/// `config`.
fn loop_settings(config: &Config) -> Result<(Option<Duration>, usize, bool), config::Error> {
    let batch_timeout = config.timeout(
        config::CONCURRENT_TOOL_TIMEOUT,
        env(config::CONCURRENT_TOOL_TIMEOUT.env),
        DEFAULT_CONCURRENT_TOOL_TIMEOUT,
    )?;
    let max_steps = config.limit(
        config::MAX_STEPS,
        env(config::MAX_STEPS.env),
        DEFAULT_MAX_STEPS,
    )?;
    let empty_guard = config.switch(
        config::EMPTY_RESPONSE_GUARD,
        env(config::EMPTY_RESPONSE_GUARD.env),
        true,
    );
    Ok((batch_timeout, max_steps, empty_guard))
}

/// The context length of `route` under the settings of `config` as [`window::resolve`] finds
/// it, with the routes `pins` holds; when it holds none and the route has no setting, it first
/// reads them from the gateway at `socket`, and a failed read leaves the setting alone.
fn context_length(
    config: &Config,
    socket: &Path,
    route: &str,
    pins: &Pins,
) -> Result<Option<u64>, config::Error> {
    let mut pins = pins.lock().unwrap_or_else(PoisonError::into_inner);
    if pins.is_none()
        && config
            .route_positive(config::ROUTE_CONTEXT_LENGTH, route, &env)?
            .is_none()
    {
        *pins = gateway_routes(socket).ok();
    }
    Ok(window::resolve(config, &env, route, pins.as_ref())?.map(|(tokens, _)| tokens))
}

/// The routes the gateway at `socket` lists.
fn gateway_routes(socket: &Path) -> Result<RoutesAnswer, gateway::Error> {
    Client::new(socket, CONNECT_TIMEOUT, CONNECT_TIMEOUT).routes()
}

/// The compressor bound to `session` of `journal` with the usage of its last step, and the
/// window of a route of `context_length` tokens whose steps reserve `max_tokens`, under the
/// settings of `config`; its summary turns use the gateway at `socket` with the prompt cache
/// mode `cache`.
fn compressor(
    config: &Config,
    socket: &Path,
    (redactor, zone): (Redactor, Zone),
    (context_length, max_tokens, cache): (Option<u64>, u64, Option<CacheMode>),
    (journal, session): (&Journal, u64),
) -> Result<(Compressor, Option<Window>), Box<dyn std::error::Error>> {
    let settings = compress::Settings::from_settings(config, &env, MAX_TOKENS, cache)?;
    let window = context_length.map(|tokens| settings.window(tokens, max_tokens));
    let client = Client::new(socket, CONNECT_TIMEOUT, IDLE_TIMEOUT);
    let mut compressor = Compressor::new(client, settings, redactor, zone);
    compressor.bind(session);
    compressor.restore_prune_rearm(journal.prune_rearm(session)?);
    if let Some(usage) = journal.last_usage(session)? {
        compressor.observe(&usage, window);
    }
    Ok((compressor, window))
}

/// The policy chain under the settings of `config`, led by the recorder of `progress` when given,
/// after `hardline`, which saves its refused payloads under `terminal_output` and masks the
/// secrets of its warning, and the `state-db-guard` of the journal `db`, and the origin of the
/// input of `run`; the classifier of `no-ask-guard` uses the gateway at `socket` with the prompt
/// cache mode `cache`.
fn policies(
    config: &Config,
    run: &Run,
    (db, terminal_output, socket): (&Path, &Path, &Path),
    cache: Option<CacheMode>,
    progress: Option<Arc<Progress>>,
) -> Result<(Chain, Origin), Box<dyn std::error::Error>> {
    let malformed = config::HARDLINE_MALFORMED_MODE;
    let hardline = Hardline::new(
        env("HOME").map(PathBuf::from),
        terminal_output.join("blocked-scripts"),
        config.malformed_grep(malformed, env(malformed.env))?,
        owner_turn::redactor(config, &env),
    );
    let guard = StateDbGuard::new(db.to_path_buf())?;
    let mut policies: Vec<Box<dyn Policy>> = Vec::new();
    if let Some(progress) = progress {
        policies.push(Box::new(hive::Tracked(progress)));
    }
    policies.push(Box::new(hardline));
    policies.push(Box::new(guard));
    policies.push(Box::new(OwnerUrgent::default()));
    let reminder = config::TURN_REMINDER_FILE;
    if let Some(text) = config.file_text(reminder, env(reminder.env))? {
        policies.push(Box::new(TurnReminder::new(text)));
    }
    if let Some(guard) = no_ask_guard(config, socket, &run.session, cache)? {
        policies.push(Box::new(guard));
    }
    policies.push(Box::new(ToolGuardrails::new(
        GuardrailConfig::from_settings(config, &env)?,
    )));
    let main = config.text(config::MAIN_CHANNEL, env(config::MAIN_CHANNEL.env))?;
    let origin = Origin::of(run.sender, run.channel.as_deref(), main.as_deref());
    Ok((Chain::new(policies), origin))
}

/// The `no-ask-guard` policy of session `session` under the settings of `config` whose
/// classifier calls carry `cache`, or none when no classifier route is set.
fn no_ask_guard(
    config: &Config,
    socket: &Path,
    session: &str,
    cache: Option<CacheMode>,
) -> Result<Option<NoAskGuard>, config::Error> {
    let Some(route) = config.text(
        config::NO_ASK_GUARD_ROUTE,
        env(config::NO_ASK_GUARD_ROUTE.env),
    )?
    else {
        return Ok(None);
    };
    let template = |setting: config::Setting, fields: &[&str]| {
        let text = config
            .file_text(setting, env(setting.env))?
            .ok_or(config::Error::Missing(setting))?;
        TextTemplate::parse(&text, fields)
            .map_err(|reason| config::Error::Template(setting, reason))
    };
    let note = template(config::NO_ASK_GUARD_NOTE_FILE, NOTE_FIELDS)?;
    let instructions = template(config::NO_ASK_GUARD_INSTRUCTIONS_FILE, INSTRUCTION_FIELDS)?;
    let log = config.path(config::NO_ASK_GUARD_LOG, env(config::NO_ASK_GUARD_LOG.env))?;
    let timeout = config
        .timeout(
            config::NO_ASK_GUARD_TIMEOUT,
            env(config::NO_ASK_GUARD_TIMEOUT.env),
            DEFAULT_TIMEOUT,
        )?
        .unwrap_or(config::MAX_TIMEOUT);
    let classifier = Classifier {
        client: Client::new(socket, CONNECT_TIMEOUT, timeout),
        route,
        instructions,
        max_tokens: MAX_TOKENS,
        cache,
        timeout,
    };
    Ok(Some(NoAskGuard::new(
        classifier,
        note,
        log,
        session.to_owned(),
    )))
}

/// The C6 outcome of `outcome`, and its final assistant text or an exit code and one stderr
/// line.
fn answer(outcome: &Outcome) -> Finish {
    let code = match outcome.ended {
        Ended::QuotaExhausted { .. } => EXIT_QUOTA,
        Ended::Interrupted => EXIT_INTERRUPTED,
        _ => EXIT_FAILURE,
    };
    let result = outcome
        .answer()
        .ok_or_else(|| (code, outcome.line().unwrap_or_default()));
    (outcome.turn_outcome(), result)
}

/// The user message of `run` as the turn sends and journals it: the prompt, then for a prompt
/// that answers a channel message the line `[message_id: N]`, so the agent can name that
/// message to `react_to_message` in a later turn (ADR-0088).
fn journaled_prompt(run: &Run) -> String {
    match run.message_id {
        Some(id) => format!("{}\n\n[message_id: {id}]", run.prompt),
        None => run.prompt.clone(),
    }
}

/// The process's writer of the journal `db` (made here for `run`, ADR-0108), a read-only
/// connection for the turn's reads, and the session `run` runs in with its default route
/// ([`session_of`]).
fn open_journal(
    db: &Path,
    run: &Run,
) -> Result<(Writer, Journal, (Session, String)), journal::Error> {
    let writer = Writer::open(db)?;
    let journal = Journal::open_read_only(db)?;
    let session = writer.write(format_args!("session key={}", run.session), |journal| {
        session_of(journal, run)
    })?;
    Ok((writer, journal, session))
}

/// The session `run` runs in, a new one of its key for `run.new`, and the route alias a session
/// of `run` that stores none runs on ([`default_of`]).
fn session_of(journal: &mut Journal, run: &Run) -> Result<(Session, String), journal::Error> {
    let session = match run.background {
        Some(id) => journal.session_by_id(id),
        None if run.new => journal.new_session(&run.session),
        None => journal.session(&run.session),
    }?;
    Ok((session, default_of(run, journal)?))
}

/// The route alias a session of `run` that stores none runs on: the one `run` gives, else the
/// default route `journal` stores, else the configured one (ADR-0094).
fn default_of(run: &Run, journal: &Journal) -> Result<String, journal::Error> {
    Ok(match &run.route {
        Route::Given(alias) => alias.clone(),
        Route::Stored(configured) => journal
            .default_route(JOURNAL_WAIT)?
            .unwrap_or_else(|| configured.clone()),
    })
}

/// The route alias of `run` in `session`: the one it gives, else the session's, else `default`.
fn route_of<'a>(run: &'a Run, session: &'a Session, default: &'a String) -> &'a String {
    match &run.route {
        Route::Given(alias) => alias,
        Route::Stored(_) => session.route.as_ref().unwrap_or(default),
    }
}

/// The ephemeral context of `run`: the caller's, then in an owner turn the recall of the
/// garden of `garden` for its prompt, the text of its facts (ADR-0156), joined by a blank line.
/// A failed or late recall is one stderr line and no facts, and the turn goes on. The trace's
/// `garden` probe keeps its key `pointers` for the number of recalled facts. With `engine.trace_file` or
/// `engine.events_file` set, also the trace of the turn `next` on `route`, its `turn` line
/// written (ADR-0092, ADR-0116).
#[allow(
    clippy::cast_possible_truncation,
    reason = "milliseconds of a clock reading"
)]
fn turn_context(
    config: &Config,
    garden: Option<&garden::Client>,
    run: &Run,
    (next, route): (journal::Turn, &str),
) -> (Option<String>, Option<Trace>) {
    let mut probe = None;
    let recalled = garden
        .filter(|_| run.sender == Sender::Owner)
        .and_then(|garden| {
            let start = trace::now();
            let found = garden_prompt::recall(garden, &run.prompt);
            let ms = trace::millis(start, trace::now());
            let recalled = found.unwrap_or_else(|e| {
                let line = format!("paseka-engine: garden recall: {e}; the turn runs without it");
                let _ = writeln!(std::io::stderr().lock(), "{}", line.replace('\n', " "));
                probe = Some(serde_json::json!({"ms": ms, "pointers": 0, "error": e.to_string()}));
                None
            });
            if probe.is_none() {
                let count = recalled.as_deref().map_or(0, |p| p.matches("\n- ").count());
                probe = Some(serde_json::json!({"ms": ms, "pointers": count, "error": null}));
            }
            recalled
        });
    let trace = trace_of(config, next);
    if let Some(trace) = &trace {
        let now = trace::now();
        let owner = run.sender == Sender::Owner && run.received_at.is_some();
        if owner
            && run.new
            && let Some(gap) = paseka_engine::feedback::since_reply(&run.session, now)
        {
            trace.record("reset", serde_json::json!({"gap_s": gap}));
        }
        let (similar, gap) = if owner {
            paseka_engine::feedback::observe(&run.session, &run.prompt, now)
        } else {
            (None, None)
        };
        let queue_ms = run
            .received_at
            .map(|at| (now * 1000.0).round() as i64 - i64::try_from(at).unwrap_or(i64::MAX))
            .map(|ms| ms.max(0));
        trace.record_with(
            "turn",
            serde_json::json!({
                "key": run.session,
                "route": route,
                "sender": format!("{:?}", run.sender),
                "channel": run.channel,
                "caller_context_chars": run.context.as_deref().map_or(0, |c| c.chars().count()),
                "input_chars": run.prompt.chars().count(),
                "images": run.images.len(),
                "garden": probe,
            }),
            &[
                ("queue_ms", serde_json::json!(queue_ms)),
                ("stt_ms", serde_json::json!(run.stt_ms)),
                ("similar_to_previous", serde_json::json!(similar)),
                ("gap_s", serde_json::json!(gap)),
            ],
        );
    }
    let context = match (
        run.context.as_deref().filter(|c| !c.is_empty()),
        recalled.as_deref(),
    ) {
        (None, None) => None,
        (Some(one), None) | (None, Some(one)) => Some(one.to_owned()),
        (Some(caller), Some(recalled)) => Some(format!("{caller}\n\n{recalled}")),
    };
    (context, trace)
}

/// The trace of turn `next` when `engine.trace_file` or `engine.events_file` is set; a setting
/// that cannot be used is one stderr line and that file off, never a failed turn.
fn trace_of(config: &Config, next: journal::Turn) -> Option<Trace> {
    let file = |setting: config::Setting| match config.path(setting, env(setting.env)) {
        Ok(path) => Some(path),
        Err(config::Error::Missing(_)) => None,
        Err(e) => {
            let _ = writeln!(std::io::stderr().lock(), "paseka-engine: {e}; file off");
            None
        }
    };
    Trace::new(
        file(config::TRACE_FILE),
        file(config::EVENTS_FILE),
        next.session,
        next.number,
    )
}

/// The core profile block of the file `garden.core_file` names, read now; empty when the key is
/// unset or the file is absent or empty. An unreadable file is one stderr line and no block.
fn core_block(config: &Config) -> Result<String, config::Error> {
    let file = match config.path(config::GARDEN_CORE_FILE, env(config::GARDEN_CORE_FILE.env)) {
        Ok(file) => file,
        Err(config::Error::Missing(_)) => return Ok(String::new()),
        Err(e) => return Err(e),
    };
    let char_limit = config.positive(
        config::GARDEN_CORE_CHAR_LIMIT,
        env(config::GARDEN_CORE_CHAR_LIMIT.env),
        DEFAULT_CORE_CHAR_LIMIT,
    )?;
    Ok(CoreProfile { file, char_limit }
        .block()
        .unwrap_or_else(|e| {
            let line = format!("paseka-engine: garden core profile: {e}; the prompt has no block");
            let _ = writeln!(std::io::stderr().lock(), "{}", line.replace('\n', " "));
            String::new()
        }))
}

/// Registers the tools of every server of `servers` that connects before `interrupt` fires into
/// `tools`; each warning goes to stderr as one line.
fn connect_mcp(servers: &[Server], tools: &mut Registry, interrupt: &Interrupt) -> mcp::Sessions {
    /// The failed first connects of this process: a server that is down costs one turn its
    /// connect retries, the next turns a single attempt (`mcp::FAILED_CONNECT_MEMORY`).
    static FAILED: LazyLock<mcp::FailedConnects> = LazyLock::new(mcp::FailedConnects::new);
    let clock: Arc<dyn mcp::Clock> = Arc::new(mcp::SystemClock);
    let (sessions, warnings) = mcp::connect_remembering(servers, tools, &clock, interrupt, &FAILED);
    for warning in warnings {
        let _ = writeln!(
            std::io::stderr().lock(),
            "paseka-engine: {}",
            warning.replace('\n', " ")
        );
    }
    sessions
}

/// The stored system prompt of `session`, or one built now with the core's texts in force in the
/// prompts store beside the journal `db`, with the plugins' `catalog` in place of the one it has
/// (kept when `None`) and the core profile block of the garden's file `config` names, read now,
/// in place of the one it has; stored with the session when it changed.
fn system_prompt(
    writer: &Writer,
    session: &Session,
    has_history: bool,
    (brain, zone, config): (&Brain, &Zone, &Config),
    (cwd, db): (&Path, &Path),
    catalog: Option<&str>,
) -> Result<String, Box<dyn std::error::Error>> {
    let core = core_block(config)?;
    let stored = prompt::restore(session.system_prompt.as_deref(), has_history, cwd);
    let base = match stored {
        Some(stored) => stored.to_owned(),
        None => build_prompt(brain, zone, cwd, (config, db))?,
    };
    let base = match catalog {
        Some(catalog) => {
            plugins_prompt::with_catalog(&garden_prompt::with_core_block(&base, ""), catalog)
        }
        None => base,
    };
    let system = garden_prompt::with_core_block(&base, &core);
    if stored != Some(system.as_str()) {
        writer.write(
            format_args!("store_system_prompt session={}", session.id),
            |journal| journal.store_system_prompt(session.id, &system),
        )?;
    }
    Ok(system)
}

/// The system prompt of a new session, built now on this host, with the core's texts in force in
/// the prompts store beside the journal `db` under the seeds of `config` (ADR-0138); a store that
/// cannot be read is one stderr line and the prompt has the seeds.
fn build_prompt(
    brain: &Brain,
    zone: &Zone,
    cwd: &Path,
    (config, db): (&Config, &Path),
) -> Result<String, Box<dyn std::error::Error>> {
    let host = Host::detect(env("HOME"), cwd.to_owned())?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_secs()
        .cast_signed();
    let seeds = Seed::of(Core::seeds(config, &env)?);
    let (core, failed) = prompt_store::in_force(db, &seeds, &brain.core, now);
    if let Some(e) = failed {
        eprintln!("paseka-engine: {e}; the prompt has the seed texts");
    }
    let brain = Brain {
        core,
        ..brain.clone()
    };
    Ok(prompt::build(&brain, &host, zone, now)?)
}

/// The zone named `timezone`, else the host's from [`LOCALTIME`], else UTC when that file is
/// missing.
fn zone(timezone: Option<&str>) -> Result<Zone, Box<dyn std::error::Error>> {
    if let Some(name) = timezone {
        return Ok(Zone::named(name, &ZONEINFO_DIRS.map(Path::new))?);
    }
    let path = Path::new(LOCALTIME);
    Ok(match path.try_exists() {
        Ok(true) => Zone::from_file(path)?,
        Ok(false) => Zone::utc(),
        Err(e) => return Err(civil::Error::Io(path.to_owned(), e).into()),
    })
}

fn env(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stages(args: &[&str]) -> Vec<night::Stage> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let Some(Command::Night(options, _)) = parse_night(&args) else {
            panic!("not a night command: {args:?}");
        };
        options.stages
    }

    fn pass_args(args: &[&str]) -> Option<(night::Pass, Option<PathBuf>)> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        match parse(args)? {
            Command::MergePass(pass, config) => Some((pass, config)),
            _ => panic!("not a merge-pass command"),
        }
    }

    #[test]
    fn merge_pass_needs_out_and_takes_each_flag_at_most_once() {
        let pass = |out: &str, apply| night::Pass {
            out: PathBuf::from(out),
            apply,
        };
        assert_eq!(
            pass_args(&["merge-pass", "--out", "r.jsonl"]),
            Some((pass("r.jsonl", false), None))
        );
        assert_eq!(
            pass_args(&[
                "merge-pass",
                "--apply",
                "--config",
                "copy.toml",
                "--out",
                "r.jsonl"
            ]),
            Some((pass("r.jsonl", true), Some(PathBuf::from("copy.toml"))))
        );
        let refused: [&[&str]; 7] = [
            &["merge-pass"],
            &["merge-pass", "--apply"],
            &["merge-pass", "--out"],
            &["merge-pass", "--out", "a", "--out", "b"],
            &["merge-pass", "--out", "a", "--apply", "--apply"],
            &["merge-pass", "--out", "a", "--config", "x", "--config", "y"],
            &["merge-pass", "--out", "a", "--dry-run"],
        ];
        for args in refused {
            assert_eq!(pass_args(args), None, "{args:?}");
        }
    }

    #[test]
    fn night_runs_every_stage_by_default_and_stage_e_alone_on_request() {
        assert_eq!(
            stages(&[]),
            [
                night::Stage::Forget,
                night::Stage::Seedbed,
                night::Stage::History,
                night::Stage::Judge,
                night::Stage::Merge,
                night::Stage::DaySummary,
            ]
        );
        assert_eq!(stages(&["--stage", "e"]), [night::Stage::Merge]);
        assert_eq!(stages(&["--stage", "f"]), [night::Stage::DaySummary]);
        assert_eq!(
            stages(&["--dry-run", "--stage", "d,e"]),
            [night::Stage::Judge, night::Stage::Merge]
        );
    }
}
