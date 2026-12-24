//! The settings of `[api]` in `paseka.toml` (C9), the plugin host's socket and the core settings
//! the dashboard shows, read through `paseka_contracts::config` (ADR-0130 section 2).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use paseka_contracts::config::{Config, Language, Value};

use crate::board::HiveCli;
use crate::models::{self, Note, Qb};

/// The address `api.listen` defaults to.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:8760";
/// The variable that names the state directory; the unit sets it to its `StateDirectory`.
pub const STATE_ENV: &str = "PASEKA_API_STATE";

/// The checked settings of the daemon and of `login`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The TCP address it listens on.
    pub listen: SocketAddr,
    /// The address the owner opens, `http[s]://authority`, without a trailing slash.
    pub url: String,
    /// The plugin host's client socket.
    pub socket: PathBuf,
    /// The directory of the login and session files.
    pub state: PathBuf,
    /// The install language, `ru` or `en`.
    pub language: &'static str,
    /// `engine.timezone`, if set.
    pub timezone: Option<String>,
    /// `engine.day_start`, if set.
    pub day_start: Option<String>,
    /// The hive's CLI of `hive_mcp.hive_command` and `hive_mcp.hive_config`, when both are set:
    /// the agents' board and Home's "done today" and "next" read its `board --json`.
    pub hive: Option<HiveCli>,
    /// The engine's C6 socket of `engine.c6_socket`, when it is set: the core's prompts
    /// (ADR-0138).
    pub engine: Option<PathBuf>,
    /// The garden's C7 socket of `garden.socket`, when it is set: the people (ADR-0130 section 4).
    pub garden: Option<PathBuf>,
    /// qb, when `qb.socket` is set: the page "Models and subscriptions" (ADR-0130 section 9).
    pub qb: Option<Qb>,
    /// The goals' run's state file `aims_run.json` beside `engine.journal`, when that is set:
    /// Home shows a run that left items for the next or failed (ADR-0189, amendment of
    /// 2026-12-19).
    pub aims_run: Option<PathBuf>,
}

impl Settings {
    /// The settings of `config`, the environment read through `env`.
    ///
    /// # Errors
    /// One line naming the key or variable at fault.
    pub fn from_config(
        config: &Config,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let string = |key: &str| match config.get(key).map(|e| &e.value) {
            Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.trim().to_owned())),
            None => Ok(None),
            Some(_) => Err(format!("{key} must be a non-empty string")),
        };
        let listen = parse_listen(&string("api.listen")?.unwrap_or_else(|| DEFAULT_LISTEN.into()))?;
        let url = match string("api.url")? {
            Some(url) => parse_url(&url)?,
            None => format!("http://{listen}"),
        };
        let socket = match string("plugins.socket")? {
            Some(path) => PathBuf::from(path),
            None => default_socket(env)?,
        };
        let state = state_dir(env)?;
        let language = match config.language().map_err(|e| e.to_string())? {
            Language::Ru => "ru",
            Language::En => "en",
        };
        Ok(Self {
            listen,
            url,
            socket,
            state,
            language,
            timezone: string("engine.timezone")?,
            day_start: string("engine.day_start")?,
            engine: string("engine.c6_socket")?.map(PathBuf::from),
            garden: string("garden.socket")?.map(PathBuf::from),
            hive: hive_cli(
                string("hive_mcp.hive_command")?.as_deref(),
                string("hive_mcp.hive_config")?.as_deref(),
            )?,
            qb: qb(config)?,
            aims_run: string("engine.journal")?.map(|journal| {
                Path::new(&journal)
                    .parent()
                    .unwrap_or_else(|| Path::new("/"))
                    .join("aims_run.json")
            }),
        })
    }

    /// The authority (`host[:port]`) of `url`, lowercase.
    pub fn url_authority(&self) -> String {
        authority(&self.url).to_ascii_lowercase()
    }

    /// Whether the session cookie must be `Secure`.
    pub fn secure(&self) -> bool {
        self.url.starts_with("https://")
    }
}

/// qb of `qb.socket`, `api.qbd_socket`, `api.qbd_bearer_file`, `api.models_edit`, the route keys
/// of [`models::ROUTE_KEYS`], `engine.owner_session` and `[api.routes.<alias>]`; none without
/// `qb.socket`.
///
/// # Errors
/// The key at fault.
pub fn qb(config: &Config) -> Result<Option<Qb>, String> {
    let string = |key: &str| match config.get(key).map(|e| &e.value) {
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.trim().to_owned())),
        None => Ok(None),
        Some(_) => Err(format!("{key} must be a non-empty string")),
    };
    let path = |key: &str| match string(key)? {
        Some(p) if p.starts_with('/') => Ok(Some(PathBuf::from(p))),
        Some(_) => Err(format!("{key} must be an absolute path")),
        None => Ok(None),
    };
    let Some(gateway) = path("qb.socket")? else {
        return Ok(None);
    };
    let edit = match config.get("api.models_edit").map(|e| &e.value) {
        Some(Value::Bool(b)) => *b,
        None => true,
        Some(_) => return Err("api.models_edit must be true or false".into()),
    };
    let mut uses = Vec::new();
    for (key, used) in models::ROUTE_KEYS {
        if let Some(alias) = string(key)? {
            uses.push((alias, used));
        }
    }
    Ok(Some(Qb {
        gateway,
        qbd: path("api.qbd_socket")?.unwrap_or_else(|| PathBuf::from(models::DEFAULT_QBD_SOCKET)),
        qbd_bearer_file: path("api.qbd_bearer_file")?,
        edit,
        uses,
        owner_session: string("engine.owner_session")?,
        notes: route_notes(config)?,
    }))
}

/// The owner's words for route aliases, `[api.routes.<alias>]` `name` and `note`.
///
/// # Errors
/// The key at fault.
fn route_notes(config: &Config) -> Result<BTreeMap<String, Note>, String> {
    let mut notes: BTreeMap<String, Note> = BTreeMap::new();
    for entry in &config.entries {
        let Some(rest) = entry.key.strip_prefix("api.routes.") else {
            continue;
        };
        let Some((alias, field)) = rest.rsplit_once('.') else {
            continue;
        };
        let text = match &entry.value {
            Value::String(s) if !s.trim().is_empty() => s.trim().to_owned(),
            _ => return Err(format!("{} must be a non-empty string", entry.key)),
        };
        let note = notes.entry(alias.to_owned()).or_default();
        match field {
            "name" => note.name = Some(text),
            "note" => note.note = Some(text),
            _ => {}
        }
    }
    Ok(notes)
}

/// The hive's CLI of `command` and `config`, both absolute; none when neither is set.
///
/// # Errors
/// The rule it breaks.
pub fn hive_cli(command: Option<&str>, config: Option<&str>) -> Result<Option<HiveCli>, String> {
    match (command, config) {
        (None, None) => Ok(None),
        (Some(command), Some(config)) => {
            let argv: Vec<String> = command.split_whitespace().map(str::to_owned).collect();
            if !argv.first().is_some_and(|p| p.starts_with('/')) {
                return Err("hive_mcp.hive_command must start with an absolute path".into());
            }
            if !config.starts_with('/') {
                return Err("hive_mcp.hive_config must be an absolute path".into());
            }
            Ok(Some(HiveCli {
                argv,
                config: PathBuf::from(config),
            }))
        }
        (Some(_), None) => Err("hive_mcp.hive_command is set without hive_mcp.hive_config".into()),
        (None, Some(_)) => Err("hive_mcp.hive_config is set without hive_mcp.hive_command".into()),
    }
}

/// The address of `text`.
///
/// # Errors
/// The rule it breaks.
pub fn parse_listen(text: &str) -> Result<SocketAddr, String> {
    text.trim()
        .parse()
        .map_err(|_| "api.listen must be <ip>:<port>, such as 127.0.0.1:8760".to_owned())
}

/// `text` as `http[s]://authority` without a trailing slash.
///
/// # Errors
/// The rule it breaks.
pub fn parse_url(text: &str) -> Result<String, String> {
    let rule = "api.url must be http://<host>[:port] or https://<host>[:port], without a path";
    let trimmed = text.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .ok_or(rule)?;
    if rest.is_empty() || rest.contains(['/', '@', '?', '#', ' ']) {
        return Err(rule.into());
    }
    Ok(trimmed.to_owned())
}

/// The authority of an `http[s]://authority` text.
pub fn authority(url: &str) -> &str {
    url.strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .unwrap_or(url)
}

/// `$XDG_RUNTIME_DIR/paseka/plugins.sock`, or under `/run/user/<uid>` without the variable.
fn default_socket(env: &dyn Fn(&str) -> Option<String>) -> Result<PathBuf, String> {
    let runtime = if let Some(dir) = env("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        PathBuf::from(dir)
    } else {
        let uid = std::fs::metadata("/proc/self")
            .map_err(|e| format!("plugins.socket is unset and XDG_RUNTIME_DIR too: {e}"))?
            .uid();
        PathBuf::from(format!("/run/user/{uid}"))
    };
    Ok(runtime.join("paseka/plugins.sock"))
}

/// `$PASEKA_API_STATE`, else `$XDG_STATE_HOME/paseka/api`, else `$HOME/.local/state/paseka/api`.
///
/// # Errors
/// When none of the three is set.
pub fn state_dir(env: &dyn Fn(&str) -> Option<String>) -> Result<PathBuf, String> {
    let set = |name: &str| env(name).filter(|v| !v.is_empty());
    if let Some(dir) = set(STATE_ENV) {
        return Ok(PathBuf::from(dir));
    }
    if let Some(dir) = set("XDG_STATE_HOME") {
        return Ok(PathBuf::from(dir).join("paseka/api"));
    }
    if let Some(home) = set("HOME") {
        return Ok(PathBuf::from(home).join(".local/state/paseka/api"));
    }
    Err(format!(
        "no state directory: none of {STATE_ENV}, XDG_STATE_HOME or HOME is set"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(
            parse_url("https://dash.example.org/").ok().as_deref(),
            Some("https://dash.example.org")
        );
        assert_eq!(
            parse_url("http://127.0.0.1:8760").ok().as_deref(),
            Some("http://127.0.0.1:8760")
        );
        for bad in ["ftp://x", "http://", "https://x/path", "http://u@x", "x:1"] {
            assert!(parse_url(bad).is_err(), "{bad}");
        }
        assert_eq!(authority("https://Dash.example.org"), "Dash.example.org");
    }

    #[test]
    fn the_hives_cli() {
        assert_eq!(hive_cli(None, None), Ok(None));
        let cli = hive_cli(
            Some("/usr/bin/python3  /opt/hive-py/scripts/hive.py"),
            Some("/etc/hive.toml"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            cli.argv,
            ["/usr/bin/python3", "/opt/hive-py/scripts/hive.py"]
        );
        assert_eq!(cli.config, PathBuf::from("/etc/hive.toml"));
        assert!(hive_cli(Some("python3 hive.py"), Some("/c")).is_err());
        assert!(hive_cli(Some("/bin/hive"), Some("c.toml")).is_err());
        assert!(hive_cli(Some("/bin/hive"), None).is_err());
        assert!(hive_cli(None, Some("/c")).is_err());
    }

    #[test]
    fn qb_of_the_config() {
        let dir = std::env::temp_dir().join(format!("paseka-api-qb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let load = |text: &str| {
            let path = dir.join("paseka.toml");
            std::fs::write(&path, text).unwrap();
            Config::load(&path).unwrap()
        };
        assert_eq!(qb(&load("[engine]\ndefault_route = \"chat\"\n")), Ok(None));
        let full = load(concat!(
            "[engine]\ndefault_route = \"chat\"\nowner_session = \"owner:main\"\n",
            "[engine.compression]\nroute = \"compact\"\n",
            "[qb]\nsocket = \"/run/qb-gateway/gateway.sock\"\n",
            "[api]\nmodels_edit = false\nqbd_bearer_file = \"/etc/qbd-bearer\"\n",
            "[api.routes.judge]\nname = \"Judge\"\nnote = \"checks the work\"\n",
            "[api.routes.cheap]\nnote = \"cheap jobs\"\n",
        ));
        let got = qb(&full).unwrap().unwrap();
        assert_eq!(got.gateway, PathBuf::from("/run/qb-gateway/gateway.sock"));
        assert_eq!(got.qbd, PathBuf::from(models::DEFAULT_QBD_SOCKET));
        assert_eq!(got.qbd_bearer_file, Some(PathBuf::from("/etc/qbd-bearer")));
        assert!(!got.edit);
        assert_eq!(
            got.uses,
            [
                ("chat".to_owned(), "conversation"),
                ("compact".to_owned(), "compression")
            ]
        );
        assert_eq!(got.owner_session.as_deref(), Some("owner:main"));
        assert_eq!(
            got.notes.get("judge"),
            Some(&Note {
                name: Some("Judge".into()),
                note: Some("checks the work".into())
            })
        );
        assert_eq!(got.notes["cheap"].name, None);
        assert_eq!(got.notes.len(), 2);
        let edit = load("[qb]\nsocket = \"/run/g.sock\"\n");
        let plain = qb(&edit).unwrap().unwrap();
        assert!(plain.edit && plain.owner_session.is_none() && plain.notes.is_empty());
        let relative = load("[qb]\nsocket = \"/run/g.sock\"\n[api]\nqbd_bearer_file = \"b\"\n");
        assert!(qb(&relative).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_gardens_socket_is_the_configs_or_none() {
        let path = std::env::temp_dir().join(format!("paseka-api-garden-{}", std::process::id()));
        let garden = |text: &str| {
            std::fs::write(&path, text).unwrap();
            let config = Config::load(&path).unwrap();
            let env = |name: &str| (name != STATE_ENV).then(|| "/synthetic".to_owned());
            Settings::from_config(&config, &env).map(|settings| settings.garden)
        };
        let set = "[garden]\nsocket = \"/run/synthetic/garden.sock\"\n";
        let socket = PathBuf::from("/run/synthetic/garden.sock");
        assert_eq!(garden(set), Ok(Some(socket)));
        assert_eq!(garden("[engine]\ntimezone = \"UTC\"\n"), Ok(None));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn listen_addresses() {
        assert!(parse_listen("127.0.0.1:8760").is_ok());
        assert!(parse_listen("[::1]:8760").is_ok());
        assert!(parse_listen("localhost:8760").is_err());
    }

    #[test]
    fn state_directory_order() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        assert_eq!(
            state_dir(&env(&[(STATE_ENV, "/s"), ("HOME", "/h")])).ok(),
            Some(PathBuf::from("/s"))
        );
        assert_eq!(
            state_dir(&env(&[("XDG_STATE_HOME", "/x"), ("HOME", "/h")])).ok(),
            Some(PathBuf::from("/x/paseka/api"))
        );
        assert_eq!(
            state_dir(&env(&[("HOME", "/h")])).ok(),
            Some(PathBuf::from("/h/.local/state/paseka/api"))
        );
        assert!(state_dir(&env(&[])).is_err());
    }
}
