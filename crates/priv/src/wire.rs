//! The module-internal wire between `paseka-priv` and `paseka-priv serve` (ADR-0073 section 7).
//!
//! One request line per connection, at most [`MAX_REQUEST`] bytes with its newline:
//! `{"op":"list"}` or `{"op":"run","id":"<id>","args":["<value>"]}`; a `run` line carries the
//! client's stdout as one `SCM_RIGHTS` descriptor (ADR-0118 section 12.1). The reply is one JSON
//! header line, `{"decision":"refused","reason":"<reason>"}`, `{"decision":"ok","commands":
//! [{"id":..,"arg":[..]}]}` for `list`, or for `run` `{"decision":"ok","exit":..,"signal":..,
//! "timed_out":..,"stdout_bytes":N,"stderr_bytes":M,"truncated":..}` followed by exactly N bytes
//! of stdout and M bytes of stderr; N is 0 for a `stdout = "caller"` command.

use std::io::{self, IoSlice, IoSliceMut, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;

use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
};
use serde_json::{Map, Value};

/// Bytes of a request line, its newline included.
pub const MAX_REQUEST: usize = 4096;

/// A decoded request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// The ids and argument choices of the policy.
    List,
    /// One command.
    Run {
        /// Its id.
        id: String,
        /// The arguments asked for; the policy allows none or one.
        args: Vec<String>,
    },
}

/// Why a request line is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// Longer than [`MAX_REQUEST`].
    TooLarge,
    /// Not one line of a request object, or not read in time.
    Malformed,
}

impl Fault {
    /// The audit's reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TooLarge => "too_large",
            Self::Malformed => "malformed",
        }
    }
}

/// Reads one request line of at most [`MAX_REQUEST`] bytes from `r`.
///
/// # Errors
/// [`Fault::TooLarge`] past the cap, [`Fault::Malformed`] on EOF before the newline or a read
/// error (the socket's timeout included).
pub fn read_line(r: &mut impl Read) -> Result<Vec<u8>, Fault> {
    let mut buf = Vec::with_capacity(256);
    let mut chunk = [0u8; 1024];
    loop {
        let n = match r.read(&mut chunk) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(Fault::Malformed),
        };
        if n == 0 {
            return Err(Fault::Malformed);
        }
        if let Some(end) = chunk[..n].iter().position(|&b| b == b'\n') {
            if buf.len() + end + 1 > MAX_REQUEST {
                return Err(Fault::TooLarge);
            }
            buf.extend_from_slice(&chunk[..end]);
            return Ok(buf);
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() >= MAX_REQUEST {
            return Err(Fault::TooLarge);
        }
    }
}

/// A socket read that keeps the descriptors arriving with its bytes.
struct Receiver<'a> {
    stream: &'a UnixStream,
    fds: Vec<OwnedFd>,
    cut: bool,
}

impl Read for Receiver<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut control = RecvAncillaryBuffer::new(&mut space);
        let msg = recvmsg(
            self.stream,
            &mut [IoSliceMut::new(buf)],
            &mut control,
            RecvFlags::CMSG_CLOEXEC,
        )?;
        self.cut |= msg.flags.contains(ReturnFlags::CTRUNC);
        for message in control.drain() {
            if let RecvAncillaryMessage::ScmRights(fds) = message {
                self.fds.extend(fds);
            }
        }
        Ok(msg.bytes)
    }
}

/// Reads one request line from `stream` with the descriptor sent with it, if any.
///
/// # Errors
/// As [`read_line`]; [`Fault::Malformed`] also for more than one descriptor.
pub fn read_request(stream: &UnixStream) -> Result<(Vec<u8>, Option<OwnedFd>), Fault> {
    let mut rx = Receiver {
        stream,
        fds: Vec::new(),
        cut: false,
    };
    let line = read_line(&mut rx)?;
    if rx.cut || rx.fds.len() > 1 {
        return Err(Fault::Malformed);
    }
    Ok((line, rx.fds.pop()))
}

/// Writes the request line of `req` to `stream`, with `fd` as one `SCM_RIGHTS` descriptor.
///
/// # Errors
/// The send's error.
pub fn send(stream: &mut UnixStream, req: &Request, fd: Option<BorrowedFd<'_>>) -> io::Result<()> {
    let line = encode(req);
    let Some(fd) = fd else {
        return stream.write_all(&line);
    };
    let fds = [fd];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !control.push(SendAncillaryMessage::ScmRights(&fds)) {
        return Err(io::Error::other("no room for the descriptor"));
    }
    let sent = loop {
        match sendmsg(
            &*stream,
            &[IoSlice::new(&line)],
            &mut control,
            SendFlags::empty(),
        ) {
            Err(rustix::io::Errno::INTR) => {}
            done => break done?,
        }
    };
    stream.write_all(&line[sent..])
}

/// Decodes a request line without its newline.
///
/// # Errors
/// [`Fault::Malformed`] for anything but the two shapes, unknown keys included.
pub fn decode(line: &[u8]) -> Result<Request, Fault> {
    let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(line) else {
        return Err(Fault::Malformed);
    };
    let only = |keys: &[&str]| obj.keys().all(|k| keys.contains(&k.as_str()));
    match obj.get("op").and_then(Value::as_str) {
        Some("list") if only(&["op"]) => Ok(Request::List),
        Some("run") if only(&["op", "id", "args"]) => {
            let id = obj
                .get("id")
                .and_then(Value::as_str)
                .ok_or(Fault::Malformed)?;
            let args = match obj.get("args") {
                None => Vec::new(),
                Some(Value::Array(items)) => items
                    .iter()
                    .map(|v| v.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
                    .ok_or(Fault::Malformed)?,
                Some(_) => return Err(Fault::Malformed),
            };
            Ok(Request::Run {
                id: id.to_owned(),
                args,
            })
        }
        _ => Err(Fault::Malformed),
    }
}

/// The request line of `req`, with its newline.
pub fn encode(req: &Request) -> Vec<u8> {
    let mut obj = Map::new();
    match req {
        Request::List => {
            obj.insert("op".into(), "list".into());
        }
        Request::Run { id, args } => {
            obj.insert("op".into(), "run".into());
            obj.insert("id".into(), id.as_str().into());
            obj.insert("args".into(), args.clone().into());
        }
    }
    let mut line = Value::Object(obj).to_string().into_bytes();
    line.push(b'\n');
    line
}

/// The header of a refusal, with its newline.
pub fn refused(reason: &str) -> Vec<u8> {
    let mut line = serde_json::json!({"decision": "refused", "reason": reason})
        .to_string()
        .into_bytes();
    line.push(b'\n');
    line
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsFd;

    use super::*;
    use crate::test_reads::Reads;

    #[test]
    fn round_trip() {
        for req in [
            Request::List,
            Request::Run {
                id: "a".into(),
                args: vec!["x".into()],
            },
            Request::Run {
                id: "b".into(),
                args: vec![],
            },
        ] {
            let line = encode(&req);
            let mut r = line.as_slice();
            assert_eq!(decode(&read_line(&mut r).expect("line")), Ok(req));
        }
    }

    #[test]
    fn carries_one_descriptor_with_the_line() {
        let req = Request::Run {
            id: "a".into(),
            args: vec![],
        };
        let (mut client, server) = UnixStream::pair().expect("pair");
        let (mut reader, writer) = io::pipe().expect("pipe");
        send(&mut client, &req, Some(writer.as_fd())).expect("send");
        drop(writer);
        let (line, fd) = read_request(&server).expect("request");
        assert_eq!(decode(&line), Ok(req.clone()));
        let mut passed = std::fs::File::from(fd.expect("a descriptor"));
        passed.write_all(b"through").expect("write");
        drop(passed);
        let mut got = Vec::new();
        reader.read_to_end(&mut got).expect("read");
        assert_eq!(got, b"through");

        let (mut client, server) = UnixStream::pair().expect("pair");
        send(&mut client, &req, None).expect("send");
        let (line, fd) = read_request(&server).expect("request");
        assert_eq!((decode(&line), fd.is_none()), (Ok(req.clone()), true));

        let (client, server) = UnixStream::pair().expect("pair");
        let (r, w) = io::pipe().expect("pipe");
        let fds = [r.as_fd(), w.as_fd()];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(2))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        assert!(control.push(SendAncillaryMessage::ScmRights(&fds)));
        let line = encode(&req);
        sendmsg(
            &client,
            &[IoSlice::new(&line)],
            &mut control,
            SendFlags::empty(),
        )
        .expect("send");
        assert_eq!(read_request(&server).err(), Some(Fault::Malformed));
    }

    #[test]
    fn refuses_malformed_and_oversized() {
        for bad in [
            &b"not json"[..],
            b"[]",
            b"{}",
            b"{\"op\":\"exec\"}",
            b"{\"op\":\"list\",\"x\":1}",
            b"{\"op\":\"run\"}",
            b"{\"op\":\"run\",\"id\":1}",
            b"{\"op\":\"run\",\"id\":\"a\",\"args\":\"x\"}",
            b"{\"op\":\"run\",\"id\":\"a\",\"args\":[1]}",
            b"{\"op\":\"run\",\"id\":\"a\",\"env\":{\"LD_PRELOAD\":\"x\"}}",
        ] {
            assert_eq!(
                decode(bad),
                Err(Fault::Malformed),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
        let mut no_newline: &[u8] = b"{\"op\":\"list\"}";
        assert_eq!(read_line(&mut no_newline), Err(Fault::Malformed));
        let big = vec![b' '; MAX_REQUEST];
        assert_eq!(read_line(&mut big.as_slice()), Err(Fault::TooLarge));
        let mut just = vec![b' '; MAX_REQUEST - 1];
        just.push(b'\n');
        assert_eq!(
            read_line(&mut just.as_slice()).map(|l| l.len()),
            Ok(MAX_REQUEST - 1)
        );
    }

    #[test]
    fn an_interrupted_read_is_repeated_and_a_failed_one_refused() {
        let line =
            |kind: io::ErrorKind| read_line(&mut Reads(vec![Err(kind.into()), Ok(&b"line\n"[..])]));
        assert_eq!(line(io::ErrorKind::Interrupted), Ok(b"line".to_vec()));
        assert_eq!(line(io::ErrorKind::WouldBlock), Err(Fault::Malformed));
    }

    #[test]
    fn the_newline_counts_toward_the_largest_request() {
        // The first read ends off a chunk's border, so the newline comes with the line's last bytes.
        let counted = |len: usize| {
            let mut line = vec![b' '; len];
            line.push(b'\n');
            let (head, tail) = line.split_at(1000);
            read_line(&mut Read::chain(head, tail)).map(|l| l.len())
        };
        assert_eq!(counted(MAX_REQUEST - 1), Ok(MAX_REQUEST - 1));
        assert_eq!(counted(MAX_REQUEST), Err(Fault::TooLarge));
    }
}
