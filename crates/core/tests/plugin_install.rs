//! An own plugin (ADR-0177 section 12, issue #658): `paseka plugin install` takes a package folder
//! or a tar archive whose program is in the package's `bin/`, records its sha256 and leaves the
//! plugin off; it is listed and turned on, and its program runs from the package, not from the
//! host's directory, also after an upgrade replaced that directory. Installing the same package
//! again changes nothing; `paseka plugin remove` removes it with its program. Fictional data only.

#![allow(missing_docs, clippy::unwrap_used)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::packages::settings_in;
use paseka_contracts::generated::c12::Face;
use paseka_core::plugins::install::{self, OWN_DIR};
use paseka_core::plugins::{Host, Settings};
use serde_json::{Map, json};

const TOML: &str = r#"name = "mine"
version = "0.1.0"
contract = "1.0.0"
class = "product"
default_enabled = false
title_en = "Mine"
summary_en = "A plugin built outside the repository."
program = "paseka-plugin-mine"

[[tool]]
name = "fake_context"
kind = "read"
faces = ["client"]
description_en = "Echoes the request's context."
input = "schema/tools.json#/any"
"#;

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = PathBuf::from(format!(
            "/tmp/paseka-plugin-install-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The package folder `<root>/src/mine`: the manifest, its schema and its program, the tests'
/// scripted plugin copied as `bin/paseka-plugin-mine` (mode 0644, which the install raises).
fn package(root: &Path) -> PathBuf {
    let dir = root.join("src/mine");
    fs::create_dir_all(dir.join("schema")).unwrap();
    fs::create_dir_all(dir.join("bin")).unwrap();
    fs::write(dir.join("plugin.toml"), TOML).unwrap();
    fs::write(
        dir.join("schema/tools.json"),
        r#"{"any": {"type": "object"}}"#,
    )
    .unwrap();
    let program = dir.join("bin/paseka-plugin-mine");
    fs::copy(env!("CARGO_BIN_EXE_paseka-plugin-fake"), &program).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o644)).unwrap();
    dir
}

/// An install of paseka whose binaries are in `<root>/<release>/bin`: the host's own binary and
/// no plugin program.
fn settings(root: &Path, release: &str) -> Settings {
    let bin = root.join(release).join("bin");
    fs::create_dir_all(&bin).unwrap();
    let launcher = bin.join("paseka-plugins");
    fs::copy(env!("CARGO_BIN_EXE_paseka-plugins"), &launcher).unwrap();
    Settings {
        socket: root.join("run/plugins.sock"),
        launcher,
        bin_dir: bin,
        ..settings_in(root)
    }
}

fn context(host: &Host) -> serde_json::Value {
    host.call("mine", "fake_context", Map::new(), Face::Client, "en")
        .unwrap()
}

#[test]
fn a_folder_installs_off_runs_from_the_package_and_survives_an_upgrade() {
    let scratch = Scratch::new("folder");
    let root = &scratch.0;
    let source = package(root);
    let before = settings(root, "release-1");
    assert!(!before.bin_dir.join("paseka-plugin-mine").exists());

    let installed = install::install(&before, &source).unwrap();
    assert!(installed.changed && !installed.replaced);
    let dir = before.dir.join("mine");
    assert_eq!(installed.package.dir, dir);
    let program = dir.join("bin/paseka-plugin-mine");
    assert_eq!(
        fs::metadata(&program).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert_eq!(
        fs::metadata(dir.join("plugin.toml"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o644
    );
    assert_eq!(
        install::recorded(&before, "mine").unwrap().as_deref(),
        Some(installed.sha256.as_str())
    );
    let lines = install::rights_lines(&installed.package.manifest);
    assert!(lines.contains(&"network: none".to_owned()), "{lines:?}");
    assert!(lines.contains(&"hive series: no".to_owned()), "{lines:?}");

    let host = Host::open(before.clone()).unwrap();
    let entry = host
        .entries("en")
        .into_iter()
        .find(|e| e.name == "mine")
        .unwrap();
    assert!(!entry.enabled && entry.refused.is_none(), "{entry:?}");
    host.enable("mine", "en").unwrap();
    assert_eq!(context(&host)["face"], json!("client"));
    drop(host);

    // The upgrade: a new release's directory, the old one gone.
    fs::remove_dir_all(root.join("release-1")).unwrap();
    let after = settings(root, "release-2");
    let host = Host::open(after.clone()).unwrap();
    assert!(host.enabled("mine"));
    assert_eq!(context(&host)["face"], json!("client"));
    drop(host);

    // The same package again changes nothing.
    let again = install::install(&after, &source).unwrap();
    assert!(!again.changed);
    assert_eq!(again.sha256, installed.sha256);
}

#[test]
fn an_archive_installs_a_release_name_is_refused_and_remove_takes_it_away() {
    let scratch = Scratch::new("archive");
    let root = &scratch.0;
    let source = package(root);
    let archive = root.join("mine-0.1.0.tar.gz");
    let made = Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(root.join("src"))
        .arg("mine")
        .status()
        .unwrap();
    assert!(made.success());
    let settings = settings(root, "release");
    fs::create_dir_all(&settings.state).unwrap();
    let config = root.join("paseka.toml");
    fs::write(
        &config,
        format!(
            "[plugins]\ndir = \"{}\"\nstate = \"{}\"\nsocket = \"{}\"\nenv_file = \"{}\"\n",
            settings.dir.display(),
            settings.state.display(),
            settings.socket.display(),
            settings.env_file.display(),
        ),
    )
    .unwrap();
    let cli = |args: &[&str]| -> Output {
        Command::new(&settings.launcher)
            .args(args)
            .arg("--config")
            .arg(&config)
            .env_remove("PASEKA_CONFIG")
            .output()
            .unwrap()
    };
    let text = |out: &Output| String::from_utf8_lossy(&out.stdout).into_owned();
    let archive_arg = archive.to_str().unwrap();

    let out = cli(&["install", archive_arg]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let shown = text(&out);
    assert!(shown.starts_with("installed mine 0.1.0 sha256 "), "{shown}");
    assert!(shown.contains("\n  network: none\n"), "{shown}");
    assert!(shown.contains("paseka plugin enable mine"), "{shown}");
    let sha = install::recorded(&settings, "mine").unwrap().unwrap();
    // The archive and the folder give the same package.
    assert_eq!(
        install::install(&settings, &source).unwrap().sha256,
        sha,
        "the folder's package differs from the archive's"
    );

    let out = cli(&["install", archive_arg]);
    assert!(out.status.success());
    assert!(text(&out).starts_with(&format!("unchanged mine 0.1.0 sha256 {sha} ")));

    let out = cli(&["list"]);
    assert!(text(&out).contains("mine 0.1.0 off Mine"), "{}", text(&out));
    let out = cli(&["enable", "mine"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = cli(&["remove", "mine", "--yes"]);
    assert!(!out.status.success(), "an enabled plugin was removed");
    cli(&["disable", "mine"]);

    let out = cli(&["remove", "mine"]);
    assert!(out.status.success());
    assert!(text(&out).contains("nothing removed"));
    assert!(settings.dir.join("mine/bin/paseka-plugin-mine").is_file());
    let out = cli(&["remove", "mine", "--yes"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text(&out).starts_with("removed mine 0.1.0"),
        "{}",
        text(&out)
    );
    assert!(!settings.dir.join("mine").exists());
    assert!(!settings.state.join(OWN_DIR).join("mine").exists());

    // A package paseka put in place is not an own plugin: neither replaced nor removed.
    let release = settings.dir.join("mine");
    fs::create_dir_all(&release).unwrap();
    fs::copy(source.join("plugin.toml"), release.join("plugin.toml")).unwrap();
    let out = cli(&["install", archive_arg]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("not an own plugin"));
    let out = cli(&["remove", "mine", "--yes"]);
    assert!(!out.status.success());
    assert!(release.join("plugin.toml").is_file());
}

#[test]
fn an_archive_or_a_folder_with_a_link_is_refused() {
    let scratch = Scratch::new("unsafe");
    let root = &scratch.0;
    let source = package(root);
    std::os::unix::fs::symlink("/etc/passwd", source.join("schema/link.json")).unwrap();
    let archive = root.join("linked.tar");
    let made = Command::new("tar")
        .arg("-cf")
        .arg(&archive)
        .arg("-C")
        .arg(root.join("src"))
        .arg("mine")
        .status()
        .unwrap();
    assert!(made.success());
    let settings = settings(root, "release");
    let refused = install::install(&settings, &archive).unwrap_err();
    assert!(
        refused.contains("neither a file nor a directory"),
        "{refused}"
    );
    // The folder itself is refused the same way.
    let refused = install::install(&settings, &source).unwrap_err();
    assert!(
        refused.contains("neither a file nor a directory"),
        "{refused}"
    );
    assert!(!settings.dir.join("mine").exists());
}
