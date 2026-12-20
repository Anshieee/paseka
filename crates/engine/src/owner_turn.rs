//! What a turn of `paseka-engine` is composed of under its settings, in the order a turn builds
//! it: the brain, the built-in tools, then the tools over the journal and the stores. `env` reads
//! a setting variable, `None` when it is unset.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::compress::Superseded;
use crate::config::{self, Config};
use crate::mcp::Server;
use crate::policy::Origin;
use crate::prompt::core::{Core, Offered};
use crate::prompt::store::{self, Seed};
use crate::prompt::{Brain, DEFAULT_MEMORY_CHAR_LIMIT, DEFAULT_USER_CHAR_LIMIT};
use crate::skills::Skills;
use crate::tools::connectors::{self, ASSISTANT_SOCKET, Broker};
use crate::tools::redact::Redactor;
use crate::tools::web::{DEFAULT_EXTRACT_CHAR_LIMIT, EXA_CALL_TIMEOUT, Web, clamp_char_limit};
use crate::tools::{
    ArchiveRead, ArchiveSearch, Budget, CorePromptPropose, DuplicateTool, Forget, GardenPropose,
    GardenReview, GardenSearch, Memory, ReactToMessage, Reactions, Registry, ServiceUnit,
    SessionSearch, SetModel, Stash, StashList,
};
use crate::{aim_run, archive, garden, gateway, journal};

/// The prompt files, char limits, skills and core, and the time zone of the prompt when one is set.
///
/// # Errors
/// The first [`config::Error`] of a setting.
pub fn brain(
    config: &Config,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<(Brain, Option<String>), config::Error> {
    let path = |setting: config::Setting| config.path(setting, env(setting.env));
    let count =
        |setting: config::Setting, default| config.count(setting, env(setting.env), default);
    let offered = Offered::from_settings(config, env)?;
    let brain = Brain {
        soul: path(config::SOUL_FILE)?,
        name: config.text(config::BOT_NAME, env(config::BOT_NAME.env))?,
        memory: path(config::MEMORY_FILE)?,
        user: path(config::USER_FILE)?,
        memory_char_limit: count(config::MEMORY_CHAR_LIMIT, DEFAULT_MEMORY_CHAR_LIMIT)?,
        user_char_limit: count(config::USER_CHAR_LIMIT, DEFAULT_USER_CHAR_LIMIT)?,
        skills: Skills {
            dir: path(config::SKILLS_DIR)?,
            disabled: config.names(config::DISABLED_SKILLS, env(config::DISABLED_SKILLS.env)),
        },
        skills_index: config.switch(config::SKILLS_INDEX, env(config::SKILLS_INDEX.env), false),
        web: offered.web,
        skill_manage: offered.skills,
        core: Core::from_settings(config, env)?,
    };
    let timezone = config.text(config::TIMEZONE, env(config::TIMEZONE.env))?;
    Ok((brain, timezone))
}

/// The secret redaction of tool output and compaction under the settings of `config`.
pub fn redactor(config: &Config, env: &dyn Fn(&str) -> Option<OsString>) -> Redactor {
    Redactor {
        enabled: config.switch(
            config::REDACT_SECRETS,
            env(config::REDACT_SECRETS.env),
            true,
        ),
    }
}

/// The built-in tools with `memory` over the stores of `brain`, and the MCP servers under the
/// settings of `config`.
///
/// # Errors
/// A setting that cannot be used, or a tool registered twice.
pub fn tools(
    config: &Config,
    env: &dyn Fn(&str) -> Option<OsString>,
    terminal_output: &Path,
    service: Option<ServiceUnit>,
    brain: &Brain,
    redactor: Redactor,
) -> Result<(Registry, Vec<Server>), Box<dyn std::error::Error>> {
    let stash_dir = stash_dir(config, env)?;
    let web = web(config, env, stash_dir.as_deref())?;
    let servers = Server::from_settings(config, env)?;
    let skills = &brain.skills;
    let mut registry = Registry::builtin(terminal_output, redactor, service, skills, web.as_ref());
    registry.spill_budget(Budget::from_settings(config, env)?);
    let stash = Stash::new(stash_dir);
    registry.use_stash(stash.clone());
    registry.register(Box::new(Memory::new(brain)))?;
    registry.register(Box::new(StashList::new(stash)))?;
    let view_image = registry.view_image();
    registry.register(Box::new(view_image))?;
    Ok((registry, servers))
}

/// The directory of the owner's secrets (ADR-0128): `stash.dir`, which must be UTF-8 since the
/// web helper's request carries it, else the one `paseka-tg` writes under `XDG_STATE_HOME` or
/// `HOME`; `None` without any of them.
fn stash_dir(
    config: &Config,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Option<PathBuf>, config::Error> {
    let dir = config.utf8_path(config::STASH_DIR, env(config::STASH_DIR.env))?;
    Ok(dir.or_else(|| {
        paseka_stash::default_dir(env("XDG_STATE_HOME").as_deref(), env("HOME").as_deref())
    }))
}

/// The settings of the web tools over the stash under `stash_dir`, or none when no helper is
/// configured; the helper and store paths must be UTF-8, as the helper's request carries them.
fn web(
    config: &Config,
    env: &dyn Fn(&str) -> Option<OsString>,
    stash_dir: Option<&Path>,
) -> Result<Option<Web>, config::Error> {
    let Some(helper) = config.utf8_path(config::WEB_HELPER, env(config::WEB_HELPER.env))? else {
        return Ok(None);
    };
    let base_url = config.https_url(config::WEB_BASE_URL, env(config::WEB_BASE_URL.env))?;
    let store_dir = config
        .utf8_path(config::WEB_STORE, env(config::WEB_STORE.env))?
        .ok_or(config::Error::Missing(config::WEB_STORE))?;
    let char_limit = config.count(
        config::WEB_EXTRACT_CHAR_LIMIT,
        env(config::WEB_EXTRACT_CHAR_LIMIT.env),
        DEFAULT_EXTRACT_CHAR_LIMIT,
    )?;
    Ok(Some(Web {
        helper,
        base_url,
        stash_dir: stash_dir.map(Path::to_path_buf),
        store_dir,
        char_limit: clamp_char_limit(Some(&char_limit.into()), DEFAULT_EXTRACT_CHAR_LIMIT),
        timeout: EXA_CALL_TIMEOUT,
    }))
}

/// The garden and the archive the memory tools call, each `None` when its socket is unset, and
/// the connectors runner's assistant socket the mail and calendar tools call (ADR-0194).
pub struct Stores {
    /// The garden of `garden.socket`.
    pub garden: Option<garden::Client>,
    /// The archive of `memory.socket`.
    pub archive: Option<archive::Client>,
    /// The mail and calendar tools, none without `connectors.run_dir` or without `gmail` or
    /// `calendar` in `connectors.enabled`.
    pub connectors: Option<connectors::Settings>,
}

/// The garden, the archive and the connectors runner the config names.
///
/// # Errors
/// A socket or deadline setting that cannot be used.
pub fn stores(
    config: &Config,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Stores, config::Error> {
    Ok(Stores {
        garden: garden(config, env)?,
        archive: archive(config, env)?,
        connectors: connector_tools(config, env)?,
    })
}

/// The mail tools when `connectors.enabled` lists `gmail` and the calendar tools when it lists
/// `calendar`, over `assistant.sock` in `connectors.run_dir`; none without that directory or
/// either connector.
fn connector_tools(
    config: &Config,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Option<connectors::Settings>, config::Error> {
    let run_dir = match config.path(
        config::CONNECTORS_RUN_DIR,
        env(config::CONNECTORS_RUN_DIR.env),
    ) {
        Ok(dir) => dir,
        Err(config::Error::Missing(_)) => return Ok(None),
        Err(e) => return Err(e),
    };
    let enabled = config.names(
        aim_run::CONNECTORS_ENABLED,
        env(aim_run::CONNECTORS_ENABLED.env),
    );
    let on = |name: &str| enabled.iter().any(|n| n == name);
    let (gmail, calendar) = (on("gmail"), on("calendar"));
    Ok((gmail || calendar).then(|| connectors::Settings {
        socket: run_dir.join(ASSISTANT_SOCKET),
        gmail,
        calendar,
    }))
}

/// The client of the garden `garden.socket` names with the deadline of
/// `garden.pointers_deadline_ms`, or none when the socket is unset.
fn garden(
    config: &Config,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Option<garden::Client>, config::Error> {
    match config.path(config::GARDEN_SOCKET, env(config::GARDEN_SOCKET.env)) {
        Ok(socket) => {
            let deadline =
                garden::pointers_deadline(config, env(config::GARDEN_POINTERS_DEADLINE_MS.env))?;
            Ok(Some(garden::Client::with_pointers_deadline(
                socket, deadline,
            )))
        }
        Err(config::Error::Missing(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// The client of the archive `memory.socket` names, or none when it is unset.
fn archive(
    config: &Config,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Option<archive::Client>, config::Error> {
    match config.path(config::MEMORY_SOCKET, env(config::MEMORY_SOCKET.env)) {
        Ok(socket) => Ok(Some(archive::Client::new(socket))),
        Err(config::Error::Missing(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// What the journal tools read of one turn and of the run it belongs to.
pub struct TurnRun<'a> {
    /// The turn.
    pub turn: journal::Turn,
    /// The session key of the run.
    pub key: &'a str,
    /// The route in force when the session stores none.
    pub default: &'a str,
    /// The configured default route.
    pub configured: &'a str,
    /// Who sent the prompt and where.
    pub origin: Origin,
    /// The channel's id of the owner message the prompt answers.
    pub message_id: Option<u64>,
    /// Where `react_to_message` records the turn's reactions; `None` offers no such tool.
    pub reactions: Option<&'a Reactions>,
}

/// Registers `session_search` over the journal file `db` for the turn of `run`, reaching the live
/// messages a compaction of the turn records in `superseded`, then `forget` and `archive_search`
/// over it and `stores` when the garden or the archive is configured and `archive_read` when the
/// archive is, then `set_model` over `gateway`, then `core_prompt_propose` over the prompts store
/// beside `db` with the core's `seeds`, then `react_to_message` when the run records reactions,
/// then `garden_search`, `garden_review` and `garden_propose` when the garden is configured,
/// then the mail and calendar tools of the connectors runner's assistant socket. A
/// tool is offered only with a store it serves beyond the journal, which `session_search` covers,
/// so the model never meets a tool that can only answer that its store is not configured.
///
/// # Errors
/// A tool registered twice.
pub fn journal_tools(
    tools: &mut Registry,
    (db, superseded): (&Path, &Superseded),
    gateway: gateway::Client,
    stores: Stores,
    run: &TurnRun<'_>,
    seeds: Vec<Seed>,
) -> Result<(), DuplicateTool> {
    let (turn, origin) = (run.turn, run.origin);
    tools.register(Box::new(
        SessionSearch::new(db.to_path_buf(), turn.session).superseding(superseded.clone()),
    ))?;
    if stores.garden.is_some() || stores.archive.is_some() {
        tools.register(Box::new(Forget::new(
            db.to_path_buf(),
            stores.garden.clone(),
            stores.archive.clone(),
            turn,
            origin,
        )))?;
        tools.register(Box::new(ArchiveSearch::new(
            db.to_path_buf(),
            turn.session,
            stores.garden.clone(),
            stores.archive.clone(),
        )))?;
    }
    if let Some(archive) = stores.archive {
        tools.register(Box::new(ArchiveRead::new(Some(archive))))?;
    }
    tools.register(Box::new(SetModel::new(
        db.to_path_buf(),
        run.key.to_owned(),
        (run.default.to_owned(), run.configured.to_owned()),
        gateway,
        origin,
    )))?;
    tools.register(Box::new(CorePromptPropose::new(store::beside(db), seeds)))?;
    if let Some(reactions) = run.reactions {
        tools.register(Box::new(ReactToMessage::new(
            run.message_id,
            reactions.clone(),
        )))?;
    }
    if let Some(garden) = stores.garden {
        tools.register(Box::new(GardenSearch::new(garden.clone())))?;
        tools.register(Box::new(GardenReview::new(garden.clone())))?;
        tools.register(Box::new(GardenPropose::new(garden, origin)))?;
    }
    if let Some(settings) = stores.connectors {
        let broker = Broker::new(settings.socket.clone(), turn, origin);
        connectors::register(tools, &settings, &broker)?;
    }
    Ok(())
}
