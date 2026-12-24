//! The engine's face (ADR-0129 section 6): MCP Streamable HTTP on `plugins.listen` with the
//! `Host`, `Origin` and bearer checks of `paseka-hive-mcp` (ADR-0071), listing the `agent` tools
//! of the enabled plugins and calling them through the host. The bearer lives in
//! `plugins.env_file` as `Authorization=Bearer <token>`, the file the engine's
//! `[engine.mcp.plugins] env_file` names; the host writes it when it is missing.

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use paseka_contracts::BUILD_VERSION;
use paseka_contracts::generated::c12::Face;
use serde_json::{Map, Value, json};

use super::Host;
use super::host::SETTINGS_TOOL;
use super::host::aim_agent::{AIM_CLOSE, AIM_STEP, AIM_UPDATE, aim_tools};
use super::host::goals::GOAL_NUDGES_TOOL;
use super::host::now;
use super::manifest::text_in;
use super::skill_manage::{self, SKILL_MANAGE};

/// The endpoint's path.
pub const PATH: &str = "/mcp";
/// Protocol revisions served, oldest first; the last is offered by default.
pub const VERSIONS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
/// The most sessions kept; a new one drops the oldest.
pub const MAX_SESSIONS: usize = 32;
/// The most connections served at once.
pub const MAX_CONNECTIONS: usize = 4;
/// The longest wait for one read or write of a connection.
pub const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// The most bytes of a request head.
pub const MAX_HEAD: usize = 16 * 1024;
/// The most bytes of a request body.
pub const MAX_BODY: usize = 1024 * 1024;

/// A stream whose every read ends by one deadline: a client that sends its request a byte at a
/// time cannot hold a connection past the deadline (a timeout per read alone would let it).
pub struct Deadline<'a> {
    stream: &'a TcpStream,
    until: Instant,
}

impl<'a> Deadline<'a> {
    /// Reads of `stream` until `until`.
    pub fn new(stream: &'a TcpStream, until: Instant) -> Self {
        Self { stream, until }
    }
}

impl Read for Deadline<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        let mut stream = self.stream;
        stream.read(buf)
    }
}

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// The bearer token of `env_file`, written there with a new random token, mode 0600, when the
/// file is missing.
///
/// # Errors
/// The file cannot be read or written, or holds no `Authorization=Bearer <token>`.
pub fn bearer(env_file: &Path) -> Result<String, String> {
    if !env_file.exists() {
        if let Some(dir) = env_file.parent() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let token = random_hex(32).ok_or("no random bytes from /dev/urandom")?;
        let written = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(env_file)
            .and_then(|mut f| f.write_all(format!("Authorization=Bearer {token}\n").as_bytes()));
        match written {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{}: {e}", env_file.display())),
        }
    }
    let entries = paseka_contracts::env_file::read(env_file)
        .map_err(|e| format!("{}: {e}", env_file.display()))?;
    entries
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .and_then(|(_, value)| {
            let (scheme, token) = value.split_once(' ')?;
            scheme
                .eq_ignore_ascii_case("bearer")
                .then(|| token.trim().to_owned())
        })
        .filter(|token| token.len() >= 32)
        .ok_or_else(|| {
            format!(
                "{}: no Authorization=Bearer <token of 32 characters or more>",
                env_file.display()
            )
        })
}

/// `bytes` random bytes from `/dev/urandom` as lower-case hex.
pub fn random_hex(bytes: usize) -> Option<String> {
    let mut buf = vec![0u8; bytes];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .ok()?;
    let mut text = String::with_capacity(bytes * 2);
    for b in buf {
        let _ = write!(text, "{b:02x}");
    }
    Some(text)
}

/// One HTTP request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The method.
    pub method: String,
    /// The target without query.
    pub path: String,
    /// The header fields, names lowercase.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

impl Request {
    /// The value of the first header `name` (lowercase).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// One HTTP answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The status code.
    pub status: u16,
    /// Extra header fields.
    pub headers: Vec<(&'static str, String)>,
    /// The body, JSON when not empty.
    pub body: Vec<u8>,
}

impl Answer {
    /// An answer of `status` without body.
    pub fn empty(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// A JSON answer of `status`.
    pub fn json(status: u16, body: &Value) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.to_string().into_bytes(),
        }
    }

    /// The same answer with header `name: value`.
    #[must_use]
    pub fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let mut text = format!(
            "HTTP/1.1 {} {}\r\nServer: paseka-plugins {BUILD_VERSION}\r\n",
            self.status,
            reason(self.status)
        );
        for (name, value) in &self.headers {
            let _ = write!(text, "{name}: {value}\r\n");
        }
        if !self.body.is_empty() {
            text.push_str("Content-Type: application/json\r\n");
        }
        let _ = write!(
            text,
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            self.body.len()
        );
        let mut bytes = text.into_bytes();
        bytes.extend_from_slice(&self.body);
        out.write_all(&bytes)?;
        out.flush()
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        431 => "Request Header Fields Too Large",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

/// Reads one request from `input`.
///
/// # Errors
/// The status answering a request outside the limits, or none when the peer sent nothing usable.
pub fn read_request(input: &mut impl Read) -> Result<Request, Option<u16>> {
    let mut buf = Vec::new();
    let mut piece = [0u8; 4096];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HEAD {
            return Err(Some(431));
        }
        match input.read(&mut piece) {
            Ok(0) | Err(_) => return Err(None),
            Ok(n) => buf.extend_from_slice(&piece[..n]),
        }
    };
    if end > MAX_HEAD {
        return Err(Some(431));
    }
    let head = std::str::from_utf8(&buf[..end - 4]).map_err(|_| Some(400))?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (first.next(), first.next(), first.next(), first.next())
    else {
        return Err(Some(400));
    };
    if !version.starts_with("HTTP/1.") || method.is_empty() {
        return Err(Some(400));
    }
    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(Some(400))?;
        if name.is_empty() || name.contains([' ', '\t']) {
            return Err(Some(400));
        }
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
    let request = Request {
        method: method.to_owned(),
        path: target.split('?').next().unwrap_or_default().to_owned(),
        headers,
        body: Vec::new(),
    };
    if request.header("transfer-encoding").is_some() {
        return Err(Some(501));
    }
    // Two `Content-Length` fields are a smuggling shape (RFC 9112 section 6.3): refused.
    if request
        .headers
        .iter()
        .filter(|(n, _)| n == "content-length")
        .count()
        > 1
    {
        return Err(Some(400));
    }
    let length = match request.header("content-length") {
        None => 0,
        Some(v) => v.parse::<usize>().map_err(|_| Some(400))?,
    };
    if length > MAX_BODY {
        return Err(Some(413));
    }
    let mut body = buf.split_off(end);
    while body.len() < length {
        match input.read(&mut piece) {
            Ok(0) | Err(_) => return Err(None),
            Ok(n) => body.extend_from_slice(&piece[..n]),
        }
    }
    if body.len() > length {
        return Err(Some(400));
    }
    Ok(Request { body, ..request })
}

/// The MCP server over a host.
#[derive(Debug)]
pub struct Server {
    host: Arc<Host>,
    token: String,
    sessions: Mutex<Vec<String>>,
    connections: AtomicUsize,
}

impl Server {
    /// A server of `host` that admits the bearer `token`.
    pub fn new(host: Arc<Host>, token: String) -> Self {
        Self {
            host,
            token,
            sessions: Mutex::new(Vec::new()),
            connections: AtomicUsize::new(0),
        }
    }

    /// Serves `listener` for ever, one thread per connection, at most [`MAX_CONNECTIONS`].
    pub fn serve(self: &Arc<Self>, listener: &TcpListener) {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            if self.connections.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                self.connections.fetch_sub(1, Ordering::AcqRel);
                let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
                let _ = Answer::empty(503).write(&mut stream);
                continue;
            }
            let server = Arc::clone(self);
            let spawned = thread::Builder::new()
                .name("plugins-mcp".into())
                .spawn(move || {
                    server.connection(stream);
                    server.connections.fetch_sub(1, Ordering::AcqRel);
                });
            if spawned.is_err() {
                self.connections.fetch_sub(1, Ordering::AcqRel);
            }
        }
    }

    /// Serves one request, read whole within [`IO_TIMEOUT`].
    fn connection(&self, mut stream: TcpStream) {
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        let mut input = Deadline::new(&stream, Instant::now() + IO_TIMEOUT);
        let answer = match read_request(&mut input) {
            Ok(request) => self.handle(&request),
            Err(Some(status)) => Answer::empty(status),
            Err(None) => return,
        };
        let _ = answer.write(&mut stream);
    }

    /// The answer to one request.
    pub fn handle(&self, request: &Request) -> Answer {
        if !request.header("host").is_some_and(loopback_host) {
            return Answer::empty(403);
        }
        if let Some(origin) = request.header("origin")
            && !loopback_origin(origin)
        {
            return error_body(403, "Forbidden: Origin is not a loopback origin");
        }
        if !self.authorized(request.header("authorization")) {
            return Answer::empty(401).with("WWW-Authenticate", "Bearer");
        }
        if request.path != PATH {
            return Answer::empty(404);
        }
        match request.method.as_str() {
            "POST" => self.post(request),
            "DELETE" => self.delete(request),
            _ => Answer::empty(405).with("Allow", "POST, DELETE"),
        }
    }

    fn authorized(&self, header: Option<&str>) -> bool {
        let Some(given) = header.and_then(|h| {
            let (scheme, token) = h.split_once(' ')?;
            scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
        }) else {
            return false;
        };
        let want = self.token.as_bytes();
        let given = given.as_bytes();
        given.len() == want.len()
            && given
                .iter()
                .zip(want)
                .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                == 0
    }

    fn known(&self, id: &str) -> bool {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|s| s == id)
    }

    fn delete(&self, request: &Request) -> Answer {
        let Some(id) = request.header("mcp-session-id") else {
            return Answer::empty(400);
        };
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        match sessions.iter().position(|s| s == id) {
            Some(at) => {
                sessions.remove(at);
                Answer::empty(204)
            }
            None => Answer::empty(404),
        }
    }

    fn post(&self, request: &Request) -> Answer {
        let media = request
            .header("content-type")
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if media != "application/json" {
            return Answer::empty(415);
        }
        if let Some(accept) = request.header("accept")
            && !(accept.contains("application/json") || accept.contains("*/*"))
        {
            return Answer::empty(406);
        }
        if let Some(version) = request.header("mcp-protocol-version")
            && !VERSIONS.contains(&version)
        {
            return error_body(400, "Bad Request: unsupported MCP-Protocol-Version");
        }
        let Ok(message) = serde_json::from_slice::<Value>(&request.body) else {
            return Answer::json(400, &rpc_error(&Value::Null, PARSE_ERROR, "Parse error"));
        };
        let Some(object) = message.as_object() else {
            return Answer::json(
                400,
                &rpc_error(
                    &Value::Null,
                    INVALID_REQUEST,
                    "Invalid Request: one JSON-RPC message per POST",
                ),
            );
        };
        let method = object.get("method").and_then(Value::as_str);
        let id = object.get("id").cloned();
        if method == Some("initialize")
            && let Some(id) = id
        {
            return self.initialize(&id, object.get("params"));
        }
        match request.header("mcp-session-id") {
            None => return error_body(400, "Bad Request: Mcp-Session-Id header is required"),
            Some(s) if !self.known(s) => return error_body(404, "Session not found"),
            Some(_) => {}
        }
        let (Some(method), Some(id)) = (method, id) else {
            return Answer::empty(202);
        };
        let params = object.get("params").cloned().unwrap_or(Value::Null);
        let answer = match method {
            "ping" => rpc_result(&id, json!({})),
            "tools/list" => rpc_result(&id, self.list()),
            "tools/call" => self.call(&id, &params),
            _ => rpc_error(&id, METHOD_NOT_FOUND, "Method not found"),
        };
        Answer::json(200, &answer)
    }

    fn initialize(&self, id: &Value, params: Option<&Value>) -> Answer {
        let asked = params
            .and_then(|p| p.get("protocolVersion"))
            .and_then(Value::as_str);
        let version = asked
            .filter(|v| VERSIONS.contains(v))
            .unwrap_or(VERSIONS[VERSIONS.len() - 1]);
        let Some(session) = random_hex(16) else {
            return Answer::json(500, &rpc_error(id, -32603, "no session id"));
        };
        {
            let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
            while sessions.len() >= MAX_SESSIONS {
                sessions.remove(0);
            }
            sessions.push(session.clone());
        }
        let result = json!({
            "protocolVersion": version,
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "paseka-plugins", "version": BUILD_VERSION},
            "instructions": "The tools of the owner's enabled product plugins. Each plugin's program does the arithmetic, the checks and the storage: report the numbers its answers give and never add numbers yourself.",
        });
        Answer::json(200, &rpc_result(id, result)).with("Mcp-Session-Id", session)
    }

    /// The `tools/list` result: the `agent` tools of the enabled plugins, the host's
    /// [`SETTINGS_TOOL`] while an enabled plugin has settings, and its [`GOAL_NUDGES_TOOL`]
    /// while an enabled plugin has a `[goals]` (ADR-0143 section 5), and the core goals' tools
    /// `aim_close`, `aim_update` and `aim_step` (ADR-0189, amendment of 2026-12-19), and the
    /// agent's own skill writer `skill_manage` while `engine.skills_dir` is set (ADR-0195 section
    /// 2).
    pub fn list(&self) -> Value {
        let lang = self.host.settings().lang;
        let mut tools = self.host.agent_tools(|package, tool| {
            object([
                ("name", json!(tool.name)),
                ("description", json!(text_in(&tool.description, lang))),
                ("inputSchema", package.input_schema(tool)),
            ])
        });
        let with_settings = self.host.packages().iter().any(|p| {
            self.host.enabled(p.name())
                && p.manifest.setting.as_ref().is_some_and(|s| !s.is_empty())
        });
        if with_settings {
            tools.push(settings_tool(lang));
        }
        if self.host.has_goals() {
            tools.push(goal_nudges_tool(lang));
        }
        tools.extend(aim_tools());
        if self.host.settings().skills_dir.is_some() {
            tools.push(skill_manage::tool());
        }
        object([("tools", Value::Array(tools))])
    }

    fn call(&self, id: &Value, params: &Value) -> Value {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return rpc_error(id, INVALID_PARAMS, "tools/call needs a tool name");
        };
        let arguments = match params.get("arguments") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(_) => return rpc_error(id, INVALID_PARAMS, "arguments must be an object"),
        };
        if name == SKILL_MANAGE
            && let Some(dir) = &self.host.settings().skills_dir
        {
            let output = skill_manage::call(dir, &arguments, now());
            let failed = output["success"] != json!(true);
            eprintln!(
                "paseka-plugins: {name} {}",
                if failed { "refused" } else { "ok" }
            );
            return rpc_result(
                id,
                json!({
                    "content": [{"type": "text", "text": output.to_string()}],
                    "structuredContent": output,
                    "isError": failed,
                }),
            );
        }
        let lang = self.host.settings().lang;
        let host_tool = match name {
            SETTINGS_TOOL => Some(self.host.agent_settings(&arguments, lang)),
            GOAL_NUDGES_TOOL if self.host.has_goals() => {
                Some(self.host.agent_goal_nudges(&arguments, lang))
            }
            AIM_CLOSE | AIM_UPDATE | AIM_STEP => Some(self.host.agent_aim(name, &arguments)),
            _ => None,
        };
        if let Some(outcome) = host_tool {
            let result = match outcome {
                Ok(output) => {
                    eprintln!("paseka-plugins: {name} ok");
                    json!({
                        "content": [{"type": "text", "text": output.to_string()}],
                        "structuredContent": output,
                        "isError": false,
                    })
                }
                Err(refusal) => {
                    eprintln!("paseka-plugins: {name} {}", refusal.code.as_str());
                    json!({
                        "content": [{"type": "text", "text": format!("{}: {}", refusal.code.as_str(), refusal.message)}],
                        "isError": true,
                    })
                }
            };
            return rpc_result(id, result);
        }
        let Some(package) = self
            .host
            .owner_of(name)
            .filter(|p| p.tool(name).is_some_and(|t| t.faces.contains(&Face::Agent)))
        else {
            let shown: String = name.chars().take(64).collect();
            return rpc_error(id, INVALID_PARAMS, &format!("Unknown tool: {shown}"));
        };
        let result = match self
            .host
            .call(package.name(), name, arguments, Face::Agent, lang)
        {
            Ok(output) => {
                eprintln!("paseka-plugins: {name} ok");
                json!({
                    "content": [{"type": "text", "text": output.to_string()}],
                    "structuredContent": output,
                    "isError": false,
                })
            }
            Err(refusal) => {
                eprintln!("paseka-plugins: {name} {}", refusal.code.as_str());
                json!({
                    "content": [{"type": "text", "text": format!("{}: {}", refusal.code.as_str(), refusal.message)}],
                    "isError": true,
                })
            }
        };
        rpc_result(id, result)
    }
}

/// The host's [`GOAL_NUDGES_TOOL`] as `tools/list` shows it, its description in `lang`.
fn goal_nudges_tool(lang: &str) -> Value {
    let description = if lang == "ru" {
        "Подсказки по целям: настройки (тихие часы, вкл/выкл, как часто, не напоминать про какие \
         плагины) и пауза. С `set` меняет только то, что владелец назвал в этом разговоре («реже» \
         — goal_nudges_intensity: rarely). Тона у подсказки нет: она звучит вашим обычным \
         голосом, а пожелание владельца о нём («подкалывай пожёстче») запомните в памяти. `pause_until` (`YYYY-MM-DD` или `today`) останавливает подсказки до конца того \
         дня: «не сегодня», «отстань до понедельника»; вызывайте с `today` и после разговора о \
         здоровье, самочувствии или переживаниях о еде и теле. Пустая строка снимает паузу."
    } else {
        "Goal nudges: their settings (quiet hours, on or off, how often, which plugins never) and \
         the pause. With `set`, change only what the owner named in this conversation (\"less \
         often\": goal_nudges_intensity rarely). The line has no tone of its own: it speaks in your \
         usual voice, and the owner's wish about it (\"be harsher\") goes to memory. \
         `pause_until` (`YYYY-MM-DD` or `today`) stops the nudges until that day ends: \"not \
         today\", \"leave me alone till Monday\"; call it with `today` also after a talk about \
         health, mood, or distress about food or body. An empty text resumes them."
    };
    json!({
        "name": GOAL_NUDGES_TOOL,
        "description": description,
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "set": {
                    "type": "object",
                    "description": "Setting key to its new value: quiet_start, quiet_end (HH:MM), goal_nudges (bool), goal_nudges_intensity (rarely, normally, often), goal_nudges_max_per_day (1-6), goal_nudges_min_gap_hours (1-12), goal_nudges_exclude (plugin names), goal_nudges_lone_message (bool), aim_reminders (bool), aim_reminders_step_days (days 1-365, comma-separated), aim_reminders_step_every_days (1-365), aim_reminders_due_days (days 0-30, comma-separated), aim_reminders_silence_days (1-365), aim_reminders_still_needed_days (days 1-365, comma-separated, the last repeating); an empty text restores the default.",
                    "additionalProperties": {"type": ["string", "number", "boolean", "array"]}
                },
                "pause_until": {"type": "string", "description": "YYYY-MM-DD or today; empty resumes."}
            }
        }
    })
}

/// The host's [`SETTINGS_TOOL`] as `tools/list` shows it, its description in `lang`.
fn settings_tool(lang: &str) -> Value {
    let description = if lang == "ru" {
        "Настройки включённого плагина (цели, время напоминаний) со значениями на сегодня. С `set` \
         меняет их так, как владелец попросил в этом разговоре: только названные им значения, \
         ничего не придумывая; датированные действуют с `valid_from` (по умолчанию с сегодня). \
         Диапазон пишется `мин-макс`, например `2000-2200`; пустая строка снимает значение."
    } else {
        "An enabled plugin's settings (targets, reminder times) with their values in force today. \
         With `set`, change them as the owner asked in this conversation: only values the owner \
         named, never invented; dated ones take effect from `valid_from` (today by default). A \
         range is `min-max`, such as `2000-2200`; an empty text clears a value."
    };
    json!({
        "name": SETTINGS_TOOL,
        "description": description,
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["plugin"],
            "properties": {
                "plugin": {"type": "string", "description": "The plugin's name, such as `nutrition`."},
                "set": {
                    "type": "object",
                    "description": "Setting key to its new value.",
                    "additionalProperties": {"type": ["string", "number", "boolean"]}
                },
                "valid_from": {"type": "string", "pattern": "^[0-9]{4}-[0-9]{2}-[0-9]{2}$"}
            }
        }
    })
}

fn rpc_result(id: &Value, result: Value) -> Value {
    object([
        ("jsonrpc", json!("2.0")),
        ("id", id.clone()),
        ("result", result),
    ])
}

/// The object of `fields`, which it takes: `json!` copies every value put into it.
fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Object(
        fields
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}

fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn error_body(status: u16, message: &str) -> Answer {
    Answer::json(
        status,
        &json!({"jsonrpc": "2.0", "error": {"code": INVALID_REQUEST, "message": message}}),
    )
}

/// The host of `authority` (`host[:port]`), lowercase, brackets kept for IPv6.
fn host_of(authority: &str) -> String {
    let authority = authority.trim().to_ascii_lowercase();
    if authority.starts_with('[') {
        return authority
            .split_once(']')
            .map_or(authority.clone(), |(h, _)| format!("{h}]"));
    }
    authority
        .split_once(':')
        .map_or(authority.clone(), |(h, _)| h.to_owned())
}

/// Whether a `Host` value names a loopback host.
pub fn loopback_host(value: &str) -> bool {
    matches!(host_of(value).as_str(), "localhost" | "127.0.0.1" | "[::1]")
}

/// Whether an `Origin` value is an `http` or `https` origin on a loopback host.
pub fn loopback_origin(value: &str) -> bool {
    let value = value.trim();
    let rest = value
        .strip_prefix("http://")
        .or_else(|| value.strip_prefix("https://"));
    rest.is_some_and(|authority| !authority.contains(['/', '@']) && loopback_host(authority))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_content_lengths_are_refused() {
        let raw = b"POST /mcp HTTP/1.1\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(read_request(&mut &raw[..]), Err(Some(400)));
    }

    #[test]
    fn a_request_sent_a_byte_at_a_time_ends_at_the_deadline() {
        use std::io::Write as _;
        use std::net::TcpListener;
        use std::time::Duration;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        // A byte every 20 ms for 3 s: no single read waits long, the whole request never ends.
        let trickle = std::thread::spawn(move || {
            for _ in 0..150 {
                if client.write_all(b"a").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let started = Instant::now();
        let mut input = Deadline::new(&server, started + Duration::from_millis(200));
        assert_eq!(read_request(&mut input), Err(None));
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "{:?}",
            started.elapsed()
        );
        drop(server);
        trickle.join().unwrap();
    }

    #[test]
    fn hosts_origins_and_requests() {
        assert!(loopback_host("127.0.0.1:8741") && loopback_host("[::1]:1"));
        assert!(!loopback_host("evil.test") && !loopback_origin("http://evil.test"));
        let raw = b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\n\r\n{}";
        let r = read_request(&mut &raw[..]).unwrap();
        assert_eq!((r.method.as_str(), r.body.as_slice()), ("POST", &b"{}"[..]));
    }

    #[test]
    fn a_missing_env_file_gets_a_token_once() {
        let dir = std::env::temp_dir().join(format!("paseka-plugins-env-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("mcp.env");
        let first = bearer(&file).unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(bearer(&file).unwrap(), first);
        let _ = fs::remove_dir_all(&dir);
    }
}
