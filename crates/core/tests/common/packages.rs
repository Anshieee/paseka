//! Builders of test packages run by the scripted `paseka-plugin-fake`, and the host settings of a
//! scratch install holding them.

use std::fs;
use std::path::{Path, PathBuf};

use paseka_core::plugins::{Host, Settings};
use serde_json::Value;

use super::Scratch;

/// The top-level keys of the package `name` of `class` run by the fake.
pub(crate) fn head(name: &str, class: &str) -> String {
    format!(
        "name = \"{name}\"\nversion = \"0.1.0\"\ncontract = \"1.0.0\"\nclass = \"{class}\"\n\
         default_enabled = false\ntitle_en = \"{name}\"\nsummary_en = \"A test package.\"\n\
         program = \"paseka-plugin-fake\"\n"
    )
}

/// A `[[tool]]` `name` of `kind` for the client's face, taking any object.
pub(crate) fn tool(name: &str, kind: &str) -> String {
    format!(
        "\n[[tool]]\nname = \"{name}\"\nkind = \"{kind}\"\nfaces = [\"client\"]\n\
         description_en = \"A tool.\"\ninput = \"schema/tools.json#/any\"\n"
    )
}

/// Writes the package `name` with `toml` as its `plugin.toml` and the schema its tools name
/// into `dir`.
pub(crate) fn write_package(dir: &Path, name: &str, toml: &str) {
    let package = dir.join(name);
    fs::create_dir_all(package.join("schema")).expect("package dir");
    fs::write(package.join("plugin.toml"), toml).expect("plugin.toml");
    fs::write(
        package.join("schema/tools.json"),
        r#"{"any": {"type": "object"}}"#,
    )
    .expect("tools schema");
}

/// `plugin`'s store in `scratch` holds `events` for a `fake_data` run without them in its arguments.
pub(crate) fn stage(scratch: &Scratch, plugin: &str, events: &Value) {
    let store = scratch.0.join("state").join(plugin);
    fs::create_dir_all(&store).expect("store dir");
    fs::write(store.join("events.json"), events.to_string()).expect("events.json");
}

/// The audit lines the host keeps for `plugin`, without their times.
pub(crate) fn audit(host: &Host, plugin: &str) -> Vec<String> {
    host.audit_lines(plugin)
        .into_iter()
        .map(|(_, what)| what)
        .collect()
}

/// The settings of a host over the packages in `scratch`'s `plugins`, with no stash.
pub(crate) fn settings(scratch: &Scratch) -> Settings {
    settings_in(&scratch.0)
}

/// [`settings`] of a scratch install in the directory `root`.
pub(crate) fn settings_in(root: &Path) -> Settings {
    let fake = PathBuf::from(env!("CARGO_BIN_EXE_paseka-plugin-fake"));
    Settings {
        dir: root.join("plugins"),
        state: root.join("state"),
        socket: root.join("plugins.sock"),
        listen: "127.0.0.1:0".parse().expect("address"),
        env_file: root.join("state/mcp.env"),
        skills_dir: None,
        timezone: None,
        day_start: 0,
        lang: "en",
        launcher: PathBuf::from(env!("CARGO_BIN_EXE_paseka-plugins")),
        config: root.join("paseka.toml"),
        bin_dir: fake.parent().expect("bin dir").to_path_buf(),
        hive: None,
        inbox: None,
        stash: None,
        garden: None,
    }
}

/// Writes the `paseka.toml` holding the `[plugins]` keys of [`settings`] and answers its path.
pub(crate) fn config(scratch: &Scratch) -> PathBuf {
    let settings = settings(scratch);
    let text = format!(
        "[plugins]\ndir = \"{}\"\nstate = \"{}\"\nsocket = \"{}\"\nenv_file = \"{}\"\n",
        settings.dir.display(),
        settings.state.display(),
        settings.socket.display(),
        settings.env_file.display(),
    );
    fs::write(&settings.config, text).expect("paseka.toml");
    settings.config
}
