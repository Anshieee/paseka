//! `paseka-priv serve` as the test's own user on a temp policy, socket and audit file, driven by
//! the `paseka-priv` client and by raw requests (ADR-0073).

use std::fmt::Write as _;
use std::fs;
use std::io::{self, BufRead, BufReader, IoSlice, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use paseka_priv::policy;
use rustix::io::Errno;
use rustix::process::{Pid, Resource, Rlimit, prlimit};
use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_paseka-priv");

fn uid() -> u32 {
    rustix::process::getuid().as_raw()
}

/// The longest base a `Dir` is made under: with its name and a socket file name the path stays
/// within the 107 bytes a Unix socket path may have.
const MAX_BASE: usize = 48;

/// A fresh directory 0700, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        Self::under(&std::env::temp_dir())
    }

    /// Under `base`, or under `/tmp` when `base` is longer than `MAX_BASE`.
    fn under(base: &Path) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let base = if base.as_os_str().len() <= MAX_BASE {
            base
        } else {
            Path::new("/tmp")
        };
        let path = base.join(format!(
            "paseka-priv-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).expect("temp dir");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("chmod");
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn policy_text(dir: &Path, allowed: u32) -> String {
    let touched = dir.join("touched");
    format!(
        r#"allowed_uids = [{allowed}]

[[command]]
id = "echo"
argv = ["/bin/echo", "hello"]

[[command]]
id = "echo-arg"
argv = ["/bin/echo", "value={{arg}}"]
arg = ["a", "b"]

[[command]]
id = "sleep"
argv = ["/bin/sleep", "30"]
timeout_s = 1

[[command]]
id = "slow"
argv = ["/bin/sleep", "30"]

[[command]]
id = "yes"
argv = ["/usr/bin/yes"]
max_output_bytes = 1000

[[command]]
id = "fail"
argv = ["/bin/ls", "/nonexistent-paseka-priv"]

[[command]]
id = "missing"
argv = ["/nonexistent/paseka-priv-program"]

[[command]]
id = "touch"
argv = ["/usr/bin/touch", "{touched}"]
"#,
        touched = touched.display()
    )
}

/// Writes `text` as the policy file of `dir`, mode 0644.
fn write_policy(dir: &Path, text: &str) -> PathBuf {
    let policy = dir.join("priv.toml");
    fs::write(&policy, text).expect("policy");
    fs::set_permissions(&policy, fs::Permissions::from_mode(0o644)).expect("chmod");
    policy
}

struct Daemon {
    dir: Dir,
    child: Child,
    log: Arc<Mutex<Vec<String>>>,
}

impl Daemon {
    fn socket(&self) -> PathBuf {
        self.dir.0.join("priv.sock")
    }

    fn audit(&self) -> PathBuf {
        self.dir.0.join("audit.jsonl")
    }

    fn start(allowed: u32) -> Self {
        Self::start_with(allowed, |_| String::new())
    }

    /// Starts on the base policy followed by `extra`'s commands for the daemon's directory.
    fn start_with(allowed: u32, extra: impl Fn(&Path) -> String) -> Self {
        let dir = Dir::new();
        let policy = write_policy(&dir.0, &(policy_text(&dir.0, allowed) + &extra(&dir.0)));
        Self::start_in(dir, &policy)
    }

    /// Starts on `policy` with the socket and the audit file in `dir`.
    fn start_in(dir: Dir, policy: &Path) -> Self {
        let mut child = serve(&dir.0, policy).spawn().expect("spawn serve");
        let log = Arc::new(Mutex::new(Vec::new()));
        let stderr = child.stderr.take().expect("stderr");
        let (tx, rx) = std::sync::mpsc::channel();
        let sink = Arc::clone(&log);
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if line.starts_with("paseka-priv: ready: ") {
                    let _ = tx.send(());
                }
                sink.lock().expect("log").push(line);
            }
        });
        if rx.recv_timeout(Duration::from_secs(10)).is_err() {
            let _ = child.kill();
            panic!("no ready line: {:?}", log.lock().expect("log"));
        }
        Self { dir, child, log }
    }

    fn client(&self, args: &[&str]) -> Output {
        Command::new(BIN)
            .arg("--socket")
            .arg(self.socket())
            .args(args)
            .output()
            .expect("client")
    }

    fn client_to(&self, args: &[&str], stdout: impl Into<Stdio>) -> Output {
        Command::new(BIN)
            .arg("--socket")
            .arg(self.socket())
            .args(args)
            .stdout(stdout)
            .output()
            .expect("client")
    }

    fn audit_lines(&self) -> Vec<Value> {
        fs::read_to_string(self.audit())
            .expect("audit file")
            .lines()
            .map(|l| serde_json::from_str(l).expect("audit line is JSON"))
            .collect()
    }

    fn last_audit(&self) -> Value {
        self.audit_lines().pop().expect("an audit line")
    }

    /// The audit lines the daemon has written to its stderr so far.
    fn logged_audits(&self) -> Vec<Value> {
        let log = self.log.lock().expect("log");
        log.iter()
            .filter_map(|l| serde_json::from_str(l.strip_prefix("paseka-priv: audit ")?).ok())
            .collect()
    }

    /// Sends raw bytes and returns the reply header.
    fn raw(&self, bytes: &[u8]) -> Value {
        let mut s = UnixStream::connect(self.socket()).expect("connect");
        let _ = s.write_all(bytes);
        let mut reply = String::new();
        BufReader::new(s).read_line(&mut reply).expect("reply");
        serde_json::from_str(&reply).expect("reply JSON")
    }
}

/// Sends `bytes` with `fds`, at most two, as `SCM_RIGHTS` descriptors; the reply header and what
/// follows it.
fn raw_with(socket: &Path, bytes: &[u8], fds: &[BorrowedFd<'_>]) -> (Value, Vec<u8>) {
    let mut s = UnixStream::connect(socket).expect("connect");
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(2))];
    let mut control = rustix::net::SendAncillaryBuffer::new(&mut space);
    assert!(control.push(rustix::net::SendAncillaryMessage::ScmRights(fds)));
    let sent = rustix::net::sendmsg(
        &s,
        &[IoSlice::new(bytes)],
        &mut control,
        rustix::net::SendFlags::empty(),
    )
    .expect("sendmsg");
    assert_eq!(sent, bytes.len());
    let mut reply = Vec::new();
    s.read_to_end(&mut reply).expect("reply");
    let end = reply.iter().position(|&b| b == b'\n').expect("header line") + 1;
    let rest = reply.split_off(end);
    (serde_json::from_slice(&reply).expect("reply JSON"), rest)
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn serve(dir: &Path, policy: &Path) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.arg("serve")
        .arg("--policy")
        .arg(policy)
        .arg("--socket")
        .arg(dir.join("priv.sock"))
        .arg("--audit")
        .arg(dir.join("audit.jsonl"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    cmd
}

/// Polls `ready` every 20 ms; panics with `what` when it does not hold within 10 s.
fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < until, "{what} within 10 s");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn assert_refused(out: &Output, reason: &str) {
    assert_eq!(out.status.code(), Some(77), "{}", stderr(out));
    assert_eq!(stderr(out), format!("paseka-priv: refused: {reason}\n"));
    assert_eq!(out.stdout.len(), 0);
}

#[test]
fn a_dir_under_a_long_temp_dir_still_holds_a_socket() {
    let long = PathBuf::from(format!("/{}", "t".repeat(199)));
    let dir = Dir::under(&long);
    let socket = dir.0.join("priv.sock");
    assert!(socket.as_os_str().len() < 107, "{}", socket.display());
    let mode = fs::metadata(&dir.0).expect("dir").permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    UnixListener::bind(&socket).expect("bind the socket");
}

#[test]
fn runs_a_listed_command_and_audits_it() {
    let d = Daemon::start(uid());
    let out = d.client(&["run", "echo"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(out.stdout, b"hello\n");
    let a = d.last_audit();
    assert_eq!(a["decision"], "ok");
    assert_eq!(a["op"], "run");
    assert_eq!(a["id"], "echo");
    assert_eq!(a["args"], serde_json::json!([]));
    assert_eq!(a["uid"], uid());
    assert_eq!(a["gid"], rustix::process::getgid().as_raw());
    assert!(a["pid"].as_i64().is_some_and(|p| p > 0));
    assert!(
        a.get("unit").is_some(),
        "unit key, null when the peer has none"
    );
    assert_eq!(a["exit"], 0);
    assert_eq!(a["signal"], Value::Null);
    assert_eq!(a["timed_out"], false);
    assert_eq!(a["stdout_bytes"], 6);
    assert_eq!(a["stderr_bytes"], 0);
    assert_eq!(a["truncated"], false);
    assert!(a["duration_ms"].as_u64().is_some());
    let time = a["time"].as_str().expect("time");
    assert!(
        time.len() == 24 && time.ends_with('Z') && time.as_bytes()[10] == b'T',
        "{time}"
    );
    let mode = fs::metadata(d.audit()).expect("audit").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let sock = fs::metadata(d.socket())
        .expect("socket")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(sock, 0o666);
    // The same line on stderr, for the journal; the log thread may not have read it yet.
    let in_log = || d.logged_audits().contains(&a);
    wait_until(&format!("{a} in the daemon's stderr"), in_log);

    let out = d.client(&["run", "echo-arg", "b"]);
    assert_eq!(
        (out.status.code(), out.stdout.as_slice()),
        (Some(0), &b"value=b\n"[..])
    );
    assert_eq!(d.last_audit()["args"], serde_json::json!(["b"]));
    let out = d.client(&["run", "fail"]);
    assert_eq!(out.status.code(), Some(2), "the child's exit code");
    assert!(!out.stderr.is_empty(), "the child's stderr");
}

#[test]
fn refuses_ids_and_arguments_off_the_policy() {
    let d = Daemon::start(uid());
    for (args, reason) in [
        (&["run", "nope"][..], "unknown_command"),
        (&["run", "echo-arg", "c"], "bad_argument"),
        (&["run", "echo-arg"], "bad_argument"),
        (&["run", "echo-arg", "a", "b"], "bad_argument"),
        (&["run", "echo", "x"], "bad_argument"),
        (&["run", "echo-arg", "a; id"], "bad_argument"),
        (&["run", "missing"], "exec_failed"),
    ] {
        let out = d.client(args);
        assert_refused(&out, reason);
        let a = d.last_audit();
        assert_eq!(a["decision"], format!("refused:{reason}"), "{args:?}");
        assert_eq!(a["id"], args[1]);
        assert_eq!(a["exit"], Value::Null);
    }
    assert_eq!(d.audit_lines().len(), 7, "one line per call");
}

#[test]
fn lists_the_calls() {
    let d = Daemon::start(uid());
    let out = d.client(&["list"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).expect("utf-8");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "paseka-priv run echo");
    assert_eq!(
        lines[1..3],
        ["paseka-priv run echo-arg a", "paseka-priv run echo-arg b"]
    );
    assert_eq!(lines.len(), 9);
    let a = d.last_audit();
    assert_eq!(
        (a["op"].as_str(), a["decision"].as_str()),
        (Some("list"), Some("ok"))
    );
}

#[test]
fn kills_at_the_timeout_and_cuts_at_the_cap() {
    let d = Daemon::start(uid());
    let started = Instant::now();
    let out = d.client(&["run", "sleep"]);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(out.status.code(), Some(128 + 15), "{}", stderr(&out));
    assert!(stderr(&out).contains("paseka-priv: timed out"));
    let a = d.last_audit();
    assert_eq!(
        (a["timed_out"].as_bool(), a["signal"].as_i64()),
        (Some(true), Some(15))
    );
    assert!(a["duration_ms"].as_u64().is_some_and(|ms| ms >= 1000));

    let out = d.client(&["run", "yes"]);
    assert_eq!(out.stdout.len(), 1000);
    assert!(stderr(&out).contains("paseka-priv: output truncated"));
    assert_eq!(
        out.status.code(),
        Some(128 + 13),
        "SIGPIPE once the pipe is closed"
    );
    let a = d.last_audit();
    assert_eq!(
        (a["truncated"].as_bool(), a["stdout_bytes"].as_u64()),
        (Some(true), Some(1000))
    );
}

/// The pid of a child of `parent` whose cmdline is `cmdline`, if one runs now.
fn child_with(parent: u32, cmdline: &[u8]) -> Option<i32> {
    fs::read_dir("/proc")
        .expect("proc")
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .find(|pid| {
            // Field 4 of `stat`, after the parenthesised command name, is the parent's pid.
            let ppid = fs::read_to_string(format!("/proc/{pid}/stat"))
                .ok()
                .and_then(|s| {
                    s.rsplit_once(')')?
                        .1
                        .split_whitespace()
                        .nth(1)?
                        .parse::<u32>()
                        .ok()
                });
            ppid == Some(parent)
                && fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| c == cmdline)
        })
}

#[test]
fn one_command_at_a_time() {
    let d = Daemon::start(uid());
    let mut first = Command::new(BIN)
        .arg("--socket")
        .arg(d.socket())
        .args(["run", "slow"])
        .stdout(Stdio::null())
        .spawn()
        .expect("first");
    // The first holds the lock once the daemon's own child runs; that child sleeps until it is
    // stopped below, so the second call meets the lock however slow the host is.
    let mut slow = None;
    wait_until("the daemon's child of the first command", || {
        slow = child_with(d.child.id(), b"/bin/sleep\x0030\x00");
        slow.is_some()
    });
    assert_refused(&d.client(&["run", "echo"]), "busy");
    assert_eq!(d.last_audit()["decision"], "refused:busy");
    let slow = rustix::process::Pid::from_raw(slow.expect("pid")).expect("pid");
    rustix::process::kill_process(slow, rustix::process::Signal::TERM).expect("stop the first");
    assert_eq!(first.wait().expect("first").code(), Some(128 + 15));
    assert_eq!(d.client(&["run", "echo"]).status.code(), Some(0));
}

#[test]
fn refuses_oversized_malformed_and_crowded_requests() {
    let d = Daemon::start(uid());
    let big = vec![b'x'; 5000];
    assert_eq!(d.raw(&big)["reason"], "too_large");
    assert_eq!(d.last_audit()["decision"], "refused:too_large");
    for bad in [
        &b"hello\n"[..],
        b"{\"op\":\"run\",\"id\":\"echo\",\"env\":{}}\n",
        b"{\"op\":\"exec\"}\n",
    ] {
        assert_eq!(d.raw(bad)["reason"], "malformed");
        assert_eq!(d.last_audit()["decision"], "refused:malformed");
    }
    // Each handled connection is one thread named "call"; it frees its slot after its reply.
    let calls = || {
        fs::read_dir(format!("/proc/{}/task", d.child.id()))
            .expect("daemon tasks")
            .flatten()
            .filter(|t| fs::read(t.path().join("comm")).is_ok_and(|c| c == b"call\n"))
            .count()
    };
    wait_until("the daemon handling no connection", || calls() == 0);
    // Four connections that send nothing hold every slot; the fifth is busy at once.
    let held: Vec<UnixStream> = (0..4)
        .map(|_| UnixStream::connect(d.socket()).expect("connect"))
        .collect();
    wait_until("the daemon holding four connections", || calls() == 4);
    let started = Instant::now();
    assert_eq!(d.raw(b"{\"op\":\"list\"}\n")["reason"], "busy");
    assert!(started.elapsed() < Duration::from_secs(2));
    drop(held);
}

#[test]
fn refuses_a_uid_off_the_list() {
    let d = Daemon::start(uid() + 1);
    assert_refused(&d.client(&["run", "echo"]), "uid_not_allowed");
    assert_refused(&d.client(&["list"]), "uid_not_allowed");
    let a = d.last_audit();
    assert_eq!(a["decision"], "refused:uid_not_allowed");
    assert_eq!(a["uid"], uid());
    // Refused before anything is read: a silent peer holds no slot.
    let started = Instant::now();
    assert_eq!(d.raw(b"")["reason"], "uid_not_allowed");
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(d.audit_lines().len(), 3);
}

#[test]
fn refuses_when_the_audit_cannot_be_written() {
    if uid() == 0 {
        return; // root writes a 0400 file.
    }
    let d = Daemon::start(uid());
    assert_eq!(d.client(&["run", "echo"]).status.code(), Some(0));
    fs::set_permissions(d.audit(), fs::Permissions::from_mode(0o400)).expect("chmod");
    assert_refused(&d.client(&["run", "touch"]), "audit_failed");
    assert!(!d.dir.0.join("touched").exists(), "the command did not run");
    assert_refused(&d.client(&["run", "nope"]), "audit_failed");
    assert_refused(&d.client(&["list"]), "audit_failed");
    fs::set_permissions(d.audit(), fs::Permissions::from_mode(0o600)).expect("chmod");
    assert_eq!(d.client(&["run", "touch"]).status.code(), Some(0));
    assert!(d.dir.0.join("touched").exists());
}

#[test]
fn client_without_a_daemon_exits_69() {
    let dir = Dir::new();
    let out = Command::new(BIN)
        .arg("--socket")
        .arg(dir.0.join("none.sock"))
        .args(["run", "echo"])
        .output()
        .expect("client");
    assert_eq!(out.status.code(), Some(69));
    assert!(stderr(&out).starts_with("paseka-priv: daemon unavailable at "));
    let help = Command::new(BIN).arg("--help").output().expect("help");
    assert_eq!(help.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&help.stdout).contains("paseka-priv run <id> [<arg>]"));
    assert_eq!(
        Command::new(BIN).output().expect("usage").status.code(),
        Some(2)
    );
}

#[test]
fn serve_refuses_a_bad_policy_or_socket() {
    let check = |text: &str, mode: u32, expect: &str| {
        let dir = Dir::new();
        let policy = dir.0.join("priv.toml");
        fs::write(&policy, text).expect("policy");
        fs::set_permissions(&policy, fs::Permissions::from_mode(mode)).expect("chmod");
        let mut child = serve(&dir.0, &policy).spawn().expect("serve");
        let mut err = String::new();
        child
            .stderr
            .take()
            .expect("stderr")
            .read_to_string(&mut err)
            .expect("read");
        assert_eq!(child.wait().expect("wait").code(), Some(2), "{err}");
        assert!(err.contains(expect), "{expect} in {err}");
    };
    let good = policy_text(Path::new("/nonexistent"), uid());
    if uid() != 0 {
        check(&good, 0o664, "writable by group or others");
        check(&good, 0o646, "writable by group or others");
    }
    check(
        &good.replace("\"/bin/sleep\"", "\"sleep\""),
        0o644,
        "not an absolute path",
    );
    check(&good.replace("echo-arg", "<PASEKA_USER>"), 0o644, "id");
    check("allowed_uids = [<PASEKA_UID>]\n", 0o644, "line 1");
    let dir = Dir::new();
    let policy = dir.0.join("priv.toml");
    fs::write(&policy, &good).expect("policy");
    fs::set_permissions(&policy, fs::Permissions::from_mode(0o644)).expect("chmod");
    fs::write(dir.0.join("priv.sock"), "not a socket").expect("file");
    let out = serve(&dir.0, &policy).output().expect("serve");
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("exists and is not a socket"));
}

#[test]
fn shipped_example_parses_once_filled() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/priv/priv.example.toml");
    let text = fs::read_to_string(path).expect("example");
    assert!(
        paseka_priv::policy::parse(&text).is_err(),
        "placeholders refused"
    );
    let filled = text
        .replace("<PASEKA_UID>", "1000")
        .replace("<PASEKA_USER>", "someone");
    let p = paseka_priv::policy::parse(&filled).expect("the filled example parses");
    let ids: Vec<&str> = p.commands.iter().map(|c| c.id.as_str()).collect();
    for id in [
        "sshd-effective",
        "docker-ps",
        "ufw-status",
        "fail2ban-status",
        "fail2ban-sshd",
        "restart-engine",
        "restart-user-unit",
        "status-engine",
        "status-user-unit",
        "journal-engine",
        "journal-user-unit",
    ] {
        assert!(ids.contains(&id), "{id} in the example");
    }
    let docker = &p.commands[1];
    assert_eq!(docker.argv[3], "{{.Names}}\t{{.Status}}\t{{.Ports}}");
    for c in &p.commands {
        let program = Path::new(&c.argv[0]);
        let name = program.file_name().and_then(|n| n.to_str()).unwrap_or("");
        assert!(
            !["sh", "bash", "env", "sudo", "su"].contains(&name),
            "{}: {name}",
            c.id
        );
    }
    let (_, argv) = p
        .resolve("journal-user-unit", &["paseka-tg.service".into()])
        .expect("resolves");
    assert_eq!(
        argv[1..3],
        ["_UID=1000", "_SYSTEMD_USER_UNIT=paseka-tg.service"]
    );
}

/// Commands whose stdout is the caller's, under the daemon's directory `dir`. `caller-fail` is the
/// client without arguments: its usage in one write longer than the cap, then exit 2, so closing
/// the pipe at the cap cannot meet a later write.
fn caller_commands(dir: &Path) -> String {
    format!(
        r#"
[[command]]
id = "big"
argv = ["/bin/cat", "{big}"]
stdout = "caller"
max_output_bytes = 10

[[command]]
id = "caller-echo"
argv = ["/bin/echo", "hello"]
stdout = "caller"

[[command]]
id = "caller-fail"
argv = ["{bin}"]
stdout = "caller"
max_output_bytes = 10

[[command]]
id = "caller-touch"
argv = ["/usr/bin/touch", "{touched}"]
stdout = "caller"

[[command]]
id = "caller-yes"
argv = ["/usr/bin/yes"]
stdout = "caller"
timeout_s = 20
"#,
        big = dir.join("big").display(),
        bin = BIN,
        touched = dir.join("caller-touched").display(),
    )
}

/// `len` bytes of a fixed xorshift sequence.
fn synthetic(len: usize) -> Vec<u8> {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out.truncate(len);
    out
}

#[test]
fn streams_a_caller_command_into_the_clients_stdout() {
    let d = Daemon::start_with(uid(), caller_commands);
    let data = synthetic(64 << 20);
    fs::write(d.dir.0.join("big"), &data).expect("big");
    let out = d.client(&["run", "big"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(
        out.stdout == data,
        "{} of {} bytes",
        out.stdout.len(),
        data.len()
    );
    assert_eq!(stderr(&out), "", "max_output_bytes does not cut stdout");
    let a = d.last_audit();
    assert_eq!(a["decision"], "ok");
    assert_eq!(a["stdout"], "caller");
    assert!(a.get("stdout_bytes").is_none(), "{a}");
    assert_eq!(
        (a["exit"].as_i64(), a["truncated"].as_bool()),
        (Some(0), Some(false))
    );

    // A regular file open for writing, and the reply header without stdout bytes.
    let path = d.dir.0.join("out");
    let file = fs::File::create(&path).expect("out");
    let (header, rest) = raw_with(
        &d.socket(),
        b"{\"op\":\"run\",\"id\":\"caller-echo\"}\n",
        &[file.as_fd()],
    );
    drop(file);
    assert_eq!(header["decision"], "ok", "{header}");
    assert_eq!(
        (
            header["stdout_bytes"].as_u64(),
            header["stderr_bytes"].as_u64()
        ),
        (Some(0), Some(0))
    );
    assert_eq!(rest, b"");
    assert_eq!(fs::read(&path).expect("out"), b"hello\n");

    // max_output_bytes caps stderr.
    let out = d.client(&["run", "caller-fail"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(out.stdout, b"");
    let err = stderr(&out);
    assert!(err.ends_with("paseka-priv: output truncated\n"), "{err}");
    assert_eq!(
        err.len(),
        10 + "paseka-priv: output truncated\n".len(),
        "{err}"
    );
    let a = d.last_audit();
    assert_eq!(
        (a["stderr_bytes"].as_u64(), a["truncated"].as_bool()),
        (Some(10), Some(true))
    );
}

#[test]
fn refuses_a_caller_command_without_a_writable_descriptor() {
    let d = Daemon::start_with(uid(), caller_commands);
    let touched = d.dir.0.join("caller-touched");
    assert_eq!(
        d.raw(b"{\"op\":\"run\",\"id\":\"caller-touch\"}\n")["reason"],
        "bad_stdout"
    );
    let (reader, writer) = std::io::pipe().expect("pipe");
    drop(writer);
    assert_refused(&d.client_to(&["run", "caller-touch"], reader), "bad_stdout");
    let read_only = d.dir.0.join("read-only");
    fs::write(&read_only, b"").expect("file");
    let file = fs::File::open(&read_only).expect("open");
    assert_refused(&d.client_to(&["run", "caller-touch"], file), "bad_stdout");
    let null = fs::OpenOptions::new()
        .write(true)
        .open("/dev/null")
        .expect("null");
    assert_refused(&d.client_to(&["run", "caller-touch"], null), "bad_stdout");
    let (socket, _peer) = UnixStream::pair().expect("pair");
    assert_refused(
        &d.client_to(&["run", "caller-touch"], std::os::fd::OwnedFd::from(socket)),
        "bad_stdout",
    );
    assert!(!touched.exists(), "the command did not run");
    let lines = d.audit_lines();
    assert_eq!(lines.len(), 5);
    assert!(
        lines.iter().all(|a| a["decision"] == "refused:bad_stdout"),
        "{lines:?}"
    );

    let writable = fs::File::create(d.dir.0.join("out")).expect("out");
    let out = d.client_to(&["run", "caller-touch"], writable);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(touched.exists());
}

#[test]
fn a_reader_that_hangs_up_ends_a_caller_command() {
    let d = Daemon::start_with(uid(), caller_commands);
    let started = Instant::now();
    let mut client = Command::new(BIN)
        .arg("--socket")
        .arg(d.socket())
        .args(["run", "caller-yes"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("client");
    let mut head = vec![0u8; 64 * 1024];
    client
        .stdout
        .take()
        .expect("stdout")
        .read_exact(&mut head)
        .expect("the command's output");
    assert!(head.starts_with(b"y\ny\n"));
    let out = client.wait_with_output().expect("client");
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "within the timeout"
    );
    assert_eq!(out.status.code(), Some(128 + 13), "{}", stderr(&out));
    let a = d.last_audit();
    assert_eq!(
        (
            a["signal"].as_i64(),
            a["timed_out"].as_bool(),
            a["stdout"].as_str()
        ),
        (Some(13), Some(false), Some("caller"))
    );
}

#[test]
fn lists_a_policy_of_many_commands_whole() {
    let d = Daemon::start_with(uid(), |_| {
        (0..100).fold(String::new(), |mut text, n| {
            write!(
                text,
                "\n[[command]]\nid = \"many-{n}\"\nargv = [\"/bin/true\"]\n"
            )
            .expect("write");
            text
        })
    });
    let out = d.client(&["list"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = String::from_utf8(out.stdout).expect("utf-8");
    let many = text
        .lines()
        .filter(|l| l.starts_with("paseka-priv run many-"))
        .count();
    assert_eq!(many, 100, "{text}");
}

#[test]
fn keeps_256_kib_of_output_without_max_output_bytes() {
    let d = Daemon::start_with(uid(), |_| {
        "\n[[command]]\nid = \"flood\"\nargv = [\"/usr/bin/yes\"]\n".to_owned()
    });
    let out = d.client(&["run", "flood"]);
    assert_eq!(out.stdout.len(), 262_144);
    assert_eq!(stderr(&out), "paseka-priv: output truncated\n");
}

#[test]
fn the_reply_is_the_header_line_then_stdout_then_stderr() {
    let d = Daemon::start_with(uid(), |_| {
        "\n[[command]]\nid = \"both\"\nargv = [\"/bin/sh\", \"-c\", \"echo late >&2; echo early\"]\n"
            .to_owned()
    });
    let (header, rest) = raw_with(
        &d.socket(),
        b"{\"op\":\"run\",\"id\":\"both\",\"args\":[]}\n",
        &[],
    );
    assert_eq!(
        (
            header["stdout_bytes"].as_u64(),
            header["stderr_bytes"].as_u64()
        ),
        (Some(6), Some(5))
    );
    assert_eq!(rest, b"early\nlate\n");
}

#[test]
fn the_client_answers_help_and_version_only_before_a_command() {
    let version = Command::new(BIN).arg("--version").output().expect("client");
    assert_eq!(version.status.code(), Some(0), "{}", stderr(&version));
    assert_eq!(
        String::from_utf8_lossy(&version.stdout),
        format!("paseka-priv {}\n", paseka_contracts::BUILD_VERSION)
    );
    let d = Daemon::start(uid());
    for option in ["--help", "--version"] {
        assert_refused(&d.client(&["run", "echo", option]), "bad_argument");
        assert_eq!(d.last_audit()["args"], serde_json::json!([option]));
    }
}

#[test]
fn a_connection_lost_before_the_reply_is_reported_with_its_cause() {
    let dir = Dir::new();
    let socket = dir.0.join("priv.sock");
    let listener = UnixListener::bind(&socket).expect("bind");
    let peer = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        // Closing it with the rest of the request unread resets the connection.
        stream.read_exact(&mut [0u8; 1]).expect("the request");
    });
    let out = Command::new(BIN)
        .arg("--socket")
        .arg(&socket)
        .arg("list")
        .output()
        .expect("client");
    peer.join().expect("peer");
    assert_eq!(out.status.code(), Some(69));
    assert_eq!(
        stderr(&out),
        format!(
            "paseka-priv: daemon unavailable at {}: {}\n",
            socket.display(),
            io::Error::from(Errno::CONNRESET)
        )
    );
}

#[test]
fn the_policy_is_a_regular_file_in_a_directory_only_its_owner_writes() {
    let dir = Dir::new();
    let good = write_policy(&dir.0, &policy_text(&dir.0, uid()));
    assert!(policy::load(&good, uid()).is_ok());
    let refused = |path: &Path, why: &str| {
        let error = policy::load(path, uid()).expect_err("refused");
        assert_eq!(error.0, format!("policy {}: {why}", path.display()));
    };
    let link = dir.0.join("link.toml");
    symlink(&good, &link).expect("symlink");
    refused(&link, "not a regular file");
    let nested = dir.0.join("nested.toml");
    fs::create_dir(&nested).expect("directory");
    refused(&nested, "not a regular file");
    fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o770)).expect("chmod");
    refused(
        &good,
        "its directory is writable by group or others (mode 0770)",
    );
}

#[test]
fn serve_takes_over_the_socket_a_stopped_daemon_left() {
    let dir = Dir::new();
    let policy = write_policy(&dir.0, &policy_text(&dir.0, uid()));
    drop(UnixListener::bind(dir.0.join("priv.sock")).expect("bind"));
    let d = Daemon::start_in(dir, &policy);
    assert_eq!(d.client(&["run", "echo"]).stdout, b"hello\n");
}

#[test]
fn serve_names_the_cause_of_a_socket_path_it_cannot_look_up() {
    let dir = Dir::new();
    let policy = write_policy(&dir.0, &policy_text(&dir.0, uid()));
    let socket = dir.0.join("s".repeat(256));
    let out = serve(&dir.0, &policy)
        .arg("--socket")
        .arg(&socket)
        .output()
        .expect("serve");
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        stderr(&out),
        format!(
            "paseka-priv: socket {}: {}\n",
            socket.display(),
            io::Error::from(Errno::NAMETOOLONG)
        )
    );
}

#[test]
fn a_second_descriptor_the_daemon_has_no_room_for_is_malformed() {
    let d = Daemon::start(uid());
    let open: Vec<u64> = fs::read_dir(format!("/proc/{}/fd", d.child.id()))
        .expect("daemon descriptors")
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect();
    // The connection takes the first free number; the next `accept` and the descriptors compete for
    // the second, so at most one descriptor arrives.
    let limit = (0..).filter(|n| !open.contains(n)).nth(2);
    let new = Rlimit {
        current: limit,
        maximum: limit,
    };
    prlimit(Some(Pid::from_child(&d.child)), Resource::Nofile, new).expect("prlimit");
    let (reader, writer) = io::pipe().expect("pipe");
    let (header, _) = raw_with(
        &d.socket(),
        b"{\"op\":\"list\"}\n",
        &[reader.as_fd(), writer.as_fd()],
    );
    assert_eq!(header["decision"], "refused", "{header}");
    // The audit file may find no free number either, so the reason is read from the stderr line.
    wait_until("the audit line in the daemon's stderr", || {
        !d.logged_audits().is_empty()
    });
    assert_eq!(d.logged_audits()[0]["decision"], "refused:malformed");
}
