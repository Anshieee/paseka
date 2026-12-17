//! The run's network (ADR-0056 section 5.3): the connector has no TCP connect of its own, so it
//! asks the runner's broker, fd 3 named `broker`, for `host:443` with a C11 `BrokerRequest` line
//! and gets the connected socket by `SCM_RIGHTS`; TLS over it comes from `paseka-https`.

use std::io::{self, IoSliceMut, Read, Write};
use std::mem::MaybeUninit;
use std::net::{SocketAddr, TcpStream};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;

use listenfd::ListenFd;
use paseka_contracts::generated::c11::{BrokerReply, BrokerRequest, Error, ErrorCode};
use paseka_https::{Dial, TIMEOUT, Tls, TlsConfig};
use rustix::net::{
    AddressFamily, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SocketType,
};

use crate::stdio::fail;

/// The longest reply line the broker sends.
const MAX_REPLY: usize = 4096;

/// The address of the test switch `--loopback HOST:PORT` in `args`, the arguments after the
/// program; none without arguments.
///
/// # Errors
/// `bad_request` for any other argument, and for `--loopback` without the `loopback-http` test
/// switch or with an address that is not `ip:port` on a loopback address.
pub fn loopback(args: &[String]) -> Result<Option<SocketAddr>, Error> {
    match args {
        [] => Ok(None),
        #[cfg(feature = "loopback-http")]
        [flag, addr] if flag == "--loopback" => match addr.parse::<SocketAddr>() {
            Ok(addr) if addr.ip().is_loopback() => Ok(Some(addr)),
            _ => Err(fail(
                ErrorCode::BadRequest,
                format!("--loopback {addr:?} is not a loopback ip:port"),
            )),
        },
        _ => Err(fail(
            ErrorCode::BadRequest,
            format!("unknown arguments {args:?}"),
        )),
    }
}

/// How a connection reaches its host: TLS to `host:443`, or under the test switch plain HTTP to
/// a loopback address.
enum Mode {
    Tls(TlsConfig),
    Loopback(SocketAddr),
}

/// The run's broker: the [`Dial`] of a connector's client.
pub struct BrokerDial {
    stream: UnixStream,
    mode: Mode,
}

impl BrokerDial {
    /// The broker systemd passed to this process, dialing TLS to each host, or plain HTTP to
    /// `loopback` when the test switch names one.
    ///
    /// # Errors
    /// `internal` when no broker fd was passed or TLS cannot be configured.
    pub fn take(loopback: Option<SocketAddr>) -> Result<Self, Error> {
        let stream = broker().map_err(|e| fail(ErrorCode::Internal, format!("no broker: {e}")))?;
        let mode = match loopback {
            Some(addr) => Mode::Loopback(addr),
            None => {
                Mode::Tls(paseka_https::tls_config().map_err(|e| fail(ErrorCode::Internal, e))?)
            }
        };
        Ok(Self { stream, mode })
    }

    /// The connected socket for `entry` (`host:port`), or the broker's reason.
    fn socket(&self, entry: &str) -> Result<TcpStream, String> {
        let request = BrokerRequest {
            connect: entry.to_owned(),
        };
        let mut line = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
        line.push(b'\n');
        (&self.stream)
            .write_all(&line)
            .map_err(|e| format!("broker write: {e}"))?;
        let (mut reply, mut fd): (Vec<u8>, Option<OwnedFd>) = (Vec::new(), None);
        while !reply.ends_with(b"\n") {
            let mut buf = [0u8; 256];
            let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
            let mut control = RecvAncillaryBuffer::new(&mut space);
            let got = rustix::net::recvmsg(
                &self.stream,
                &mut [IoSliceMut::new(&mut buf)],
                &mut control,
                RecvFlags::CMSG_CLOEXEC,
            )
            .map_err(|e| format!("broker recvmsg: {e}"))?;
            if got.bytes == 0 {
                return Err("the broker closed".to_owned());
            }
            reply.extend_from_slice(&buf[..got.bytes]);
            for message in control.drain() {
                if let RecvAncillaryMessage::ScmRights(mut rights) = message {
                    fd = fd.or_else(|| rights.next());
                }
            }
            if reply.len() > MAX_REPLY {
                return Err("the broker's reply is too long".to_owned());
            }
        }
        reply.pop();
        let answer: BrokerReply = serde_json::from_slice(&reply)
            .map_err(|e| format!("the broker's reply is not C11: {e}"))?;
        let tcp = match (answer.ok, answer.error, fd) {
            (Some(_), _, Some(fd)) => TcpStream::from(fd),
            (_, Some(code), _) => return Err(format!("broker: {} {entry}", code.as_str())),
            _ => return Err(format!("broker: no socket for {entry}")),
        };
        tcp.set_read_timeout(Some(TIMEOUT))
            .and_then(|()| tcp.set_write_timeout(Some(TIMEOUT)))
            .map_err(|e| format!("socket: {e}"))?;
        Ok(tcp)
    }
}

impl Dial for BrokerDial {
    type Conn = Conn;

    fn dial(&mut self, host: &str) -> Result<Conn, String> {
        match &self.mode {
            Mode::Tls(config) => {
                let tcp = self.socket(&format!("{host}:443"))?;
                paseka_https::tls(config, host, tcp).map(|tls| Conn::Tls(Box::new(tls)))
            }
            Mode::Loopback(addr) => self.socket(&addr.to_string()).map(Conn::Plain),
        }
    }
}

/// One connection of a run.
pub enum Conn {
    /// TLS to the host.
    Tls(Box<Tls<TcpStream>>),
    /// Plain HTTP to the test switch's loopback address.
    Plain(TcpStream),
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tls(stream) => stream.read(buf),
            Self::Plain(stream) => stream.read(buf),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tls(stream) => stream.write(buf),
            Self::Plain(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Tls(stream) => stream.flush(),
            Self::Plain(stream) => stream.flush(),
        }
    }
}

/// The broker socket systemd passed to this pid as the fd named `broker` (`sd_listen_fds(3)`),
/// taken once.
fn broker() -> Result<UnixStream, String> {
    let var = |name: &str| std::env::var(name).map_err(|e| format!("{name}: {e}"));
    // listenfd accepts a missing LISTEN_PID; a connector run always has one.
    if var("LISTEN_PID")?.parse::<u32>().ok() != Some(std::process::id()) {
        return Err("LISTEN_PID is not this process".to_owned());
    }
    let names = var("LISTEN_FDNAMES")?;
    let index = names
        .split(':')
        .position(|name| name == "broker")
        .ok_or_else(|| format!("no fd named broker in LISTEN_FDNAMES {names}"))?;
    let family = i32::from(AddressFamily::UNIX.as_raw());
    let stream = i32::try_from(SocketType::STREAM.as_raw()).map_err(|e| e.to_string())?;
    ListenFd::from_env()
        .take_custom::<UnixStream>(index, family, stream, "unix stream socket")
        .map_err(|e| format!("fd {index} of LISTEN_FDS: {e}"))?
        .ok_or_else(|| format!("LISTEN_FDS passes no fd {index}"))
}
