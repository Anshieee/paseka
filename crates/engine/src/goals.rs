//! The core's goal nudges in an owner turn (ADR-0143 section 5), an owner-designed addition, not
//! a port. At the start of a top-level owner turn the engine asks the plugin host's client socket
//! `plugins.socket` for C12 `goals_context`, the whole call within [`DEADLINE`]; an offer becomes
//! the `<goals-today>` block of the turn's ephemeral context ([`block`]), never journaled. The
//! agent may begin one line of its reply with [`MARKER`]; [`Nudge`] removes the marker from every
//! text the owner gets, keeps the first marked line of the turn and drops the others, and the
//! engine reports C12 `goals_nudged` with whether a line was kept.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Duration;

use paseka_contracts::generated::c12::GoalPeriod;
use paseka_contracts::plugin_client::{
    AimOfferItem, AimStepOwner, AimWhy, ClientOp, ClientRequest, GoalOffer, GoalOfferEntry,
    GoalOfferItem, GoalsContext, GoalsNudged, Lang,
};

use crate::plugin_host;
pub use crate::plugin_host::Error;

/// The whole `goals_context` call, connect to last byte: a later answer starts the turn without
/// the block (ADR-0143 section 5, as the garden's pointers of ADR-0077). 400 ms, a bound of its own
/// that does not follow the garden's `DEFAULT_POINTERS_DEADLINE`: on the reference deployment the
/// host answered Vlad's real turns in 157 ms twice, and a late offer is lost for the turn.
pub const DEADLINE: Duration = Duration::from_millis(400);
/// The whole `goals_nudged` report after the turn; the reply is already final then.
pub const REPORT_DEADLINE: Duration = Duration::from_secs(2);
/// The marker the agent begins its goal line with; the owner never sees it.
pub const MARKER: &str = "⟦goal⟧";
/// Most bytes of a host answer.
const MAX_ANSWER: usize = 256 * 1024;

/// The id of the core prompt that frames the block (ADR-0138). The line speaks in the agent's
/// usual voice, the one the owner shaped in its character and memory: no tone of its own
/// (ADR-0143, amendment of the tone).
pub const PROMPT_RULES: &str = "goal_nudges";

/// Client of the plugin host's client socket for the two goal operations.
#[derive(Debug, Clone)]
pub struct Client {
    socket: PathBuf,
    deadline: Duration,
}

impl Client {
    /// A client of the host listening at `socket` whose `goals_context` ends within [`DEADLINE`].
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self::with_deadline(socket, DEADLINE)
    }

    /// A client whose `goals_context` ends within `deadline`.
    pub fn with_deadline(socket: impl Into<PathBuf>, deadline: Duration) -> Self {
        Self {
            socket: socket.into(),
            deadline,
        }
    }

    /// C12 `goals_context`: at most one offer, or why there is none.
    ///
    /// # Errors
    /// [`Error`] when the host is down, late, refuses or answers out of contract.
    pub fn context(&self) -> Result<GoalsContext, Error> {
        let answer = self.call(&request(ClientOp::GoalsContext), self.deadline)?;
        serde_json::from_value(answer).map_err(|e| Error::Malformed(e.to_string()))
    }

    /// C12 `goals_nudged`: whether the reply used the offer `offer_id`.
    ///
    /// # Errors
    /// As [`Client::context`].
    pub fn nudged(&self, offer_id: &str, used: bool) -> Result<GoalsNudged, Error> {
        let mut report = request(ClientOp::GoalsNudged);
        report.offer_id = Some(offer_id.to_owned());
        report.used = Some(used);
        let answer = self.call(&report, REPORT_DEADLINE)?;
        serde_json::from_value(answer).map_err(|e| Error::Malformed(e.to_string()))
    }

    /// The answer to `request`, the whole exchange within `budget`.
    fn call(&self, request: &ClientRequest, budget: Duration) -> Result<serde_json::Value, Error> {
        let line = serde_json::to_vec(request).map_err(|e| Error::Malformed(e.to_string()))?;
        plugin_host::call(&self.socket, line, budget, MAX_ANSWER)
    }
}

/// A request of `op` with no other field; the host answers in its own language.
fn request(op: ClientOp) -> ClientRequest {
    ClientRequest {
        op,
        lang: None,
        plugin: None,
        enabled: None,
        view: None,
        tool: None,
        args: None,
        key: None,
        value: None,
        valid_from: None,
        offer_id: None,
        used: None,
        connector: None,
        kind: None,
        command: None,
        dashboard: None,
        session: None,
        state: None,
        code: None,
        confirm: None,
        from: None,
        to: None,
        aim: None,
        cause: None,
        goal: None,
        edit: None,
        entry: None,
        people: None,
    }
}

/// The `<goals-today>` block of `offer`: the rules `rules`, then one line per item: a plugin's
/// gap with the host's numbers as given, a core goal with the store's words.
pub fn block(offer: &GoalOffer, rules: &str) -> String {
    let lines: Vec<String> = offer
        .items
        .iter()
        .map(|entry| match entry {
            GoalOfferEntry::Plugin(item) => gap_line(item, offer.lang),
            GoalOfferEntry::Aim(item) => aim_line(item),
        })
        .collect();
    format!(
        "<goals-today>\n{}\n\n{}\n</goals-today>",
        rules.trim(),
        lines.join("\n")
    )
}

/// The line of a core goal's reminder, in English whatever the language: the goal's own texts
/// are the user's words, and the reply's language is the model's.
fn aim_line(item: &AimOfferItem) -> String {
    let mut line = format!("- goal {}: {}", item.id, one_line(&item.gist));
    if let Some(step) = &item.next_step {
        let owner = match step.owner {
            AimStepOwner::Owner => "the owner",
            AimStepOwner::Agent => "you, the assistant",
            AimStepOwner::ThirdParty => "someone else",
        };
        let _ = write!(line, " | next step ({owner}): {}", one_line(&step.text));
    }
    if let Some(due) = &item.due {
        let _ = write!(line, " | due {due}");
    }
    let why = match item.why {
        AimWhy::Step => "a reminder of the owner's step".to_owned(),
        AimWhy::Due => "the due day is near".to_owned(),
        AimWhy::Movement => match &item.news {
            Some(news) => format!("news: {}", one_line(news)),
            None => "news in its journal".to_owned(),
        },
        AimWhy::Silence => "no news for a long time".to_owned(),
        AimWhy::StillNeeded => "a draft; ask the owner: is it still needed?".to_owned(),
        AimWhy::Closed => match (&item.news, &item.link) {
            (Some(news), Some(source)) => format!("closed: {} | link: {source}", one_line(news)),
            _ => "closed".to_owned(),
        },
    };
    let _ = write!(line, " | why now: {why}");
    line
}

/// `text` on one line: each run of white space one space.
pub(crate) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The Russian of [`gap_line`], one `key = text` line per key, a locale file.
const RU: &str = include_str!("goals.ru.txt");

/// The Russian text of `key`, else the key itself.
fn russian(key: &'static str) -> &'static str {
    RU.lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(" = "))
        .unwrap_or(key)
}

/// The line of a plugin's gap with the host's numbers as given.
fn gap_line(item: &GoalOfferItem, lang: Lang) -> String {
    let week = item.period == GoalPeriod::Week;
    let unit = if item.unit.is_empty() {
        String::new()
    } else {
        format!(" {}", item.unit)
    };
    let (remaining, value) = (number(item.remaining), number(item.value));
    match (lang, item.min) {
        (Lang::Ru, min) => {
            let week = if week {
                format!(" {}", russian("week"))
            } else {
                String::new()
            };
            // The plugin's own texts last, so a brace in them is never filled.
            russian(if min.is_some() { "of" } else { "open" })
                .replace("{remaining}", &remaining)
                .replace("{value}", &value)
                .replace("{min}", &min.map(number).unwrap_or_default())
                .replace("{week}", &week)
                .replace("{unit}", &unit)
                .replace("{label}", &item.label)
        }
        (Lang::En, Some(min)) => format!(
            "- {}: {remaining}{unit} to go ({value} of {}{})",
            item.label,
            number(min),
            if week { " this week" } else { "" }
        ),
        (Lang::En, None) => format!(
            "- {}: {remaining}{unit} to go{}",
            item.label,
            if week { " this week" } else { "" }
        ),
    }
}

/// `value` as the host rounded it: a whole number without a fraction.
fn number(value: f64) -> String {
    if value.fract().abs() < f64::EPSILON && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

/// The goal line of one turn across its texts. In a turn with an offer, the first line that
/// begins with [`MARKER`] is kept without it and every later one is dropped; in a turn without
/// one, every such line is dropped, since the host allowed no nudge. A marker inside a line is
/// removed, and in a turn with an offer it makes that line the kept one.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Nudge {
    offered: bool,
    kept: bool,
}

impl Nudge {
    /// The goal line of a turn the host gave an offer, or none when `offered` is false.
    pub const fn new(offered: bool) -> Self {
        Self {
            offered,
            kept: false,
        }
    }

    /// Whether a goal line was kept.
    pub const fn used(self) -> bool {
        self.kept
    }

    /// `text` as the owner gets it.
    pub fn strip(&mut self, text: &str) -> String {
        if !text.contains(MARKER) {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        let mut dropped = false;
        for line in text.split_inclusive('\n') {
            let body = line
                .trim_start()
                .trim_start_matches(['-', '*', '•'])
                .trim_start();
            let open = self.offered && !self.kept;
            if body.starts_with(MARKER) {
                if !open {
                    dropped = true;
                    continue;
                }
                self.kept = true;
            } else if line.contains(MARKER) && open {
                self.kept = true;
            }
            out.push_str(&remove_marker(line));
        }
        if dropped {
            let end = out.trim_end().len();
            out.truncate(end);
        }
        out
    }
}

/// `line` without any marker, and without the one space that follows a marker.
fn remove_marker(line: &str) -> String {
    line.replace(&format!("{MARKER} "), "").replace(MARKER, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_goals_context_deadline_is_400_ms() {
        assert_eq!(DEADLINE, Duration::from_millis(400));
    }

    fn offer(lang: Lang) -> GoalOffer {
        GoalOffer {
            id: "o1".into(),
            lang,
            items: vec![
                GoalOfferEntry::Plugin(GoalOfferItem {
                    plugin: "nutrition".into(),
                    label: "белок".into(),
                    value: 105.0,
                    min: Some(120.0),
                    remaining: 15.0,
                    unit: "г".into(),
                    period: GoalPeriod::Day,
                }),
                GoalOfferEntry::Plugin(GoalOfferItem {
                    plugin: "activity".into(),
                    label: "отжимания".into(),
                    value: 0.0,
                    min: Some(50.0),
                    remaining: 50.0,
                    unit: "раз".into(),
                    period: GoalPeriod::Week,
                }),
                GoalOfferEntry::Plugin(GoalOfferItem {
                    plugin: "nutrition".into(),
                    label: "клетчатка".into(),
                    value: 12.5,
                    min: None,
                    remaining: 7.5,
                    unit: "г".into(),
                    period: GoalPeriod::Day,
                }),
            ],
        }
    }

    #[test]
    fn the_block_frames_the_rules_and_one_line_per_item_with_the_given_numbers() {
        assert_eq!(
            block(&offer(Lang::Ru), " Rules.\n"),
            "<goals-today>\nRules.\n\n- белок: ещё 15 г (105 из 120)\n\
             - отжимания: ещё 50 раз (0 из 50 за неделю)\n- клетчатка: ещё 7.5 г\n</goals-today>"
        );
        assert!(
            block(&offer(Lang::En), "R").contains("- белок: 15 г to go (105 of 120)\n"),
            "{}",
            block(&offer(Lang::En), "R")
        );
    }

    #[test]
    fn the_first_marked_line_is_kept_without_its_marker_and_later_ones_are_dropped() {
        let mut nudge = Nudge::new(true);
        assert_eq!(nudge.strip("Paris."), "Paris.");
        assert!(!nudge.used());
        let reply = "Yes, Paris.\n\n⟦goal⟧ Protein: 15 g to go.\n⟦goal⟧ Push-ups: 50.\n";
        assert_eq!(nudge.strip(reply), "Yes, Paris.\n\nProtein: 15 g to go.");
        assert!(nudge.used());
        assert_eq!(nudge.strip("Later.\n⟦goal⟧ Again."), "Later.");
        assert_eq!(nudge.strip("inline ⟦goal⟧ marker"), "inline marker");
    }

    #[test]
    fn a_marker_inside_a_line_makes_that_line_the_goal_line() {
        let mut nudge = Nudge::new(true);
        assert_eq!(nudge.strip("Paris. ⟦goal⟧Go run."), "Paris. Go run.");
        assert!(nudge.used());
    }

    #[test]
    fn without_an_offer_every_marked_line_is_dropped() {
        let mut nudge = Nudge::new(false);
        assert_eq!(nudge.strip("Paris.\n⟦goal⟧ Protein!\n"), "Paris.");
        assert_eq!(nudge.strip("Paris. ⟦goal⟧inline"), "Paris. inline");
        assert!(!nudge.used());
    }

    #[test]
    fn a_host_that_is_absent_fails_fast() {
        let client = Client::new("/nonexistent/plugins.sock");
        assert!(matches!(client.context(), Err(Error::Io(_))));
    }
}
