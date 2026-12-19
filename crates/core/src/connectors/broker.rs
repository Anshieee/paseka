//! The network broker of a run (ADR-0056 section 5.3): a socket the unit's manager connects as
//! the connector's fd 3, on which each C11 `BrokerRequest` gets a `BrokerReply` and, when it is
//! `ok`, the connected TCP socket by `SCM_RIGHTS`. A run with a grant (ADR-0191) also sends
//! `BrokerCall`s: each one an operation of the grant matches and the caller's policy allows goes
//! to the grant's holder, which adds the credential; the answer comes back with its body.

use std::collections::BTreeMap;
use std::fs::{self, Permissions};
use std::io::{self, BufRead, BufReader, IoSlice, Read, Write};
use std::mem::MaybeUninit;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use paseka_contracts::generated::c11::{
    BrokerCall, BrokerCallError, BrokerCallReply, BrokerErrorCode, BrokerReply, BrokerRequest,
    OperationTag,
};
use paseka_stash::connectors::{Check, Connector, Tag};
use rustix::event::{PollFd, PollFlags, Timespec};
use rustix::net::{
    AddressFamily, SendAncillaryBuffer, SendAncillaryMessage, SendFlags, SocketFlags, SocketType,
};

use super::api::{self, Api};
use super::holder::{Credential, Held};
use super::policy::{self, Caller, Decision};

/// Connections a run gets.
pub(super) const MAX_CONNECTIONS: usize = 32;
/// How long one address may take to connect.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Bytes of a request line, newline included; a longer line ends the broker.
const MAX_REQUEST: u64 = 4096;
/// Bytes of an answer line of the holder, newline included.
const MAX_ANSWER: u64 = 4096;
/// Most bytes of a call's response body, C11 `BrokerCallReply.length`.
const MAX_BODY: u64 = 16 * 1024 * 1024;

/// The `host:port` entries a run may reach.
#[derive(Debug, Clone, Default)]
pub(crate) struct Policy {
    /// The manifest's `source.addresses`, or a plugin's `rights.network`, which alone may hold
    /// the masks `*.domain:port` and `*:port`.
    pub listed: Vec<String>,
    /// The owner's `allow`, which also admits the addresses [`class`] names.
    pub allow: Vec<String>,
}

/// The number of dot-separated labels of `host` when each is a non-empty run of ASCII letters,
/// digits and `-`; none for another text.
pub(crate) fn labels(host: &str) -> Option<usize> {
    let mut count = 0;
    for label in host.split('.') {
        if label.is_empty()
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return None;
        }
        count += 1;
    }
    Some(count)
}

/// Whether the listed `rule` admits the requested `entry`: the same text; for a mask
/// `*.domain:port` a host name under `domain`, not `domain` itself, at that port; for `*:port`
/// any host name at that port.
fn admits(rule: &str, entry: &str) -> bool {
    if rule == entry {
        return true;
    }
    let (Some((pattern, port)), Some((host, asked))) =
        (rule.rsplit_once(':'), entry.rsplit_once(':'))
    else {
        return false;
    };
    if port != asked || labels(host).is_none() {
        return false;
    }
    match pattern.strip_prefix('*') {
        Some("") => true,
        Some(suffix) => {
            suffix.starts_with('.')
                && host.len() > suffix.len()
                && host
                    .get(host.len() - suffix.len()..)
                    .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
        }
        None => false,
    }
}

/// The class of `ip` that a name may resolve to only under the owner's `allow`; an IPv6
/// address embedding an IPv4 one (mapped, compatible, NAT64 `64:ff9b::/96`, 6to4 `2002::/16`)
/// takes its class.
pub(super) fn class(ip: IpAddr) -> Option<&'static str> {
    match ip {
        IpAddr::V4(v4) => class_v4(v4),
        IpAddr::V6(v6) => class_v6(v6),
    }
}

fn class_v4(ip: Ipv4Addr) -> Option<&'static str> {
    let [a, b, ..] = ip.octets();
    if ip.is_loopback() {
        Some("loopback")
    } else if ip.is_private() {
        Some("private")
    } else if a == 100 && b & 0xc0 == 64 {
        Some("shared")
    } else if ip.is_link_local() {
        Some("link-local")
    } else if a == 0 {
        Some("unspecified")
    } else if ip.is_multicast() {
        Some("multicast")
    } else if ip.is_broadcast() {
        Some("broadcast")
    } else if a & 0xf0 == 240 {
        Some("reserved")
    } else {
        None
    }
}

fn class_v6(ip: Ipv6Addr) -> Option<&'static str> {
    let s = ip.segments();
    if ip.is_loopback() {
        return Some("loopback");
    }
    if ip.is_unspecified() {
        return Some("unspecified");
    }
    let compatible = s[..6] == [0; 6];
    let mapped = s[..5] == [0; 5] && s[5] == 0xffff;
    let nat64 = s[..6] == [0x64, 0xff9b, 0, 0, 0, 0];
    let o = ip.octets();
    if compatible || mapped || nat64 {
        return class_v4(Ipv4Addr::new(o[12], o[13], o[14], o[15]));
    }
    if s[0] == 0x2002 {
        return class_v4(Ipv4Addr::new(o[2], o[3], o[4], o[5]));
    }
    if s[..3] == [0x64, 0xff9b, 1] {
        Some("local NAT64")
    } else if s[0] & 0xfe00 == 0xfc00 {
        Some("private")
    } else if s[0] & 0xffc0 == 0xfe80 {
        Some("link-local")
    } else if ip.is_multicast() {
        Some("multicast")
    } else {
        None
    }
}

/// The grant of a run whose key names one of the registry (ADR-0191), or of a registered api
/// source (ADR-0193 section 10): the operations its entry declares go out with it, as far as the
/// caller's policy allows, through its holder.
#[derive(Clone)]
pub(crate) struct Grant {
    /// Whose credential it is.
    pub entry: Entry,
    /// Who the run calls as.
    pub caller: Caller,
    /// The entry's stash secrets by name, which only the holder reads.
    pub secrets: BTreeMap<String, String>,
    /// The holder's program.
    pub holder: PathBuf,
}

/// Whose credential a grant holds.
#[derive(Clone)]
pub(crate) enum Entry {
    /// An OAuth connector of the registry.
    Registry(&'static Connector),
    /// The api source of the custom connector `name`, registered as `api`.
    Api { name: String, api: Api },
}

impl Entry {
    /// The registry entry's name, or the custom connector's.
    pub(super) fn name(&self) -> &str {
        match self {
            Self::Registry(connector) => connector.name,
            Self::Api { name, .. } => name,
        }
    }
}

/// The operation of `entry` that `call` makes, as its service, name and tag: for a registry
/// entry the same method and host and a path, its query aside, that matches the operation's
/// pattern segment by segment; for an api source `GET` or `HEAD` of a path on its host.
fn declared(entry: &Entry, call: &BrokerCall) -> Option<(&'static str, &'static str, Tag)> {
    if !call.path.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    let route = route(&call.path);
    match entry {
        Entry::Api { api, .. } => (api.operation(&call.method, &call.host, route))
            .map(|name| (api::SERVICE, name, api::TAG)),
        Entry::Registry(connector) => {
            let Check::OAuth(oauth) = &connector.check else {
                return None;
            };
            oauth.services.iter().find_map(|service| {
                (service.operations.iter())
                    .find(|op| {
                        op.method == call.method && op.host == call.host && matches(op.path, route)
                    })
                    .map(|op| (service.name, op.name, op.tag))
            })
        }
    }
}

/// `path` without its query.
pub(super) fn route(path: &str) -> &str {
    path.split_once('?').map_or(path, |(route, _)| route)
}

/// Whether `route` matches `pattern`: each segment the same, a `{id}` segment one of ASCII
/// letters, digits, `-` and `_`.
fn matches(pattern: &str, route: &str) -> bool {
    let (mut want, mut got) = (pattern.split('/'), route.split('/'));
    loop {
        match (want.next(), got.next()) {
            (None, None) => return true,
            (Some("{id}"), Some(segment))
                if !segment.is_empty()
                    && segment
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') => {}
            (Some(fixed), Some(segment)) if fixed != "{id}" && fixed == segment => {}
            _ => return false,
        }
    }
}

/// The C11 tag of `tag`.
fn wire(tag: Tag) -> OperationTag {
    match tag {
        Tag::Read => OperationTag::Read,
        Tag::WriteSelf => OperationTag::WriteSelf,
        Tag::ActExternal => OperationTag::ActExternal,
    }
}

/// The `BrokerCallReply` of a failed call.
pub(super) fn failed(code: BrokerCallError, message: impl Into<String>) -> BrokerCallReply {
    BrokerCallReply {
        status: None,
        length: None,
        error: Some(code),
        message: Some(message.into()),
        operation: None,
        tag: None,
    }
}

/// Writes `answer` as one line on `stream`.
fn answer_line(stream: &UnixStream, answer: &BrokerCallReply) -> io::Result<()> {
    let mut line = serde_json::to_vec(answer)?;
    line.push(b'\n');
    let mut writer = stream;
    writer.write_all(&line)
}

/// The pipes of a grant's holder: the broker writes its calls into `input` and reads their
/// answers from `output`.
pub(super) struct Holder {
    input: Box<dyn Write>,
    output: BufReader<Box<dyn Read>>,
}

impl Holder {
    /// The holder on `input` and `output`, sent the credential of `grant` as its first line.
    ///
    /// # Errors
    /// `input` fails.
    pub(super) fn open(
        grant: &Grant,
        mut input: Box<dyn Write>,
        output: Box<dyn Read>,
    ) -> io::Result<Self> {
        let credential = Credential {
            entry: grant.entry.name().to_owned(),
            secrets: grant.secrets.clone(),
            api: match &grant.entry {
                Entry::Registry(_) => None,
                Entry::Api { api, .. } => Some(api.clone()),
            },
        };
        let mut line = serde_json::to_vec(&credential)?;
        line.push(b'\n');
        input.write_all(&line)?;
        input.flush()?;
        Ok(Self {
            input,
            output: BufReader::new(output),
        })
    }

    /// The holder's checked answer to `held`.
    fn ask(&mut self, held: &Held) -> io::Result<BrokerCallReply> {
        let mut line = serde_json::to_vec(held)?;
        line.push(b'\n');
        self.input.write_all(&line)?;
        self.input.flush()?;
        let mut answer = Vec::new();
        (self.output.by_ref())
            .take(MAX_ANSWER)
            .read_until(b'\n', &mut answer)?;
        let answer = answer
            .strip_suffix(b"\n")
            .ok_or_else(|| io::Error::other("no answer line"))?;
        let answer: BrokerCallReply = serde_json::from_slice(answer)?;
        let fields = (answer.status, answer.length, answer.error);
        let response = matches!(fields, (Some(_), Some(length), None) if length <= MAX_BODY);
        if response || matches!(fields, (None, None, Some(_))) {
            Ok(answer)
        } else {
            Err(io::Error::other(
                "an answer that is neither a response nor an error",
            ))
        }
    }
}

/// What starts the holder of a grant.
type Start<'a> = Box<dyn FnMut(&Grant) -> io::Result<Holder> + 'a>;

/// The calls of one run with a grant; its holder starts at the first call the policy allows.
pub(super) struct Calls<'a> {
    grant: Grant,
    start: Start<'a>,
    holder: Option<Holder>,
}

impl<'a> Calls<'a> {
    /// The calls of `grant`, whose holder `start` starts.
    pub(super) fn new(grant: Grant, start: impl FnMut(&Grant) -> io::Result<Holder> + 'a) -> Self {
        Self {
            grant,
            start: Box::new(start),
            holder: None,
        }
    }

    /// Answers `call` on `stream`: refused unless an operation of the grant matches it and the
    /// caller's policy allows it, which no byte to the holder precedes; else the holder's answer
    /// with its body.
    ///
    /// # Errors
    /// `stream` fails, or the holder failed, which `stream` is told as `internal`.
    fn answer(&mut self, call: &BrokerCall, stream: &UnixStream) -> io::Result<()> {
        let Some((service, name, stash_tag)) = declared(&self.grant.entry, call) else {
            let why = format!(
                "{} declares no {} {}{}",
                self.grant.entry.name(),
                call.method,
                call.host,
                route(&call.path)
            );
            return answer_line(stream, &failed(BrokerCallError::NotDeclared, why));
        };
        let (caller, tag) = (&self.grant.caller, wire(stash_tag));
        let refusal = match policy::decide(caller, name, stash_tag) {
            Decision::Allow => None,
            Decision::Refuse => Some((
                BrokerCallError::Refused,
                format!("{caller} may not make {name} ({})", tag.as_str()),
            )),
            Decision::Gate => Some((
                BrokerCallError::Gated,
                format!(
                    "{caller} makes {name} ({}) only with the owner's confirmation at the gate",
                    tag.as_str()
                ),
            )),
        };
        if let Some((code, why)) = refusal {
            let mut refused = failed(code, why);
            refused.operation = Some(name.to_owned());
            refused.tag = Some(tag);
            return answer_line(stream, &refused);
        }
        let held = Held {
            service: service.to_owned(),
            method: call.method.clone(),
            host: call.host.clone(),
            path: call.path.clone(),
        };
        let mut holder = match self.holder.take() {
            Some(holder) => holder,
            None => match (self.start)(&self.grant) {
                Ok(holder) => holder,
                Err(e) => {
                    let why = format!("the grant's holder did not start: {e}");
                    answer_line(stream, &failed(BrokerCallError::Internal, why))?;
                    return Err(e);
                }
            },
        };
        relay(&mut holder, &held, stream)?;
        self.holder = Some(holder);
        Ok(())
    }
}

/// Passes `held` to `holder` and its answer, with the body it announces, to `stream`.
///
/// # Errors
/// `stream` fails, or the holder failed, which `stream` is told as `internal`.
fn relay(holder: &mut Holder, held: &Held, stream: &UnixStream) -> io::Result<()> {
    let answer = match holder.ask(held) {
        Ok(answer) => answer,
        Err(e) => {
            let why = format!("the grant's holder: {e}");
            answer_line(stream, &failed(BrokerCallError::Internal, why))?;
            return Err(e);
        }
    };
    answer_line(stream, &answer)?;
    let length = answer.length.unwrap_or(0);
    let mut writer = stream;
    let copied = io::copy(&mut holder.output.by_ref().take(length), &mut writer)?;
    if copied == length {
        Ok(())
    } else {
        Err(io::ErrorKind::UnexpectedEof.into())
    }
}

/// The answers of one run's broker; it counts the connections it handed out.
pub(super) struct Answerer<R, C> {
    policy: Policy,
    used: usize,
    resolve: R,
    connect: C,
}

impl<R, C> Answerer<R, C>
where
    R: Fn(&str) -> io::Result<Vec<SocketAddr>>,
    C: Fn(&SocketAddr) -> io::Result<TcpStream>,
{
    pub(super) fn new(policy: Policy, resolve: R, connect: C) -> Self {
        Self {
            policy,
            used: 0,
            resolve,
            connect,
        }
    }

    /// The reply to one request line without its newline and the socket an `ok` carries; none
    /// for a line that is not a `BrokerRequest`.
    pub(super) fn answer(&mut self, line: &[u8]) -> Option<(BrokerReply, Option<TcpStream>)> {
        let request: BrokerRequest = serde_json::from_slice(line).ok()?;
        let refused = |code| {
            Some((
                BrokerReply {
                    ok: None,
                    error: Some(code),
                },
                None,
            ))
        };
        if self.used >= MAX_CONNECTIONS {
            return refused(BrokerErrorCode::Limit);
        }
        let entry = request.connect;
        let allowed = self.policy.allow.contains(&entry);
        if !allowed && !self.policy.listed.iter().any(|rule| admits(rule, &entry)) {
            return refused(BrokerErrorCode::NotAllowed);
        }
        let addresses = match (self.resolve)(&entry) {
            Ok(addresses) if !addresses.is_empty() => addresses,
            _ => return refused(BrokerErrorCode::ResolveFailed),
        };
        if !allowed && addresses.iter().any(|a| class(a.ip()).is_some()) {
            return refused(BrokerErrorCode::NotAllowed);
        }
        for address in &addresses {
            if let Ok(stream) = (self.connect)(address) {
                self.used += 1;
                let reply = BrokerReply {
                    ok: Some(address.to_string()),
                    error: None,
                };
                return Some((reply, Some(stream)));
            }
        }
        refused(BrokerErrorCode::ConnectFailed)
    }
}

/// Answers the request lines of `stream` until it ends, a line is malformed or a reply cannot
/// be sent; `calls` answers the calls of a run with a grant. The runner never reads a connected
/// socket.
pub(super) fn serve<R, C>(
    stream: &UnixStream,
    answerer: &mut Answerer<R, C>,
    mut calls: Option<&mut Calls<'_>>,
) where
    R: Fn(&str) -> io::Result<Vec<SocketAddr>>,
    C: Fn(&SocketAddr) -> io::Result<TcpStream>,
{
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut reader).take(MAX_REQUEST).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let Some(request) = line.strip_suffix(b"\n") else {
            return;
        };
        if let Ok(call) = serde_json::from_slice::<BrokerCall>(request) {
            let replied = match calls.as_deref_mut() {
                Some(calls) => calls.answer(&call, stream),
                None => answer_line(
                    stream,
                    &failed(BrokerCallError::NotDeclared, "the run has no grant"),
                ),
            };
            if replied.is_err() {
                return;
            }
            continue;
        }
        let Some((reply, socket)) = answerer.answer(request) else {
            return;
        };
        if send(stream, &reply, socket.as_ref()).is_err() {
            return;
        }
    }
}

/// Writes `reply` as one line with `socket` attached to its first bytes.
///
/// # Errors
/// The line cannot be written.
pub(super) fn send(
    stream: &UnixStream,
    reply: &BrokerReply,
    socket: Option<&TcpStream>,
) -> io::Result<()> {
    let mut line = serde_json::to_vec(reply)?;
    line.push(b'\n');
    let fds: Vec<_> = socket.iter().map(|s| s.as_fd()).collect();
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !fds.is_empty() && !control.push(SendAncillaryMessage::ScmRights(&fds)) {
        return Err(io::Error::other("SCM_RIGHTS does not fit its buffer"));
    }
    let sent = rustix::net::sendmsg(
        stream,
        &[IoSlice::new(&line)],
        &mut control,
        SendFlags::NOSIGNAL,
    )?;
    let mut rest = stream;
    rest.write_all(&line[sent..])
}

/// Connects a TCP socket to `address` within [`CONNECT_TIMEOUT`], ending early with an error
/// once `ended` is readable or hung up.
///
/// # Errors
/// The connect failed, timed out or was ended.
pub(super) fn connect(address: &SocketAddr, ended: &impl AsFd) -> io::Result<TcpStream> {
    let family = match address {
        SocketAddr::V4(_) => AddressFamily::INET,
        SocketAddr::V6(_) => AddressFamily::INET6,
    };
    let socket: OwnedFd = rustix::net::socket_with(
        family,
        SocketType::STREAM,
        SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
        None,
    )?;
    match rustix::net::connect(&socket, address) {
        Ok(()) => {}
        Err(rustix::io::Errno::INPROGRESS) => {
            let timeout = Timespec {
                tv_sec: CONNECT_TIMEOUT.as_secs().try_into().unwrap_or(i64::MAX),
                tv_nsec: 0,
            };
            let mut fds = [
                PollFd::new(&socket, PollFlags::OUT),
                PollFd::new(ended, PollFlags::IN),
            ];
            loop {
                match rustix::event::poll(&mut fds, Some(&timeout)) {
                    Err(rustix::io::Errno::INTR) => {}
                    Err(e) => return Err(e.into()),
                    Ok(0) => return Err(io::ErrorKind::TimedOut.into()),
                    Ok(_) => break,
                }
            }
            if !fds[1].revents().is_empty() {
                return Err(io::Error::other("the run ended"));
            }
            rustix::net::sockopt::socket_error(&socket)??;
        }
        Err(e) => return Err(e.into()),
    }
    let stream = TcpStream::from(socket);
    stream.set_nonblocking(false)?;
    Ok(stream)
}

/// What the broker's thread and the run share.
#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    conn: Mutex<Option<UnixStream>>,
    /// The grant's holder once started, killed when the run ends.
    holder: Mutex<Option<Child>>,
}

/// A run's broker: its socket file until the manager connects, then the thread answering on
/// that connection. Dropping it ends the broker, a connect in flight included, and removes the
/// socket file.
pub(crate) struct Broker {
    path: PathBuf,
    shared: Arc<Shared>,
    /// Shut down when the run ends, which wakes a connect in flight.
    ended: UnixStream,
    thread: Option<JoinHandle<()>>,
}

impl Broker {
    /// Listens on `path`, mode 0600, for one connection, answers it under `policy` through the
    /// system resolver and the calls of `grant` through its holder, and unlinks `path` once
    /// connected.
    ///
    /// # Errors
    /// The socket cannot be bound or its mode set; the text names the path.
    pub(crate) fn listen(
        path: &Path,
        policy: Policy,
        grant: Option<Grant>,
    ) -> Result<Self, String> {
        let failed = |e: io::Error| format!("broker socket {}: {e}", path.display());
        let listener = UnixListener::bind(path).map_err(failed)?;
        if let Err(e) = fs::set_permissions(path, Permissions::from_mode(0o600)) {
            let _ = fs::remove_file(path);
            return Err(failed(e));
        }
        let (ended, watched) = match UnixStream::pair() {
            Ok(pair) => pair,
            Err(e) => {
                let _ = fs::remove_file(path);
                return Err(failed(e));
            }
        };
        let shared = Arc::new(Shared::default());
        let (owned, mine) = (path.to_owned(), Arc::clone(&shared));
        let thread = thread::spawn(move || {
            accept_and_serve(&listener, &owned, &mine, &watched, policy, grant);
        });
        Ok(Self {
            path: path.to_owned(),
            shared,
            ended,
            thread: Some(thread),
        })
    }
}

impl Drop for Broker {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        let _ = self.ended.shutdown(Shutdown::Both);
        // Wakes an accept still waiting; once the path is unlinked this finds nothing.
        drop(UnixStream::connect(&self.path));
        let conn = self
            .shared
            .conn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(conn) = conn {
            let _ = conn.shutdown(Shutdown::Both);
        }
        let holder = self
            .shared
            .holder
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(mut holder) = holder {
            let _ = holder.kill();
            let _ = holder.wait();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}

fn accept_and_serve(
    listener: &UnixListener,
    path: &Path,
    shared: &Shared,
    ended: &UnixStream,
    policy: Policy,
    grant: Option<Grant>,
) {
    let Ok((conn, _)) = listener.accept() else {
        return;
    };
    let _ = fs::remove_file(path);
    let Ok(handle) = conn.try_clone() else {
        return;
    };
    {
        let mut slot = shared.conn.lock().unwrap_or_else(PoisonError::into_inner);
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        *slot = Some(handle);
    }
    let resolve = |entry: &str| entry.to_socket_addrs().map(Iterator::collect);
    let connect = |address: &SocketAddr| connect(address, ended);
    let mut calls = grant.map(|grant| Calls::new(grant, |grant: &Grant| spawn(grant, shared)));
    serve(
        &conn,
        &mut Answerer::new(policy, resolve, connect),
        calls.as_mut(),
    );
}

/// Starts the holder of `grant` with its stdin and stdout piped, kept in `shared` so that the
/// end of the run kills it.
fn spawn(grant: &Grant, shared: &Shared) -> io::Result<Holder> {
    let mut child = Command::new(&grant.holder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", grant.holder.display())))?;
    let pipes = (child.stdin.take(), child.stdout.take());
    {
        let mut slot = shared.holder.lock().unwrap_or_else(PoisonError::into_inner);
        if shared.stop.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("the run ended"));
        }
        *slot = Some(child);
    }
    let (Some(input), Some(output)) = pipes else {
        return Err(io::Error::other("the holder has no pipes"));
    };
    Holder::open(grant, Box::new(input), Box::new(output))
}

#[cfg(test)]
mod tests {
    use std::io::IoSliceMut;
    use std::net::TcpListener;
    use std::os::fd::OwnedFd;

    use std::sync::atomic::AtomicUsize;

    use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags};
    use serde_json::{Value, json};

    use super::*;
    use crate::connectors::fake_google::{
        self, ACCESS_TOKEN, CALENDAR_SCOPE, CLIENT_SECRET, FakeGoogle, GMAIL_SCOPE, MESSAGE,
        REFRESH_TOKEN,
    };
    use crate::connectors::holder;
    use crate::scratch::Scratch;

    fn reply(line: &[u8]) -> String {
        String::from_utf8(line.to_vec()).expect("UTF-8")
    }

    /// A resolver answering every name with `answer`.
    fn resolving(answer: &'static [&'static str]) -> impl Fn(&str) -> io::Result<Vec<SocketAddr>> {
        move |_| Ok(answer.iter().map(|a| a.parse().expect("address")).collect())
    }

    fn line(answer: Option<(BrokerReply, Option<TcpStream>)>) -> (String, bool) {
        let (reply, socket) = answer.expect("a reply");
        (
            serde_json::to_string(&reply).expect("reply"),
            socket.is_some(),
        )
    }

    #[test]
    fn address_classes_follow_the_broker_rule() {
        for (ip, want) in [
            ("127.0.0.1", Some("loopback")),
            ("127.255.0.9", Some("loopback")),
            ("::1", Some("loopback")),
            ("10.1.2.3", Some("private")),
            ("172.16.0.1", Some("private")),
            ("172.31.255.255", Some("private")),
            ("192.168.0.1", Some("private")),
            ("fc00::1", Some("private")),
            ("fdff::1", Some("private")),
            ("169.254.169.254", Some("link-local")),
            ("fe80::1", Some("link-local")),
            ("0.0.0.0", Some("unspecified")),
            ("::", Some("unspecified")),
            ("224.0.0.1", Some("multicast")),
            ("ff02::1", Some("multicast")),
            ("::ffff:127.0.0.1", Some("loopback")),
            ("::ffff:10.0.0.1", Some("private")),
            ("100.64.0.1", Some("shared")),
            ("100.127.255.254", Some("shared")),
            ("100.63.255.255", None),
            ("100.128.0.1", None),
            ("0.1.2.3", Some("unspecified")),
            ("255.255.255.255", Some("broadcast")),
            ("::127.0.0.1", Some("loopback")),
            ("::192.168.1.1", Some("private")),
            ("::93.184.216.34", None),
            ("64:ff9b::7f00:1", Some("loopback")),
            ("64:ff9b::100.64.0.9", Some("shared")),
            ("64:ff9b::93.184.216.34", None),
            ("::ffff:169.254.169.254", Some("link-local")),
            ("::ffff:255.255.255.255", Some("broadcast")),
            ("172.32.0.1", None),
            ("93.184.216.34", None),
            ("2606:2800:220:1::1", None),
            ("::ffff:93.184.216.34", None),
            ("240.0.0.1", Some("reserved")),
            ("255.255.255.254", Some("reserved")),
            ("239.255.255.255", Some("multicast")),
            ("64:ff9b:1::a00:1", Some("local NAT64")),
            ("64:ff9b:1:ffff::5db8:d822", Some("local NAT64")),
            ("64:ff9b:2::1", None),
            ("2002:7f00:1::1", Some("loopback")),
            ("2002:c0a8:101::1", Some("private")),
            ("2002:a9fe:a9fe::1", Some("link-local")),
            ("2002:5db8:d822::1", None),
        ] {
            let ip: IpAddr = ip.parse().expect("ip");
            assert_eq!(class(ip), want, "{ip}");
        }
    }

    #[test]
    fn only_listed_entries_reach_public_addresses_and_allow_admits_private_ones() {
        let policy = Policy {
            listed: vec![
                "notes.example.test:443".to_owned(),
                "lan.example.test:80".to_owned(),
            ],
            allow: vec!["owner.example.test:8443".to_owned()],
        };
        let open = TcpListener::bind("127.0.0.1:0").expect("listener");
        let port = open.local_addr().expect("addr").port();
        let connect = move |_: &SocketAddr| TcpStream::connect((Ipv4Addr::LOCALHOST, port));
        let table: [(&str, &'static [&'static str], &str, bool); 7] = [
            (
                "notes.example.test:443",
                &["93.184.216.34:443"],
                r#"{"ok":"93.184.216.34:443"}"#,
                true,
            ),
            (
                "other.example.test:443",
                &["93.184.216.34:443"],
                r#"{"error":"not_allowed"}"#,
                false,
            ),
            (
                "notes.example.test:444",
                &["93.184.216.34:444"],
                r#"{"error":"not_allowed"}"#,
                false,
            ),
            (
                "lan.example.test:80",
                &["192.168.1.5:80"],
                r#"{"error":"not_allowed"}"#,
                false,
            ),
            (
                "notes.example.test:443",
                &["93.184.216.34:443", "[::1]:443"],
                r#"{"error":"not_allowed"}"#,
                false,
            ),
            (
                "owner.example.test:8443",
                &["127.0.0.1:8443"],
                r#"{"ok":"127.0.0.1:8443"}"#,
                true,
            ),
            (
                "notes.example.test:443",
                &[],
                r#"{"error":"resolve_failed"}"#,
                false,
            ),
        ];
        for (entry, resolved, want, passed) in table {
            let mut answerer = Answerer::new(policy.clone(), resolving(resolved), connect);
            let request = format!(r#"{{"connect":"{entry}"}}"#);
            assert_eq!(
                line(answerer.answer(request.as_bytes())),
                (want.to_owned(), passed),
                "{entry} -> {resolved:?}"
            );
        }
    }

    #[test]
    fn each_address_is_tried_and_none_connecting_is_connect_failed() {
        let policy = Policy {
            listed: vec!["notes.example.test:443".to_owned()],
            allow: Vec::new(),
        };
        let open = TcpListener::bind("127.0.0.1:0").expect("listener");
        let port = open.local_addr().expect("addr").port();
        let second = |a: &SocketAddr| {
            if a.ip() == "93.184.216.35".parse::<IpAddr>().expect("ip") {
                TcpStream::connect(("127.0.0.1", port))
            } else {
                Err(io::Error::from(io::ErrorKind::TimedOut))
            }
        };
        let request = br#"{"connect":"notes.example.test:443"}"#;
        let mut answerer = Answerer::new(
            policy.clone(),
            resolving(&["93.184.216.34:443", "93.184.216.35:443"]),
            second,
        );
        assert_eq!(
            line(answerer.answer(request)),
            (r#"{"ok":"93.184.216.35:443"}"#.to_owned(), true)
        );
        let mut answerer = Answerer::new(
            policy,
            resolving(&["93.184.216.34:443"]),
            |_: &SocketAddr| Err(io::Error::from(io::ErrorKind::ConnectionRefused)),
        );
        assert_eq!(
            line(answerer.answer(request)),
            (r#"{"error":"connect_failed"}"#.to_owned(), false)
        );
    }

    #[test]
    fn a_mask_admits_subdomains_at_its_port_and_exact_entries_stay_exact() {
        let open = TcpListener::bind("127.0.0.1:0").expect("listener");
        let port = open.local_addr().expect("addr").port();
        let connect = move |_: &SocketAddr| TcpStream::connect((Ipv4Addr::LOCALHOST, port));
        let masked = Policy {
            listed: vec![
                "*.example.com:443".to_owned(),
                "notes.example.test:443".to_owned(),
            ],
            allow: Vec::new(),
        };
        let any = Policy {
            listed: vec!["*:443".to_owned()],
            allow: Vec::new(),
        };
        let public: &'static [&'static str] = &["93.184.216.34:443"];
        let ok = r#"{"ok":"93.184.216.34:443"}"#;
        let refused = r#"{"error":"not_allowed"}"#;
        let table: [(&Policy, &str, &'static [&'static str], &str, bool); 10] = [
            (&masked, "a.example.com:443", public, ok, true),
            (&masked, "b.a.example.com:443", public, ok, true),
            (&masked, "example.com:443", public, refused, false),
            (&masked, "a.example.com:80", public, refused, false),
            (&masked, "aexample.com:443", public, refused, false),
            (
                &masked,
                "a.example.com:443",
                &["10.0.0.5:443"],
                refused,
                false,
            ),
            (&masked, "notes.example.test:443", public, ok, true),
            (&masked, "a.notes.example.test:443", public, refused, false),
            (&any, "any.example.org:443", public, ok, true),
            (&any, "any.example.org:80", public, refused, false),
        ];
        for (policy, entry, resolved, want, passed) in table {
            let mut answerer = Answerer::new(policy.clone(), resolving(resolved), connect);
            let request = format!(r#"{{"connect":"{entry}"}}"#);
            assert_eq!(
                line(answerer.answer(request.as_bytes())),
                (want.to_owned(), passed),
                "{:?} {entry} -> {resolved:?}",
                policy.listed
            );
        }
    }

    #[test]
    fn a_mask_gives_at_most_thirty_two_connections() {
        let open = TcpListener::bind("127.0.0.1:0").expect("listener");
        let port = open.local_addr().expect("addr").port();
        let policy = Policy {
            listed: vec!["*.example.com:443".to_owned()],
            allow: Vec::new(),
        };
        let mut answerer = Answerer::new(
            policy,
            resolving(&["93.184.216.34:443"]),
            move |_: &SocketAddr| TcpStream::connect((Ipv4Addr::LOCALHOST, port)),
        );
        let mut kept = Vec::new();
        for n in 1..=MAX_CONNECTIONS {
            let request = format!(r#"{{"connect":"h{n}.example.com:443"}}"#);
            let (reply, socket) = answerer.answer(request.as_bytes()).expect("reply");
            assert_eq!(reply.ok.as_deref(), Some("93.184.216.34:443"), "{n}");
            kept.push(socket.expect("socket"));
        }
        assert_eq!(
            line(answerer.answer(br#"{"connect":"last.example.com:443"}"#)),
            (r#"{"error":"limit"}"#.to_owned(), false)
        );
    }

    #[test]
    fn the_thirty_third_request_is_limit_and_malformed_lines_get_no_reply() {
        let open = TcpListener::bind("127.0.0.1:0").expect("listener");
        let port = open.local_addr().expect("addr").port();
        let entry = format!("127.0.0.1:{port}");
        let policy = Policy {
            listed: Vec::new(),
            allow: vec![entry.clone()],
        };
        let mut answerer = Answerer::new(
            policy,
            |e: &str| e.to_socket_addrs().map(Iterator::collect),
            |a: &SocketAddr| TcpStream::connect(a),
        );
        let request = format!(r#"{{"connect":"{entry}"}}"#);
        let mut kept = Vec::new();
        for n in 1..=MAX_CONNECTIONS {
            let (reply, socket) = answerer.answer(request.as_bytes()).expect("reply");
            assert_eq!(reply.ok.as_deref(), Some(entry.as_str()), "{n}");
            kept.push(socket.expect("socket"));
        }
        assert_eq!(
            line(answerer.answer(request.as_bytes())),
            (r#"{"error":"limit"}"#.to_owned(), false)
        );
        for malformed in [&b"connect me"[..], br#"{"connect":"a:1","x":1}"#, b"{}"] {
            assert!(answerer.answer(malformed).is_none(), "{}", reply(malformed));
        }
    }

    /// Reads one reply line from `stream` and the fds that came with it.
    fn receive(stream: &UnixStream) -> (String, Vec<OwnedFd>) {
        let mut got = Vec::new();
        let mut fds = Vec::new();
        while !got.ends_with(b"\n") {
            let mut buf = [0u8; 256];
            let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
            let mut control = RecvAncillaryBuffer::new(&mut space);
            let msg = rustix::net::recvmsg(
                stream,
                &mut [IoSliceMut::new(&mut buf)],
                &mut control,
                RecvFlags::empty(),
            )
            .expect("recvmsg");
            assert!(msg.bytes > 0, "the broker closed");
            got.extend_from_slice(&buf[..msg.bytes]);
            for message in control.drain() {
                if let RecvAncillaryMessage::ScmRights(rights) = message {
                    fds.extend(rights);
                }
            }
        }
        (reply(&got), fds)
    }

    #[test]
    fn an_ok_reply_carries_the_connected_socket_over_scm_rights() {
        let source = TcpListener::bind("127.0.0.1:0").expect("source");
        let port = source.local_addr().expect("addr").port();
        let entry = format!("127.0.0.1:{port}");
        let (runner, connector) = UnixStream::pair().expect("pair");
        let policy = Policy {
            listed: Vec::new(),
            allow: vec![entry.clone()],
        };
        let server = thread::spawn(move || {
            let mut answerer = Answerer::new(
                policy,
                |e: &str| e.to_socket_addrs().map(Iterator::collect),
                |a: &SocketAddr| TcpStream::connect(a),
            );
            serve(&runner, &mut answerer, None);
        });
        let mut writer = &connector;
        writeln!(writer, r#"{{"connect":"{entry}"}}"#).expect("request");
        let (line, mut fds) = receive(&connector);
        assert_eq!(line, format!("{{\"ok\":\"{entry}\"}}\n"));
        assert_eq!(fds.len(), 1);
        let (mut accepted, _) = source.accept().expect("accept");
        accepted.write_all(b"first line\n").expect("source writes");
        let mut passed = BufReader::new(TcpStream::from(fds.remove(0)));
        let mut first = String::new();
        passed
            .read_line(&mut first)
            .expect("read through the passed socket");
        assert_eq!(first, "first line\n");
        writeln!(writer, r#"{{"connect":"127.0.0.1:1"}}"#).expect("request");
        let (line, fds) = receive(&connector);
        assert_eq!(line, "{\"error\":\"not_allowed\"}\n");
        assert!(fds.is_empty());
        writer.write_all(b"not json\n").expect("malformed");
        server.join().expect("the broker ends on a malformed line");
    }

    #[test]
    fn a_connect_in_flight_ends_when_the_run_ends() {
        // A listener that never accepts, with its queue of one full: the kernel drops further
        // SYNs, so a connect to it stays in flight.
        let full = TcpListener::bind("127.0.0.1:0").expect("listener");
        rustix::net::listen(&full, 0).expect("backlog 0");
        let address = full.local_addr().expect("addr");
        let _queued = TcpStream::connect(address).expect("the queued connection");
        let (ended, watched) = UnixStream::pair().expect("pair");
        let started = std::time::Instant::now();
        let attempt = thread::spawn(move || connect(&address, &watched));
        ended.shutdown(Shutdown::Both).expect("end the run");
        let result = attempt.join().expect("the connect thread");
        assert_eq!(
            result.map(|_| ()).map_err(|e| e.to_string()),
            Err("the run ended".to_owned())
        );
        assert!(
            started.elapsed() < CONNECT_TIMEOUT / 2,
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn the_broker_unlinks_its_socket_once_connected_and_ends_with_its_run() {
        let scratch = Scratch::new("broker");
        let path = scratch.0.join("run.sock");
        let broker = Broker::listen(&path, Policy::default(), None).expect("listen");
        let mode = fs::metadata(&path).expect("socket").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let conn = UnixStream::connect(&path).expect("connect");
        let mut writer = &conn;
        writeln!(writer, r#"{{"connect":"a.example.test:1"}}"#).expect("request");
        let (line, _) = receive(&conn);
        assert_eq!(line, "{\"error\":\"not_allowed\"}\n");
        assert!(!path.exists());
        drop(broker);
        let mut rest = Vec::new();
        assert_eq!((&conn).read_to_end(&mut rest).expect("eof"), 0);

        let unused = scratch.0.join("unused.sock");
        drop(Broker::listen(&unused, Policy::default(), None).expect("listen"));
        assert!(!unused.exists());
        assert_eq!(fs::read_dir(&scratch.0).expect("dir").count(), 0);
    }

    /// The grant of the synthetic Google client and grant of `scope`, calling as `caller`.
    fn grant(caller: Caller, scope: Option<&str>) -> Grant {
        Grant {
            entry: Entry::Registry(paseka_stash::connectors::find("google").expect("google")),
            caller,
            secrets: fake_google::secrets(scope),
            holder: PathBuf::from("/nonexistent/holder"),
        }
    }

    /// Starts an in-process holder that sends to `google`, counting its starts in `starts`.
    fn in_process(
        google: SocketAddr,
        starts: &AtomicUsize,
    ) -> impl FnMut(&Grant) -> io::Result<Holder> + '_ {
        move |grant: &Grant| {
            starts.fetch_add(1, Ordering::SeqCst);
            let (ours, theirs) = UnixStream::pair()?;
            let mut writer = theirs.try_clone()?;
            thread::spawn(move || {
                let mut https = holder::loopback_client(google);
                let _ = holder::serve(&mut BufReader::new(theirs), &mut writer, &mut https);
            });
            Holder::open(grant, Box::new(ours.try_clone()?), Box::new(ours))
        }
    }

    /// One call of the connector: method, host and path.
    type Call<'a> = (&'a str, &'a str, &'a str);

    /// Each answer line the connector read, with the body it announces.
    type Answers = Vec<(Value, Vec<u8>)>;

    /// What the connector read for `calls` from a broker of `grant` against `google`: each
    /// answer line with the body it announces, everything it received, and how often the holder
    /// started.
    fn exchange(
        google: &FakeGoogle,
        grant: Option<Grant>,
        calls: &[Call<'_>],
    ) -> (Answers, Vec<u8>, usize) {
        let starts = AtomicUsize::new(0);
        let counted = &starts;
        let addr = google.addr;
        let (runner, connector) = UnixStream::pair().expect("pair");
        let (got, received) = thread::scope(|scope| {
            scope.spawn(move || {
                let mut answerer = Answerer::new(
                    Policy::default(),
                    |_: &str| Ok(Vec::new()),
                    |_: &SocketAddr| Err(io::Error::other("no connect in this test")),
                );
                let mut calls = grant.map(|grant| Calls::new(grant, in_process(addr, counted)));
                serve(&runner, &mut answerer, calls.as_mut());
            });
            let mut reader = BufReader::new(&connector);
            let (mut got, mut received) = (Vec::new(), Vec::new());
            for (method, host, path) in calls {
                let mut writer = &connector;
                let call = json!({"method": method, "host": host, "path": path});
                writeln!(writer, "{call}").expect("call");
                let mut line = Vec::new();
                reader.read_until(b'\n', &mut line).expect("answer");
                let answer: Value = serde_json::from_slice(&line).expect("answer line");
                let length = answer["length"].as_u64().unwrap_or(0);
                let mut body = vec![0; usize::try_from(length).expect("length")];
                reader.read_exact(&mut body).expect("body");
                received.extend_from_slice(&line);
                received.extend_from_slice(&body);
                got.push((answer, body));
            }
            connector.shutdown(Shutdown::Both).expect("close");
            (got, received)
        });
        (got, received, starts.load(Ordering::SeqCst))
    }

    const GMAIL: &str = "gmail.googleapis.com";

    #[test]
    fn a_background_read_reaches_the_api_with_the_injected_token_and_the_connector_never_sees_it() {
        let google = FakeGoogle::start();
        let list = format!("{MESSAGE}?maxResults=500");
        let one = format!("{MESSAGE}/18c0000000000001?format=raw");
        let (got, received, starts) = exchange(
            &google,
            Some(grant(Caller::Background, Some(GMAIL_SCOPE))),
            &[("GET", GMAIL, &list), ("GET", GMAIL, &one)],
        );
        let statuses: Vec<Option<u64>> = got.iter().map(|(a, _)| a["status"].as_u64()).collect();
        assert_eq!(statuses, [Some(200), Some(200)]);
        assert_eq!(got[1].1, fake_google::message_body("18c0000000000001"));
        assert_eq!(starts, 1);
        let seen = google.take_seen();
        let lines: Vec<String> = seen.iter().map(fake_google::Seen::line).collect();
        assert_eq!(
            lines,
            [
                "POST /token".to_owned(),
                format!("GET {list}"),
                format!("GET {one}")
            ]
        );
        let bearer = format!("Bearer {ACCESS_TOKEN}");
        assert!(
            seen[0]
                .body
                .contains(&format!("refresh_token={REFRESH_TOKEN}")),
            "the refresh carries the grant's refresh token"
        );
        assert!(
            seen[1..]
                .iter()
                .all(|s| s.authorization.as_deref() == Some(bearer.as_str())),
            "each read carries the refreshed access token"
        );
        let received = String::from_utf8_lossy(&received);
        for (what, secret) in [
            ("the access token", ACCESS_TOKEN),
            ("the refresh token", REFRESH_TOKEN),
            ("the client secret", CLIENT_SECRET),
        ] {
            assert!(!received.contains(secret), "{what} reached the connector");
        }
    }

    #[test]
    fn background_writes_and_external_acts_are_refused_before_a_byte_is_sent() {
        let google = FakeGoogle::start();
        let modify = format!("{MESSAGE}/18c0000000000001/modify");
        let delete = format!("{MESSAGE}/18c0000000000001");
        let send = format!("{MESSAGE}/send");
        let (got, _, starts) = exchange(
            &google,
            Some(grant(Caller::Background, Some(GMAIL_SCOPE))),
            &[
                ("POST", GMAIL, &modify),
                ("POST", GMAIL, &send),
                ("DELETE", GMAIL, &delete),
            ],
        );
        let refused = |name: &str, tag: &str| {
            json!({
                "error": "refused",
                "message": format!("a background caller may not make {name} ({tag})"),
                "operation": name,
                "tag": tag,
            })
        };
        let answers: Vec<Value> = got.into_iter().map(|(answer, _)| answer).collect();
        assert_eq!(
            answers,
            [
                refused("gmail.messages.modify", "write_self"),
                refused("gmail.messages.send", "act_external"),
                refused("gmail.messages.delete", "act_external"),
            ]
        );
        assert_eq!(starts, 0);
        assert_eq!(google.take_lines(), [] as [String; 0]);
    }

    #[test]
    fn a_background_calendar_run_reads_and_each_calendar_write_is_refused_before_a_byte_is_sent() {
        const CALENDAR: &str = "www.googleapis.com";
        const EVENTS: &str = "/calendar/v3/calendars/primary/events";
        let google = FakeGoogle::start();
        let event = format!("{EVENTS}/evt0001");
        let moved = format!("{event}/move");
        let background = || Some(grant(Caller::Background, Some(CALENDAR_SCOPE)));
        let (got, _, starts) = exchange(
            &google,
            background(),
            &[
                ("POST", CALENDAR, EVENTS),
                ("PATCH", CALENDAR, &event),
                ("DELETE", CALENDAR, &event),
                ("POST", CALENDAR, &moved),
            ],
        );
        let refused = |name: &str, tag: &str| {
            json!({
                "error": "refused",
                "message": format!("a background caller may not make {name} ({tag})"),
                "operation": name,
                "tag": tag,
            })
        };
        let answers: Vec<Value> = got.into_iter().map(|(answer, _)| answer).collect();
        assert_eq!(
            answers,
            [
                refused("calendar.events.insert", "write_self"),
                refused("calendar.events.patch", "write_self"),
                refused("calendar.events.delete", "act_external"),
                refused("calendar.events.move", "act_external"),
            ]
        );
        assert_eq!(starts, 0);
        assert_eq!(google.take_lines(), [] as [String; 0]);

        let list = format!("{EVENTS}?maxResults=250&syncToken=sync-1");
        let (got, _, starts) = exchange(&google, background(), &[("GET", CALENDAR, &list)]);
        // The fake has no calendar: its 404 shows the read reached the API.
        assert_eq!(got[0].0["status"], 404);
        assert_eq!(starts, 1);
        assert_eq!(
            google.take_lines(),
            ["POST /token".to_owned(), format!("GET {list}")]
        );
    }

    #[test]
    fn the_assistant_writes_its_own_data_and_reaches_the_gate_for_an_external_act() {
        let google = FakeGoogle::start();
        let modify = format!("{MESSAGE}/18c0000000000001/modify");
        let send = format!("{MESSAGE}/send");
        let (got, _, starts) = exchange(
            &google,
            Some(grant(Caller::Assistant, Some(GMAIL_SCOPE))),
            &[("POST", GMAIL, &send), ("POST", GMAIL, &modify)],
        );
        assert_eq!(
            got[0].0,
            json!({
                "error": "gated",
                "message": "the assistant makes gmail.messages.send (act_external) only with the \
                            owner's confirmation at the gate",
                "operation": "gmail.messages.send",
                "tag": "act_external",
            })
        );
        // The fake has no modify: its 404 shows the write reached the API.
        assert_eq!(got[1].0["status"], 404);
        assert_eq!(starts, 1);
        assert_eq!(
            google.take_lines(),
            ["POST /token".to_owned(), format!("POST {modify}")]
        );
    }

    #[test]
    fn a_call_no_operation_declares_is_refused_whoever_calls() {
        let names: Vec<String> = match &paseka_stash::connectors::find("google")
            .expect("google")
            .check
        {
            Check::OAuth(oauth) => (oauth.services.iter())
                .flat_map(|s| s.operations)
                .map(|op| op.name.to_owned())
                .collect(),
            Check::Header(_) => panic!("google is a grant"),
        };
        let settings = "/gmail/v1/users/me/settings/filters";
        let dotted = format!("{MESSAGE}/../labels");
        let escaped = format!("{MESSAGE}/18c0%2F1");
        let spaced = format!("{MESSAGE}?q=a b");
        let calls: [Call<'_>; 8] = [
            ("GET", GMAIL, settings),
            (
                "GET",
                "www.googleapis.com",
                "/calendar/v3/calendars/primary/acl",
            ),
            (
                "GET",
                "www.googleapis.com",
                "/calendar/v3/calendars/owner%40example.test/events",
            ),
            ("POST", "oauth2.googleapis.com", "/token"),
            ("GET", "mail.example.test", MESSAGE),
            ("GET", GMAIL, &dotted),
            ("GET", GMAIL, &escaped),
            ("PUT", GMAIL, MESSAGE),
        ];
        let google = FakeGoogle::start();
        for caller in [Caller::Background, Caller::Assistant, Caller::Plugin(names)] {
            let (got, _, starts) = exchange(
                &google,
                Some(grant(caller.clone(), Some(GMAIL_SCOPE))),
                &calls,
            );
            let codes: Vec<&str> = got
                .iter()
                .filter_map(|(a, _)| a["error"].as_str())
                .collect();
            assert_eq!(codes, ["not_declared"; 8], "{caller}");
            assert_eq!(starts, 0, "{caller}");
        }
        let (got, _, _) = exchange(&google, None, &[("GET", GMAIL, MESSAGE)]);
        assert_eq!(
            got[0].0,
            json!({"error": "not_declared", "message": "the run has no grant"})
        );
        let (got, _, _) = exchange(
            &google,
            Some(grant(Caller::Background, Some(GMAIL_SCOPE))),
            &[("GET", GMAIL, &spaced)],
        );
        assert_eq!(
            got[0].0,
            json!({
                "error": "not_declared",
                "message": format!("google declares no GET {GMAIL}{MESSAGE}"),
            })
        );
        assert_eq!(google.take_lines(), [] as [String; 0]);
    }

    #[test]
    fn a_refused_refresh_ends_the_call_in_auth_failed() {
        let google = FakeGoogle::start();
        google.token_answer(400, r#"{"error": "invalid_grant"}"#);
        let (got, received, _) = exchange(
            &google,
            Some(grant(Caller::Background, Some(GMAIL_SCOPE))),
            &[("GET", GMAIL, MESSAGE)],
        );
        assert_eq!(
            got[0].0,
            json!({
                "error": "auth_failed",
                "message": "the token refresh at oauth2.googleapis.com answered HTTP 400 invalid_grant",
            })
        );
        assert!(
            !String::from_utf8_lossy(&received).contains(REFRESH_TOKEN),
            "the refresh token reached the connector"
        );
        assert_eq!(google.take_lines(), ["POST /token"]);
    }

    /// The host and the synthetic key of the api source `notes`.
    const NOTES: &str = "api.example.test";
    const NOTES_KEY: &str = "synthetic-key-one";

    /// The grant of the api source `notes` registered for [`NOTES`], its key in `Authorization`
    /// after `Token `, calling as `caller`.
    fn api_grant(caller: Caller) -> Grant {
        Grant {
            entry: Entry::Api {
                name: "notes".to_owned(),
                api: Api {
                    host: NOTES.to_owned(),
                    header: "Authorization".to_owned(),
                    prefix: "Token ".to_owned(),
                    secret: "NOTES_KEY".to_owned(),
                    explore: "/".to_owned(),
                },
            },
            caller,
            secrets: BTreeMap::from([("NOTES_KEY".to_owned(), NOTES_KEY.to_owned())]),
            holder: PathBuf::from("/nonexistent/holder"),
        }
    }

    #[test]
    fn a_background_read_of_an_api_source_carries_its_key_in_its_header_and_never_to_the_connector()
    {
        let google = FakeGoogle::start();
        let list = format!("{MESSAGE}?order=asc");
        let (got, received, starts) = exchange(
            &google,
            Some(api_grant(Caller::Background)),
            &[("GET", NOTES, list.as_str())],
        );
        assert_eq!(got[0].0["status"], 200);
        assert_eq!(starts, 1);
        let seen = google.take_seen();
        assert_eq!(
            seen.iter().map(fake_google::Seen::line).collect::<Vec<_>>(),
            [format!("GET {list}")]
        );
        let keyed = format!("Token {NOTES_KEY}");
        assert!(
            seen[0].authorization.as_deref() == Some(keyed.as_str()),
            "the key goes in the registered header after its prefix"
        );
        assert!(
            !String::from_utf8_lossy(&received).contains(NOTES_KEY),
            "the key reached the connector"
        );
    }

    #[test]
    fn a_write_or_another_host_of_an_api_source_is_not_declared_before_a_byte_is_sent() {
        let calls: [Call<'_>; 7] = [
            ("POST", NOTES, MESSAGE),
            ("PUT", NOTES, MESSAGE),
            ("PATCH", NOTES, MESSAGE),
            ("DELETE", NOTES, MESSAGE),
            ("GET", "other.example.test", MESSAGE),
            ("GET", "api.example.test.other.example", MESSAGE),
            ("GET", NOTES, "gmail/v1"),
        ];
        let google = FakeGoogle::start();
        for caller in [Caller::Background, Caller::Assistant] {
            let (got, _, starts) = exchange(&google, Some(api_grant(caller.clone())), &calls);
            let codes: Vec<&str> = got
                .iter()
                .filter_map(|(a, _)| a["error"].as_str())
                .collect();
            assert_eq!(codes, ["not_declared"; 7], "{caller}");
            assert_eq!(starts, 0, "{caller}");
        }
        let (got, _, _) = exchange(
            &google,
            Some(api_grant(Caller::Background)),
            &[("POST", NOTES, "/v1/notes?send=1")],
        );
        assert_eq!(
            got[0].0,
            json!({
                "error": "not_declared",
                "message": "notes declares no POST api.example.test/v1/notes",
            })
        );
        assert_eq!(google.take_lines(), [] as [String; 0]);
    }
}
