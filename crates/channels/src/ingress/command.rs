// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! Owner commands `/new`, `/stop`, `/status` (alias `/usage`), `/model`, the engine seam they act
//! through, and the replies the owner sees.

use std::fmt;

use paseka_civil::Zone;
use paseka_contracts::config::Language;

use super::prepare::Turn;
use super::text::command_name;
use super::words::{filled, words};

/// A parsed owner command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `/new` (or `/reset`): start a fresh session.
    New,
    /// `/stop`: interrupt the running turn, keep the session.
    Stop,
    /// `/status` (or `/usage`): show the session state, its model, context and billed tokens.
    Status,
    /// `/model [alias] [--global]`: switch the model route, or show the current one.
    Model {
        /// The route alias; `None` shows the current one.
        alias: Option<String>,
        /// `--global` was given: the alias also becomes the default of new sessions.
        global: bool,
    },
}

impl Command {
    /// Parses `/name[@bot] args`; `None` for other commands.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim_start();
        let (head, args) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let name = command_name(head.strip_prefix('/')?).to_lowercase();
        let args = args.trim();
        match name.as_str() {
            "new" | "reset" => Some(Self::New),
            "stop" => Some(Self::Stop),
            "status" | "usage" => Some(Self::Status),
            "model" => Some(model_args(args)),
            _ => None,
        }
    }
}

/// An owner request of the stash (ADR-0128). `paseka-tg` answers it itself: it never reaches
/// the engine, the inbox or a journal. `Debug` never shows a form's payload.
#[derive(Clone, PartialEq, Eq)]
pub enum StashRequest {
    /// `/secret`: a one-time form link.
    New,
    /// `/secrets`: the names and comments, never a value.
    List,
    /// `/secret_delete NAME`; `None` without a name.
    Delete(Option<String>),
    /// The payload `Telegram.WebApp.sendData` delivered in a `web_app_data` message.
    Form(String),
}

impl fmt::Debug for StashRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::New => f.write_str("New"),
            Self::List => f.write_str("List"),
            Self::Delete(name) => f.debug_tuple("Delete").field(name).finish(),
            Self::Form(payload) => write!(f, "Form(<{} bytes>)", payload.len()),
        }
    }
}

impl StashRequest {
    /// Parses `/secret`, `/secrets` and `/secret_delete NAME` (each also as `/name@bot`); `None`
    /// for other text.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim_start();
        let (head, args) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let name = command_name(head.strip_prefix('/')?).to_lowercase();
        let args = args.trim();
        match name.as_str() {
            "secret" => Some(Self::New),
            "secrets" => Some(Self::List),
            "secret_delete" => Some(Self::Delete((!args.is_empty()).then(|| args.to_owned()))),
            _ => None,
        }
    }
}

/// An owner request of the feedback block (ADR-0127, ADR-0134). `paseka-tg` answers it itself by
/// running `paseka-feedback`: it never reaches the engine as a turn, and no tool of the model can
/// make one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedbackRequest {
    /// `/bug [words]`: mark the last turn and draft a bug report of it.
    Bug(Option<String>),
    /// `/feedback`: build the pending statistics batch and show its summary.
    Digest,
    /// `/feedback send HASH`: approve the batch or report with this hash and export it.
    Send(String),
    /// `/feedback no HASH`: reject it.
    No(String),
    /// `/feedback` with other words: its usage.
    Usage,
    /// `/insights [days]`: the owner's own report.
    Insights(Option<u64>),
    /// The owner's emoji reaction on one of the bot's messages, never typed: a mark of the
    /// turn before it, sorted by `paseka-feedback` into `feedback.negative_reactions` or
    /// `feedback.positive_reactions` (ADR-0127 section 2); no reply.
    Reaction {
        /// The emoji.
        emoji: String,
        /// When the owner reacted, Unix milliseconds.
        at_ms: i64,
    },
}

impl FeedbackRequest {
    /// Parses `/bug`, `/feedback` and `/insights` (each also as `/name@bot`); `None` for other
    /// text.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim_start();
        let (head, args) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let name = command_name(head.strip_prefix('/')?).to_lowercase();
        let args = args.trim();
        let hex = |h: &str| {
            (h.len() >= 8 && h.len() <= 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| h.to_ascii_lowercase())
        };
        match name.as_str() {
            "bug" => Some(Self::Bug((!args.is_empty()).then(|| args.to_owned()))),
            "insights" => Some(Self::Insights(args.parse().ok())),
            "feedback" => {
                let words: Vec<&str> = args.split_whitespace().collect();
                Some(match words.as_slice() {
                    [] => Self::Digest,
                    ["send" | "yes", h] => hex(h).map_or(Self::Usage, Self::Send),
                    ["no" | "reject", h] => hex(h).map_or(Self::Usage, Self::No),
                    _ => Self::Usage,
                })
            }
            _ => None,
        }
    }
}

/// Whether `text` is `/dashboard` (also `/dashboard@bot`; words after it are ignored): the owner's
/// request of a one-time login link of the web dashboard (ADR-0130 section 12). `paseka-tg`
/// answers it itself by running `paseka-api login`: it never reaches the engine as a turn.
pub(crate) fn is_dashboard(text: &str) -> bool {
    let text = text.trim_start();
    let head = text.split(char::is_whitespace).next().unwrap_or(text);
    head.strip_prefix('/')
        .is_some_and(|word| command_name(word).eq_ignore_ascii_case("dashboard"))
}

/// Flags of `/model` the reference parser consumes; only `--global` changes the reply here.
const MODEL_FLAGS: [&str; 4] = ["global", "session", "refresh", "once"];

/// Splits `/model` arguments as the reference does: a Unicode dash before a flag name (the
/// messenger's autocorrection of `--`) counts as `--`, flags are taken out wherever they stand
/// (`--provider` with its value), and the remaining words are the alias.
fn model_args(args: &str) -> Command {
    let mut global = false;
    let mut words = Vec::new();
    let mut parts = args.split_whitespace();
    while let Some(part) = parts.next() {
        let flag = part
            .strip_prefix("--")
            .or_else(|| part.strip_prefix(['\u{2012}', '\u{2013}', '\u{2014}', '\u{2015}']));
        match flag {
            Some("global") => global = true,
            Some("provider") => {
                parts.next();
            }
            Some(f) if MODEL_FLAGS.contains(&f) => {}
            _ => words.push(part),
        }
    }
    let alias = words.join(" ");
    Command::Model {
        alias: (!alias.is_empty()).then_some(alias),
        global,
    }
}

/// A failed engine call; `message` is shown to the owner where the reference shows errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineError {
    /// Short reason.
    pub message: String,
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for EngineError {}

/// What `/stop` found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interrupted {
    /// A turn was running and is stopped.
    Running,
    /// A turn was accepted but had not started.
    Pending,
    /// Nothing was running.
    Nothing,
}

/// Session state for `/status`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EngineStatus {
    /// Session id.
    pub session_id: String,
    /// Session title.
    pub title: Option<String>,
    /// Unix time the session was created, when the engine reports it.
    pub created: Option<i64>,
    /// Unix time of the last activity.
    pub last_activity: i64,
    /// Model route alias.
    pub model: Option<String>,
    /// Prompt tokens of the last call.
    pub context_used: u64,
    /// Context window of the route.
    pub context_total: u64,
    /// Tokens billed over the session, when the engine reports them.
    pub tokens_billed: Option<u64>,
    /// A turn is running.
    pub running: bool,
    /// Turns waiting in the queue.
    pub queued: u64,
}

/// Result of `/new`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NewSession {
    /// A previous session existed and was reset.
    pub reset_existing: bool,
    /// Model route alias of the new session.
    pub model: Option<String>,
    /// Context window of that route.
    pub context_total: Option<u64>,
}

/// Result of `/model <alias>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RouteSwitch {
    /// The alias now in use.
    pub alias: String,
    /// The alias is now also the engine's default route.
    pub global: bool,
    /// Its context window.
    pub context_total: Option<u64>,
}

/// The agent engine as the channel uses it.
pub trait Engine {
    /// Queues one turn; the id of the accepted turn.
    ///
    /// Seam: C6 `submit_turn`.
    ///
    /// # Errors
    /// The engine did not accept the turn.
    fn submit_turn(&mut self, turn: &Turn) -> Result<String, EngineError>;

    /// Interrupts the running turn at once, keeping the session.
    ///
    /// Seam: C6 `interrupt`.
    ///
    /// # Errors
    /// The engine could not be reached.
    fn interrupt(&mut self) -> Result<Interrupted, EngineError>;

    /// Session state.
    ///
    /// Seam: C6 `status`.
    ///
    /// # Errors
    /// The engine could not be reached.
    fn status(&mut self) -> Result<EngineStatus, EngineError>;

    /// Switches the model route of the session to `alias`, and with `global` also makes it the
    /// engine's default route for new sessions and after a restart.
    ///
    /// Seam: C6 `set_route`.
    ///
    /// # Errors
    /// The alias is unknown (the message is shown to the owner) or the engine is unreachable.
    fn set_route(&mut self, alias: &str, global: bool) -> Result<RouteSwitch, EngineError>;

    /// Ends the session and starts a fresh one.
    ///
    /// Seam: C6 new session.
    ///
    /// # Errors
    /// The engine could not be reached.
    fn new_session(&mut self) -> Result<NewSession, EngineError>;
}

/// Runs a command against the engine and returns the reply for the owner in `language`.
///
/// # Errors
/// The engine call failed (for `/model <alias>` the failure is the reply instead).
pub fn run_command(
    engine: &mut dyn Engine,
    command: &Command,
    zone: &Zone,
    language: Language,
) -> Result<String, EngineError> {
    let say = |key| words(language, key).to_owned();
    let fill = |key, name, value: &str| filled(language, key, name, value);
    Ok(match command {
        Command::New => {
            let s = engine.new_session()?;
            let header = if s.reset_existing {
                say("new_reset")
            } else {
                say("new_started")
            };
            let mut info = Vec::new();
            if let Some(model) = &s.model {
                info.push(format!("◆ Model: `{model}`"));
            }
            if let Some(total) = s.context_total {
                info.push(format!("◆ Context: {} tokens", context_display(total)));
            }
            if info.is_empty() {
                header
            } else {
                format!("{header}\n\n{}", info.join("\n"))
            }
        }
        Command::Stop => match engine.interrupt()? {
            Interrupted::Running => say("stopped"),
            Interrupted::Pending => say("stopped_pending"),
            Interrupted::Nothing => say("nothing_to_stop"),
        },
        Command::Status => status_text(&engine.status()?, zone, language),
        Command::Model { alias: None, .. } => {
            let current = engine
                .status()?
                .model
                .unwrap_or_else(|| "unknown".to_owned());
            format!(
                "{}\n\n{}",
                fill("model_current", "model", &current),
                say("model_usage")
            )
        }
        Command::Model {
            alias: Some(alias),
            global,
        } => match engine.set_route(alias, *global) {
            Ok(switch) => {
                let mut lines = vec![fill("model_switched", "model", &switch.alias)];
                if let Some(total) = switch.context_total {
                    lines.push(fill("model_context", "tokens", &thousands(total)));
                }
                // The reference saves to its config file; the engine keeps the default in its
                // journal (ADR-0094), so the line names the effect instead of the file.
                lines.push(if switch.global {
                    say("model_global")
                } else {
                    say("model_session")
                });
                lines.join("\n")
            }
            Err(e) => fill("error", "error", &e.message),
        },
    })
}

fn status_text(s: &EngineStatus, zone: &Zone, language: Language) -> String {
    let say = |key| words(language, key).to_owned();
    let fill = |key, name, value: &str| filled(language, key, name, value);
    let mut lines = vec![
        say("status_head"),
        String::new(),
        fill("status_session", "id", &s.session_id),
    ];
    if let Some(title) = s.title.as_deref().filter(|t| !t.is_empty()) {
        lines.push(fill("status_title", "title", title));
    }
    if let Some(created) = s.created {
        lines.push(fill("status_created", "at", &zone.local(created).ymd_hm()));
    }
    lines.push(fill(
        "status_activity",
        "at",
        &zone.local(s.last_activity).ymd_hm(),
    ));
    if let Some(model) = &s.model {
        lines.push(format!("**Model:** `{model}`"));
    }
    if s.context_total > 0 {
        let pct = ((u128::from(s.context_used) * 100 + u128::from(s.context_total) / 2)
            / u128::from(s.context_total))
        .min(100);
        lines.push(format!(
            "**Context:** {} / {} ({pct}%)",
            thousands(s.context_used),
            thousands(s.context_total)
        ));
    } else if s.context_used > 0 {
        lines.push(format!(
            "**Context:** ~{} tokens",
            thousands(s.context_used)
        ));
    }
    if let Some(billed) = s.tokens_billed {
        lines.push(format!(
            "**Lifetime tokens billed:** {} _(not your current context size)_",
            thousands(billed)
        ));
    }
    lines.push(say(if s.running {
        "status_running"
    } else {
        "status_idle"
    }));
    if s.queued > 0 {
        lines.push(fill("status_queued", "n", &s.queued.to_string()));
    }
    lines.push(String::new());
    lines.push(say("status_platforms"));
    lines.join("\n")
}

/// `1234567` as `1,234,567`.
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `1.0M`, `200K` or the plain number.
fn context_display(n: u64) -> String {
    if n >= 1_000_000 {
        let tenths = (n + 50_000) / 100_000;
        format!("{}.{}M", tenths / 10, tenths % 10)
    } else if n >= 1_000 {
        format!("{}K", n / 1_000)
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod feedback_tests {
    use super::FeedbackRequest as F;

    #[test]
    fn feedback_commands_parse() {
        assert_eq!(F::parse("/bug"), Some(F::Bug(None)));
        assert_eq!(
            F::parse("/bug@some_bot it forgot my list"),
            Some(F::Bug(Some("it forgot my list".to_owned())))
        );
        assert_eq!(F::parse("/feedback"), Some(F::Digest));
        assert_eq!(
            F::parse("/feedback send 0A1B2C3D"),
            Some(F::Send("0a1b2c3d".to_owned()))
        );
        assert_eq!(
            F::parse("/feedback no 0a1b2c3d4e"),
            Some(F::No("0a1b2c3d4e".to_owned()))
        );
        assert_eq!(F::parse("/feedback send xyz"), Some(F::Usage));
        assert_eq!(F::parse("/insights 30"), Some(F::Insights(Some(30))));
        assert_eq!(F::parse("/new"), None);
    }

    #[test]
    fn the_dashboard_command_parses_with_and_without_the_bot_name() {
        use super::is_dashboard;
        assert!(is_dashboard("/dashboard"));
        assert!(is_dashboard("  /Dashboard@some_bot please"));
        assert!(!is_dashboard("/dashboards"));
        assert!(!is_dashboard("dashboard"));
        assert!(!is_dashboard("/status"));
    }
}
