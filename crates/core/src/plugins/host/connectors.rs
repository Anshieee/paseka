//! The connectors' live state (ADR-0159 section 6): each connector of the registry with the
//! verdict of its check, `paseka-tg connector NAME` run with the host's config as `paseka doctor`
//! runs it, every check of one request at once; and an OAuth connector's consent: its page with a
//! single-use `state` bound to the asking session, and the exchange of the code that comes back,
//! run by `paseka-tg connector-grant NAME`, which stores the grant; and the registration of a
//! custom connector, the user's MCP server, CLI program or HTTPS source read with a key from the
//! stash, and the writing of its recipe (ADR-0193 sections 2, 10 and 12).

use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::thread;

use paseka_contracts::config::Config;
use paseka_contracts::generated::c11::{Manifest, Schedule, SourceAddresses, Transport};
use paseka_contracts::generated::c12::{Refusal, RefusalCode};
use paseka_contracts::plugin_client::{
    ConnectorAuthorization, ConnectorCapability, ConnectorEntry, ConnectorGrant,
    ConnectorGrantReason, ConnectorGuideStep, ConnectorService, ConnectorState,
};
use paseka_stash::Store;
use paseka_stash::connectors::{CONNECTORS, Capability, Check, Connector, OAuth, find};
use paseka_stash::oauth::{self, Client, Grant};
use serde_json::{Map, Value};

use super::{Host, internal, lock};
use crate::connectors::{self as runner, API, Api, CUSTOM, CUSTOM_PROGRAM, MANIFEST, RECIPE};
use crate::doctor::{self, Checked, Verdict};
use crate::plugins::run::refusal;

/// How long a consent's `state` stays usable, in seconds.
pub const CONSENT_SECONDS: i64 = 600;
/// Most consents waiting at once; a further one drops the oldest.
const MAX_CONSENTS: usize = 16;
/// Seconds between the runs of a registered custom connector.
pub const CUSTOM_EVERY: u64 = 3600;
/// The wrapper's file name beside the host.
const WRAPPER: &str = "paseka-connector-custom";

/// A consent page given out, until its `state` comes back.
#[derive(Debug)]
struct Consent {
    connector: &'static str,
    state: String,
    session: String,
    redirect_uri: String,
    expires: i64,
}

/// The consents waiting for their `state`, oldest first.
#[derive(Debug, Default)]
pub struct Consents(Mutex<Vec<Consent>>);

impl Host {
    /// One entry per connector of the registry, in its order, its title, guide and services in
    /// `lang` and an OAuth connector's redirect URI under `dashboard`; the checks run at once, so
    /// the answer waits at most [`doctor::CONNECTOR_TIMEOUT`].
    pub fn connectors(&self, lang: &str, dashboard: Option<&str>) -> Vec<ConnectorEntry> {
        let config = Some(self.settings().config.as_path());
        let checked: Vec<Checked> = thread::scope(|scope| {
            let runs: Vec<_> = CONNECTORS
                .iter()
                .map(|found| {
                    thread::Builder::new()
                        .name("connector-check".into())
                        .spawn_scoped(scope, move || doctor::check(found, config))
                })
                .collect();
            runs.into_iter()
                .map(|run| match run {
                    Ok(run) => run.join().unwrap_or_else(|_| {
                        Checked::Unrunnable("the check's thread panicked".to_owned())
                    }),
                    Err(e) => Checked::Unrunnable(format!("the check's thread: {e}")),
                })
                .collect()
        });
        CONNECTORS
            .iter()
            .zip(checked)
            .map(|(found, checked)| {
                let mut entry = entry(found, &checked, lang);
                if let Check::OAuth(oauth) = &found.check {
                    let grant = self.grant_of(oauth);
                    entry.services = Some(services(oauth, grant.as_ref(), lang));
                    entry.redirect_uri = dashboard.map(|d| redirect_uri(d, found.name));
                }
                entry
            })
            .collect()
    }

    /// The consent page of the OAuth connector `name` for `session`, its redirect URI under
    /// `dashboard` and a fresh `state` kept for [`CONSENT_SECONDS`] after `now`; without a usable
    /// client, what the owner sends first.
    ///
    /// # Errors
    /// `invalid` for a connector without consent; `internal` when the stash or the random source
    /// fails.
    pub fn connector_authorize(
        &self,
        name: &str,
        dashboard: &str,
        session: &str,
        now: i64,
    ) -> Result<ConnectorAuthorization, Refusal> {
        let (found, oauth) = oauth_connector(name)?;
        let Some(client) = self.client_of(found)? else {
            return Ok(ConnectorAuthorization {
                url: None,
                todo: Some(doctor::send_todo(found)),
            });
        };
        let state = oauth::state().map_err(|e| refusal(RefusalCode::Internal, e))?;
        let redirect_uri = redirect_uri(dashboard, found.name);
        let url = oauth::authorize_url(oauth, &client.id, &redirect_uri, &state);
        let mut consents = lock(&self.consents.0);
        consents.retain(|c| c.expires > now);
        if consents.len() >= MAX_CONSENTS {
            consents.remove(0);
        }
        consents.push(Consent {
            connector: found.name,
            state,
            session: session.to_owned(),
            redirect_uri,
            expires: now + CONSENT_SECONDS,
        });
        Ok(ConnectorAuthorization {
            url: Some(url),
            todo: None,
        })
    }

    /// Spends the `state` of a consent of the OAuth connector `name` that `session` was given
    /// before it expired, then has `code` exchanged into the stored grant; else stores nothing.
    /// The state is spent whatever the outcome.
    ///
    /// # Errors
    /// `invalid` for a connector without consent.
    pub fn connector_grant(
        &self,
        name: &str,
        session: &str,
        state: &str,
        code: &str,
        now: i64,
    ) -> Result<ConnectorGrant, Refusal> {
        let (found, _) = oauth_connector(name)?;
        let consent = {
            let mut consents = lock(&self.consents.0);
            consents
                .iter()
                .position(|c| c.connector == found.name && c.state == state)
                .map(|at| consents.remove(at))
        };
        let refused = |reason| {
            Ok(ConnectorGrant {
                granted: false,
                reason: Some(reason),
            })
        };
        let Some(consent) = consent.filter(|c| c.session == session && c.expires > now) else {
            eprintln!(
                "paseka-plugins: {name} consent: refused an unknown, spent, expired or another \
                 session's state"
            );
            return refused(ConnectorGrantReason::State);
        };
        let input = format!("{}\n{code}", consent.redirect_uri);
        let checked = doctor::grant(found, Some(&self.settings().config), input.as_bytes());
        eprintln!("paseka-plugins: {name} consent: {}", checked.line());
        match checked {
            Checked::Passed(_) => Ok(ConnectorGrant {
                granted: true,
                reason: None,
            }),
            Checked::NotConnected(_) => refused(ConnectorGrantReason::Client),
            _ => refused(ConnectorGrantReason::Exchange),
        }
    }

    /// Registers the custom connector `name`, the user's source of `kind` (`mcp` or `cli`) that
    /// `command` runs: a new directory in `connectors.dir` with its own copy of the wrapper, its
    /// manifest and the marker discovery connects it by. Its runs explore it until its recipe is
    /// written.
    ///
    /// # Errors
    /// `invalid` for a name that is no connector name, an unknown kind or an empty program or
    /// argument; `duplicate` for a name of the registry or of an existing directory; `internal`
    /// when the config, the wrapper or a write fails, and then nothing stays behind.
    pub fn connector_custom_add(
        &self,
        name: &str,
        kind: &str,
        command: &[String],
    ) -> Result<Manifest, Refusal> {
        let invalid = |message: String| refusal(RefusalCode::Invalid, message);
        if !matches!(kind, "mcp" | "cli") {
            return Err(invalid(format!("kind {kind:?} is neither mcp nor cli")));
        }
        if command.is_empty() || command.iter().any(String::is_empty) {
            return Err(invalid(
                "command needs a program and no empty argument".to_owned(),
            ));
        }
        self.register(name, |target| {
            self.write_custom(target, name, kind, command, None)
        })
    }

    /// Registers the custom connector `name`, the HTTPS source `api` read with the owner's key
    /// from the stash (ADR-0193 section 10): as [`Host::connector_custom_add`] with `api.json`
    /// written before the marker and a wrapper that names no program.
    ///
    /// # Errors
    /// `invalid` for a name that is no connector name or a registration that fails
    /// [`Api::check`]; otherwise as [`Host::connector_custom_add`].
    pub fn connector_custom_add_api(&self, name: &str, api: &Api) -> Result<Manifest, Refusal> {
        api.check()
            .map_err(|message| refusal(RefusalCode::Invalid, message))?;
        self.register(name, |target| {
            self.write_custom(target, name, "api", &[], Some(api))
        })
    }

    /// Removes the custom connector `name` that [`Host::connector_custom_add`] registered: its
    /// directory and its state in `connectors.state`; answers its name.
    ///
    /// # Errors
    /// `invalid` for a name that is no connector name; `not_allowed` for a directory without
    /// the marker of a registration; `internal` when the config or a removal fails.
    pub fn connector_custom_remove(&self, name: &str) -> Result<String, Refusal> {
        let (target, kept) = self.marked(name)?;
        fs::remove_dir_all(&target).map_err(|e| internal(format!("{}: {e}", target.display())))?;
        match fs::remove_dir_all(&kept) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                Err(internal(format!("{}: {e}", kept.display())))
            }
            _ => Ok(name.to_owned()),
        }
    }

    /// Writes `recipe` as the `recipe.json` of the custom connector `name` that
    /// [`Host::connector_custom_add`] registered (ADR-0193 section 12): at 0644, through a synced
    /// temporary file that the connector's own wrapper parses with `--check-recipe` before the
    /// rename; answers its name.
    ///
    /// # Errors
    /// `invalid` for a name that is no connector name or a recipe the wrapper rejects, with the
    /// wrapper's message; `not_allowed` for a directory without the marker; `duplicate` when its
    /// `recipe.json` exists; `internal` when the config, the manifest, the wrapper or a write
    /// fails, and then no recipe is written.
    pub fn connector_custom_recipe(
        &self,
        name: &str,
        recipe: &Map<String, Value>,
    ) -> Result<String, Refusal> {
        let (target, _) = self.marked(name)?;
        let path = target.join(RECIPE);
        let failed = |e: io::Error| internal(format!("{}: {e}", path.display()));
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                return Err(refusal(
                    RefusalCode::Duplicate,
                    format!("{} exists and is never replaced", path.display()),
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(failed(e)),
        }
        let kind = custom_kind(&target)?;
        let bytes = serde_json::to_vec_pretty(recipe).map_err(|e| internal(e.to_string()))?;
        let temp = runner::stage(&target, RECIPE, &bytes, 0o644).map_err(failed)?;
        let placed = check_recipe(&target, &temp, &kind)
            .and_then(|()| fs::rename(&temp, &path).map_err(failed));
        if placed.is_err() {
            let _ = fs::remove_file(&temp);
        }
        placed.map(|()| name.to_owned())
    }

    /// The directory of the custom connector `name` that [`Host::connector_custom_add`]
    /// registered, and its state in `connectors.state`.
    ///
    /// # Errors
    /// `invalid` for a name that is no connector name; `not_allowed` for a directory without the
    /// marker; `internal` when the config fails.
    fn marked(&self, name: &str) -> Result<(PathBuf, PathBuf), Refusal> {
        if !runner::is_name(name) {
            return Err(refusal(
                RefusalCode::Invalid,
                format!("{name:?} is not a connector name"),
            ));
        }
        let (dir, state) = self.connector_dirs()?;
        let target = dir.join(name);
        if !target.join(CUSTOM).is_file() {
            return Err(refusal(
                RefusalCode::NotAllowed,
                format!(
                    "{} is no custom connector that connector_custom_add registered",
                    target.display()
                ),
            ));
        }
        Ok((target, state.join(name)))
    }

    /// Creates the directory of the custom connector `name` in `connectors.dir` and has `write`
    /// fill it; a failed `write` removes the directory, which this call created.
    fn register(
        &self,
        name: &str,
        write: impl FnOnce(&Path) -> Result<Manifest, Refusal>,
    ) -> Result<Manifest, Refusal> {
        if !runner::is_name(name) {
            return Err(refusal(
                RefusalCode::Invalid,
                format!(
                    "{name:?} is not a connector name (^[a-z][a-z0-9_-]{{0,63}}$, not dialogue)"
                ),
            ));
        }
        if find(name).is_some() {
            return Err(refusal(
                RefusalCode::Duplicate,
                format!("{name} is a connector of the registry"),
            ));
        }
        let (dir, _) = self.connector_dirs()?;
        let target = dir.join(name);
        let failed = |path: &Path, e: io::Error| internal(format!("{}: {e}", path.display()));
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|e| failed(&dir, e))?;
        match DirBuilder::new().mode(0o755).create(&target) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                return Err(refusal(
                    RefusalCode::Duplicate,
                    format!("{} exists", target.display()),
                ));
            }
            Err(e) => return Err(failed(&target, e)),
        }
        let written = write(&target);
        if written.is_err() {
            // This call created the directory, so removing it loses nothing of the owner's.
            let _ = fs::remove_dir_all(&target);
        }
        written
    }

    /// Writes the custom connector `name` of `kind` into its new directory `target`: its wrapper,
    /// `api`'s registration when given, its manifest running the wrapper with `command` when
    /// that names a program, and the marker last, so discovery never finds it half written.
    fn write_custom(
        &self,
        target: &Path,
        name: &str,
        kind: &str,
        command: &[String],
        api: Option<&Api>,
    ) -> Result<Manifest, Refusal> {
        let failed = |path: &Path, e: io::Error| internal(format!("{}: {e}", path.display()));
        let recipe = target.join(RECIPE);
        let recipe = recipe
            .to_str()
            .ok_or_else(|| internal(format!("{} is not UTF-8", recipe.display())))?
            .to_owned();
        let mut argv = vec![
            CUSTOM_PROGRAM.to_owned(),
            "--kind".to_owned(),
            kind.to_owned(),
            "--recipe".to_owned(),
            recipe,
        ];
        if !command.is_empty() {
            argv.push("--".to_owned());
            argv.extend_from_slice(command);
        }
        let manifest = Manifest {
            name: name.to_owned(),
            version: "0.1.0".to_owned(),
            contract: runner::c11_version().map_err(internal)?.to_owned(),
            transport: Transport::Mcp,
            command: argv,
            schedule: Schedule {
                every: CUSTOM_EVERY,
            },
            timeout: None,
            source: SourceAddresses {
                addresses: Vec::new(),
            },
            key: None,
        };
        let bin = target.join("bin");
        DirBuilder::new()
            .mode(0o755)
            .create(&bin)
            .map_err(|e| failed(&bin, e))?;
        let wrapper = self.settings().bin_dir.join(WRAPPER);
        fs::copy(&wrapper, target.join(CUSTOM_PROGRAM)).map_err(|e| failed(&wrapper, e))?;
        if let Some(api) = api {
            let text = serde_json::to_vec_pretty(api).map_err(|e| internal(e.to_string()))?;
            let path = target.join(API);
            fs::write(&path, text).map_err(|e| failed(&path, e))?;
        }
        let text = serde_json::to_vec_pretty(&manifest).map_err(|e| internal(e.to_string()))?;
        let path = target.join(MANIFEST);
        fs::write(&path, text).map_err(|e| failed(&path, e))?;
        let marker = target.join(CUSTOM);
        fs::write(&marker, b"").map_err(|e| failed(&marker, e))?;
        Ok(manifest)
    }

    /// `connectors.dir` and `connectors.state` of the host's config, both absolute.
    fn connector_dirs(&self) -> Result<(PathBuf, PathBuf), Refusal> {
        let config = Config::read(Some(self.settings().config.as_path()))
            .map_err(|e| internal(e.to_string()))?;
        let path = |key: &str| {
            let path = PathBuf::from(crate::config::string(&config, key).map_err(internal)?);
            if path.is_absolute() {
                Ok(path)
            } else {
                Err(internal(format!("{key} must be an absolute path")))
            }
        };
        Ok((path("connectors.dir")?, path("connectors.state")?))
    }

    /// The usable client of `found` in the stash, or none when it is absent or not a client.
    fn client_of(&self, found: &Connector) -> Result<Option<Client>, Refusal> {
        let Some(dir) = &self.settings().stash else {
            return Ok(None);
        };
        let value = Store::new(dir)
            .get(found.secret())
            .map_err(|e| refusal(RefusalCode::Internal, format!("stash: {e}")))?;
        Ok(value.and_then(|v| Client::parse(&v).ok()))
    }

    /// The stored grant of `oauth`, none when there is no stash, no grant or an unreadable one,
    /// which the connector's check reports.
    fn grant_of(&self, oauth: &OAuth) -> Option<Grant> {
        let dir = self.settings().stash.as_ref()?;
        let value = Store::new(dir).get(oauth.grant).ok()??;
        Grant::parse(&value).ok()
    }
}

/// The kind the manifest of the custom connector in `target` gives its wrapper with `--kind`.
fn custom_kind(target: &Path) -> Result<String, Refusal> {
    let path = target.join(MANIFEST);
    let fault = |what: String| internal(format!("{}: {what}", path.display()));
    let bytes = fs::read(&path).map_err(|e| fault(e.to_string()))?;
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|e| fault(e.to_string()))?;
    let at = manifest.command.iter().position(|arg| arg == "--kind");
    at.and_then(|at| manifest.command.get(at + 1))
        .cloned()
        .ok_or_else(|| fault("the command names no --kind".to_owned()))
}

/// Has the wrapper of the custom connector in `target` parse the recipe at `temp` for `kind`
/// (`--check-recipe`).
///
/// # Errors
/// `invalid` with the wrapper's message when it rejects the recipe; `internal` when it does not
/// start.
fn check_recipe(target: &Path, temp: &Path, kind: &str) -> Result<(), Refusal> {
    let wrapper = target.join(CUSTOM_PROGRAM);
    let output = Command::new(&wrapper)
        .arg("--check-recipe")
        .arg(temp)
        .args(["--kind", kind])
        .env_clear()
        .output()
        .map_err(|e| internal(format!("{}: {e}", wrapper.display())))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let said = stderr.trim();
    let message = if said.is_empty() {
        format!(
            "{} rejected the recipe: {}",
            wrapper.display(),
            output.status
        )
    } else {
        said.to_owned()
    };
    Err(refusal(RefusalCode::Invalid, message))
}

/// The OAuth connector named `name`.
fn oauth_connector(name: &str) -> Result<(&'static Connector, &'static OAuth), Refusal> {
    match find(name) {
        Some(
            found @ Connector {
                check: Check::OAuth(oauth),
                ..
            },
        ) => Ok((found, oauth)),
        _ => Err(refusal(
            RefusalCode::Invalid,
            format!("no connector {name} with an OAuth consent"),
        )),
    }
}

/// The callback of the connector `name` on the dashboard at `dashboard`.
fn redirect_uri(dashboard: &str, name: &str) -> String {
    format!("{dashboard}/api/connectors/{name}/callback")
}

/// The services of `oauth` in `lang`, each granted when `grant` holds its scope.
fn services(oauth: &OAuth, grant: Option<&Grant>, lang: &str) -> Vec<ConnectorService> {
    oauth
        .services
        .iter()
        .map(|service| ConnectorService {
            name: service.name.to_owned(),
            title: oauth.title(service, lang).to_owned(),
            granted: grant.is_some_and(|g| g.holds(service)),
        })
        .collect()
}

/// The entry of `found` whose check found `checked`, its title and guide in `lang`.
fn entry(found: &Connector, checked: &Checked, lang: &str) -> ConnectorEntry {
    let (state, todo) = match doctor::classify(found, checked) {
        Verdict::NotConnected => (ConnectorState::NotConnected, None),
        Verdict::Connected => (ConnectorState::Connected, None),
        Verdict::Failing(todo) => (ConnectorState::Failing, Some(todo)),
    };
    ConnectorEntry {
        name: found.name.to_owned(),
        title: if lang == "ru" {
            found.title_ru
        } else {
            found.title_en
        }
        .to_owned(),
        capabilities: found
            .capabilities
            .iter()
            .map(|c| match c {
                Capability::Tools => ConnectorCapability::Tools,
                Capability::Source => ConnectorCapability::Source,
                Capability::Storage => ConnectorCapability::Storage,
                Capability::Service => ConnectorCapability::Service,
            })
            .collect(),
        secret: found.secret().to_owned(),
        state,
        observed: checked.line().to_owned(),
        todo,
        guide: found.guide.map(|guide| {
            guide
                .steps(lang)
                .map(|step| ConnectorGuideStep {
                    text: step.text.to_owned(),
                    links: (!step.links.is_empty())
                        .then(|| step.links.iter().map(|&link| link.to_owned()).collect()),
                })
                .collect()
        }),
        services: None,
        redirect_uri: None,
    }
}
