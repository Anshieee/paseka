//! The product plugins' host `paseka-plugins` (ADR-0126, ADR-0129): packages in `plugins.dir`,
//! the registry, one program run per operation under the connectors' launcher, the MCP face for
//! the engine, the client socket for `paseka-api`, the outbox of events, the core events and the
//! one evening summary (ADR-0139).

pub mod aims;
pub mod client;
pub mod host;
pub mod install;
pub mod layer;
pub mod manifest;
pub mod mcp;
pub mod registry;
mod rights;
pub mod run;
pub mod series;

use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use paseka_contracts::config::{Config, Language, Value};

pub use host::Host;

/// The default loopback address of the MCP face.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:8741";

/// What the host reads from `paseka.toml` and its environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The `paseka.toml` the host was started with, which the connectors' checks read.
    pub config: PathBuf,
    /// `plugins.dir`: the installed packages.
    pub dir: PathBuf,
    /// `plugins.state`: the registry and the plugins' stores.
    pub state: PathBuf,
    /// `plugins.socket`: the client socket.
    pub socket: PathBuf,
    /// `plugins.listen`: the MCP face's loopback address.
    pub listen: SocketAddr,
    /// `plugins.env_file`: the bearer of the MCP face.
    pub env_file: PathBuf,
    /// `engine.skills_dir`: where a plugin's skills are copied; none copies nothing.
    pub skills_dir: Option<PathBuf>,
    /// `engine.timezone`; none for the host's `/etc/localtime`.
    pub timezone: Option<String>,
    /// `engine.day_start` in minutes after midnight.
    pub day_start: u32,
    /// `engine.language`: `ru` or `en`.
    pub lang: &'static str,
    /// The launcher: this host's own binary.
    pub launcher: PathBuf,
    /// The directory of the plugins' programs: this host's own.
    pub bin_dir: PathBuf,
    /// `hive_mcp.hive_command` and `hive_mcp.hive_config`: the hive's CLI that carries the
    /// plugins' `[[schedule]]` as series; none makes no series.
    pub hive: Option<series::HiveCli>,
    /// `inbox.root` and `inbox.socket`: where the evening summary, the lone goal nudge and the
    /// plugins' notifies are published; none when either key is unset, and then none is sent.
    pub inbox: Option<(PathBuf, PathBuf)>,
    /// `stash.dir`, else the stash's default under the state home: where the owner's secrets
    /// saved through /secret are read for a plugin's `rights.secrets` (ADR-0151); none when the
    /// environment gives no home, and then no plugin gets a secret.
    pub stash: Option<PathBuf>,
    /// `garden.socket`: the garden whose dated facts answer the calendar's important days
    /// (C7 `dated`, ADR-0190); none when the key is unset, and then the layer stays unanswered.
    pub garden: Option<PathBuf>,
}

fn optional(config: &Config, key: &str) -> Result<Option<String>, String> {
    match config.get(key).map(|e| &e.value) {
        None => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Err(format!("{key} is empty")),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("{key} must be a string")),
    }
}

/// The absolute path of `key`, else `default`.
fn absolute(config: &Config, key: &str, default: Option<PathBuf>) -> Result<PathBuf, String> {
    match optional(config, key)? {
        Some(text) if Path::new(&text).is_absolute() => Ok(PathBuf::from(text)),
        Some(_) => Err(format!("{key} must be an absolute path")),
        None => default.ok_or_else(|| format!("set {key}: its default needs HOME")),
    }
}

/// `plugins.dir` of `config`, else its default under the data home of `env`.
///
/// # Errors
/// The key is not an absolute path, or the environment gives no default; one line.
pub fn packages_dir(
    config: &Config,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, String> {
    absolute(
        config,
        "plugins.dir",
        xdg(env, "XDG_DATA_HOME", ".local/share", "paseka/plugins"),
    )
}

/// `$<var>/<rest>` when the variable is an absolute path, else `$HOME/<home_rest>`.
fn xdg(
    env: &dyn Fn(&str) -> Option<OsString>,
    var: &str,
    home_rest: &str,
    rest: &str,
) -> Option<PathBuf> {
    match env(var).map(PathBuf::from) {
        Some(dir) if dir.is_absolute() => Some(dir.join(rest)),
        _ => env("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
            .map(|home| home.join(home_rest).join(rest)),
    }
}

impl Settings {
    /// The settings of `config` with the defaults of C9 from `env`, the launcher `launcher`
    /// and the programs beside it.
    ///
    /// # Errors
    /// A key of the wrong kind or form, or a default that the environment cannot give; one line.
    pub fn from_config(
        config: &Config,
        env: &dyn Fn(&str) -> Option<OsString>,
        launcher: &Path,
    ) -> Result<Self, String> {
        let path = |key: &str, default: Option<PathBuf>| absolute(config, key, default);
        let dir = packages_dir(config, env)?;
        let state = path(
            "plugins.state",
            xdg(env, "XDG_STATE_HOME", ".local/state", "paseka/plugins"),
        )?;
        let runtime = env("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .map(|p| p.join("paseka/plugins.sock"));
        let socket = path("plugins.socket", runtime)?;
        let env_file = path("plugins.env_file", Some(state.join("mcp.env")))?;
        let listen_text =
            optional(config, "plugins.listen")?.unwrap_or_else(|| DEFAULT_LISTEN.to_owned());
        let listen: SocketAddr = listen_text
            .parse()
            .map_err(|_| format!("plugins.listen {listen_text:?} is not an address and port"))?;
        if !listen.ip().is_loopback() {
            return Err("plugins.listen must be a loopback address".to_owned());
        }
        let skills_dir = optional(config, "engine.skills_dir")?.map(PathBuf::from);
        let timezone = optional(config, "engine.timezone")?;
        let day_start = match optional(config, "engine.day_start")? {
            None => 0,
            Some(text) => host::parse_hhmm(&text)
                .ok_or_else(|| format!("engine.day_start {text:?} is not HH:MM"))?,
        };
        let lang = match config.language().map_err(|e| e.to_string())? {
            Language::Ru => "ru",
            Language::En => "en",
        };
        let hive = series::hive_cli(
            optional(config, "hive_mcp.hive_command")?.as_deref(),
            optional(config, "hive_mcp.hive_config")?.as_deref(),
        )?;
        let inbox = match (
            optional(config, "inbox.root")?,
            optional(config, "inbox.socket")?,
        ) {
            (Some(root), Some(socket)) => {
                let (root, socket) = (PathBuf::from(root), PathBuf::from(socket));
                if !root.is_absolute() || !socket.is_absolute() {
                    return Err("inbox.root and inbox.socket must be absolute paths".to_owned());
                }
                Some((root, socket))
            }
            _ => None,
        };
        let stash = match optional(config, "stash.dir")? {
            Some(text) if Path::new(&text).is_absolute() => Some(PathBuf::from(text)),
            Some(_) => return Err("stash.dir must be an absolute path".to_owned()),
            None => {
                paseka_stash::default_dir(env("XDG_STATE_HOME").as_deref(), env("HOME").as_deref())
            }
        };
        let garden = match optional(config, "garden.socket")? {
            Some(text) if Path::new(&text).is_absolute() => Some(PathBuf::from(text)),
            Some(text) => {
                eprintln!(
                    "paseka-plugins: garden.socket {text:?} is not an absolute path; the calendar's important days stay unanswered"
                );
                None
            }
            None => None,
        };
        let bin_dir = launcher
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| "the host's binary has no directory".to_owned())?;
        Ok(Self {
            config: config.path.clone(),
            dir,
            state,
            socket,
            listen,
            env_file,
            skills_dir,
            timezone,
            day_start,
            lang,
            launcher: launcher.to_path_buf(),
            bin_dir,
            hive,
            inbox,
            stash,
            garden,
        })
    }
}
