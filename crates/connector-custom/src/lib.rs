//! `paseka-connector-custom`, the C11 MCP connector that serves the user's own source, a ready MCP
//! server, a CLI program that prints JSON or an HTTPS source read with the owner's key
//! (ADR-0193). It serves `paseka_pull` over stdio: each call asks the source for the entries after
//! the cursor and answers them mapped by the connector's recipe as one `Page`, or an `Error` with
//! `isError`.
//!
//! `paseka-connector-custom --kind mcp|cli --recipe PATH [--granted KEYS] -- PROGRAM [ARG...]`
//! `paseka-connector-custom --kind api --recipe PATH [--granted KEYS]`
//! `paseka-connector-custom --check-recipe PATH --kind mcp|cli|api`
//! `paseka-connector-custom --version`
//!
//! - `--version` alone prints `paseka-connector-custom <build identity>`, as every released binary
//!   does (ADR-0109): the release ships the wrapper among its binaries.
//! - `--recipe` is the connector's `recipe.json` (`recipe::Recipe`); a connector without one is
//!   unexplored.
//! - `--explore`, anywhere before `--`, reads no recipe and serves nothing: it prints one listing
//!   of the source, or the C11 `Error` that stopped it, as one JSON line (`explore::run`).
//! - `--check-recipe` starts nothing: it exits 0 when PATH holds a recipe of the kind, or prints
//!   why not on stderr and exits 1. The plugin host runs it before it writes a recipe.
//! - `--granted` lists the widenings of the owner's `[connectors.<name>]` record, comma-separated,
//!   or `none`; the runner passes it to a registered custom connector.
//! - `mcp`: the first call starts PROGRAM as a child over stdio and lists its tools, and each call
//!   calls the recipe's tool. `cli`: each call runs PROGRAM with its ARGs, the recipe's `after`
//!   flag with the cursor when there is one and its `limit` flag with the request's limit, and
//!   reads the one JSON document it prints. `api`: each call sends one `GET` of the recipe's path,
//!   its `after` and `limit` query parameters added, to the host of `api.json` beside the recipe
//!   as a C11 `BrokerCall` on the run's broker, whose holder adds the key.
//! - `read_only::read_only` decides before every call; a refused call never starts.
//!
//! Errors: a `Request` that is not a C11 `Request` is `bad_request`; an argv that does not parse,
//! a missing recipe (unexplored), a recipe that does not parse, a refused tool, program or HTTPS
//! call (named), a program that does not start, a result without the entries array, an entry
//! that maps to no C11 `Item`, or a call the broker does not send, `internal`; the wrapped server
//! ending or answering anything but its JSON-RPC 2.0 result, a cli program that exits
//! unsuccessfully, or an HTTPS answer of another status than 2xx, 401 and 403 or not JSON,
//! `source_unavailable`; 401 and 403, `auth_failed`; a key the holder cannot read,
//! `key_unreadable`; an `isError` result passes on its `structuredContent` when that is a C11
//! `Error` and is `source_unavailable` with its text otherwise.

mod api;
mod cli;
mod explore;
mod mcp;
mod read_only;
mod recipe;

use std::io::{self, BufRead, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use listenfd::ListenFd;
use paseka_contracts::generated::c11::{Error, ErrorCode, Page, Request};
use serde_json::{Value, json};

use recipe::Recipe;

const PROTOCOL: &str = "2025-11-25";
const TOOL: &str = "paseka_pull";
const NAME: &str = env!("CARGO_PKG_NAME");
/// The build identity, as every paseka binary reports it (ADR-0109).
const VERSION: &str = paseka_contracts::BUILD_VERSION;
/// The variables of this process the wrapped program gets: the ones the run's launcher sets.
const KEPT_ENV: [&str; 4] = ["PATH", "HOME", "TMPDIR", "LANG"];
/// Most bytes of one message of the wrapped server or of a cli program's output.
const MAX_MESSAGE: u64 = 64 * 1024 * 1024;
/// Most UTF-8 bytes of a C11 `Cursor`.
const MAX_CURSOR: usize = 4096;

/// The program `paseka-connector-custom`: its argv, stdin and stdout are this process's.
pub fn run() -> ExitCode {
    let given: Vec<String> = std::env::args().skip(1).collect();
    if given == ["--version"] {
        return match writeln!(io::stdout().lock(), "{NAME} {VERSION}") {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }
    if let Some((flag, rest)) = given.split_first()
        && flag == "--check-recipe"
    {
        return check_recipe(rest);
    }
    let started =
        take_broker().and_then(|broker| Args::parse(given.into_iter()).map(|args| (args, broker)));
    let source = match started {
        Ok((args, broker)) if args.explore => return explore::run(&args, broker),
        Ok((args, broker)) => Source::read(args, broker),
        Err(e) => Err(e),
    };
    let mut server = Server {
        source,
        wrapped: None,
    };
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(e) => {
                eprintln!("{NAME}: stdin: {e}");
                return ExitCode::FAILURE;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = server.answer(&line)
            && let Err(e) = send(&mut out, &reply)
        {
            eprintln!("{NAME}: stdout: {e}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

/// The page of `output`, what an `mcp` source answered as its tool's result or a `cli` one printed,
/// by `recipe`. For the fuzz target `connector_custom`, which starts no source; the wrapper reads
/// its sources through the same functions.
///
/// # Errors
/// As a `paseka_pull` over that source.
#[doc(hidden)]
pub fn page_of(
    kind: &str,
    recipe: &Value,
    request: &Request,
    output: &[u8],
) -> Result<Page, Error> {
    let recipe = Kind::parse(kind)
        .and_then(|kind| Recipe::parse(recipe, kind))
        .map_err(internal)?;
    let content = cli::document("the source", output)?;
    let content = match &recipe.tool {
        Some(tool) => mcp::content(tool, content)?,
        None => content,
    };
    recipe.page("the source", request, &content)
}

/// The kind of the user's source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A ready MCP server over stdio.
    Mcp,
    /// A program run once per page that prints one JSON document.
    Cli,
    /// An HTTPS source read through the run's broker with the owner's key.
    Api,
}

impl Kind {
    /// The kind `name` names.
    fn parse(name: &str) -> Result<Self, String> {
        match name {
            "mcp" => Ok(Self::Mcp),
            "cli" => Ok(Self::Cli),
            "api" => Ok(Self::Api),
            other => Err(format!("--kind {other} is neither mcp, cli nor api")),
        }
    }
}

/// What argv names.
struct Args {
    kind: Kind,
    recipe: PathBuf,
    /// The owner's widenings `--granted` lists; none when argv names no `--granted`.
    granted: Option<Vec<String>>,
    /// PROGRAM of an `mcp` or `cli` source; an `api` source names none.
    program: Option<String>,
    argv: Vec<String>,
    /// Whether argv names `--explore`.
    explore: bool,
}

impl Args {
    fn parse(mut argv: impl Iterator<Item = String>) -> Result<Self, String> {
        let (mut kind, mut recipe, mut granted, mut program) = (None, None, None, None);
        let mut explore = false;
        while let Some(flag) = argv.next() {
            if flag == "--" {
                program = Some(argv.next().ok_or("argv names no PROGRAM after --")?);
                break;
            }
            if flag == "--explore" {
                if explore {
                    return Err("repeated argument --explore".to_owned());
                }
                explore = true;
                continue;
            }
            let value = argv.next().ok_or_else(|| format!("{flag} needs a value"))?;
            let slot = match flag.as_str() {
                "--kind" => &mut kind,
                "--recipe" => &mut recipe,
                "--granted" => &mut granted,
                _ => return Err(format!("unknown argument {flag}")),
            };
            if slot.replace(value).is_some() {
                return Err(format!("repeated argument {flag}"));
            }
        }
        let kind = Kind::parse(kind.as_deref().ok_or("argv lacks --kind")?)?;
        match (kind, &program) {
            (Kind::Api, Some(program)) => {
                return Err(format!(
                    "an api source runs no program, and argv names {program}"
                ));
            }
            (Kind::Mcp | Kind::Cli, None) => return Err("argv has no -- PROGRAM".to_owned()),
            _ => {}
        }
        let granted = granted.map(|list| {
            list.split(',')
                .map(str::trim)
                .filter(|key| !key.is_empty() && *key != "none")
                .map(str::to_owned)
                .collect()
        });
        Ok(Self {
            kind,
            recipe: PathBuf::from(recipe.ok_or("argv lacks --recipe")?),
            granted,
            program,
            argv: argv.collect(),
            explore,
        })
    }

    /// PROGRAM of an `mcp` or `cli` source.
    fn program(&self) -> Result<&str, Error> {
        self.program
            .as_deref()
            .ok_or_else(|| internal("argv has no -- PROGRAM".to_owned()))
    }
}

/// The user's source: argv and the recipe it names.
struct Source {
    args: Args,
    recipe: Recipe,
    /// An `api` source's registered host and the run's broker.
    api: Option<api::Api>,
}

impl Source {
    /// The source `args` name; an `api` source keeps `broker`, another drops it, closing it
    /// before any program starts.
    fn read(args: Args, broker: Option<UnixStream>) -> Result<Self, String> {
        let recipe = Recipe::read(&args.recipe, args.kind)?;
        let api = match args.kind {
            Kind::Api => {
                let broker = broker.ok_or("no fd named broker was passed to an api source")?;
                Some(api::Api::open(&args.recipe, broker)?)
            }
            Kind::Mcp | Kind::Cli => None,
        };
        Ok(Self { args, recipe, api })
    }
}

/// The connector's side of the session with the runner.
struct Server {
    /// The source, or why there is none.
    source: Result<Source, String>,
    /// The wrapped MCP server once a call started it.
    wrapped: Option<mcp::Wrapped>,
}

impl Server {
    /// The answer to one message of the runner; none for a notification or a response.
    fn answer(&mut self, line: &str) -> Option<Value> {
        let message: Value = match serde_json::from_str(line) {
            Ok(message) => message,
            Err(e) => {
                return Some(rpc_error(
                    &Value::Null,
                    -32700,
                    &format!("Parse error: {e}"),
                ));
            }
        };
        let (Some(method), Some(id)) = (message["method"].as_str(), message.get("id")) else {
            return None;
        };
        let params = &message["params"];
        Some(match method {
            "initialize" => reply(
                id,
                &json!({
                    "protocolVersion": PROTOCOL,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": NAME, "version": VERSION},
                }),
            ),
            "ping" => reply(id, &json!({})),
            "tools/list" => reply(
                id,
                &json!({"tools": [{
                    "name": TOOL,
                    "description": "The user's source's entries after the cursor as a C11 Page.",
                    "inputSchema": {"type": "object"},
                    "annotations": {"readOnlyHint": true},
                }]}),
            ),
            "tools/call" if params["name"] == TOOL => reply(id, &self.pull(&params["arguments"])),
            "tools/call" => rpc_error(id, -32602, &format!("Unknown tool: {}", params["name"])),
            _ => rpc_error(id, -32601, "Method not found"),
        })
    }

    /// The `tools/call` result of `paseka_pull` with `arguments`.
    fn pull(&mut self, arguments: &Value) -> Value {
        match self.page(arguments) {
            Ok(page) => json!({
                "content": [{"type": "text", "text": format!("{} items", page.items.len())}],
                "structuredContent": page,
            }),
            Err(error) => json!({
                "content": [{"type": "text", "text": error.message}],
                "structuredContent": error,
                "isError": true,
            }),
        }
    }

    fn page(&mut self, arguments: &Value) -> Result<Page, Error> {
        let request = request(arguments).map_err(|m| error(ErrorCode::BadRequest, m))?;
        let source = self.source.as_mut().map_err(|m| internal(m.clone()))?;
        let (from, content) = match source.args.kind {
            Kind::Api => {
                let api = source
                    .api
                    .as_mut()
                    .ok_or_else(|| internal("an api source without its broker".to_owned()))?;
                api.list(&source.recipe, &request)?
            }
            Kind::Cli => {
                let program = source.args.program()?;
                let content = cli::list(program, &source.args, &source.recipe, &request)?;
                (program.to_owned(), content)
            }
            Kind::Mcp => {
                let wrapped = if let Some(wrapped) = &mut self.wrapped {
                    wrapped
                } else {
                    let started = mcp::Wrapped::start(source.args.program()?, &source.args)?;
                    self.wrapped.insert(started)
                };
                let listed = wrapped.list(&source.recipe, &request);
                if listed.is_err() {
                    // A server that failed once is started afresh by the next call.
                    self.wrapped = None;
                }
                (source.args.program()?.to_owned(), listed?)
            }
        };
        let from = source.recipe.tool.as_ref().unwrap_or(&from);
        source.recipe.page(from, &request, &content)
    }
}

/// `--check-recipe PATH --kind KIND`, `argv` after its flag: success when PATH holds a recipe of
/// KIND, else failure with why on stderr.
fn check_recipe(argv: &[String]) -> ExitCode {
    let checked = match argv {
        [path, flag, kind] if flag == "--kind" => {
            Kind::parse(kind).and_then(|kind| Recipe::read(Path::new(path), kind))
        }
        _ => Err(format!(
            "usage: {NAME} --check-recipe PATH --kind mcp|cli|api"
        )),
    };
    match checked {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// The C11 `Request` in `arguments`, with the bounds its Rust type does not carry.
fn request(arguments: &Value) -> Result<Request, String> {
    let fields = ["contract", "cursor", "limit", "key_file", "data_dir"];
    if let Some(missing) = fields.iter().find(|field| arguments.get(field).is_none()) {
        return Err(format!("the request lacks {missing}"));
    }
    let request: Request = serde_json::from_value(arguments.clone())
        .map_err(|e| format!("the request is not a C11 Request: {e}"))?;
    if request.limit == 0 {
        return Err("the request's limit is 0".to_owned());
    }
    if request
        .cursor
        .as_ref()
        .is_some_and(|c| c.len() > MAX_CURSOR)
    {
        return Err(format!("the request's cursor is over {MAX_CURSOR} bytes"));
    }
    if request.data_dir.is_empty() || request.key_file.as_deref() == Some("") {
        return Err("the request has an empty data_dir or key_file".to_owned());
    }
    Ok(request)
}

/// `program` with `args` under a cleared environment that holds only [`KEPT_ENV`].
fn child(program: &str, args: &[String]) -> Command {
    let mut command = Command::new(program);
    command.args(args).env_clear();
    for name in KEPT_ENV {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
}

/// Takes the run's broker socket, the fd named `broker` systemd passed to this process
/// (`sd_listen_fds(3)`) and marks it close-on-exec, so no wrapped program inherits it; none when
/// none was passed to this process.
fn take_broker() -> Result<Option<UnixStream>, String> {
    let Ok(names) = std::env::var("LISTEN_FDNAMES") else {
        return Ok(None);
    };
    let pid = std::env::var("LISTEN_PID")
        .ok()
        .and_then(|p| p.parse::<u32>().ok());
    let Some(index) = names
        .split(':')
        .position(|name| name == "broker")
        .filter(|_| pid == Some(std::process::id()))
    else {
        return Ok(None);
    };
    // `listenfd` checks the fd is an AF_UNIX stream socket, the connected one systemd passes.
    ListenFd::from_env()
        .take_unix_listener(index)
        .map(|taken| taken.map(|socket| UnixStream::from(OwnedFd::from(socket))))
        .map_err(|e| format!("broker fd {index}: {e}"))
}

fn error(code: ErrorCode, message: String) -> Error {
    Error {
        code,
        message,
        retry_after: None,
    }
}

fn internal(message: String) -> Error {
    error(ErrorCode::Internal, message)
}

fn unavailable(message: String) -> Error {
    error(ErrorCode::SourceUnavailable, message)
}

fn reply(id: &Value, result: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Writes `message` as one line and flushes it.
fn send(out: &mut impl Write, message: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *out, message)?;
    out.write_all(b"\n")?;
    out.flush()
}
