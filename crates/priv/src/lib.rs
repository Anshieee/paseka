//! `paseka-priv`: the privileged helper (ADR-0073). `serve` runs as root and executes a fixed list
//! of commands for allowed uids over a Unix socket, audited; `list` and `run` are its client.

pub mod audit;
pub mod child;
pub mod client;
pub mod policy;
pub mod serve;
pub mod wire;

/// The policy `serve` reads without `--policy`.
pub const DEFAULT_POLICY: &str = "/etc/paseka/priv.toml";
/// The socket without `--socket`.
pub const DEFAULT_SOCKET: &str = "/run/paseka-priv/priv.sock";
/// The audit file without `--audit`.
pub const DEFAULT_AUDIT: &str = "/var/log/paseka-priv/audit.jsonl";

#[cfg(test)]
mod test_reads {
    use std::io::{self, Read};

    /// A reader that answers each read with the next result, then with the end of the file.
    pub(crate) struct Reads(pub(crate) Vec<io::Result<&'static [u8]>>);

    impl Read for Reads {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0.is_empty() {
                return Ok(0);
            }
            let bytes = self.0.remove(0)?;
            buf[..bytes.len()].copy_from_slice(bytes);
            Ok(bytes.len())
        }
    }
}
