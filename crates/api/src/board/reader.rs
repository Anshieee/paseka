//! The reading of the hive: its long-lived reader, else one run of its CLI, behind the kept
//! snapshot.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Board, CardRead, MAX_REPORT, card_id};

/// How long one snapshot is served before a background read refreshes it.
pub const FRESH: Duration = Duration::from_secs(15);

/// The longest one CLI run, or one answer of the reader, may take before it is killed.
pub const TIMEOUT: Duration = Duration::from_secs(20);

/// After the reader ended without one answer (a hive without `reader`, a broken install), the
/// CLI serves for this long before the reader is started again.
pub const READER_BACKOFF: Duration = Duration::from_secs(60);

/// The reader is stopped once nothing asked it for this long; the next request starts it again.
/// It takes about 50 MB, and the board is looked at a few times a day.
pub const QUIET: Duration = Duration::from_secs(10 * 60);

/// How long a reader whose stdin was closed may take to end by itself before it is killed.
const GRACE: Duration = Duration::from_secs(2);

/// The most bytes of stdout read (of one CLI run, or of one answer line of the reader).
pub const MAX_STDOUT: usize = 4 * 1024 * 1024;

/// The most bytes of stderr read.
pub const MAX_STDERR: usize = 16 * 1024;

/// Variables of the daemon's environment the CLI keeps; everything else is cleared.
pub const KEPT_ENV: [&str; 4] = ["PATH", "HOME", "LANG", "XDG_RUNTIME_DIR"];

const POLL: Duration = Duration::from_millis(20);

/// The hive's CLI as `[hive_mcp]` names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiveCli {
    /// `hive_mcp.hive_command` split on whitespace; the first word is an absolute path.
    pub argv: Vec<String>,
    /// `hive_mcp.hive_config`, absolute.
    pub config: PathBuf,
}

/// The board of the hive: its reader, else its CLI; one board read at a time, at most one per
/// [`FRESH`]; cards read in parallel.
pub struct Cli {
    inner: Arc<Inner>,
}

struct Inner {
    cli: HiveCli,
    fresh: Duration,
    reader: Reader,
    /// The last snapshot and when its read ended.
    cache: Mutex<Option<(Instant, Value)>>,
    /// Held for the whole of a board read: one at a time.
    run: Mutex<()>,
    /// Whether a background read is going.
    refreshing: Mutex<bool>,
    /// Held for a card read through the CLI (two Python processes of 30 to 40 MB under the
    /// unit's memory cap), never for one through the reader.
    cli_card: Mutex<()>,
}

impl Cli {
    /// The board of `cli`.
    pub fn new(cli: HiveCli) -> Self {
        Self::with_ages(cli, FRESH)
    }

    /// The board of `cli` with its snapshot fresh for `fresh`.
    pub fn with_ages(cli: HiveCli, fresh: Duration) -> Self {
        Self::with_timeouts(cli, fresh, TIMEOUT, QUIET)
    }

    /// The board of `cli` with its snapshot fresh for `fresh`, the reader's answers awaited for
    /// `timeout` and the reader stopped once nothing asked it for `quiet`.
    pub fn with_timeouts(
        cli: HiveCli,
        fresh: Duration,
        timeout: Duration,
        quiet: Duration,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                reader: Reader::new(cli.clone(), timeout, quiet),
                cli,
                fresh,
                cache: Mutex::new(None),
                run: Mutex::new(()),
                refreshing: Mutex::new(false),
                cli_card: Mutex::new(()),
            }),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Inner {
    /// The cached snapshot and its age.
    fn cached(&self) -> Option<(Duration, Value)> {
        lock(&self.cache)
            .as_ref()
            .map(|(at, value)| (at.elapsed(), value.clone()))
    }

    /// One read of the board `through` the reader or the CLI that stores its snapshot; a request
    /// that finds a read going waits for it and takes its snapshot when it is fresh.
    fn refresh(&self, through: Through) -> Result<Value, String> {
        let _run = lock(&self.run);
        if let Some((age, value)) = self.cached()
            && age < self.fresh
        {
            return Ok(value);
        }
        let answer = match through {
            Through::Reader => self.reader.ask(json!({"op": "board"})),
            Through::Cli => None,
        };
        let value = match answer {
            Some(Ok(Answer::Ok(value))) => value,
            Some(Ok(Answer::None)) => return Err("the hive's reader gave no board".into()),
            Some(Err(e)) => return Err(e),
            None => run(&self.cli)?,
        };
        *lock(&self.cache) = Some((Instant::now(), value.clone()));
        Ok(value)
    }
}

/// What a read of the board goes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Through {
    /// The reader, else the CLI.
    Reader,
    /// One run of the CLI: nobody asked for the board, so no reader is started for it.
    Cli,
}

/// Starts one background read of `inner`, which clears `refreshing` when it ends; whether it
/// started.
fn background(inner: Arc<Inner>, through: Through) -> bool {
    thread::Builder::new()
        .name("board-refresh".into())
        .spawn(move || {
            if let Err(e) = inner.refresh(through) {
                eprintln!("paseka-api: board: background refresh: {e}");
            }
            *lock(&inner.refreshing) = false;
        })
        .is_ok()
}

impl Cli {
    fn refresh_behind(&self, through: Through) {
        let mut refreshing = lock(&self.inner.refreshing);
        if !*refreshing {
            *refreshing = background(Arc::clone(&self.inner), through);
        }
    }

    /// A card through the CLI: `inspect <id> --json --no-github` and `file <id> REPORT.md`.
    fn cli_card(&self, id: &str) -> Result<Option<CardRead>, String> {
        let _one = lock(&self.inner.cli_card);
        let cli = &self.inner.cli;
        let inspect = match run_args(cli, &["inspect", id, "--json", "--no-github"]) {
            Ok(out) => serde_json::from_slice::<Value>(&out)
                .map_err(|e| format!("the hive's card is not JSON: {e}"))?,
            Err(Failure::Refused(line)) if line.ends_with("no such card") => return Ok(None),
            Err(Failure::Refused(line)) => return Err(format!("the hive's CLI failed: {line}")),
            Err(Failure::Other(e)) => return Err(e),
        };
        let limit = MAX_REPORT.to_string();
        // A card without REPORT.md (not run yet, or a report kept in the hive only) has none.
        let report = run_args(cli, &["file", id, "REPORT.md", "--limit", &limit])
            .ok()
            .and_then(|out| serde_json::from_slice::<Value>(&out).ok())
            .filter(|v| v["text"].is_string());
        Ok(Some(CardRead { inspect, report }))
    }
}

impl Board for Cli {
    fn snapshot(&self) -> Result<Value, String> {
        match self.inner.cached() {
            Some((age, value)) => {
                if age >= self.inner.fresh {
                    self.refresh_behind(Through::Reader);
                }
                Ok(value)
            }
            None => self.inner.refresh(Through::Reader),
        }
    }

    fn refreshing(&self) -> bool {
        *lock(&self.inner.refreshing)
    }

    fn age(&self) -> Option<Duration> {
        self.inner.cached().map(|(age, _)| age)
    }

    fn warm(&self) {
        if self.inner.cached().is_none() {
            self.refresh_behind(Through::Cli);
        }
    }

    fn card(&self, id: &str) -> Result<Option<CardRead>, String> {
        if !card_id(id) {
            return Ok(None);
        }
        let request = json!({"op": "card", "card": id, "report_limit": MAX_REPORT});
        match self.inner.reader.ask(request) {
            Some(Ok(Answer::Ok(mut read))) => {
                let report = Some(read["report"].take()).filter(|v| v["text"].is_string());
                let inspect = read["inspect"].take();
                if inspect.is_object() {
                    Ok(Some(CardRead { inspect, report }))
                } else {
                    Err("the hive's reader gave a card without its snapshot".into())
                }
            }
            Some(Ok(Answer::None)) => Ok(None),
            Some(Err(e)) => Err(e),
            None => self.cli_card(id),
        }
    }
}

/// One answer of the reader.
#[derive(Debug)]
enum Answer {
    /// `ok`: the value asked for.
    Ok(Value),
    /// `none`: the hive does not know the card.
    None,
}

/// What the reader's stdout thread hands a waiting request.
#[derive(Debug)]
enum Handed {
    /// The reader's answer.
    Answer(Answer),
    /// The reader's `error` line.
    Failed(String),
    /// The reader ended before it answered; the request goes to the CLI.
    Gone,
}

/// The hive's long-lived reader `<argv> reader` (hive-py `hive/reader.py`): one JSON request per
/// line on its stdin, one answer per line on its stdout, matched by `id`, several at once.
/// Started on the first read, stopped once nothing asked it for `quiet` and started again by the
/// next read, as after it ends by itself; while it cannot start or ends without one answer,
/// [`Reader::ask`] gives none and the CLI serves.
struct Reader {
    cli: HiveCli,
    timeout: Duration,
    quiet: Duration,
    slot: Arc<Slot>,
    next: AtomicU64,
    /// Until when the CLI serves instead (the reader ended without an answer).
    off_until: Arc<Mutex<Option<Instant>>>,
}

/// The running reader, if any.
#[derive(Default)]
struct Slot {
    proc: Mutex<Option<Proc>>,
    /// Told when a reader left the slot, for the thread that waits to stop it.
    left: Condvar,
}

struct Proc {
    child: Child,
    /// When the last request was sent to it.
    asked: Instant,
    stdin: ChildStdin,
    /// The requests sent and not answered yet.
    pending: Arc<Mutex<HashMap<u64, mpsc::Sender<Handed>>>>,
    /// Cleared by the stdout thread when the reader's stdout ends.
    alive: Arc<AtomicBool>,
}

impl Proc {
    fn stop(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Ends the reader by the end of its stdin, so that it closes the hive's store, and kills it
    /// when it has not ended after [`GRACE`].
    fn retire(self) {
        let Self {
            mut child, stdin, ..
        } = self;
        drop(stdin);
        let _ = wait(&mut child, GRACE);
    }
}

/// The thread that stops the reader `alive` belongs to once nothing asked it for `quiet` and
/// none of its answers is awaited; ends with that reader. It sleeps until that time and does not
/// wake for a request.
fn retire_when_quiet(slot: &Slot, alive: &Arc<AtomicBool>, quiet: Duration) {
    let mut held = lock(&slot.proc);
    let retired = loop {
        let Some(proc) = held.as_ref().filter(|p| Arc::ptr_eq(&p.alive, alive)) else {
            return;
        };
        let left = quiet.saturating_sub(proc.asked.elapsed());
        let wait = if !left.is_zero() {
            left
        } else if lock(&proc.pending).is_empty() {
            break held.take();
        } else {
            quiet.min(TIMEOUT)
        };
        held = slot
            .left
            .wait_timeout(held, wait)
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0;
    };
    // A request from here on starts another reader and does not wait for this one.
    drop(held);
    if let Some(proc) = retired {
        proc.retire();
    }
}

impl Reader {
    fn new(cli: HiveCli, timeout: Duration, quiet: Duration) -> Self {
        Self {
            cli,
            timeout,
            quiet,
            slot: Arc::default(),
            next: AtomicU64::new(1),
            off_until: Arc::new(Mutex::new(None)),
        }
    }

    /// The reader's answer to `request` (without `id`); none when the reader is not available, so
    /// the CLI serves this request.
    fn ask(&self, mut request: Value) -> Option<Result<Answer, String>> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        request["id"] = json!(id);
        let mut line = request.to_string();
        line.push('\n');
        let (tx, rx) = mpsc::channel();
        let (pending, alive) = {
            let mut slot = lock(&self.slot.proc);
            if let Some(p) = slot.take_if(|p| !p.alive.load(Ordering::Acquire)) {
                self.slot.left.notify_all();
                p.stop();
            }
            if slot.is_none() {
                *slot = Some(self.start()?);
            }
            let proc = slot.as_mut()?;
            proc.asked = Instant::now();
            lock(&proc.pending).insert(id, tx);
            if proc
                .stdin
                .write_all(line.as_bytes())
                .and_then(|()| proc.stdin.flush())
                .is_err()
            {
                if let Some(p) = slot.take() {
                    self.slot.left.notify_all();
                    p.stop();
                }
                return None;
            }
            (Arc::clone(&proc.pending), Arc::clone(&proc.alive))
        };
        match rx.recv_timeout(self.timeout) {
            Ok(Handed::Answer(answer)) => Some(Ok(answer)),
            Ok(Handed::Failed(e)) => Some(Err(e)),
            Ok(Handed::Gone) | Err(mpsc::RecvTimeoutError::Disconnected) => None,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                lock(&pending).remove(&id);
                // A reader that does not answer in time is stopped; the next read starts another.
                let mut slot = lock(&self.slot.proc);
                if let Some(p) = slot.take_if(|p| Arc::ptr_eq(&p.alive, &alive)) {
                    self.slot.left.notify_all();
                    p.stop();
                }
                Some(Err(format!(
                    "the hive's reader did not answer within {} s",
                    self.timeout.as_secs()
                )))
            }
        }
    }

    /// Starts the reader with its stdout and stderr threads and the one that stops it when it is
    /// quiet; none while it is off.
    fn start(&self) -> Option<Proc> {
        if lock(&self.off_until).is_some_and(|until| Instant::now() < until) {
            return None;
        }
        let mut command = command(&self.cli, &["reader"])
            .map_err(|e| eprintln!("paseka-api: board: {e}"))
            .ok()?;
        command.stdin(Stdio::piped());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(e) => {
                eprintln!("paseka-api: board: the hive's reader could not be started: {e}");
                *lock(&self.off_until) = Some(Instant::now() + READER_BACKOFF);
                return None;
            }
        };
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        };
        let pending: Arc<Mutex<HashMap<u64, mpsc::Sender<Handed>>>> = Arc::default();
        let alive = Arc::new(AtomicBool::new(true));
        let (p, a, off) = (
            Arc::clone(&pending),
            Arc::clone(&alive),
            Arc::clone(&self.off_until),
        );
        let started = thread::Builder::new()
            .name("hive-reader".into())
            .spawn(move || answers(stdout, &p, &a, &off))
            .is_ok();
        let _ = thread::Builder::new()
            .name("hive-reader-err".into())
            .spawn(move || {
                for line in BufReader::new(stderr.take(MAX_STDERR as u64)).lines() {
                    let Ok(line) = line else { break };
                    let line: String = line.chars().take(200).collect();
                    eprintln!("paseka-api: board: hive reader: {line}");
                }
            });
        // It waits for the slot, which the caller holds until the reader is in it.
        let (slot, watched, quiet) = (Arc::clone(&self.slot), Arc::clone(&alive), self.quiet);
        let started = started
            && thread::Builder::new()
                .name("hive-reader-quiet".into())
                .spawn(move || retire_when_quiet(&slot, &watched, quiet))
                .is_ok();
        let proc = Proc {
            child,
            asked: Instant::now(),
            stdin,
            pending,
            alive,
        };
        if started {
            Some(proc)
        } else {
            proc.stop();
            None
        }
    }
}

/// The reader's stdout thread: hands each answer to its request; at the end of stdout, hands
/// every waiting request [`Gone`] and, when the reader never answered, turns it off for
/// [`READER_BACKOFF`].
fn answers(
    stdout: std::process::ChildStdout,
    pending: &Mutex<HashMap<u64, mpsc::Sender<Handed>>>,
    alive: &AtomicBool,
    off_until: &Mutex<Option<Instant>>,
) {
    let mut out = BufReader::new(stdout);
    let mut answered = false;
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut out)
            .take(MAX_STDOUT as u64 + 1)
            .read_until(b'\n', &mut line)
        {
            Ok(0) | Err(_) => break,
            Ok(n) if n > MAX_STDOUT => {
                eprintln!("paseka-api: board: the hive's reader wrote a line longer than is read");
                break;
            }
            Ok(_) => {}
        }
        let Ok(mut v) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let Some(id) = v["id"].as_u64() else { continue };
        answered = true;
        let handed = if v.get("ok").is_some() {
            Handed::Answer(Answer::Ok(v["ok"].take()))
        } else if v["none"] == json!(true) {
            Handed::Answer(Answer::None)
        } else {
            let e = v["error"].as_str().unwrap_or("no answer").chars().take(300);
            Handed::Failed(format!(
                "the hive's reader failed: {}",
                e.collect::<String>()
            ))
        };
        if let Some(tx) = lock(pending).remove(&id) {
            let _ = tx.send(handed);
        }
    }
    alive.store(false, Ordering::Release);
    if !answered {
        eprintln!(
            "paseka-api: board: the hive's reader ended without an answer; the CLI serves for {} s",
            READER_BACKOFF.as_secs()
        );
        *lock(off_until) = Some(Instant::now() + READER_BACKOFF);
    }
    for (_, tx) in lock(pending).drain() {
        let _ = tx.send(Handed::Gone);
    }
}

/// Runs `<argv> board --json` with the environment cleared to [`KEPT_ENV`] and `HIVE_CONFIG`.
fn run(cli: &HiveCli) -> Result<Value, String> {
    let out = run_args(cli, &["board", "--json"]).map_err(|e| match e {
        Failure::Refused(line) => format!("the hive's CLI failed: {line}"),
        Failure::Other(e) => e,
    })?;
    serde_json::from_slice(&out).map_err(|e| format!("the hive's board is not JSON: {e}"))
}

/// Why a run of the CLI gave no output.
#[derive(Debug)]
enum Failure {
    /// It exited with an error; the last line it wrote to stderr.
    Refused(String),
    /// It could not be started, timed out or wrote too much.
    Other(String),
}

/// `<argv> <extra>` with the environment cleared to [`KEPT_ENV`] and `HIVE_CONFIG`, stdout and
/// stderr piped, stdin closed.
fn command(cli: &HiveCli, extra: &[&str]) -> Result<Command, String> {
    let (program, args) = cli
        .argv
        .split_first()
        .ok_or_else(|| "hive_mcp.hive_command is empty".to_owned())?;
    let mut command = Command::new(program);
    command
        .args(args)
        .args(extra)
        .env_clear()
        .env("HIVE_CONFIG", &cli.config)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in KEPT_ENV {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    Ok(command)
}

/// Runs `<argv> <args>` with the environment cleared to [`KEPT_ENV`] and `HIVE_CONFIG`; its
/// stdout of at most [`MAX_STDOUT`] bytes.
fn run_args(cli: &HiveCli, extra: &[&str]) -> Result<Vec<u8>, Failure> {
    let mut child = command(cli, extra)
        .map_err(Failure::Other)?
        .spawn()
        .map_err(|e| Failure::Other(format!("the hive's CLI could not be started: {e}")))?;
    let stdout = reader(child.stdout.take(), MAX_STDOUT);
    let stderr = reader(child.stderr.take(), MAX_STDERR);
    let status = wait(&mut child, TIMEOUT).map_err(Failure::Other)?;
    let out = stdout.join().unwrap_or_default();
    let err = stderr.join().unwrap_or_default();
    if out.len() > MAX_STDOUT {
        return Err(Failure::Other(
            "the hive's answer is larger than is read".into(),
        ));
    }
    if !status.success() {
        let last = String::from_utf8_lossy(&err)
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .chars()
            .take(200)
            .collect::<String>();
        return Err(Failure::Refused(format!("({status}) {last}")));
    }
    Ok(out)
}

fn reader<R: std::io::Read + Send + 'static>(
    pipe: Option<R>,
    cap: usize,
) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(pipe) = pipe {
            // One byte past the cap tells a too long output from one of exactly the cap.
            let _ = pipe
                .take(u64::try_from(cap).unwrap_or(u64::MAX).saturating_add(1))
                .read_to_end(&mut out);
        }
        out
    })
}

fn wait(child: &mut Child, timeout: Duration) -> Result<std::process::ExitStatus, String> {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "the hive's CLI did not finish within {} s",
                    timeout.as_secs()
                ));
            }
            Ok(None) => thread::sleep(POLL),
            Err(e) => return Err(format!("the hive's CLI: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hive CLI that counts its runs, takes `delay` seconds and prints `{"n": <run>}`.
    fn counting_cli(name: &str, delay: &str) -> HiveCli {
        let dir =
            std::env::temp_dir().join(format!("paseka-api-board-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("hive.sh");
        let count = dir.join("runs");
        std::fs::write(
            &script,
            format!(
                "[ \"$1\" = reader ] && exit 2; \
                 n=$(( $(cat {c} 2>/dev/null || echo 0) + 1 )); echo $n > {c}; sleep {delay}; \
                 printf '{{\"n\": %s}}' $n\n",
                c = count.display()
            ),
        )
        .unwrap();
        HiveCli {
            argv: vec!["/bin/sh".into(), script.display().to_string()],
            config: dir.join("hive.toml"),
        }
    }

    fn settle(board: &Cli) {
        let until = Instant::now() + Duration::from_secs(20);
        while board.refreshing() && Instant::now() < until {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(!board.refreshing(), "the background run did not end");
    }

    #[test]
    fn a_stale_board_is_served_at_once_and_refreshed_behind() {
        let board = Cli::with_ages(counting_cli("swr", "1"), Duration::ZERO);
        assert_eq!(board.snapshot().unwrap(), json!({"n": 1}));
        let started = Instant::now();
        assert_eq!(board.snapshot().unwrap(), json!({"n": 1}));
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "a stale snapshot waited for the CLI: {:?}",
            started.elapsed()
        );
        assert!(board.refreshing());
        // A second request while the run goes starts no other run.
        assert_eq!(board.snapshot().unwrap(), json!({"n": 1}));
        settle(&board);
        assert_eq!(board.snapshot().unwrap(), json!({"n": 2}));
        settle(&board);
    }

    #[test]
    fn an_old_board_is_served_at_once_and_warm_reads_the_first_one_behind() {
        let board = Cli::with_ages(counting_cli("old", "1"), Duration::ZERO);
        let started = Instant::now();
        board.warm();
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(board.refreshing() && board.age().is_none());
        settle(&board);
        // However old the snapshot is, the request does not wait for the hive.
        thread::sleep(Duration::from_millis(1100));
        let started = Instant::now();
        assert_eq!(board.snapshot().unwrap(), json!({"n": 1}));
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(board.age().unwrap() >= Duration::from_secs(1));
        settle(&board);
        assert_eq!(board.snapshot().unwrap(), json!({"n": 2}));
        settle(&board);
    }

    #[test]
    fn a_fresh_board_runs_the_cli_once() {
        let board = Cli::new(counting_cli("fresh", "0"));
        assert_eq!(board.snapshot().unwrap(), json!({"n": 1}));
        assert_eq!(board.snapshot().unwrap(), json!({"n": 1}));
        assert!(!board.refreshing());
    }

    #[test]
    fn the_cli_reads_a_card_with_inspect_and_file_and_knows_an_unknown_one() {
        let dir = std::env::temp_dir().join(format!("paseka-api-card-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("hive.sh");
        std::fs::write(
            &script,
            "#!/bin/sh
             case \"$*\" in
             'inspect h_0000abcd --json --no-github') printf '{\"card_id\":\"h_0000abcd\",\"card\":{\"title\":\"t\"}}' ;;
             'file h_0000abcd REPORT.md --limit 65536') printf '{\"text\":\"RESULT: done\",\"truncated\":false}' ;;
             'inspect h_00000bad --json --no-github') echo 'no such card' >&2; exit 1 ;;
             'inspect h_0000dead --json --no-github') echo 'database is locked' >&2; exit 1 ;;
             'inspect h_00000e00 --json --no-github') printf '{\"card_id\":\"h_00000e00\"}' ;;
             'file h_00000e00 REPORT.md --limit 65536') echo 'hive: REPORT.md: no such file' >&2; exit 2 ;;
             *) exit 9 ;;
             esac
",
        )
        .unwrap();
        let board = Cli::new(HiveCli {
            argv: vec!["/bin/sh".into(), script.display().to_string()],
            config: dir.join("hive.toml"),
        });
        let read = board.card("h_0000abcd").unwrap().unwrap();
        assert_eq!(read.inspect["card"]["title"], "t");
        assert_eq!(read.report.unwrap()["text"], "RESULT: done");
        assert_eq!(board.card("h_00000bad").unwrap(), None);
        assert_eq!(board.card("../x").unwrap(), None);
        let e = board.card("h_0000dead").unwrap_err();
        assert!(e.contains("database is locked"), "{e}");
        let bare = board.card("h_00000e00").unwrap().unwrap();
        assert_eq!(bare.report, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A hive whose `reader` answers board and card requests (a card `h_0000abcd` after 1 s, in
    /// the background, so two of them run at once) and counts its starts in `starts`.
    fn reader_hive(name: &str) -> (PathBuf, HiveCli) {
        let dir =
            std::env::temp_dir().join(format!("paseka-api-reader-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("hive.sh");
        std::fs::write(
            &script,
            r#"[ "$1" = reader ] || { echo "cli $*" >&2; exit 9; }
echo started >> "$(dirname "$HIVE_CONFIG")/starts"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed 's/.*"id":\([0-9]*\).*/\1/')
  case "$line" in
    *'"op":"board"'*) printf '{"id":%s,"ok":{"columns":{},"n":%s}}\n' "$id" "$id" ;;
    *'"card":"h_0000abcd"'*) (sleep 1; printf '{"id":%s,"ok":{"inspect":{"card_id":"h_0000abcd","card":{"title":"t"}},"report":{"text":"RESULT: done","truncated":false}}}\n' "$id") & ;;
    *'"card":"h_00000e00"'*) printf '{"id":%s,"ok":{"inspect":{"card_id":"h_00000e00"},"report":null}}\n' "$id" ;;
    *'"card":"h_0000dead"'*) printf '{"id":%s,"error":"OperationalError: disk I/O error"}\n' "$id" ;;
    *'"card":"h_0000beef"'*) exit 1 ;;
    *) printf '{"id":%s,"none":true}\n' "$id" ;;
  esac
done
wait
echo eof > "$(dirname "$HIVE_CONFIG")/ended"
"#,
        )
        .unwrap();
        let cli = HiveCli {
            argv: vec!["/bin/sh".into(), script.display().to_string()],
            config: dir.join("hive.toml"),
        };
        (dir, cli)
    }

    fn starts(dir: &std::path::Path) -> usize {
        std::fs::read_to_string(dir.join("starts"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    #[test]
    fn the_reader_is_started_once_and_reads_cards_in_parallel() {
        let (dir, cli) = reader_hive("once");
        let board = Arc::new(Cli::new(cli));
        assert_eq!(board.snapshot().unwrap()["n"], 1);
        let started = Instant::now();
        let both: Vec<_> = (0..2)
            .map(|_| {
                let board = Arc::clone(&board);
                thread::spawn(move || board.card("h_0000abcd").unwrap().unwrap())
            })
            .collect();
        for read in both {
            let read = read.join().unwrap();
            assert_eq!(read.inspect["card"]["title"], "t");
            assert_eq!(read.report.unwrap()["text"], "RESULT: done");
        }
        // No card waits for another: two reads of 1 s take about 1 s, not 2.
        assert!(
            started.elapsed() < Duration::from_millis(1800),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(board.card("h_00000e00").unwrap().unwrap().report, None);
        assert_eq!(board.card("h_00000bad").unwrap(), None);
        assert_eq!(board.card("../x").unwrap(), None);
        let e = board.card("h_0000dead").unwrap_err();
        assert!(e.contains("disk I/O error"), "{e}");
        assert_eq!(starts(&dir), 1, "one reader serves every read");
        // A reader that ends mid-request hands that request to the CLI, and the next read starts
        // a new reader.
        let e = board.card("h_0000beef").unwrap_err();
        assert!(e.contains("the hive's CLI failed"), "{e}");
        assert_eq!(board.card("h_00000bad").unwrap(), None);
        assert_eq!(starts(&dir), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reader_that_does_not_answer_in_time_is_stopped_and_started_again() {
        let (dir, cli) = reader_hive("slow");
        let board = Cli::with_timeouts(cli, FRESH, Duration::from_millis(300), QUIET);
        let e = board.card("h_0000abcd").unwrap_err();
        assert!(e.contains("did not answer"), "{e}");
        assert_eq!(board.card("h_00000bad").unwrap(), None);
        assert_eq!(starts(&dir), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Waits until `done`, at most 10 s.
    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let started = Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(10), "{what}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// The pid of the running reader of `board`.
    fn pid(board: &Cli) -> Option<u32> {
        lock(&board.inner.reader.slot.proc)
            .as_ref()
            .map(|p| p.child.id())
    }

    #[test]
    fn a_quiet_reader_is_stopped_and_the_next_read_starts_it_again() {
        let (dir, cli) = reader_hive("quiet");
        let quiet = Duration::from_millis(600);
        let board = Cli::with_timeouts(cli, Duration::ZERO, TIMEOUT, quiet);
        assert_eq!(board.snapshot().unwrap()["n"], 1);
        // Requests keep it past the time it would have been stopped after the first one.
        let started = Instant::now();
        while started.elapsed() < quiet * 2 {
            assert_eq!(board.card("h_00000bad").unwrap(), None);
            thread::sleep(quiet / 6);
        }
        assert_eq!(starts(&dir), 1);
        let first = pid(&board).unwrap();
        until("the reader was not stopped", || pid(&board).is_none());
        // It ended by itself at the end of its stdin, and was waited for.
        until("the reader is still there", || {
            !std::path::Path::new(&format!("/proc/{first}")).exists()
        });
        assert_eq!(std::fs::read_to_string(dir.join("ended")).unwrap(), "eof\n");
        // The kept snapshot is served without a start, and the read behind it starts a reader at
        // once: a quiet stop is no failure that leaves the CLI to serve.
        assert!(lock(&board.inner.reader.off_until).is_none());
        assert_eq!(board.snapshot().unwrap()["n"], 1);
        settle(&board);
        assert_eq!(starts(&dir), 2);
        assert_ne!(board.snapshot().unwrap()["n"], 1);
        settle(&board);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reader_that_still_owes_an_answer_is_not_quiet() {
        let (dir, cli) = reader_hive("owes");
        let board = Cli::with_timeouts(cli, FRESH, TIMEOUT, Duration::from_millis(200));
        // This card takes the reader 1 s.
        let read = board.card("h_0000abcd").unwrap().unwrap();
        assert_eq!(read.inspect["card"]["title"], "t");
        assert_eq!(starts(&dir), 1);
        until("the reader was not stopped", || pid(&board).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn warm_reads_the_first_board_without_a_reader() {
        let (dir, cli) = reader_hive("warm");
        let script = dir.join("hive.sh");
        let text = std::fs::read_to_string(&script).unwrap();
        let board = r#"[ "$1" = board ] && { printf '{"n":0}'; exit 0; }"#;
        std::fs::write(&script, format!("{board}\n{text}")).unwrap();
        let board = Cli::new(cli);
        board.warm();
        settle(&board);
        assert_eq!(board.snapshot().unwrap()["n"], 0);
        assert_eq!((starts(&dir), pid(&board)), (0, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_cli_runs_with_its_config_and_a_cleared_environment() {
        let dir = std::env::temp_dir().join(format!("paseka-api-board-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let script = dir.join("hive.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\n[ \"$1 $2\" = 'board --json' ] || exit 3\n[ -z \"$SECRET\" ] || exit 4\nprintf '{\"columns\":{},\"config\":\"%s\"}' \"$HIVE_CONFIG\"\n",
        )
        .unwrap();
        let cli = HiveCli {
            argv: vec!["/bin/sh".into(), script.display().to_string()],
            config: PathBuf::from("/etc/hive.toml"),
        };
        let board = Cli::new(cli);
        assert_eq!(board.snapshot().unwrap()["config"], "/etc/hive.toml");
        let failing = HiveCli {
            argv: vec![
                "/bin/sh".into(),
                "-c".into(),
                "echo oops >&2; exit 5".into(),
            ],
            config: PathBuf::from("/etc/hive.toml"),
        };
        let e = run(&failing).unwrap_err();
        assert!(e.contains("oops"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
