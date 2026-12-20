//! The core tier of the system prompt: the safeguards and the meta-skills, shipped as data with
//! ids, and the guidance texts that follow them. `[engine.core.<id>]` replaces
//! the text of a safeguard or meta-skill with a file or disables it. What this module gives is the
//! seed; the texts in force come from the store of [`super::store`] (ADR-0138).

use std::ffi::OsString;
use std::path::Path;

use paseka_contracts::config::Language;

use crate::config::{self, Config, Fault};
use crate::tools::py_strip;

/// Whether an item is a safeguard or a meta-skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A rule the agent keeps unless the owner says otherwise.
    Safeguard,
    /// How the agent finds what the prompt does not hold.
    MetaSkill,
    /// A guidance text of the stable tier after the safeguards and meta-skills (ADR-0020 section
    /// 1); it has no `engine.core` settings.
    Guidance,
}

/// One safeguard or meta-skill of the core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Its id in `engine.core.<id>`.
    pub id: &'static str,
    /// Safeguard or meta-skill.
    pub kind: Kind,
    /// The text the prompt carries.
    pub text: String,
}

/// The id of the meta-skill whose default text points to [`config::TASK_BOARD_FILE`] or the hive.
const TASK_DELEGATION: &str = "task_delegation";
/// The id of the meta-skill whose default text names `web_search` only when it is offered.
const SEARCH: &str = "search";

/// The shipped items in prompt order; the search and task-delegation texts are set by
/// [`Core::defaults`].
const DEFAULTS: [(&str, Kind, &str); 6] = [
    (
        "no_unasked_messages",
        Kind::Safeguard,
        "Never write to other people without a direct command from the owner: no email, no \
         messenger message, no issue in someone else's public repository, no blog post, nothing \
         of the kind.",
    ),
    (
        "no_unfiled_promises",
        Kind::Safeguard,
        "Never say that you will do something later unless a task for it is actually filed.",
    ),
    (
        "no_irreversible_deletion",
        Kind::Safeguard,
        "Never delete data irreversibly without a direct command from the owner. The exception \
         is a routine the owner has already agreed to, such as the weekly compaction of \
         correspondence.",
    ),
    (SEARCH, Kind::MetaSkill, ""),
    (
        "terminal_and_files",
        Kind::MetaSkill,
        "Terminal and files: run commands with terminal; read files with read_file and change \
         them with patch or write_file. Read a file before you change it, and check what a \
         command really returned before you report it.",
    ),
    (TASK_DELEGATION, Kind::MetaSkill, ""),
];

/// The search meta-skill; `{web}` is [`WEB_TOOLS`] when the web tools are offered, else empty.
const SEARCH_TEXT: &str = "Search and retrieval: what this prompt does not hold, facts about the \
    owner, notes, preferences, skills and tools, you find yourself. Find files and text with \
    search_files and read them with read_file. List the skills with skills_list and load the one a \
    task needs with skill_view before you start. Use {web}the retrieval tools of your MCP servers \
    when you have them. Look things up before you answer from memory or ask the owner.";

/// The words of [`SEARCH_TEXT`] that name the web tools.
const WEB_TOOLS: &str = "web_search and ";

/// The optional tools a seed names only when the engine offers them (ADR-0020 section 2: a text
/// about a tool comes with its tool).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Offered {
    /// `web_search` and `web_extract`, offered with [`config::WEB_HELPER`].
    pub web: bool,
    /// The hive's tools, `hive_create` among them, offered with an MCP server named
    /// [`crate::hive::SERVER`] in [`config::MCP_SERVERS`].
    pub hive: bool,
    /// The plugin host's `skill_manage`, offered with its MCP server
    /// [`crate::tools::plugins::SERVER`] and [`config::SKILLS_DIR`] (ADR-0195 section 2).
    pub skills: bool,
}

impl Offered {
    /// What the settings of `config` offer.
    ///
    /// # Errors
    /// The error of reading [`config::WEB_HELPER`].
    pub fn from_settings(
        config: &Config,
        env: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Self, config::Error> {
        let servers = config.names(config::MCP_SERVERS, env(config::MCP_SERVERS.env));
        let serves = |server: &str| servers.iter().any(|name| name == server);
        Ok(Self {
            web: config
                .text(config::WEB_HELPER, env(config::WEB_HELPER.env))?
                .is_some(),
            hive: serves(crate::hive::SERVER),
            skills: serves(crate::tools::plugins::SERVER)
                && config
                    .path(config::SKILLS_DIR, env(config::SKILLS_DIR.env))
                    .is_ok(),
        })
    }
}

/// The id of the guidance on talking to the owner: whether to answer, how briefly, and when to
/// stay silent.
pub const OWNER_CHANNEL: &str = "owner_channel";
/// The id of the guidance on finishing the job with real results.
pub const TASK_COMPLETION: &str = "task_completion";
/// The id of the guidance on long tasks and the work the machinery moves to the background.
pub const BACKGROUND_WORK: &str = "background_work";
/// The id of the guidance on batching independent tool calls.
pub const PARALLEL_TOOL_CALLS: &str = "parallel_tool_calls";
/// The id of the guidance that comes with the `memory` tool.
pub const MEMORY_GUIDANCE: &str = "memory_guidance";

/// The guidance texts in prompt order; the owner-channel, background-work and memory texts are set
/// by [`Core::defaults`] in the install language. The background-work text reaches the system
/// prompt only when the hive is offered ([`Core::seeds`]); the
/// last one never reaches the system prompt: it frames the `<goals-today>` block of an owner turn
/// with an offer (ADR-0143 section 6).
const GUIDANCE: [(&str, &str); 6] = [
    (OWNER_CHANNEL, ""),
    (TASK_COMPLETION, super::TASK_COMPLETION_GUIDANCE),
    (BACKGROUND_WORK, ""),
    (PARALLEL_TOOL_CALLS, super::PARALLEL_TOOL_CALL_GUIDANCE),
    (MEMORY_GUIDANCE, super::MEMORY_GUIDANCE),
    (crate::goals::PROMPT_RULES, GOAL_NUDGES),
];

/// The ids of the guidance texts that only frame the turn's `<goals-today>` block.
pub const TURN_ONLY: [&str; 1] = [crate::goals::PROMPT_RULES];

/// The seed of `goal_nudges`: the rules and the serious topics of ADR-0143 sections 6 and 7.
const GOAL_NUDGES: &str =
    "Goals today: the block lists what the owner still misses toward his own \
goals today, with the numbers his plugins computed, or one of his goals that is due a reminder. \
You may add one line about it to this reply, or nothing; nothing is always a good answer.
- Answer the message in full first. Never skip or shorten the answer for this line; the line \
comes last, at the end of the reply, in the reply's language. One line, which may name several \
gaps.
- Say it in your usual voice, the one the owner shaped in your character and memory: no \
tone of its own for this line.
- Use only the numbers given, rounded as given. No new number, no advice beyond the obvious \
(eat some cottage cheese, go do the push-ups).
- A goal line reminds of one of the owner's own goals: name it with its next step or due day in a \
few words, from that line only. No step, date or promise the line does not hold. A draft's line \
asks whether it is still needed; a closed goal's line says so with its link.
- No other question, no second message and no tool call for this line.
- When this turn writes to a plugin (a meal, an activity), use that tool's fresh answer for that \
plugin or say nothing about it: the block was read before the write.
- Begin the line with the marker ⟦goal⟧; the owner never sees it. Without the marker, no line.
- No line when the reply, or any of the last few turns, touches a serious topic:
  1. health, the owner's or a close person's: symptoms, illness, injury, pain, a medicine, a \
doctor, tests, hospital, pregnancy, a fast or a diet a doctor ordered;
  2. mental state: stress, anxiety, low mood, burnout, insomnia, crisis, any mention of \
self-harm or suicide;
  3. food and body as distress: guilt or shame about eating, weight or body; restriction, \
bingeing; any sign of an eating disorder;
  4. death and grief: a death, a funeral, an anniversary of a loss, a pet's death;
  5. relationships in trouble: a breakup, divorce, a fight, a family conflict, trouble with \
children;
  6. money trouble: a debt, a large loss, a failed payment, fraud, a blocked card;
  7. legal and official matters: a court, the police, a lawyer, a fine, taxes due, a visa, \
residence, documents, a border;
  8. safety and emergencies: an accident, a threat, a disaster, a travel disruption under way, \
being lost or stranded;
  9. work under pressure: a production incident, a security incident, a leaked secret, a deadline \
at risk the owner is stressed about, a hard conversation at work;
  10. security and consent: the stash (/secret), a consent of the gate, passwords, 2FA codes, a \
payment, a signature or an order awaiting confirmation;
  11. irreversible actions: a deletion, a send to someone else, a purchase or a booking being \
confirmed;
  12. the owner unhappy with the assistant: a complaint, /bug, a thumbs down, /feedback, a \
correction of the assistant's mistake, an angry message;
  13. other people's words: a draft to another person, a relayed message, a guest agent's \
message, any reply not addressed to the owner alone;
  14. no room: the owner said he is busy or in a hurry, asked for brevity, or the reply is only \
an error, a refusal or a file;
  15. the assistant itself: its install, setup, settings, plugins, connectors or keys, a check \
or an error of its own, or any other technical reply about how the assistant works.
- After topics 1 to 3 also call goal_nudges with pause_until today. When the owner says \
\"not today\" or asks for fewer nudges, call goal_nudges with pause_until or set. When he asks for a softer or \
harsher line, that is your voice: keep it in memory, not in a setting.";

/// The seed of `owner_channel` in English: the rules of every turn with the owner. It leaves out
/// what a safeguard already says (`no_unasked_messages`: nothing to other people unasked) and names
/// no optional tool (ADR-0020 section 6): a reaction is set with whatever reaction tool the turn
/// has, and `NO_REPLY` is the channel's marker of intentional silence.
const OWNER_CHANNEL_EN: &str = "# Talking to the owner
These rules hold in every turn.
- First decide whether the owner needs an answer at all. When nothing needs saying, answer \
exactly NO_REPLY.
- Answer briefly and start with the result; give details only when they are asked for or needed \
to act.
- When nothing is needed from the owner (a thanks, an acknowledgement, a done notice), put a \
reaction on the message instead of text, then answer NO_REPLY.
- Stay silent about technical events: restarts, retries, errors you have handled, background \
bookkeeping. Mention one only when it changes what the owner gets or must do.
- Ask for a password, token, key or code only through /secret, never in the chat.";

/// The seed of `owner_channel` in Russian, a locale file.
const OWNER_CHANNEL_RU: &str = include_str!("owner_channel.ru.md");

/// The seed of `background_work` in English: the owner's flow for long work (ADR-0140 section 8).
const BACKGROUND_WORK_EN: &str = "# Long and background work
A clearly big task: create a hive card for it at once with hive_create and say that the result \
will come. Otherwise do the task yourself, fully. Do not count time and do not mention seconds \
or time limits. The machinery may move a long turn to the background on its own; the result of \
its card then comes back to you as an event, and you retell it. Do not say that background work \
is done before its result has arrived.";

/// The seed of `background_work` in Russian, a locale file.
const BACKGROUND_WORK_RU: &str = include_str!("background_work.ru.md");

/// The seed of `memory_guidance` in Russian, a locale file (ADR-0161).
const MEMORY_GUIDANCE_RU: &str = include_str!("memory_guidance.ru.md");

/// The seed of `owner_channel` in `language`.
fn owner_channel(language: Language) -> &'static str {
    match language {
        Language::En => OWNER_CHANNEL_EN,
        Language::Ru => py_strip(OWNER_CHANNEL_RU),
    }
}

/// The seed of `memory_guidance` in `language`.
fn memory_guidance(language: Language) -> &'static str {
    match language {
        Language::En => super::MEMORY_GUIDANCE,
        Language::Ru => py_strip(MEMORY_GUIDANCE_RU),
    }
}

/// The seed of `background_work` in `language`.
fn background_work(language: Language) -> &'static str {
    match language {
        Language::En => BACKGROUND_WORK_EN,
        Language::Ru => py_strip(BACKGROUND_WORK_RU),
    }
}

const TASK_BOARD: &str = "Task delegation: to file a task or hand one out, read {task_board_file} \
                          with read_file. It gives the address of the task board and the commands \
                          to use.";

const HIVE_TASK_BOARD: &str = "Task delegation: the hive is your task board. To file a task or \
                               hand one out, create a card with hive_create; see the cards with \
                               hive_list and hive_show.";

const NO_TASK_BOARD: &str = "Task delegation: no task board is configured, so you cannot file a \
                             task or hand one out. Say so instead.";

/// The enabled safeguards and meta-skills, in shipped order, then the guidance texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Core {
    /// The items the prompt carries.
    pub items: Vec<Item>,
}

impl Core {
    /// Every shipped item with its default text; the task-delegation text points to `task_board`
    /// when set, else to the hive's tools when `offered` has the hive, else says that no task
    /// board is configured. The search text names `web_search` only when `offered` has the web
    /// tools, the memory text ends with the skills guidance only when it has `skill_manage`, and
    /// the owner-channel, background-work and memory texts are in `language`.
    pub fn defaults(task_board: Option<&Path>, offered: Offered, language: Language) -> Self {
        let items = DEFAULTS
            .iter()
            .map(|&(id, kind, text)| Item {
                id,
                kind,
                text: match (id, task_board) {
                    (TASK_DELEGATION, Some(path)) => {
                        TASK_BOARD.replace("{task_board_file}", &path.display().to_string())
                    }
                    (TASK_DELEGATION, None) if offered.hive => HIVE_TASK_BOARD.to_owned(),
                    (TASK_DELEGATION, None) => NO_TASK_BOARD.to_owned(),
                    (SEARCH, _) => {
                        SEARCH_TEXT.replace("{web}", if offered.web { WEB_TOOLS } else { "" })
                    }
                    _ => text.to_owned(),
                },
            })
            .chain(GUIDANCE.iter().map(|&(id, text)| Item {
                id,
                kind: Kind::Guidance,
                text: match id {
                    OWNER_CHANNEL => owner_channel(language).to_owned(),
                    BACKGROUND_WORK => background_work(language).to_owned(),
                    MEMORY_GUIDANCE if offered.skills => {
                        format!("{}\n{}", memory_guidance(language), super::SKILLS_GUIDANCE)
                    }
                    MEMORY_GUIDANCE => memory_guidance(language).to_owned(),
                    _ => text.to_owned(),
                },
            }))
            .collect();
        Self { items }
    }

    /// The ids of every shipped item in prompt order.
    pub fn ids() -> Vec<&'static str> {
        DEFAULTS
            .iter()
            .map(|&(id, _, _)| id)
            .chain(GUIDANCE.iter().map(|&(id, _)| id))
            .collect()
    }

    /// The text of item `id`, when the core holds it.
    pub fn text(&self, id: &str) -> Option<&str> {
        self.items
            .iter()
            .find(|item| item.id == id)
            .map(|item| item.text.as_str())
    }

    /// The defaults under the settings of `config`: [`config::TASK_BOARD_FILE`], the tools it
    /// offers ([`Offered::from_settings`]) and `engine.language`, then for each id
    /// [`config::CORE_ENABLED`] and [`config::CORE_FILE`], whose stripped text replaces it.
    ///
    /// # Errors
    /// Those of [`Core::seeds`].
    pub fn from_settings(
        config: &Config,
        env: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Self, config::Error> {
        let items = Self::seeds(config, env)?
            .into_iter()
            .filter_map(|(item, enabled)| enabled.then_some(item))
            .collect();
        Ok(Self { items })
    }

    /// Every shipped item, in prompt order, with its seed under the settings of `config` and
    /// whether it is enabled; a disabled item keeps its shipped text and its file is not read. A
    /// guidance text is enabled, but for the background-work text without the hive: it is the
    /// flow of the hive's cards, and without the hive no turn detaches (ADR-0140 section 8).
    ///
    /// # Errors
    /// [`config::Error::UnknownItem`] for a key or section of an id that is not shipped,
    /// [`config::Error::Item`] for an empty setting or a blank file, and
    /// [`config::Error::ItemUnreadable`] for a file that is not readable UTF-8 text, and the errors
    /// of [`Offered::from_settings`] and [`Config::language`].
    pub fn seeds(
        config: &Config,
        env: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Vec<(Item, bool)>, config::Error> {
        let ids = DEFAULTS.map(|(id, _, _)| id);
        config.known_items(config::CORE_FILE.section, &ids)?;
        let task_board =
            match config.path(config::TASK_BOARD_FILE, env(config::TASK_BOARD_FILE.env)) {
                Ok(path) => Some(path),
                Err(config::Error::Missing(_)) => None,
                Err(e) => return Err(e),
            };
        let offered = Offered::from_settings(config, env)?;
        let language = config.language()?;
        let mut items = Vec::new();
        for mut item in Self::defaults(task_board.as_deref(), offered, language).items {
            if item.kind == Kind::Guidance {
                let enabled = item.id != BACKGROUND_WORK || offered.hive;
                items.push((item, enabled));
                continue;
            }
            if !config.item_switch(config::CORE_ENABLED, item.id, env, true) {
                items.push((item, false));
                continue;
            }
            if let Some(text) = config.item_file_text(config::CORE_FILE, item.id, env)? {
                let text = py_strip(&text);
                if text.is_empty() {
                    return Err(
                        config::CORE_FILE.error(item.id, Fault::Invalid("names a blank file"))
                    );
                }
                text.clone_into(&mut item.text);
            }
            items.push((item, true));
        }
        Ok(items)
    }

    /// The tier text: the safeguards under `# Safeguards`, then the meta-skills under
    /// `# Meta-skills`, one item per line; a heading without items is left out.
    pub fn render(&self) -> String {
        let section = |kind: Kind, heading: &str| {
            let texts: Vec<&str> = self
                .items
                .iter()
                .filter(|item| item.kind == kind)
                .map(|item| py_strip(&item.text))
                .collect();
            if texts.is_empty() {
                String::new()
            } else {
                format!("{heading}\n{}", texts.join("\n"))
            }
        };
        [
            section(Kind::Safeguard, "# Safeguards"),
            section(Kind::MetaSkill, "# Meta-skills"),
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
    }
}
