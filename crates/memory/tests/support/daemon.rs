//! A scratch directory with the archive, the sockets and the `paseka.toml` of one
//! `paseka-memory serve`, and the running daemon, both gone on drop; shared by `tests/import.rs`
//! and `tests/serve.rs`.

use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A fresh 0700 directory short enough for a socket path, removed on drop.
pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let temp = std::env::temp_dir();
        let base = if temp.as_os_str().len() <= 48 {
            temp
        } else {
            PathBuf::from("/tmp")
        };
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("paseka-memory-it-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self(dir)
    }

    pub(crate) fn archive(&self) -> PathBuf {
        self.0.join("data/memory.archive")
    }

    pub(crate) fn socket(&self) -> PathBuf {
        self.0.join("run/memory.sock")
    }

    /// The engine's C6 socket; nothing listens there unless a test starts a fake one.
    pub(crate) fn engine(&self) -> PathBuf {
        self.0.join("engine.sock")
    }

    /// `paseka.toml` naming the archive, the socket and the engine.
    pub(crate) fn config(&self) -> PathBuf {
        let path = self.0.join("paseka.toml");
        fs::write(
            &path,
            format!(
                "[memory]\narchive = \"{}\"\nsocket = \"{}\"\n\n[engine]\nc6_socket = \"{}\"\n",
                self.archive().display(),
                self.socket().display(),
                self.engine().display()
            ),
        )
        .unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A running daemon, killed on drop.
pub(crate) struct Daemon(pub(crate) Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
