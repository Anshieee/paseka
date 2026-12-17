//! HTTPS through the run's network broker (ADR-0151): the program has no TCP connect of its own
//! (Landlock), so it asks the host's broker on `Request.broker` for `host:443` with a C11
//! `BrokerRequest` line and gets the connected socket by `SCM_RIGHTS`; HTTP/1.1 with keep-alive
//! and TLS come from `paseka-https` (ADR-0191).

use std::io::{IoSliceMut, Write};
use std::mem::MaybeUninit;
use std::net::TcpStream;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;

use paseka_contracts::generated::c11::{BrokerReply, BrokerRequest};
use paseka_https::{Client, Dial, TIMEOUT, Tls, TlsConfig};
use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags};

/// The name the program gives itself in `User-Agent`.
const AGENT: &str = "paseka-plugin-garmin";

/// The run's broker and the TLS configuration: the [`Dial`] of the program.
pub struct BrokerDial {
    stream: UnixStream,
    tls: TlsConfig,
}

/// The program's client: HTTPS through the run's broker.
pub type Broker = Client<BrokerDial>;

/// The client over the broker socket `path` of the request.
///
/// # Errors
/// The socket cannot be reached, or TLS cannot be configured.
pub fn connect(path: &str) -> Result<Broker, String> {
    let stream = UnixStream::connect(path).map_err(|e| format!("broker {path}: {e}"))?;
    let tls = paseka_https::tls_config()?;
    Ok(Client::new(BrokerDial { stream, tls }, AGENT))
}

impl BrokerDial {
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
            if reply.len() > 4096 {
                return Err("the broker's reply is too long".to_owned());
            }
        }
        reply.pop();
        let answer: BrokerReply = serde_json::from_slice(&reply)
            .map_err(|e| format!("the broker's reply is not C11: {e}"))?;
        match (answer.ok, answer.error, fd) {
            (Some(_), _, Some(fd)) => Ok(TcpStream::from(fd)),
            (_, Some(code), _) => Err(format!("broker: {} {entry}", code.as_str())),
            _ => Err(format!("broker: no socket for {entry}")),
        }
    }
}

impl Dial for BrokerDial {
    type Conn = Tls<TcpStream>;

    fn dial(&mut self, host: &str) -> Result<Self::Conn, String> {
        let tcp = self.socket(&format!("{host}:443"))?;
        tcp.set_read_timeout(Some(TIMEOUT))
            .and_then(|()| tcp.set_write_timeout(Some(TIMEOUT)))
            .map_err(|e| format!("socket: {e}"))?;
        paseka_https::tls(&self.tls, host, tcp)
    }
}
