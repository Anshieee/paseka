//! `paseka-garden --version` prints the build identity.
//!
//! `paseka-garden serve [--config PATH]`: the garden daemon, the one process that opens the live
//! store (ADR-0047 section 2). Every failure to start is one stderr line: exit 2 when the config
//! is refused (no restart fixes it, ADR-0075), else exit 1, a producer key file that does not
//! exist yet included.
//!
//! `paseka-garden places import FILE [--dry-run] [--config PATH]`: a client of the daemon's socket
//! that writes a places file into the bed (ADR-0080 section 4). It prints one JSON object on
//! stdout: the report, exit 0; or an error, every refused line included, exit 1.
//!
//! `paseka-garden places search|add-candidate|verdict ...`: clients of the daemon's socket over the
//! bed (ADR-0080 section 7). Each prints one JSON object on stdout: the answer, exit 0; or an
//! error, exit 1, or exit 2 for arguments that form no command.
//!
//! `paseka-garden decisions export STORE`: writes the journal entries of the owner's decisions
//! already in the store file `STORE` (ADR-0178 section 10), after the upgrade every open does.
//! It prints one JSON object on stdout: the counts per kind and each decision without a stable
//! key, exit 0; or an error, exit 1.
//!
//! `paseka-garden decisions apply --from OLD_STORE NEW_STORE`: exports the journal of `OLD_STORE`
//! and performs each of its entries again in `NEW_STORE` (ADR-0178 section 10). It prints the
//! line `applied <n> present <n> pending <n> refused <n>` and one line per entry applied in part,
//! pending or refused on stdout, exit 0; a store failure is one stderr line, exit 1; bad arguments or a
//! missing store, exit 2.
//!
//! `paseka-garden owner namesakes STORE [--apply] [--max-facts N]`: lists the people, events,
//! visits and preferences named like the owner's entity in the store file `STORE` and, with
//! `--apply`, merges those with at most `N` (default 1) current facts into it
//! ([`namesakes::merge`]); the report and exit codes are in `README.md`.

#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use paseka_garden::embed::pipe::StartError;
use paseka_garden::embed::supervisor::Supervisor;
use paseka_garden::miss::Inbox;
use paseka_garden::namesakes;
use paseka_garden::places_cli;
use paseka_garden::places_import::{self, ImportError};
use paseka_garden::places_wire::Socket;
use paseka_garden::profile::Profile;
use paseka_garden::serve::{Server, Settings, TIMEOUT, bind, open};
use paseka_garden::store::{Store, StoreError};
use paseka_garden::worker::{self, Clock, SystemClock, Wake, Worker};
use serde_json::{Value, json};

const USAGE: &str = "\
usage: paseka-garden serve [--config PATH]
       paseka-garden --version
       paseka-garden places import FILE [--dry-run] [--config PATH]
       paseka-garden places search [--cuisine TERM]... [--near 'LAT, LON'] [--max-distance-m M]
           [--min-rating X] [--max-price-for-two X] [--status STATUS]... [--vibe WORDS]
           [--open-now --local-time YYYY-MM-DDTHH:MM] [--limit N] [--config PATH]
       paseka-garden places search --request JSON [--config PATH]
       paseka-garden places add-candidate NAME --source SOURCE [--attr KEY=VALUE]...
           [--checked-at UNIX] [--config PATH]
       paseka-garden places verdict (--id ID | --name NAME) --verdict -1|0|+1 --source-ref REF
           [--note TEXT] [--said-at UNIX] [--better-than ID] [--config PATH]
       paseka-garden decisions export STORE
       paseka-garden decisions apply --from OLD_STORE NEW_STORE
       paseka-garden owner namesakes STORE [--apply] [--max-facts N]
example: paseka-garden places search --cuisine noodles --near '0.5041, -25.0032' --limit 3
example: paseka-garden places add-candidate 'Tidepool Kitchen' --source fixture-delivery-app \\
           --attr 'address=Harbour Row 9' --attr cuisine=seafood
example: paseka-garden places verdict --name 'Tidepool Kitchen' --verdict +1 \\
           --source-ref chat:msg-9003 --note 'good chowder'
example: paseka-garden owner namesakes /srv/example/state/garden/garden.sqlite3 --apply
";

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if let [places, import, rest @ ..] = args.as_slice()
        && places == "places"
        && import == "import"
    {
        if let Some((file, dry_run, flag)) = import_args(rest) {
            return places_import(&file, dry_run, flag.as_deref());
        }
        let _ = std::io::stderr().write_all(USAGE.as_bytes());
        return ExitCode::from(2);
    }
    if let [places, sub, rest @ ..] = args.as_slice()
        && places == "places"
        && let Some(sub @ ("search" | "add-candidate" | "verdict")) = sub.to_str()
    {
        if rest.iter().any(|a| a == "--help" || a == "-h") {
            return help();
        }
        return places_command(sub, rest);
    }
    if let [decisions, export, store] = args.as_slice()
        && decisions == "decisions"
        && export == "export"
    {
        return export_decisions(Path::new(store));
    }
    if let [decisions, apply, rest @ ..] = args.as_slice()
        && decisions == "decisions"
        && apply == "apply"
    {
        if let [flag, old, new] = rest
            && flag == "--from"
        {
            return apply_decisions(Path::new(old), Path::new(new));
        }
        let _ = std::io::stderr().write_all(USAGE.as_bytes());
        return ExitCode::from(2);
    }
    if let [owner, sub, rest @ ..] = args.as_slice()
        && owner == "owner"
        && sub == "namesakes"
    {
        let Some((store, apply, max_facts)) = namesake_args(rest) else {
            let _ = std::io::stderr().write_all(USAGE.as_bytes());
            return ExitCode::from(2);
        };
        return owner_namesakes(&store, apply, max_facts);
    }
    let flag = match args.as_slice() {
        [command] if command == "serve" => None,
        [command, flag, path] if command == "serve" && flag == "--config" => {
            Some(PathBuf::from(path))
        }
        [flag] if flag == "--help" || flag == "-h" => return help(),
        [flag] if flag == "--version" => {
            return match writeln!(
                std::io::stdout(),
                "paseka-garden {}",
                paseka_contracts::BUILD_VERSION
            ) {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::from(1),
            };
        }
        _ => {
            let _ = std::io::stderr().write_all(USAGE.as_bytes());
            return ExitCode::from(2);
        }
    };
    let settings = match Settings::read(flag.as_deref()) {
        Ok(settings) => settings,
        Err(refusal) => {
            let _ = writeln!(std::io::stderr(), "garden: {refusal}");
            // A refused config is no failure a restart fixes; a producer key the inbox has not
            // created yet is (ADR-0075).
            return ExitCode::from(if refusal.lasting { 2 } else { 1 });
        }
    };
    let line = serve(&settings);
    let _ = writeln!(std::io::stderr(), "garden: {line}");
    ExitCode::from(1)
}

/// Prints the usage on stdout.
fn help() -> ExitCode {
    match std::io::stdout().lock().write_all(USAGE.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(1),
    }
}

/// The file, `--dry-run` and the `--config` path of `places import`, in any order.
fn import_args(args: &[OsString]) -> Option<(PathBuf, bool, Option<PathBuf>)> {
    let (mut file, mut dry_run, mut flag) = (None, false, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--dry-run" && !dry_run {
            dry_run = true;
        } else if arg == "--config" && flag.is_none() {
            flag = Some(PathBuf::from(args.next()?));
        } else if file.is_none() && !arg.to_string_lossy().starts_with("--") {
            file = Some(PathBuf::from(arg));
        } else {
            return None;
        }
    }
    Some((file?, dry_run, flag))
}

/// Checks the places file `file` and, unless `dry_run`, writes it through the socket of the
/// config `flag` names; prints the one JSON answer.
fn places_import(file: &Path, dry_run: bool, flag: Option<&Path>) -> ExitCode {
    let (code, value) = match import(file, dry_run, flag) {
        Ok((clean, report)) => (u8::from(!clean), report),
        Err(e) => (1, e.to_json()),
    };
    let mut out = std::io::stdout().lock();
    match writeln!(out, "{value}").and_then(|()| out.flush()) {
        Ok(()) => ExitCode::from(code),
        Err(_) => ExitCode::from(1),
    }
}

/// The report of the dry run or the write, and whether the daemon wrote every line.
fn import(file: &Path, dry_run: bool, flag: Option<&Path>) -> Result<(bool, Value), ImportError> {
    let failed = |m: String| ImportError::Failed(m);
    let text =
        std::fs::read_to_string(file).map_err(|e| failed(format!("{}: {e}", file.display())))?;
    let name = file
        .file_name()
        .ok_or_else(|| failed(format!("{}: no file name", file.display())))?
        .to_string_lossy();
    let plan = places_import::check(&text, &name, SystemClock.now())?;
    if dry_run {
        return Ok((true, plan.counts()));
    }
    let socket = paseka_garden::serve::socket(flag).map_err(failed)?;
    let written = places_import::write(&plan, &mut Socket(socket))?;
    Ok((written.refused.is_empty(), written.to_json()))
}

/// Runs the places command `sub` with `args` and prints its one JSON answer.
fn places_command(sub: &str, args: &[OsString]) -> ExitCode {
    let (code, line) = match places_cli::run(sub, args, SystemClock.now()) {
        Ok(line) => (0, line),
        Err(e) => (e.exit_code(), e.to_json().to_string()),
    };
    let mut out = std::io::stdout().lock();
    match writeln!(out, "{line}").and_then(|()| out.flush()) {
        Ok(()) => ExitCode::from(code),
        Err(_) => ExitCode::from(1),
    }
}

/// Writes the journal entries of the owner's decisions already in the existing store at `path`
/// and prints the one JSON report.
fn export_decisions(path: &Path) -> ExitCode {
    let exported = if path.is_file() {
        Store::open(path).and_then(|mut s| s.export_decisions())
    } else {
        Err(StoreError::NotFound(format!("store {}", path.display())))
    };
    let (code, value) = match exported {
        Ok(report) => (0, report.to_json()),
        Err(e) => (1, json!({"error": e.class(), "message": e.to_string()})),
    };
    let mut out = std::io::stdout().lock();
    match writeln!(out, "{value}").and_then(|()| out.flush()) {
        Ok(()) => ExitCode::from(code),
        Err(_) => ExitCode::from(1),
    }
}

/// Exports the journal of the existing store at `old`, performs its entries again in the
/// existing store at `new` and prints the count line and each entry left pending or refused.
fn apply_decisions(old: &Path, new: &Path) -> ExitCode {
    if let Some(missing) = [old, new].into_iter().find(|p| !p.is_file()) {
        let _ = writeln!(
            std::io::stderr(),
            "garden: store {}: not found",
            missing.display()
        );
        return ExitCode::from(2);
    }
    let applied = Store::open(old).and_then(|mut old| {
        let mut new = Store::open(new)?;
        new.apply_decisions(&mut old, SystemClock.now())
    });
    let report = match applied {
        Ok(report) => report,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "garden: {e}");
            return ExitCode::from(1);
        }
    };
    let mut out = std::io::stdout().lock();
    let written = report
        .lines()
        .iter()
        .try_for_each(|line| writeln!(out, "{line}"))
        .and_then(|()| out.flush());
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(1),
    }
}

/// The store, `--apply` and the `--max-facts` bound of `owner namesakes`, in any order.
fn namesake_args(args: &[OsString]) -> Option<(PathBuf, bool, usize)> {
    let (mut store, mut apply, mut max_facts) = (None, false, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--apply" && !apply {
            apply = true;
        } else if arg == "--max-facts" && max_facts.is_none() {
            max_facts = Some(args.next()?.to_str()?.parse::<usize>().ok()?);
        } else if store.is_none() && !arg.to_string_lossy().starts_with("--") {
            store = Some(PathBuf::from(arg));
        } else {
            return None;
        }
    }
    Some((store?, apply, max_facts.unwrap_or(namesakes::MAX_FACTS)))
}

/// Lists the owner's namesakes in the existing store at `path` and, with `apply`, merges those
/// with at most `max_facts` current facts into the owner; prints the report's lines.
fn owner_namesakes(path: &Path, apply: bool, max_facts: usize) -> ExitCode {
    if !path.is_file() {
        let _ = writeln!(
            std::io::stderr(),
            "garden: store {}: not found",
            path.display()
        );
        return ExitCode::from(2);
    }
    let run = Store::open(path)
        .and_then(|mut s| namesakes::merge(&mut s, max_facts, apply, SystemClock.now()));
    let run = match run {
        Ok(run) => run,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "garden: {e}");
            return ExitCode::from(1);
        }
    };
    let mut out = std::io::stdout().lock();
    let written = namesakes::lines(&run)
        .iter()
        .try_for_each(|line| writeln!(out, "{line}"))
        .and_then(|()| out.flush());
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(1),
    }
}

/// One loud stderr line: the daemon starts lexical-only because the model file is corrupted.
fn lexical_only(reason: &str) {
    let _ = writeln!(
        std::io::stderr(),
        "garden: embedder: starting lexical-only, dense down until the model file verifies \
         again: {reason}"
    );
}

/// Holds `helper` down, lexical-only, when the last check of the store found the model file
/// corrupted, until a check passes.
fn hold_after_a_failed_check(store: &Store, helper: &Supervisor) -> Result<(), StoreError> {
    if let Some((_, reason)) = store.model_checks()?.failed
        && !helper.is_corrupted()
    {
        lexical_only(&reason);
        helper.corrupt(&reason);
    }
    Ok(())
}

/// Starts the daemon with `settings` and serves until `accept` fails; the line saying why it
/// stopped.
fn serve(settings: &Settings) -> String {
    let wake = Arc::new(Wake::default());
    // The content check of the engine's weight file (ADR-0087 section 8), decided at every run.
    let (check, engine) = settings.embedder.as_ref().map_or((None, false), |e| {
        (Some((e.check(), e.model_file())), e.runs_engine())
    });
    let helper = match &settings.embedder {
        None => None,
        Some(embedder) => {
            let start = embedder.clone();
            let starter = move || start.start();
            match Supervisor::start(starter.clone(), Arc::clone(&wake)) {
                Ok(helper) => Some(Arc::new(helper)),
                // Only a corrupted weight file starts the daemon lexical-only; every other
                // refusal stops the start.
                Err(StartError::Corrupt(reason)) if engine => {
                    lexical_only(&reason);
                    Some(Arc::new(Supervisor::corrupted(
                        starter,
                        Arc::clone(&wake),
                        reason,
                    )))
                }
                Err(e) => return format!("embedder: {}: {e}", embedder.helper.display()),
            }
        }
    };
    let garden = match open(settings, helper.clone()) {
        Ok(garden) => garden,
        Err(e) => return format!("store {}: {e}", settings.store.display()),
    };
    if let Some(helper) = helper.as_ref().filter(|_| engine)
        && let Err(e) = hold_after_a_failed_check(garden.store(), helper)
    {
        return format!("store {}: {e}", settings.store.display());
    }
    let profile = settings
        .core
        .as_ref()
        .map(|core| Arc::new(Profile::new(core.file.clone(), core.char_limit)));
    if let Some(profile) = &profile
        && let Err(e) = profile.render(garden.store(), SystemClock.now())
    {
        return format!("core profile {}: {e}", profile.file().display());
    }
    let uid = rustix::process::geteuid().as_raw();
    let listener = match bind(&settings.socket, uid) {
        Ok(listener) => listener,
        Err(e) => return format!("{}: {e}", settings.socket.display()),
    };
    let inbox = Inbox::new(settings.inbox_socket.clone(), settings.producer_key.clone());
    let shared = garden
        .writer()
        .cloned()
        .ok_or_else(|| StoreError::Invalid("the garden shares no writer".into()));
    let background = match shared.and_then(|writer| {
        let worker = Worker::new(
            writer,
            settings.schedule,
            SystemClock,
            inbox,
            settings.second_level.source(),
            settings.api.edge,
        )?;
        let worker = match helper {
            Some(helper) => worker.with_helper(helper),
            None => worker,
        };
        let worker = match check {
            Some((check, look)) => worker.with_check(check).with_check_file(look),
            None => worker,
        };
        Ok(match &profile {
            Some(profile) => worker.with_profile(Arc::clone(profile)),
            None => worker,
        })
    }) {
        Ok(background) => background,
        Err(e) => return format!("store {}: {e}", settings.store.display()),
    };
    if let Err(e) = worker::spawn(background, Arc::clone(&wake)) {
        return format!("worker: {e}");
    }
    let mut out = std::io::stdout().lock();
    if let Err(e) = writeln!(out, "paseka-garden ready {}", settings.socket.display())
        .and_then(|()| out.flush())
    {
        return format!("stdout: {e}");
    }
    drop(out);
    let server = Server::new(garden, uid, TIMEOUT, wake, SystemClock);
    let mut server = match profile {
        Some(profile) => server.with_profile(profile),
        None => server,
    };
    let e = server.run(&listener);
    format!("accept: {e}")
}
