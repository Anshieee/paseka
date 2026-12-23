//! The assistant's mail and calendar tools (ADR-0194): each call is one C11 `AssistantCall` line
//! to the connector runner's socket `<connectors.run_dir>/assistant.sock`, which makes it as
//! caller `assistant` through its broker. The runner holds the owner's Google grant and does the
//! work; mail to people, trash and deletion come back awaiting the owner's confirmation with a
//! one-time token, which only a later turn of the owner's own message may pass back. The engine
//! holds no secret, token or credential and builds no request to Google. An owner-designed
//! addition, not a port.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use paseka_contracts::generated::c4g;
use paseka_contracts::generated::c11::{AssistantCall, AssistantReply};
use serde_json::{Map, Value};

use super::{Context, DuplicateTool, Output, Registry, untrusted};
use crate::journal::Turn;
use crate::policy::Origin;

/// The file name of the assistant's socket in `connectors.run_dir`.
pub const ASSISTANT_SOCKET: &str = "assistant.sock";
/// How long one call may take, the runner's calls to Google included.
const DEADLINE: Duration = Duration::from_secs(90);
/// Most bytes of the runner's answer line.
const MAX_ANSWER: u64 = 1024 * 1024;

/// The mail tools, then the calendar tools, as the model sees them: name, description and the
/// properties of the input; the gated ones also take `confirm`.
const DEFINITIONS: &str = r#"[
{"name": "mail_search", "gmail": true, "description": "Search the owner's Gmail with Gmail's search syntax (for example `from:bank newer_than:30d`, `subject:invoice`, `is:unread`), newest first. Each message comes with its id, sender, recipients, subject, date, labels and snippet; read one whole with mail_read.",
 "properties": {"query": {"type": "string", "description": "Gmail search syntax."}, "limit": {"type": "integer", "description": "Most messages, 1 to 20; default 10."}}, "required": ["query"]},
{"name": "mail_read", "gmail": true, "description": "Read one message of the owner's Gmail by its id from mail_search: its headers, its plain text and the names of its attachments.",
 "properties": {"id": {"type": "string", "description": "The message id from mail_search."}}, "required": ["id"]},
{"name": "mail_draft", "gmail": true, "description": "Create a draft in the owner's Gmail; nothing is sent, the owner finds it among their drafts. Use it when the owner asks for a draft or to prepare a letter.",
 "letter": true, "required": ["to", "subject", "text"]},
{"name": "mail_label", "gmail": true, "description": "Add or remove labels of one message of the owner's Gmail, by label name; a label that does not exist yet is created. Removing INBOX archives the message, removing UNREAD marks it read. To trash a message use mail_trash.",
 "properties": {"id": {"type": "string", "description": "The message id from mail_search."}, "add": {"type": "array", "items": {"type": "string"}, "description": "Label names to add."}, "remove": {"type": "array", "items": {"type": "string"}, "description": "Label names to remove."}}, "required": ["id"]},
{"name": "mail_send", "gmail": true, "gated": true, "description": "Send an email from the owner's Gmail to people. It goes out only with the owner's confirmation: the first call sends nothing and answers awaiting_confirmation with a token; show the owner the recipients, the subject and the whole text and ask. Only after the owner confirms in their next message, call again with the same arguments and confirm set to the token.",
 "letter": true, "required": ["to", "subject", "text"]},
{"name": "mail_trash", "gmail": true, "gated": true, "description": "Move one message of the owner's Gmail to the trash, by its id. Only with the owner's confirmation: the first call answers awaiting_confirmation with a token; tell the owner which message it is and ask, then call again with the token after the owner confirms in their next message.",
 "properties": {"id": {"type": "string", "description": "The message id from mail_search."}}, "required": ["id"]},
{"name": "calendar_events", "gmail": false, "description": "List the events of the owner's primary Google Calendar between two times (RFC 3339 with the owner's offset, or YYYY-MM-DD), by default the next 7 days, optionally matching a text.",
 "properties": {"from": {"type": "string", "description": "Start, default now."}, "to": {"type": "string", "description": "End, default 7 days after from."}, "query": {"type": "string", "description": "Text the events match."}, "limit": {"type": "integer", "description": "Most events, 1 to 100; default 25."}}, "required": []},
{"name": "calendar_add", "gmail": false, "description": "Add an event to the owner's primary Google Calendar that only the owner sees: no guests are invited and nobody is notified. Times are RFC 3339 with the owner's offset, or YYYY-MM-DD for an all-day event (end is the day after the last day).",
 "properties": {"summary": {"type": "string", "description": "The title."}, "start": {"type": "string", "description": "RFC 3339 time or YYYY-MM-DD."}, "end": {"type": "string", "description": "RFC 3339 time or YYYY-MM-DD."}, "location": {"type": "string", "description": "Where, optional."}, "description": {"type": "string", "description": "Notes, optional."}}, "required": ["summary", "start", "end"]},
{"name": "calendar_delete", "gmail": false, "gated": true, "description": "Delete one event of the owner's primary Google Calendar, by its id from calendar_events. Only with the owner's confirmation: the first call answers awaiting_confirmation with a token; tell the owner which event it is and ask, then call again with the token after the owner confirms in their next message.",
 "properties": {"id": {"type": "string", "description": "The event id from calendar_events."}}, "required": ["id"]}
]"#;

/// The input of a letter tool.
const LETTER: &str = r#"{"to": {"type": "array", "items": {"type": "string"}, "description": "The recipients: `name@domain` or `Name <name@domain>` each."}, "cc": {"type": "array", "items": {"type": "string"}, "description": "Copies, optional: `name@domain` or `Name <name@domain>` each."}, "subject": {"type": "string", "description": "The subject, one line."}, "text": {"type": "string", "description": "The whole plain text of the letter."}}"#;

/// The `confirm` input of a gated tool.
const CONFIRM: &str = r#"{"type": "string", "description": "Only after the owner confirmed in their own message: the token of this tool's earlier `awaiting_confirmation` answer for the same arguments. Never set it on your own."}"#;

/// The mail and calendar tools the runner's assistant socket serves, as the settings set them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// `<connectors.run_dir>/assistant.sock`.
    pub socket: PathBuf,
    /// `connectors.enabled` lists `gmail`.
    pub gmail: bool,
    /// `connectors.enabled` lists `calendar`.
    pub calendar: bool,
}

/// The assistant's socket for the calls of one turn.
#[derive(Debug, Clone)]
pub struct Broker {
    socket: PathBuf,
    /// `<session>:<turn number>`, C11 `AssistantCall.turn`.
    turn: String,
    origin: Origin,
}

impl Broker {
    /// The socket `socket` for the calls of `turn` of `origin`.
    pub fn new(socket: PathBuf, turn: Turn, origin: Origin) -> Self {
        Self {
            socket,
            turn: format!("{}:{}", turn.session, turn.number),
            origin,
        }
    }

    /// The runner's answer to `call`.
    fn ask(&self, call: &AssistantCall) -> Result<AssistantReply, String> {
        let broken = |e: io::Error| format!("the connectors runner's socket: {e}");
        let stream = UnixStream::connect(&self.socket).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => format!(
                "the connectors runner (paseka-connectors serve) is not running, so the owner's \
                 mail and calendar cannot be reached now: {e}"
            ),
            _ => broken(e),
        })?;
        stream.set_read_timeout(Some(DEADLINE)).map_err(broken)?;
        stream.set_write_timeout(Some(DEADLINE)).map_err(broken)?;
        let mut line = serde_json::to_vec(call).map_err(|e| e.to_string())?;
        line.push(b'\n');
        (&stream).write_all(&line).map_err(broken)?;
        let mut answer = Vec::new();
        BufReader::new(&stream)
            .take(MAX_ANSWER)
            .read_until(b'\n', &mut answer)
            .map_err(broken)?;
        let answer = answer
            .strip_suffix(b"\n")
            .ok_or("the connectors runner gave no whole answer")?;
        serde_json::from_slice(answer).map_err(|e| format!("the connectors runner's answer: {e}"))
    }
}

/// Registers the mail tools with `settings.gmail` and the calendar tools with
/// `settings.calendar`, all calling through `broker`.
///
/// # Errors
/// A tool registered twice.
pub fn register(
    tools: &mut Registry,
    settings: &Settings,
    broker: &Broker,
) -> Result<(), DuplicateTool> {
    let definitions: Vec<Value> =
        serde_json::from_slice(DEFINITIONS.as_bytes()).unwrap_or_default();
    for definition in definitions {
        let gmail = definition["gmail"] == Value::Bool(true);
        if (gmail && settings.gmail) || (!gmail && settings.calendar) {
            tools.register(Box::new(ConnectorTool {
                definition,
                broker: broker.clone(),
            }))?;
        }
    }
    Ok(())
}

/// One mail or calendar tool over the assistant's socket.
struct ConnectorTool {
    /// Its entry of [`DEFINITIONS`].
    definition: Value,
    broker: Broker,
}

impl ConnectorTool {
    fn name(&self) -> &str {
        self.definition["name"].as_str().unwrap_or_default()
    }

    fn call(&self, input: &Map<String, Value>) -> Result<Output, String> {
        let mut args = input.clone();
        let confirm = match args.remove("confirm") {
            None | Some(Value::Null) => None,
            Some(Value::String(token)) if self.definition["gated"] == Value::Bool(true) => {
                Some(token)
            }
            Some(_) => {
                return Err("confirm must be the token of an awaiting_confirmation answer".into());
            }
        };
        if let Some(token) = &confirm {
            if self.broker.origin != Origin::TopLevelOwner {
                return Err(
                    "confirm is taken only on the owner's own message on the main \
                            channel; nothing was sent"
                        .to_owned(),
                );
            }
            if token.len() != 32
                || !token
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            {
                return Err(
                    "confirm must be the token of this tool's awaiting_confirmation answer".into(),
                );
            }
        }
        let call = AssistantCall {
            tool: self.name().to_owned(),
            args,
            turn: self.broker.turn.clone(),
            confirm,
        };
        let reply = self.broker.ask(&call)?;
        match (reply.result, reply.error) {
            (_, Some(error)) => Err(error),
            (Some(result), None) => {
                let output = Output::ok(Value::Object(result).to_string());
                Ok(if reply.untrusted == Some(true) {
                    untrusted(self.name(), output)
                } else {
                    output
                })
            }
            (None, None) => {
                Err("the connectors runner answered neither a result nor an error".into())
            }
        }
    }
}

impl super::Tool for ConnectorTool {
    fn definition(&self) -> c4g::Tool {
        let mut properties = match &self.definition["properties"] {
            Value::Object(p) => p.clone(),
            _ => serde_json::from_slice(LETTER.as_bytes()).unwrap_or_default(),
        };
        if self.definition["gated"] == Value::Bool(true) {
            properties.insert(
                "confirm".to_owned(),
                serde_json::from_slice(CONFIRM.as_bytes()).unwrap_or_default(),
            );
        }
        let mut schema = Map::new();
        schema.insert("type".into(), "object".into());
        schema.insert("properties".into(), Value::Object(properties));
        schema.insert("required".into(), self.definition["required"].clone());
        c4g::Tool {
            name: self.name().into(),
            description: self.definition["description"]
                .as_str()
                .unwrap_or_default()
                .into(),
            input_schema: schema,
            native: None,
        }
    }

    fn run(&self, input: &Map<String, Value>, _ctx: Context<'_>) -> Output {
        self.call(input).unwrap_or_else(Output::error)
    }
}
