//! The children of a run: restic, the `[[pre]]` commands and the command states (ADR-0118
//! sections 6 and 12.1). stdin is `/dev/null`, stdout is read in blocks until the reader stops,
//! and every child runs in a process group of its own, stopped at its timeout or when its output
//! cannot be read: SIGINT first, on which restic removes its lock, then SIGKILL.

use std::collections::VecDeque;
use std::io::{ErrorKind, PipeReader, Read};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::{Pid, PidfdFlags, Signal, kill_process_group, pidfd_open};

use crate::escape_controls;

/// How many of a child's last stderr lines are kept.
pub(crate) const KEEP: usize = 20;
/// The longest kept line, in characters.
pub(crate) const LINE_MAX: usize = 500;
/// The bytes of one line kept before its newline; the rest of a longer line is dropped.
const LINE_BYTES: usize = 64 << 10;
const BLOCK: usize = 64 << 10;
/// How long a child's process group has between SIGINT and SIGKILL.
const GRACE: Duration = Duration::from_secs(10);

/// Where a child's stderr goes.
pub(crate) enum Stderr {
    /// Into the stdout pipe, read with it.
    Merged,
    /// Into a pipe of its own; its last [`KEEP`] lines are kept.
    Kept,
}

/// How a child ended.
pub(crate) struct Ended {
    pub(crate) status: ExitStatus,
    /// Killed when its timeout passed.
    pub(crate) timed_out: bool,
    /// The error that stopped the reading of its stdout or stderr; it was killed then.
    pub(crate) unread: Option<std::io::Error>,
    /// The last lines of a [`Stderr::Kept`] stderr, escaped and clipped.
    pub(crate) stderr: VecDeque<String>,
}

/// Runs `command`, giving each block of its stdout to `sink` until `sink` returns false or the
/// output ends, then waits for it. At `timeout` the reading stops and its process group is
/// stopped by [`stop`], also while a process outside the group still holds a pipe.
///
/// # Errors
/// A pipe or the child cannot be made, or the child cannot be waited for.
pub(crate) fn run(
    command: Command,
    stderr: &Stderr,
    timeout: Option<Duration>,
    sink: impl FnMut(&[u8]) -> bool,
) -> std::io::Result<Ended> {
    run_reading(command, stderr, timeout, sink, Read::read)
}

/// [`run`] with the pipes read by `read`.
fn run_reading(
    mut command: Command,
    stderr: &Stderr,
    timeout: Option<Duration>,
    mut sink: impl FnMut(&[u8]) -> bool,
    mut read: impl FnMut(&mut PipeReader, &mut [u8]) -> std::io::Result<usize>,
) -> std::io::Result<Ended> {
    let (reader, writer) = std::io::pipe()?;
    let err_reader = match stderr {
        Stderr::Merged => {
            command.stderr(writer.try_clone()?);
            None
        }
        Stderr::Kept => {
            let (reader, writer) = std::io::pipe()?;
            command.stderr(writer);
            Some(reader)
        }
    };
    // A shell's children hold the pipes too; a kill has to end them with it.
    command.stdout(writer).stdin(Stdio::null()).process_group(0);
    let deadline = timeout.and_then(|timeout| Instant::now().checked_add(timeout));
    let mut child = command.spawn()?;
    drop(command);
    let pid = Pid::from_child(&child);
    // Readable once the child exits, so that a child that closed its pipes still meets its
    // deadline.
    let exit = match deadline
        .map(|_| pidfd_open(pid, PidfdFlags::empty()))
        .transpose()
    {
        Ok(exit) => exit,
        Err(e) => {
            stop(pid, GRACE);
            child.wait()?;
            return Err(e.into());
        }
    };
    let mut watch = Watch {
        out: Some(reader),
        err: err_reader,
        exit,
        lines: Lines::default(),
        kept: VecDeque::new(),
    };
    let (timed_out, unread) = match watch.pump(deadline, &mut sink, &mut read) {
        None => (false, None),
        Some(Stop::TimedOut) => (true, None),
        Some(Stop::Unread(e)) => (false, Some(e)),
    };
    if timed_out || unread.is_some() {
        stop(pid, GRACE);
    }
    let Watch {
        out,
        err,
        exit,
        lines,
        mut kept,
    } = watch;
    // A process outside the group may still hold the pipes; the wait must not depend on it.
    drop((out, err, exit));
    let status = child.wait()?;
    lines.finish(|line| keep(&mut kept, line));
    Ok(Ended {
        status,
        timed_out,
        unread,
        stderr: kept,
    })
}

/// The open pipes of a child and, while it runs under a deadline, its pidfd.
struct Watch {
    out: Option<PipeReader>,
    err: Option<PipeReader>,
    exit: Option<OwnedFd>,
    lines: Lines,
    kept: VecDeque<String>,
}

/// Why [`Watch::pump`] stopped before the pipes ended and the child exited.
enum Stop {
    TimedOut,
    Unread(std::io::Error),
}

/// Which pipe or event a poll entry is.
#[derive(Clone, Copy)]
enum Slot {
    Out,
    Err,
    Exit,
}

impl Watch {
    /// Reads the pipes until both end and the child exits, or until `deadline` or a failed read.
    fn pump(
        &mut self,
        deadline: Option<Instant>,
        sink: &mut impl FnMut(&[u8]) -> bool,
        read: &mut impl FnMut(&mut PipeReader, &mut [u8]) -> std::io::Result<usize>,
    ) -> Option<Stop> {
        let mut block = vec![0u8; BLOCK];
        while self.out.is_some() || self.err.is_some() || self.exit.is_some() {
            let wait = match deadline {
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Some(Stop::TimedOut);
                    }
                    Timespec::try_from(left).ok()
                }
                None => None,
            };
            let ready = match self.ready(wait.as_ref()) {
                Ok(ready) => ready,
                Err(e) => return Some(Stop::Unread(e.into())),
            };
            for slot in ready {
                let reader = match slot {
                    Slot::Out => self.out.as_mut(),
                    Slot::Err => self.err.as_mut(),
                    Slot::Exit => {
                        self.exit = None;
                        continue;
                    }
                };
                let Some(reader) = reader else { continue };
                let n = match read(reader, &mut block) {
                    Ok(n) => n,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => return Some(Stop::Unread(e)),
                };
                match slot {
                    Slot::Out if n == 0 || !sink(&block[..n]) => self.out = None,
                    Slot::Err if n == 0 => self.err = None,
                    Slot::Err => {
                        let kept = &mut self.kept;
                        self.lines.feed(&block[..n], |line| keep(kept, line));
                    }
                    Slot::Out | Slot::Exit => {}
                }
            }
        }
        None
    }

    /// The open pipes and events that are ready within `wait`, none when a signal came first.
    fn ready(&self, wait: Option<&Timespec>) -> Result<Vec<Slot>, Errno> {
        let mut slots = Vec::with_capacity(3);
        let mut fds = Vec::with_capacity(3);
        for (slot, fd) in [
            (Slot::Out, self.out.as_ref().map(AsFd::as_fd)),
            (Slot::Err, self.err.as_ref().map(AsFd::as_fd)),
            (Slot::Exit, self.exit.as_ref().map(AsFd::as_fd)),
        ] {
            if let Some(fd) = fd {
                slots.push(slot);
                fds.push(PollFd::from_borrowed_fd(fd, PollFlags::IN));
            }
        }
        match poll(&mut fds, wait) {
            Ok(_) => {}
            Err(Errno::INTR) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        }
        Ok(slots
            .into_iter()
            .zip(&fds)
            .filter(|(_, fd)| !fd.revents().is_empty())
            .map(|(slot, _)| slot)
            .collect())
    }
}

/// Stops the process group of the unreaped child `pid`; until it is reaped its pid, and so its
/// group, cannot be another process's. SIGINT first, on which restic, since 0.16, removes its
/// repository lock and exits (it handles SIGTERM only since 0.17), and a shell ends; then, once
/// the child has exited or `grace` has passed, SIGKILL of the group for whatever is left. A child
/// killed outright leaves its lock in the repository (issue #920). A group already gone is no
/// error.
fn stop(pid: Pid, grace: Duration) {
    if kill_process_group(pid, Signal::INT).is_ok()
        && let Ok(exit) = pidfd_open(pid, PidfdFlags::empty())
    {
        let until = Instant::now().checked_add(grace);
        loop {
            let left = until.map_or(Duration::ZERO, |until| {
                until.saturating_duration_since(Instant::now())
            });
            let Ok(wait) = Timespec::try_from(left) else {
                break;
            };
            let mut fds = [PollFd::from_borrowed_fd(exit.as_fd(), PollFlags::IN)];
            // Readable once the child exits; zero ready at the end of the grace.
            if poll(&mut fds, Some(&wait)) != Err(Errno::INTR) {
                break;
            }
        }
    }
    let _ = kill_process_group(pid, Signal::KILL);
}

/// Keeps `line` escaped and clipped among the last [`KEEP`] lines.
fn keep(kept: &mut VecDeque<String>, line: &[u8]) {
    if kept.len() == KEEP {
        kept.pop_front();
    }
    kept.push_back(printable(line));
}

/// Splits blocks of output into lines without their newline, at most [`LINE_BYTES`] each.
#[derive(Default)]
pub(crate) struct Lines {
    line: Vec<u8>,
}

impl Lines {
    /// Gives `each` every line `bytes` completes.
    pub(crate) fn feed(&mut self, mut bytes: &[u8], mut each: impl FnMut(&[u8])) {
        while let Some(at) = bytes.iter().position(|&b| b == b'\n') {
            self.push(&bytes[..at]);
            each(&self.line);
            self.line.clear();
            bytes = &bytes[at + 1..];
        }
        self.push(bytes);
    }

    /// Gives `each` the last line when the output did not end with a newline.
    pub(crate) fn finish(self, mut each: impl FnMut(&[u8])) {
        if !self.line.is_empty() {
            each(&self.line);
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        let room = LINE_BYTES.saturating_sub(self.line.len());
        self.line.extend_from_slice(&bytes[..bytes.len().min(room)]);
    }
}

/// `line` as one output line: lossy UTF-8, controls escaped, cut to [`LINE_MAX`] characters.
pub(crate) fn printable(line: &[u8]) -> String {
    escape_controls(&String::from_utf8_lossy(line))
        .chars()
        .take(LINE_MAX)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;

    use super::*;

    /// `command` run with every read of its output failing.
    fn unread(command: Command) -> Ended {
        run_reading(
            command,
            &Stderr::Merged,
            None,
            |_| true,
            |_, _| Err(std::io::Error::other("synthetic read error")),
        )
        .expect("run")
    }

    /// A restic stopped at a read error or its timeout gets SIGINT, on which it removes its
    /// repository lock, before any SIGKILL (issue #920); this one records the signals it gets.
    #[test]
    fn a_stopped_child_gets_sigint_first_and_ends_on_its_own() {
        let signals =
            std::env::temp_dir().join(format!("paseka-backup-signals-{}", std::process::id()));
        let _ = std::fs::remove_file(&signals);
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "trap 'echo INT >> \"$0\"; exit 130' INT; trap 'echo TERM >> \"$0\"; exit 143' TERM; \
             echo restic output; while :; do sleep 0.05; done",
        ]);
        command.arg(&signals);

        let ended = unread(command);

        let got = std::fs::read_to_string(&signals).unwrap_or_default();
        let _ = std::fs::remove_file(&signals);
        assert_eq!((got.as_str(), ended.status.code()), ("INT\n", Some(130)));
    }

    /// A group that outlives the SIGINT by its grace is killed.
    #[test]
    fn a_child_that_ignores_sigint_is_killed_after_the_grace() {
        let mut child = Command::new("sh")
            .args(["-c", "trap '' INT; while :; do sleep 0.05; done"])
            .process_group(0)
            .spawn()
            .expect("spawn");
        let started = Instant::now();
        // Give the shell the time to set its trap.
        std::thread::sleep(Duration::from_millis(200));

        stop(Pid::from_child(&child), Duration::from_millis(300));

        let status = child.wait().expect("wait");
        assert_eq!(status.signal(), Some(Signal::KILL.as_raw()));
        assert!(started.elapsed() >= Duration::from_millis(500));
    }

    #[test]
    fn a_failed_read_stops_and_reaps_the_child_that_still_writes() {
        let mut command = Command::new("sh");
        command.args(["-c", "while :; do echo restic output; done"]);
        let ended = run_reading(
            command,
            &Stderr::Merged,
            None,
            |_| true,
            |_, _| Err(std::io::Error::other("synthetic read error")),
        )
        .expect("run");
        assert_eq!(
            ended.unread.map(|e| e.to_string()).as_deref(),
            Some("synthetic read error")
        );
        assert_eq!(ended.status.signal(), Some(Signal::INT.as_raw()));
    }
}
