//! Helpers shared by the `paseka-api` integration tests: an owner-only scratch directory short
//! enough for the fakes' Unix sockets, the text of a file of the web client, and the API against a
//! fake plugin host (`bed`).

#[allow(dead_code, reason = "only some test crates ask a fake plugin host")]
pub(crate) mod bed;

use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The longest base kept: with the directory name and a socket file name it stays within the
/// 107 bytes a Unix socket path may have.
const MAX_BASE: usize = 48;

/// The text of the client's file at the request path `path`, as it is served.
#[allow(dead_code, reason = "only some test crates read the client")]
pub(crate) fn asset_text(path: &str) -> String {
    let (index, _) = paseka_api::assets::find(path).expect("a file of the client");
    let served = paseka_api::assets::served(index).expect("a served file");
    String::from_utf8(served.plain()).expect("UTF-8")
}

/// A fresh 0700 directory, removed on drop.
pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    pub(crate) fn new() -> Self {
        Self::under(&std::env::temp_dir())
    }

    /// A new directory under `base`, or under `/tmp` when `base` is longer than `MAX_BASE`, named
    /// by the pid, the start time of this test binary and a counter, so no two runs share it.
    pub(crate) fn under(base: &Path) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        static STARTED: OnceLock<u128> = OnceLock::new();
        let base = if base.as_os_str().len() <= MAX_BASE {
            base
        } else {
            Path::new("/tmp")
        };
        let started = STARTED.get_or_init(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after the epoch")
                .as_nanos()
        });
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("paseka-api-{}-{started}-{n}", std::process::id()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .expect("scratch dir");
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
