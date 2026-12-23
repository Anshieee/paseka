//! The hive series of the plugins' `[[schedule]]` (ADR-0129 section 9, amendment of 2026-11-30):
//! each schedule of an enabled plugin whose time is set becomes one recurring reminder card of
//! the hive, made and stopped through the hive's CLI (`hive_mcp.hive_command` with
//! `HIVE_CONFIG=hive_mcp.hive_config`, the keys `paseka-api` reads for the board). The hive
//! sends each reminder to the owner (ADR-0082, ADR-0100); the plugins have no timer of their own.

use std::io::{self, Read};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::Value;

/// The longest one CLI run may take before it is killed.
pub const TIMEOUT: Duration = Duration::from_secs(60);
/// The most bytes of stdout and of stderr read.
pub const MAX_OUTPUT: u64 = 64 * 1024;
/// Variables of the daemon's environment the CLI keeps; everything else is cleared.
pub const KEPT_ENV: [&str; 4] = ["PATH", "HOME", "LANG", "XDG_RUNTIME_DIR"];
/// The actor the host makes and stops its series as.
pub const ACTOR: &str = "paseka-plugins";
const POLL: Duration = Duration::from_millis(20);

/// The hive's CLI as `[hive_mcp]` names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiveCli {
    /// `hive_mcp.hive_command` split on whitespace; the first word is an absolute path.
    pub argv: Vec<String>,
    /// `hive_mcp.hive_config`, absolute.
    pub config: PathBuf,
}

/// The hive's CLI of `command` and `config`, both absolute; none when neither is set.
///
/// # Errors
/// Only one of them is set, or one is not absolute.
pub fn hive_cli(command: Option<&str>, config: Option<&str>) -> Result<Option<HiveCli>, String> {
    match (command, config) {
        (None, None) => Ok(None),
        (Some(command), Some(config)) => {
            let argv: Vec<String> = command.split_whitespace().map(str::to_owned).collect();
            if !argv.first().is_some_and(|p| p.starts_with('/')) {
                return Err("hive_mcp.hive_command must start with an absolute path".into());
            }
            if !config.starts_with('/') {
                return Err("hive_mcp.hive_config must be an absolute path".into());
            }
            Ok(Some(HiveCli {
                argv,
                config: PathBuf::from(config),
            }))
        }
        (Some(_), None) => Err("hive_mcp.hive_command is set without hive_mcp.hive_config".into()),
        (None, Some(_)) => Err("hive_mcp.hive_config is set without hive_mcp.hive_command".into()),
    }
}

/// One schedule the host keeps as a series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    /// The plugin.
    pub plugin: String,
    /// The schedule's id.
    pub schedule: String,
    /// Its five-field cron expression in the owner's time zone.
    pub cron: String,
    /// The card's title.
    pub title: String,
    /// The reminder's text, the words the owner gets.
    pub text: String,
    /// The plugin's tool whose answer the secretary sends with the reminder.
    pub tool: Option<String>,
}

/// The daily cron expression of `minutes` after midnight.
pub fn daily(minutes: u32) -> String {
    format!("{} {} * * *", minutes % 60, minutes / 60)
}

/// The monthly cron expression of `minutes` after midnight on day `day` of the month and the
/// `days` - 1 days after it; none unless `day` is 1 to 28 and `days` 1 to 7 (every month has the
/// days, so no month is skipped).
pub fn monthly(minutes: u32, day: u32, days: u32) -> Option<String> {
    if !(1..=28).contains(&day) || !(1..=7).contains(&days) {
        return None;
    }
    let list: Vec<String> = (day..day + days)
        .filter(|d| *d <= 31)
        .map(|d| d.to_string())
        .collect();
    Some(format!(
        "{} {} {} * *",
        minutes % 60,
        minutes / 60,
        list.join(",")
    ))
}

/// The CLI arguments that make the series of `wanted` in zone `tz` (the hive's `owner_tz` when
/// none) at Unix time `now`.
pub fn create_args(wanted: &Wanted, tz: Option<&str>, now: i64) -> Vec<String> {
    let goal = match &wanted.tool {
        Some(tool) => format!(
            "Plugin {plugin}, schedule {schedule}: when it falls due, claim it, call {tool} \
             and send the owner its answer in a few lines with the reminder's words \
             (reminder send --text); when the answer says ask: false, withdraw the reminder \
             with its why instead (reminder withdraw --reason); unclaimed, the hive sends the \
             words alone.",
            plugin = wanted.plugin,
            schedule = wanted.schedule,
        ),
        None => format!(
            "Plugin {plugin}, schedule {schedule}: remind the owner with these words.",
            plugin = wanted.plugin,
            schedule = wanted.schedule,
        ),
    };
    let mut args = vec![
        "create".to_owned(),
        format!("--title={}", wanted.title),
        format!("--goal={goal}"),
        "--step=1".to_owned(),
        format!("--source=plugin:{}", wanted.plugin),
        format!("--created-by={ACTOR}"),
        "--kind=series_run".to_owned(),
        format!("--cron={}", wanted.cron),
    ];
    if let Some(tz) = tz {
        args.push(format!("--tz={tz}"));
    }
    args.push(format!("--reminder={}", wanted.text));
    args.push(format!(
        "--idem=plugin:{}:{}:{now}",
        wanted.plugin, wanted.schedule
    ));
    args.push("--json".to_owned());
    args
}

/// Reads `pipe` to its end on a thread of its own, so that a full pipe never holds the child, and
/// answers its first [`MAX_OUTPUT`] bytes.
fn drain(mut pipe: impl Read + Send + 'static) -> JoinHandle<String> {
    thread::spawn(move || {
        let mut kept = Vec::new();
        let _ = pipe.by_ref().take(MAX_OUTPUT).read_to_end(&mut kept);
        let _ = io::copy(&mut pipe, &mut io::sink());
        String::from_utf8_lossy(&kept).into_owned()
    })
}

/// Runs the CLI with `args` (argv, never a shell, a cleared environment, [`TIMEOUT`]) and answers
/// its stdout.
///
/// # Errors
/// It cannot start, runs over [`TIMEOUT`] or exits non-zero: one line with its stderr.
pub fn run(cli: &HiveCli, args: &[String]) -> Result<String, String> {
    let (program, rest) = cli
        .argv
        .split_first()
        .ok_or_else(|| "hive_mcp.hive_command is empty".to_owned())?;
    let mut command = Command::new(program);
    command
        .args(rest)
        .args(args)
        .env_clear()
        .env("HIVE_CONFIG", &cli.config)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in KEPT_ENV {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let verb = args.first().map_or("", String::as_str);
    let mut child = command
        .spawn()
        .map_err(|e| format!("the hive's CLI {verb}: {e}"))?;
    let out = child.stdout.take().map(drain);
    let err = child.stderr.take().map(drain);
    let text = |pipe: Option<JoinHandle<String>>| {
        pipe.and_then(|read| read.join().ok()).unwrap_or_default()
    };
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "the hive's CLI {verb} ran over {} s",
                    TIMEOUT.as_secs()
                ));
            }
            Err(e) => return Err(format!("the hive's CLI {verb}: {e}")),
        }
    };
    if status.success() {
        Ok(text(out))
    } else {
        let why = text(err)
            .lines()
            .last()
            .unwrap_or("no stderr")
            .trim()
            .to_owned();
        Err(format!("the hive's CLI {verb} failed ({status}): {why}"))
    }
}

/// Makes the series of `wanted`; answers its card id.
///
/// # Errors
/// The CLI failed or answered no card id.
pub fn create(
    cli: &HiveCli,
    wanted: &Wanted,
    tz: Option<&str>,
    now: i64,
) -> Result<String, String> {
    let out = run(cli, &create_args(wanted, tz, now))?;
    let answer: Value = serde_json::from_slice(out.trim().as_bytes())
        .map_err(|_| "the hive's CLI create answered no JSON".to_owned())?;
    answer["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "the hive's CLI create answered no card id".to_owned())
}

/// Stops the series `card`: no new reminders. A card the hive does not know counts as stopped.
///
/// # Errors
/// The CLI failed for another reason.
pub fn stop(cli: &HiveCli, card: &str) -> Result<(), String> {
    match run(
        cli,
        &["stop".to_owned(), card.to_owned(), format!("--by={ACTOR}")],
    ) {
        Ok(_) => Ok(()),
        Err(e) if e.contains("unknown card") => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_over_the_pipes_size_does_not_hold_the_cli() {
        let cli = |script: &str| HiveCli {
            argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
            config: "/dev/null".into(),
        };
        let long = "yes out | head -c 300000; yes err | head -c 300000 >&2";
        let started = Instant::now();
        let out = run(&cli(long), &[]).unwrap();
        assert_eq!(out.len() as u64, MAX_OUTPUT);
        let failed = run(&cli(&format!("{long}; exit 3")), &[]).unwrap_err();
        assert!(failed.contains("failed"), "{failed}");
        assert!(started.elapsed() < TIMEOUT / 2);
    }

    #[test]
    fn the_hives_cli_and_the_series_arguments() {
        assert_eq!(hive_cli(None, None), Ok(None));
        let cli = hive_cli(
            Some("/usr/bin/python3  /opt/hive.py"),
            Some("/etc/hive.toml"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(cli.argv, ["/usr/bin/python3", "/opt/hive.py"]);
        assert!(hive_cli(Some("python3 hive.py"), Some("/c")).is_err());
        assert!(hive_cli(Some("/bin/hive"), None).is_err());
        assert_eq!(daily(21 * 60 + 30), "30 21 * * *");
        assert_eq!(daily(7 * 60 + 5), "5 7 * * *");
        assert_eq!(
            monthly(10 * 60, 27, 3).as_deref(),
            Some("0 10 27,28,29 * *")
        );
        assert_eq!(monthly(9 * 60 + 30, 1, 1).as_deref(), Some("30 9 1 * *"));
        assert_eq!(monthly(600, 28, 7).as_deref(), Some("0 10 28,29,30,31 * *"));
        assert_eq!(monthly(600, 0, 1), None);
        assert_eq!(monthly(600, 29, 1), None);
        assert_eq!(monthly(600, 27, 0), None);
        let wanted = Wanted {
            plugin: "nutrition".into(),
            schedule: "ask".into(),
            cron: daily(13 * 60),
            title: "Food: ask".into(),
            text: "What did you eat?".into(),
            tool: None,
        };
        let args = create_args(&wanted, Some("Asia/Nicosia"), 100);
        assert_eq!(args[0], "create");
        for want in [
            "--kind=series_run",
            "--cron=0 13 * * *",
            "--tz=Asia/Nicosia",
            "--reminder=What did you eat?",
            "--source=plugin:nutrition",
            "--created-by=paseka-plugins",
            "--idem=plugin:nutrition:ask:100",
            "--json",
        ] {
            assert!(args.contains(&want.to_owned()), "{want} not in {args:?}");
        }
    }
}
