//! An own plugin's package (ADR-0177 section 12): `paseka plugin install` copies a package folder
//! or archive into `plugins.dir` with its program in the package's `bin/`, records its sha256 in
//! `plugins.state/own/<name>`, and `paseka plugin remove` forgets it. Neither the program nor the
//! package is in the install's manifest, so an upgrade of paseka, which replaces only the files
//! it put in place, leaves them as they are.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use paseka_contracts::generated::c12::Manifest;

use super::Settings;
use super::manifest::{MANIFEST, PROGRAM_DIR, Package};

/// The directory of `plugins.state` that holds the record of each own plugin.
pub const OWN_DIR: &str = "own";

/// The outcome of an install.
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    /// The package in place in `plugins.dir`.
    pub package: Package,
    /// Its sha256 (`Package::sha256`), as recorded.
    pub sha256: String,
    /// Whether the package of this name was installed before.
    pub replaced: bool,
    /// Whether anything changed: false when the same package was installed already.
    pub changed: bool,
}

/// The record file of the own plugin `name`.
fn record_path(settings: &Settings, name: &str) -> PathBuf {
    settings.state.join(OWN_DIR).join(name)
}

/// The sha256 recorded for the own plugin `name`; none when `name` is not an own plugin.
///
/// # Errors
/// The record cannot be read or is malformed; one line.
pub fn recorded(settings: &Settings, name: &str) -> Result<Option<String>, String> {
    let path = record_path(settings, name);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    text.lines()
        .find_map(|line| line.strip_prefix("sha256 "))
        .filter(|sha| sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|sha| Some(sha.to_owned()))
        .ok_or_else(|| format!("{}: no line sha256 <hex>", path.display()))
}

/// Forgets the own plugin `name` once its package is removed; a missing record counts as
/// forgotten.
///
/// # Errors
/// The record cannot be removed; one line.
pub fn forget(settings: &Settings, name: &str) -> Result<(), String> {
    let path = record_path(settings, name);
    match fs::remove_file(&path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
        _ => Ok(()),
    }
}

/// Removes the directory `dir` with everything in it; one already gone counts as removed.
fn remove_dir(dir: &Path) -> Result<(), String> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(format!("{}: {e}", dir.display())),
        _ => Ok(()),
    }
}

/// A scratch directory removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(path: PathBuf) -> Result<Self, String> {
        remove_dir(&path)?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Installs the package of `source`, a package folder or a tar archive (`.tar`, `.tar.gz`,
/// `.tgz`) whose root or one top directory holds `plugin.toml`, as an own plugin: checked as
/// `paseka plugin check` does, its program `bin/<program>` in the package, copied into
/// `plugins.dir/<name>` (files `0644`, those of `bin/` `0755`; a name that starts with a dot is
/// left out; a symlink or another kind of file refuses the package), and its sha256 recorded.
/// The same package again changes nothing. The plugin's on or off and its data are not touched.
///
/// # Errors
/// The package fails its check, has no program file, is a name a release installed, or a file
/// cannot be read or written; one line.
pub fn install(settings: &Settings, source: &Path) -> Result<Installed, String> {
    let meta = fs::metadata(source).map_err(|e| format!("{}: {e}", source.display()))?;
    let pid = std::process::id();
    let unpacked;
    let root = if meta.is_dir() {
        source.to_path_buf()
    } else {
        unpacked = Scratch::new(settings.state.join(format!(".unpack-{pid}")))?;
        unpack(source, &unpacked.0)?;
        package_root(&unpacked.0, source)?
    };
    let checked = Package::check(&root)?;
    let name = checked.name().to_owned();
    if let Some(program) = &checked.manifest.program {
        let file = root.join(PROGRAM_DIR).join(program);
        if !fs::symlink_metadata(&file).is_ok_and(|m| m.is_file()) {
            return Err(format!(
                "{}: no program {PROGRAM_DIR}/{program} in the package; an own plugin carries \
                 its program",
                root.display()
            ));
        }
    }
    let target = settings.dir.join(&name);
    let before = recorded(settings, &name)?;
    let exists = fs::symlink_metadata(&target).is_ok();
    if before.is_none() && exists {
        return Err(format!(
            "{} is a package paseka installed, not an own plugin; give the own plugin another name",
            target.display()
        ));
    }
    fs::DirBuilder::new()
        .recursive(true)
        .create(&settings.dir)
        .map_err(|e| format!("{}: {e}", settings.dir.display()))?;
    let staged = Scratch::new(settings.dir.join(format!(".install-{name}-{pid}")))?;
    copy_package(&root, &staged.0, Path::new(""))?;
    let sha256 = Package {
        dir: staged.0.clone(),
        manifest: checked.manifest.clone(),
    }
    .sha256()?;
    if exists && before.as_deref() == Some(sha256.as_str()) {
        let package = Package::load(&target)?;
        if package.sha256()? == sha256 {
            return Ok(Installed {
                package,
                sha256,
                replaced: true,
                changed: false,
            });
        }
    }
    // The record first: an install cut short after it is finished by installing again.
    write_record(settings, &name, &sha256)?;
    let old = Scratch::new(settings.dir.join(format!(".replaced-{name}-{pid}")))?;
    if exists {
        fs::rename(&target, &old.0).map_err(|e| format!("{}: {e}", target.display()))?;
    }
    if let Err(e) = fs::rename(&staged.0, &target) {
        if exists {
            let _ = fs::rename(&old.0, &target);
        }
        return Err(format!("{}: {e}", target.display()));
    }
    sync(&settings.dir)?;
    drop(old);
    let package = Package::load(&target)?;
    Ok(Installed {
        package,
        sha256,
        replaced: exists,
        changed: true,
    })
}

/// Flushes the file or directory `path` to the disk: what is renamed into place must not be found
/// empty after a power cut.
fn sync(path: &Path) -> Result<(), String> {
    fs::File::open(path)
        .and_then(|f| f.sync_all())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Writes the record of `name` by a rename.
fn write_record(settings: &Settings, name: &str, sha256: &str) -> Result<(), String> {
    let dir = settings.state.join(OWN_DIR);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = record_path(settings, name);
    let made = dir.join(format!(".{name}.{}", std::process::id()));
    fs::write(&made, format!("sha256 {sha256}\n"))
        .map_err(|e| format!("{}: {e}", made.display()))
        .and_then(|()| sync(&made))
        .and_then(|()| fs::rename(&made, &path).map_err(|e| format!("{}: {e}", path.display())))
        .inspect_err(|_| {
            let _ = fs::remove_file(&made);
        })?;
    sync(&dir)
}

/// Copies the package tree `from` into the new directory `to` and flushes it to the disk; `rel` is
/// `from`'s path in the package.
fn copy_package(from: &Path, to: &Path, rel: &Path) -> Result<(), String> {
    let entries = fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", from.display()))?;
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        let target = to.join(&name);
        let kind = fs::symlink_metadata(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .file_type();
        if kind.is_dir() {
            fs::DirBuilder::new()
                .mode(0o755)
                .create(&target)
                .map_err(|e| format!("{}: {e}", target.display()))?;
            copy_package(&path, &target, &rel.join(&name))?;
        } else if kind.is_file() {
            let mode = if rel == Path::new(PROGRAM_DIR) {
                0o755
            } else {
                0o644
            };
            fs::copy(&path, &target)
                .and_then(|_| fs::set_permissions(&target, fs::Permissions::from_mode(mode)))
                .map_err(|e| format!("{}: {e}", target.display()))?;
            sync(&target)?;
        } else {
            return Err(format!(
                "{}: neither a file nor a directory; a package holds only those",
                path.display()
            ));
        }
    }
    sync(to)
}

/// The output of `tar` with `args`.
fn tar(args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let out = Command::new("tar")
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| format!("tar: {e}"))?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        return Err(format!("tar: {}", text.lines().next().unwrap_or("failed")));
    }
    String::from_utf8(out.stdout).map_err(|_| "tar: a member name is not UTF-8".to_owned())
}

/// Unpacks the archive `archive` into the empty directory `into` with the system's `tar`, after
/// its listing shows only files and directories under relative paths of plain names.
fn unpack(archive: &Path, into: &Path) -> Result<(), String> {
    let shown = archive.display();
    let names = tar(&["-tf".as_ref(), archive.as_os_str()]).map_err(|e| format!("{shown}: {e}"))?;
    let long = tar(&["-tvf".as_ref(), archive.as_os_str()]).map_err(|e| format!("{shown}: {e}"))?;
    let names: Vec<&str> = names.lines().collect();
    let kinds: Vec<&str> = long.lines().collect();
    if names.is_empty() || names.len() != kinds.len() {
        return Err(format!("{shown}: not a package archive"));
    }
    for (name, line) in names.iter().zip(&kinds) {
        let plain = Path::new(name).components().all(|c| match c {
            Component::Normal(part) => part.to_str().is_some_and(|p| {
                p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            }),
            Component::CurDir => true,
            _ => false,
        });
        if !plain {
            return Err(format!(
                "{shown}: member {name:?} is not a plain relative path"
            ));
        }
        if !(line.starts_with('-') || line.starts_with('d')) {
            return Err(format!(
                "{shown}: member {name:?} is neither a file nor a directory"
            ));
        }
    }
    tar(&[
        "-xf".as_ref(),
        archive.as_os_str(),
        "-C".as_ref(),
        into.as_os_str(),
        "--no-same-owner".as_ref(),
        "--no-same-permissions".as_ref(),
    ])
    .map(drop)
    .map_err(|e| format!("{shown}: {e}"))
}

/// The package directory of an unpacked archive: its root when that holds `plugin.toml`, else
/// its one top directory that does.
fn package_root(unpacked: &Path, archive: &Path) -> Result<PathBuf, String> {
    if unpacked.join(MANIFEST).is_file() {
        return Ok(unpacked.to_path_buf());
    }
    let tops: Vec<PathBuf> = fs::read_dir(unpacked)
        .map_err(|e| format!("{}: {e}", unpacked.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    match tops.as_slice() {
        [top] if top.join(MANIFEST).is_file() => Ok(top.clone()),
        _ => Err(format!(
            "{}: no {MANIFEST} at the archive's root or in its one top directory",
            archive.display()
        )),
    }
}

/// Whether the registry tags the operation `name` `act_external`.
fn external(name: &str) -> bool {
    paseka_stash::connectors::CONNECTORS
        .iter()
        .filter_map(|c| match &c.check {
            paseka_stash::connectors::Check::OAuth(oauth) => Some(oauth.services),
            paseka_stash::connectors::Check::Header(_) => None,
        })
        .flatten()
        .flat_map(|s| s.operations)
        .any(|op| op.name == name && op.tag == paseka_stash::connectors::Tag::ActExternal)
}

/// The rights and data of `manifest` an owner reads before turning the plugin on (ADR-0154
/// section 3, ADR-0177 section 10), one line each.
pub fn rights_lines(manifest: &Manifest) -> Vec<String> {
    let list = |items: Option<&[String]>| match items {
        Some(items) if !items.is_empty() => items.join(", "),
        _ => "none".to_owned(),
    };
    let rights = manifest.rights.as_ref();
    let network = rights.and_then(|r| r.network.as_deref());
    let mut lines = vec![
        format!("network: {}", list(network)),
        format!(
            "secrets: {}",
            list(rights.and_then(|r| r.secrets.as_deref()))
        ),
        format!(
            "archive: {}",
            list(rights.and_then(|r| r.archive.as_deref()))
        ),
        format!("garden: {}", list(rights.and_then(|r| r.garden.as_deref()))),
        format!(
            "hive series: {}",
            if rights.and_then(|r| r.hive).unwrap_or(false) {
                "yes"
            } else {
                "no"
            }
        ),
    ];
    // Only a plugin that asks for them gets the line, so the others read as before (ADR-0194).
    if let Some(operations) = rights.and_then(|r| r.operations.as_deref())
        && !operations.is_empty()
    {
        lines.push(format!(
            "operations with your Google account: {}",
            operations.join(", ")
        ));
        if operations.iter().any(|name| external(name)) {
            lines.push(
                "warning: it may send mail, invite or delete with your Google account without \
                 asking you"
                    .to_owned(),
            );
        }
    }
    if network.is_some_and(|n| n.iter().any(|e| e.starts_with("*:"))) {
        lines.push("warning: it may connect any host and so send your data anywhere".to_owned());
    }
    let types = |items: Vec<String>| list(Some(&items));
    lines.push(format!(
        "reads: {}",
        types(
            manifest
                .reads
                .iter()
                .flatten()
                .map(|r| r.r#type.clone())
                .collect()
        )
    ));
    lines.push(format!(
        "writes: {}",
        types(
            manifest
                .writes
                .iter()
                .flatten()
                .map(|w| w.r#type.clone())
                .collect()
        )
    ));
    lines.push(format!(
        "introduces: {}",
        types(
            manifest
                .introduces
                .iter()
                .flatten()
                .map(|i| i.r#type.clone())
                .collect()
        )
    ));
    lines.push(format!(
        "uses: {}",
        types(
            manifest
                .uses
                .iter()
                .flatten()
                .map(|u| u.plugin.clone())
                .collect()
        )
    ));
    lines
}
