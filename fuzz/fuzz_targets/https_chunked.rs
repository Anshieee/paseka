//! The body framing of `paseka-https` (`exchange`, `framed`, `chunked_end`, `dechunk`) through
//! its public `Client` over a scripted connection: the input is a list of chunks the fuzzer
//! shapes (hex overflow, extensions, a missing CRLF, trailers, a cut reply), framed as one
//! chunked response, then read back in splits the input chooses, so the fuzzer reaches the body
//! framing instead of stopping at the status line. Never a panic; a well-formed reply is its
//! chunks' bytes, a cut one an error, never a reply with a short body.
#![no_main]
use std::io::{self, Read, Write};

use libfuzzer_sys::fuzz_target;
use paseka_https::{Client, Dial, Https};

/// One scripted connection: swallows the request, answers `reply` in reads of the sizes of
/// `sizes` (1 to 256, cycled), then reads as closed.
struct Conn {
    reply: Vec<u8>,
    sizes: Vec<u8>,
    at: usize,
    turn: usize,
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut r = paseka_fuzz::Chunky { data: &self.reply, sizes: &self.sizes, at: self.at, turn: self.turn };
        let n = r.read(buf)?;
        (self.at, self.turn) = (r.at, r.turn);
        Ok(n)
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Dials the one scripted connection once.
struct Script(Option<Conn>);

impl Dial for Script {
    type Conn = Conn;
    fn dial(&mut self, _host: &str) -> Result<Conn, String> {
        self.0.take().ok_or_else(|| "no second connection".to_owned())
    }
}

fuzz_target!(|data: &[u8]| {
    let [k, flags, rest @ ..] = data else { return };
    let (sizes, mut input) = rest.split_at(usize::from(*k).min(rest.len()));
    let mut reply = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n".to_vec();
    if flags & 1 != 0 {
        reply.extend_from_slice(b"Connection: close\r\n");
    }
    reply.extend_from_slice(b"\r\n");
    let mut want = Vec::new();
    let mut well_formed = true;
    // Each chunk: a kind byte, a length byte, then that many data bytes (fewer at the end).
    while let [kind, len, tail @ ..] = input {
        let n = usize::from(*len).min(tail.len());
        let (chunk, next) = tail.split_at(n);
        input = next;
        match kind % 8 {
            // A chunk as RFC 9112 writes it; an empty one would end the body, so it is skipped.
            0 | 1 if n == 0 => {}
            0 => {
                reply.extend_from_slice(format!("{n:x}\r\n").as_bytes());
                reply.extend_from_slice(chunk);
                reply.extend_from_slice(b"\r\n");
                want.extend_from_slice(chunk);
            }
            // With an extension and upper-case hex.
            1 => {
                reply.extend_from_slice(format!("{n:X};name=\"v\"\r\n").as_bytes());
                reply.extend_from_slice(chunk);
                reply.extend_from_slice(b"\r\n");
                want.extend_from_slice(chunk);
            }
            // The CRLF after the data missing.
            2 => {
                reply.extend_from_slice(format!("{n:x}\r\n").as_bytes());
                reply.extend_from_slice(chunk);
                well_formed = false;
            }
            // A size that overflows usize, or one far beyond the data.
            3 => {
                reply.extend_from_slice(b"1ffffffffffffffff\r\n");
                reply.extend_from_slice(chunk);
                well_formed = false;
            }
            4 => {
                reply.extend_from_slice(b"fffffffffffffff0\r\n");
                reply.extend_from_slice(chunk);
                well_formed = false;
            }
            // Raw bytes where a size line belongs.
            5 => {
                reply.extend_from_slice(chunk);
                well_formed = false;
            }
            // A size line without its CRLF.
            6 => {
                reply.extend_from_slice(format!("{n:x}").as_bytes());
                reply.extend_from_slice(chunk);
                well_formed = false;
            }
            // The last chunk with a trailer of these bytes as one field.
            _ => {
                reply.extend_from_slice(b"0\r\nX-Trailer: ");
                reply.extend(chunk.iter().filter(|&&b| b != b'\r' && b != b'\n'));
                reply.extend_from_slice(b"\r\n");
                well_formed = false;
            }
        }
    }
    let cut = flags & 2 != 0;
    if !cut {
        reply.extend_from_slice(b"0\r\n\r\n");
    }
    let parsed = paseka_https::parse(&reply);
    let conn = Conn { reply, sizes: sizes.to_vec(), at: 0, turn: 0 };
    let mut client = Client::new(Script(Some(conn)), "paseka-fuzz");
    let got = client.request("GET", "example.invalid", "/", &[], b"");
    if well_formed && !cut {
        assert_eq!(parsed.as_ref().map(|r| &r.body), Ok(&want), "parse of a well-formed reply");
        assert_eq!(got.as_ref().map(|r| &r.body), Ok(&want), "the client's read of a well-formed reply");
    }
    if well_formed && cut {
        assert!(parsed.is_err(), "a cut reply parsed: {parsed:?}");
        assert!(got.is_err(), "a cut reply read: {got:?}");
    }
    if let Ok(r) = &got {
        assert_eq!(r.status, 200, "the status of the reply");
    }
});
