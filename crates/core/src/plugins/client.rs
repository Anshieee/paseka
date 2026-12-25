//! The clients' face (ADR-0129 section 6): `plugins.socket`, one `ClientRequest` line in and
//! one `ClientResponse` line out per connection, 1 MiB each way, 30 s; and the console's client.

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use paseka_contracts::generated::c12::{Face, Refusal, RefusalCode};
use paseka_contracts::plugin_client::{ClientOp, ClientRequest, ClientResponse, Lang};
use serde_json::Value;

use super::Host;
use super::host::now;
use super::run::refusal;
use crate::connectors::Api;

/// The most bytes of a request or an answer.
pub const MAX_BYTES: usize = 1024 * 1024;
/// [`MAX_BYTES`] plus one, the read limit that tells a long request.
const MAX_READ: u64 = 1024 * 1024 + 1;
/// The deadline of one connection.
pub const DEADLINE: Duration = Duration::from_secs(30);
/// The most connections served at once.
pub const MAX_CONNECTIONS: usize = 8;

/// Binds `path` (its directory made 0700, a stale socket replaced) with mode 0600.
///
/// # Errors
/// The directory or the socket cannot be made.
pub fn bind(path: &Path) -> Result<UnixListener, String> {
    if let Some(dir) = path.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", path.display())),
    }
    let listener = UnixListener::bind(path).map_err(|e| format!("{}: {e}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(listener)
}

/// Serves `listener` for ever, one thread per connection, at most [`MAX_CONNECTIONS`].
pub fn serve(host: &Arc<Host>, listener: &UnixListener) {
    let open = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if open.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
            open.fetch_sub(1, Ordering::AcqRel);
            let busy = refused(refusal(RefusalCode::Unavailable, "the host is busy"));
            let _ = write_answer(&stream, &busy);
            continue;
        }
        let (host, count) = (Arc::clone(host), Arc::clone(&open));
        let spawned = thread::Builder::new()
            .name("plugins-client".into())
            .spawn(move || {
                connection(&host, &stream);
                count.fetch_sub(1, Ordering::AcqRel);
            });
        if spawned.is_err() {
            open.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

fn connection(host: &Host, stream: &UnixStream) {
    let _ = stream.set_read_timeout(Some(DEADLINE));
    let _ = stream.set_write_timeout(Some(DEADLINE));
    let mut line = Vec::new();
    let read = BufReader::new(stream)
        .take(MAX_READ)
        .read_until(b'\n', &mut line);
    let answer = match read {
        Ok(0) | Err(_) => return,
        Ok(_) if line.len() > MAX_BYTES => {
            refused(refusal(RefusalCode::Invalid, "the request is over 1 MiB"))
        }
        Ok(_) => match serde_json::from_slice::<ClientRequest>(&line) {
            Ok(request) => handle(host, &request),
            Err(e) => refused(refusal(
                RefusalCode::Invalid,
                format!("not a C12 ClientRequest: {e}"),
            )),
        },
    };
    let _ = write_answer(stream, &answer);
}

fn write_answer(mut stream: &UnixStream, answer: &ClientResponse) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(answer).map_err(io::Error::other)?;
    if bytes.len() > MAX_BYTES {
        let too_big = refused(refusal(RefusalCode::Internal, "the answer is over 1 MiB"));
        bytes = serde_json::to_vec(&too_big).map_err(io::Error::other)?;
    }
    bytes.push(b'\n');
    stream.write_all(&bytes)?;
    stream.flush()
}

/// The refusing answer.
pub fn refused(refusal: Refusal) -> ClientResponse {
    ClientResponse {
        ok: false,
        result: None,
        refusal: Some(refusal),
    }
}

fn ok(result: Value) -> ClientResponse {
    ClientResponse {
        ok: true,
        result: Some(result),
        refusal: None,
    }
}

fn to_value(value: &impl serde::Serialize) -> Result<Value, Refusal> {
    serde_json::to_value(value).map_err(|e| refusal(RefusalCode::Internal, format!("encode: {e}")))
}

fn need<'a, T>(field: Option<&'a T>, name: &str) -> Result<&'a T, Refusal>
where
    T: ?Sized,
{
    field.ok_or_else(|| refusal(RefusalCode::Invalid, format!("this op needs `{name}`")))
}

/// The answer of `host` to one client request.
pub fn handle(host: &Host, request: &ClientRequest) -> ClientResponse {
    match answer(host, request) {
        Ok(value) => ok(value),
        Err(refusal) => refused(refusal),
    }
}

fn answer(host: &Host, request: &ClientRequest) -> Result<Value, Refusal> {
    let lang = match request.lang {
        Some(Lang::Ru) => "ru",
        Some(Lang::En) => "en",
        None => host.settings().lang,
    };
    let plugin = || need(request.plugin.as_deref(), "plugin");
    let aim = || need(request.aim.as_ref(), "aim").copied();
    let cause = || need(request.cause.as_ref(), "cause");
    let people = request.people.as_deref();
    match request.op {
        ClientOp::Plugins => to_value(&host.entries(lang)),
        ClientOp::Toggle => {
            let on = *need(request.enabled.as_ref(), "enabled")?;
            to_value(&host.toggle(plugin()?, on, lang)?)
        }
        ClientOp::View => {
            let kind = *need(request.view.as_ref(), "view")?;
            to_value(&host.view(plugin()?, kind)?)
        }
        ClientOp::Call => {
            let tool = need(request.tool.as_deref(), "tool")?;
            let args = request.args.clone().unwrap_or_default();
            host.call(plugin()?, tool, args, Face::Client, lang)
        }
        ClientOp::Settings => to_value(&host.settings_of(plugin()?, lang)?),
        ClientOp::SettingsSet => {
            let key = need(request.key.as_deref(), "key")?;
            let value = need(request.value.as_deref(), "value")?;
            to_value(&host.set_setting(
                plugin()?,
                key,
                value,
                request.valid_from.as_deref(),
                lang,
            )?)
        }
        ClientOp::Waiting => to_value(&host.waiting(lang)),
        ClientOp::CoreSettings => to_value(&host.core_settings(lang)),
        ClientOp::Connectors => to_value(&host.connectors(lang, request.dashboard.as_deref())),
        ClientOp::ConnectorAuthorize => {
            let name = need(request.connector.as_deref(), "connector")?;
            let dashboard = need(request.dashboard.as_deref(), "dashboard")?;
            let session = need(request.session.as_deref(), "session")?;
            to_value(&host.connector_authorize(name, dashboard, session, now())?)
        }
        ClientOp::ConnectorGrant => {
            let name = need(request.connector.as_deref(), "connector")?;
            let session = need(request.session.as_deref(), "session")?;
            let state = need(request.state.as_deref(), "state")?;
            let code = need(request.code.as_deref(), "code")?;
            to_value(&host.connector_grant(name, session, state, code, now())?)
        }
        ClientOp::ConnectorCustomAdd
        | ClientOp::ConnectorCustomRemove
        | ClientOp::ConnectorCustomRecipe => custom(host, request),
        ClientOp::CoreSettingsSet => {
            let key = need(request.key.as_deref(), "key")?;
            let value = need(request.value.as_deref(), "value")?;
            to_value(&host.set_core_setting(key, value, lang)?)
        }
        ClientOp::PluginRemove => {
            to_value(&host.plugin_remove(plugin()?, request.confirm.as_deref())?)
        }
        ClientOp::GoalsContext => to_value(&host.goals_context_with_aims(now(), lang)),
        ClientOp::GoalsNudged => {
            let id = need(request.offer_id.as_deref(), "offer_id")?;
            let used = *need(request.used.as_ref(), "used")?;
            to_value(&host.goals_nudged(id, used, now())?)
        }
        ClientOp::Days => {
            let from = need(request.from.as_deref(), "from")?;
            let to = need(request.to.as_deref(), "to")?;
            super::host::days::check_range(from, to)?;
            to_value(&host.days(from, to, lang))
        }
        ClientOp::AimsList => to_value(&host.aims_list(request.state.as_deref())?),
        ClientOp::AimGet => to_value(&host.aim_get(aim()?)?),
        ClientOp::AimsHeads => to_value(&host.aims_heads(request.state.as_deref(), people)?),
        ClientOp::AimsPeoplePending => to_value(&host.aims_people_pending(request.aim)?),
        ClientOp::AimHistory => to_value(&host.aim_history(aim()?)?),
        ClientOp::AimCreate => aim_create(host, request),
        ClientOp::AimEdit => {
            let edit = need(request.edit.as_ref(), "edit")?;
            to_value(&host.aim_edit(aim()?, edit, cause()?, now())?)
        }
        ClientOp::AimState => {
            let state = need(request.state.as_deref(), "state")?;
            to_value(&host.aim_state(aim()?, state, cause()?, now())?)
        }
        ClientOp::AimPeople => to_value(&host.aim_people(aim()?, need(people, "people")?)?),
        ClientOp::AimAppend => {
            let entry = need(request.entry.as_ref(), "entry")?;
            to_value(&host.aim_append(aim()?, entry, now())?)
        }
        ClientOp::AimsCleanup => to_value(&host.aims_cleanup()?),
        ClientOp::AimsToday => to_value(&host.aims_today(now())?),
    }
}

/// The answer of `aim_create`.
fn aim_create(host: &Host, request: &ClientRequest) -> Result<Value, Refusal> {
    let goal = need(request.goal.as_ref(), "goal")?;
    let state = need(request.state.as_deref(), "state")?;
    let cause = need(request.cause.as_ref(), "cause")?;
    to_value(&host.aim_create(goal, state, cause, request.entry.as_ref(), now())?)
}

/// The answer of `connector_custom_add`, `connector_custom_remove` or `connector_custom_recipe`.
fn custom(host: &Host, request: &ClientRequest) -> Result<Value, Refusal> {
    let name = need(request.connector.as_deref(), "connector")?;
    if request.op == ClientOp::ConnectorCustomRemove {
        return to_value(&host.connector_custom_remove(name)?);
    }
    if request.op == ClientOp::ConnectorCustomRecipe {
        let recipe = need(request.args.as_ref(), "args")?;
        return to_value(&host.connector_custom_recipe(name, recipe)?);
    }
    let kind = need(request.kind.as_deref(), "kind")?;
    if kind == "api" {
        let args = need(request.args.as_ref(), "args")?;
        let api = Api::from_args(args).map_err(|message| refusal(RefusalCode::Invalid, message))?;
        return to_value(&host.connector_custom_add_api(name, &api)?);
    }
    let command = need(request.command.as_deref(), "command")?;
    to_value(&host.connector_custom_add(name, kind, command)?)
}

/// Sends `request` to the host at `socket` and reads its answer.
///
/// # Errors
/// The socket cannot be reached (`NotFound` or `ConnectionRefused` when no host listens), or
/// the answer is not a `ClientResponse`.
pub fn send(socket: &Path, request: &ClientRequest) -> io::Result<ClientResponse> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(DEADLINE + Duration::from_secs(5)))?;
    let mut bytes = serde_json::to_vec(request).map_err(io::Error::other)?;
    bytes.push(b'\n');
    stream.write_all(&bytes)?;
    let mut line = Vec::new();
    BufReader::new(&stream)
        .take(MAX_READ)
        .read_until(b'\n', &mut line)?;
    serde_json::from_slice(&line).map_err(io::Error::other)
}
