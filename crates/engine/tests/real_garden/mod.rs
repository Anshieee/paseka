//! The `paseka-garden` daemon of this build for the engine's tests. A test crate uses it with
//! `mod fake_gateway; mod real_garden;`.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use crate::fake_gateway::Scratch;

/// The `paseka-garden` binary of this build: in the target directory that holds this test.
fn garden_binary() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .map(|dir| dir.join("paseka-garden"))
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!(
                "no paseka-garden above {}; build the workspace (cargo test --workspace)",
                exe.display()
            )
        })
}

/// `paseka-garden serve` on a fresh store in a scratch directory, killed on drop.
pub(crate) struct Garden(Child);

impl Garden {
    /// Started in `dir` with the tables `tables` in its config, each ending with a blank line.
    pub(crate) fn start(dir: &Scratch, tables: &str) -> Self {
        let key = dir.path("producer.key");
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&key)
            .unwrap()
            .write_all(&[0x5a; 32])
            .unwrap();
        let config = dir.path("garden.toml");
        fs::write(
            &config,
            format!(
                "[garden]\nstore = \"{}\"\nsocket = \"{}\"\nproducer_key_file = \"{}\"\n\n\
                 {tables}[inbox]\nsocket = \"{}\"\n",
                dir.path("garden.sqlite3").display(),
                dir.path("garden.sock").display(),
                key.display(),
                dir.path("inbox.sock").display(),
            ),
        )
        .unwrap();
        let mut child = Command::new(garden_binary())
            .args(["serve", "--config"])
            .arg(&config)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert!(line.starts_with("paseka-garden ready /"), "{line:?}");
        Self(child)
    }
}

impl Drop for Garden {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
