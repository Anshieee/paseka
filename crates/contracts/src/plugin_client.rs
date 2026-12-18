//! Wire types of the plugin host's client socket `plugins.socket`: one `ClientRequest` line in,
//! one `ClientResponse` line out per connection. The host's clients are the dashboard, the engine
//! and the console. Not part of C12 and with no contract id (ADR-0177 section 1); the C12 types
//! they name are imported from [`crate::generated::c12`].

use serde::{Deserialize, Deserializer, Serialize, de};

use crate::generated::c12::{
    DataTypeName, Day, Days, GoalPeriod, PluginClass, PluginName, Refusal, SettingType, ToolName,
    ViewKind,
};

/// A client socket operation; a request names one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientOp {
    /// The installed plugins, a `PluginEntry` list.
    Plugins,
    /// Turns `plugin` on or off (`enabled`), one `PluginEntry`.
    Toggle,
    /// The `view` of `plugin`, a C12 `View`.
    View,
    /// Calls `tool` of `plugin` with `args`, the tool's result.
    Call,
    /// The settings of `plugin`, a `SettingEntry` list.
    Settings,
    /// Sets `key` of `plugin` to `value` from `valid_from`, one `SettingEntry`.
    SettingsSet,
    /// "Waiting for you", a C12 `WaitingEntry` list.
    Waiting,
    /// The core's own settings, a `SettingEntry` list.
    CoreSettings,
    /// Sets the core setting `key` to `value`, one `SettingEntry`.
    CoreSettingsSet,
    /// At the start of an owner turn: at most one goal-nudge offer, a `GoalsContext`.
    GoalsContext,
    /// Reports whether the reply `used` the offer `offer_id`, a `GoalsNudged`.
    GoalsNudged,
    /// The connector registry with each live check's state, a `ConnectorEntry` list.
    Connectors,
    /// The consent page of the OAuth `connector`, a `ConnectorAuthorization`.
    ConnectorAuthorize,
    /// Spends the consent's `state` and stores the grant of `code`, a `ConnectorGrant`.
    ConnectorGrant,
    /// What removing `plugin` would remove; with `confirm`, removes it. A `PluginRemoval`.
    PluginRemove,
    /// The days `from` to `to` of every enabled plugin with `[days]`, a `DaysAnswer`.
    Days,
    /// The core's goals (ADR-0189) in `state`, or all, an `AimsList`.
    AimsList,
    /// The revisions of goal `aim`, oldest first, an `AimRevision` list.
    AimHistory,
    /// Creates `goal` in `state` (`open` or `draft`) for `cause`, with its first journal `entry`
    /// when given, the written `AimGoal`.
    AimCreate,
    /// Applies `edit` to goal `aim` for `cause`, the written `AimGoal`.
    AimEdit,
    /// Sets goal `aim` to `state` for `cause`, the written `AimGoal`.
    AimState,
    /// Appends `entry` to the journal of goal `aim`, an `AimAppended`.
    AimAppend,
    /// Trims every journal to the store's limit, the removed `AimEntry` list, oldest first.
    AimsCleanup,
    /// The goals the dashboard's Today lists, an `AimsToday`.
    AimsToday,
}

/// The language of an answer's texts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lang {
    /// Russian.
    Ru,
    /// English.
    En,
}

/// One request line; each op reads the fields its [`ClientOp`] variant names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientRequest {
    /// The operation.
    pub op: ClientOp,
    /// The answer's language; the install language when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<Lang>,
    /// The plugin the op is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<PluginName>,
    /// `toggle`: the new state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// `view`: which view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<ViewKind>,
    /// `call`: the tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<ToolName>,
    /// `call`: the tool's arguments, `$day` and `$today` already replaced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<serde_json::Map<String, serde_json::Value>>,
    /// `settings_set`, `core_settings_set`: the setting's key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// `settings_set`, `core_settings_set`: the new value as text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// `settings_set`: the first day a dated value holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_from: Option<Day>,
    /// `goals_nudged`: the `GoalOffer.id` reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer_id: Option<String>,
    /// `goals_nudged`: whether the final reply held the nudge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<bool>,
    /// `connector_authorize`, `connector_grant`: the connector's registry name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector: Option<String>,
    /// `connectors`, `connector_authorize`: the dashboard's address, the base of a redirect URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dashboard: Option<String>,
    /// `connector_authorize`, `connector_grant`: an opaque id of the asking session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// `connector_grant`: the `state` the consent page sent back. `aims_list`, `aim_create`,
    /// `aim_state`: a goal's state, as `AimState` names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// `connector_grant`: the authorization code; the host never keeps or logs it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// `plugin_remove`: the `PluginRemoval.confirm` token of the state the owner saw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
    /// `days`: the first day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Day>,
    /// `days`: the last day, at most 42 days in all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Day>,
    /// `aim_history`, `aim_edit`, `aim_state`, `aim_append`: the goal's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aim: Option<i64>,
    /// `aim_create`, `aim_edit`, `aim_state`: who caused the write and why; the host stamps the
    /// time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<AimCause>,
    /// `aim_create`: the new goal's fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<AimNew>,
    /// `aim_edit`: the one field to change and its new value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<AimEdit>,
    /// `aim_append`: the journal entry; `aim_create`: the goal's first entry, written in the
    /// same transaction. The host stamps its time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<AimNewEntry>,
}

/// The host's answer: `ok` with `result`, or `refusal`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientResponse {
    /// Whether the operation succeeded.
    pub ok: bool,
    /// The op's answer, typed as its [`ClientOp`] variant names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    /// Why the operation was refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Refusal>,
}

/// An installed plugin as the Functions page shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginEntry {
    /// Its name.
    pub name: PluginName,
    /// Its version.
    pub version: String,
    /// Its class.
    pub class: PluginClass,
    /// Whether it is on.
    pub enabled: bool,
    /// The checkbox text in the asked language.
    pub title: String,
    /// What turning it on makes the bot do, in the asked language.
    pub summary: String,
    /// Whether it has a program.
    pub has_program: bool,
    /// Its views.
    pub tabs: Vec<ViewKind>,
    /// Its settings.
    pub settings_count: u64,
    /// The data types of its `[[reads]]`, in manifest order.
    pub reads: Vec<DataTypeName>,
    /// The data types of its `[[writes]]`, in manifest order.
    pub writes: Vec<DataTypeName>,
    /// Its user types whose names look like a core type's; absent when none does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_hints: Option<Vec<TypeHint>>,
    /// True when the owner turned it off or declined the offer to turn it on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declined: Option<bool>,
    /// The line the package fails to load with; it is then off and the fields but `name` and
    /// `declined` hold nothing of its manifest. The host's own field, not in C12.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

/// A user type whose name looks like a core type's (ADR-0167 section 9); it never refuses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeHint {
    /// The user type.
    pub r#type: DataTypeName,
    /// The core type or reserved core name it looks like.
    pub core: String,
}

/// A setting with its current value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingEntry {
    /// Its key.
    pub key: String,
    /// The type of its value.
    pub r#type: SettingType,
    /// The current value as text; empty when unset.
    pub value: String,
    /// The default as text.
    pub default: String,
    /// Its label in the asked language.
    pub label: String,
    /// Whether it is dated.
    pub dated: bool,
    /// The first day the current value holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_from: Option<Day>,
    /// An `enum` or `set` setting's values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    /// An `enum` setting's value labels in the asked language, one per value of `options`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_labels: Option<Vec<String>>,
    /// Its unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// The answer of `plugin_remove`: what removing the package would remove, or what it removed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginRemoval {
    /// The package.
    pub plugin: PluginName,
    /// The installed package's version.
    pub version: String,
    /// Each user type the package introduces, in manifest order.
    pub types: Vec<RemovedType>,
    /// Whether the package has a store directory.
    pub store: bool,
    /// Its rows in the registry.
    pub registry: RemovedRows,
    /// Whether this answer is of the removal itself.
    pub removed: bool,
    /// The token of this state, to send back as `confirm`; absent once removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
}

/// A user type a removal takes away with its records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemovedType {
    /// The type.
    pub r#type: DataTypeName,
    /// Its records in the data layer, deleted ones too, whoever wrote them.
    pub records: u64,
}

/// A removed package's rows in the registry `host.sqlite`, by table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemovedRows {
    /// Its row of `plugin`.
    pub plugin: u64,
    /// Its stored setting values.
    pub setting: u64,
    /// The owner's texts of its prompts.
    pub prompt_override: u64,
    /// Its last goal state.
    pub goal_state: u64,
    /// The last runs of its jobs.
    pub core_state: u64,
    /// The pending deliveries to it and filings of its types' records.
    pub delivery: u64,
}

/// One goal-nudge offer for one owner turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalOffer {
    /// Unique per offer; `goals_nudged` reports it.
    pub id: String,
    /// The language of the labels.
    pub lang: Lang,
    /// At most three items: a due goal first, then the gaps, the largest share missing first.
    pub items: Vec<GoalOfferEntry>,
}

/// One item of an offer, named by its `kind`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GoalOfferEntry {
    /// A gap of a plugin's goal.
    Plugin(GoalOfferItem),
    /// A due reminder of one of the core's goals (ADR-0189).
    Aim(AimOfferItem),
}

impl GoalOfferEntry {
    /// The plugin's gap, none for a goal.
    pub fn gap(&self) -> Option<&GoalOfferItem> {
        match self {
            Self::Plugin(gap) => Some(gap),
            Self::Aim(_) => None,
        }
    }

    /// The goal's reminder, none for a plugin's gap.
    pub fn aim(&self) -> Option<&AimOfferItem> {
        match self {
            Self::Aim(aim) => Some(aim),
            Self::Plugin(_) => None,
        }
    }
}

impl<'de> Deserialize<'de> for GoalOfferEntry {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let (kind, rest) = untag(d)?;
        let entry = match kind.as_str() {
            "plugin" => serde_json::from_value(rest).map(Self::Plugin),
            "aim" => serde_json::from_value(rest).map(Self::Aim),
            _ => return Err(de::Error::unknown_variant(&kind, &["plugin", "aim"])),
        };
        entry.map_err(de::Error::custom)
    }
}

/// The `kind` of an internally tagged object and the object without it, read through
/// `serde_json::Value`: serde's buffered tagged form costs the engine more code than its budgets
/// leave room for.
fn untag<'de, D: Deserializer<'de>>(d: D) -> Result<(String, serde_json::Value), D::Error> {
    let mut value = serde_json::Value::deserialize(d)?;
    let Some(serde_json::Value::String(kind)) =
        value.as_object_mut().and_then(|o| o.remove("kind"))
    else {
        return Err(de::Error::missing_field("kind"));
    };
    Ok((kind, value))
}

/// One gap of an offer, with the plugin's own numbers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalOfferItem {
    /// The plugin of the goal.
    pub plugin: PluginName,
    /// The goal's label as the plugin gave it.
    pub label: String,
    /// The amount so far.
    pub value: f64,
    /// The minimum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// Left to the minimum.
    pub remaining: f64,
    /// The display unit.
    pub unit: String,
    /// The goal's period.
    pub period: GoalPeriod,
}

/// A due reminder of one of the core's goals, with the store's own words.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AimOfferItem {
    /// The goal's id in the store.
    pub id: i64,
    /// The state of the world to reach.
    pub gist: String,
    /// The next step and who owns it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<AimNextStep>,
    /// The due day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<Day>,
    /// Why it is due now.
    pub why: AimWhy,
    /// The text of the journal's newest entry with `why` `movement`, the closing line with
    /// `why` `closed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub news: Option<String>,
    /// The closing line's source, with `why` `closed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// A goal's next step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AimNextStep {
    /// What to do.
    pub text: String,
    /// Who owns it.
    pub owner: AimStepOwner,
}

/// Who owns a goal's next step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AimStepOwner {
    /// The user.
    Owner,
    /// The agent.
    Agent,
    /// Someone else the goal waits on.
    ThirdParty,
}

/// Why a goal reminds now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AimWhy {
    /// The cadence of a step the user owns.
    Step,
    /// The due day is near or today.
    Due,
    /// A step of the agent or someone else: the journal has a new entry.
    Movement,
    /// A step of the agent or someone else: no news for too long.
    Silence,
    /// A draft: whether it is still needed.
    StillNeeded,
    /// The goals' run closed it, not reported yet.
    Closed,
}

/// Why `goals_context` gave no offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalsNone {
    /// Goal nudges are off.
    Off,
    /// The quiet window.
    Quiet,
    /// Less than two hours before the quiet window.
    LastCall,
    /// The day's nudges are used.
    MaxPerDay,
    /// The last one was used too recently.
    MinGap,
    /// One was skipped less than 30 minutes ago.
    SkipPause,
    /// One given less than 10 minutes ago is not reported yet.
    Pending,
    /// The owner paused them.
    Paused,
    /// No item passes the filters and no goal is due.
    NoGaps,
}

/// The answer of `goals_context`: one `offer`, or `none` saying why there is none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalsContext {
    /// The offer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer: Option<GoalOffer>,
    /// Why there is no offer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub none: Option<GoalsNone>,
}

/// How a reported offer counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalsNudgedOutcome {
    /// The reply used it.
    Used,
    /// The reply skipped it, which starts the 30-minute pause.
    Skipped,
}

/// The answer of `goals_nudged`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalsNudged {
    /// The offer reported.
    pub offer_id: String,
    /// How it now counts.
    pub outcome: GoalsNudgedOutcome,
    /// Each item of the offer with how it counts, in the offer's order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<GoalNudgedItem>,
}

/// How one item of a reported offer counts, named by its `kind`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GoalNudgedItem {
    /// A plugin's gap.
    Plugin(GoalNudgedGap),
    /// A core goal's reminder.
    Aim(GoalNudgedAim),
}

impl<'de> Deserialize<'de> for GoalNudgedItem {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let (kind, rest) = untag(d)?;
        let item = match kind.as_str() {
            "plugin" => serde_json::from_value(rest).map(Self::Plugin),
            "aim" => serde_json::from_value(rest).map(Self::Aim),
            _ => return Err(de::Error::unknown_variant(&kind, &["plugin", "aim"])),
        };
        item.map_err(de::Error::custom)
    }
}

/// How a plugin's gap of a reported offer counts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalNudgedGap {
    /// The plugin of the goal.
    pub plugin: PluginName,
    /// The goal's label.
    pub label: String,
    /// How it counts.
    pub outcome: GoalsNudgedOutcome,
}

/// How a core goal's reminder of a reported offer counts; a used one moves the goal to its next
/// reminder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalNudgedAim {
    /// The goal's id.
    pub id: i64,
    /// Why it was due.
    pub why: AimWhy,
    /// How it counts.
    pub outcome: GoalsNudgedOutcome,
}

/// The answer of `days` (ADR-0187 section 2): one entry per enabled plugin with `[days]`, in
/// name order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DaysAnswer {
    /// The plugins' entries.
    pub plugins: Vec<DaysEntry>,
}

/// One plugin's days: exactly one of `days` and `refusal`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DaysEntry {
    /// The plugin.
    pub plugin: PluginName,
    /// Its title in the asked language.
    pub title: String,
    /// Its C12 `Days` of the asked range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<Days>,
    /// Why its days are missing: its run failed, or its answer is not the asked range's `Days`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Refusal>,
    /// True for an entry the core answers itself, not a plugin, so it has no tab: `garden`,
    /// the important days of the garden's dated facts (ADR-0190), and `goals`, the due days of
    /// the core's goals (ADR-0189). Absent = false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub core: bool,
}

/// The answer of `connector_authorize`: exactly one of `url` and `todo`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorAuthorization {
    /// The consent page, with a fresh single-use `state`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// What the owner does first, such as sending the bot /secret with the OAuth client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo: Option<String>,
}

/// What a connector gives (ADR-0159 section 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorCapability {
    /// Typed tools for the agent's turns.
    Tools,
    /// Raw items for the archive (C11).
    Source,
    /// A target for backups or files.
    Storage,
    /// A model-free service the core uses.
    Service,
}

/// One connector of the registry with the state of its live check; it never carries a secret.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorEntry {
    /// The connector's name, as `paseka doctor` prints it.
    pub name: String,
    /// Its title in the request's language.
    pub title: String,
    /// What it gives.
    pub capabilities: Vec<ConnectorCapability>,
    /// The stash name of the secret its check sends.
    pub secret: String,
    /// What its live check found.
    pub state: ConnectorState,
    /// The check's line.
    pub observed: String,
    /// With `failing` only: what the owner does next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo: Option<String>,
    /// How the owner gets the credential, in the request's language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide: Option<Vec<ConnectorGuideStep>>,
    /// An OAuth connector's services in registry order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub services: Option<Vec<ConnectorService>>,
    /// An OAuth connector's exact redirect URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_uri: Option<String>,
}

/// The answer of `connector_grant`; it never carries the code, a token or a secret.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorGrant {
    /// Whether the exchange passed and the grant is stored.
    pub granted: bool,
    /// Why nothing was stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<ConnectorGrantReason>,
}

/// Why `connector_grant` stored nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorGrantReason {
    /// The state is unknown, spent, expired or another session's.
    State,
    /// No usable OAuth client in the stash.
    Client,
    /// The code exchange failed.
    Exchange,
}

/// One step of a connector's guide.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorGuideStep {
    /// What the owner does.
    pub text: String,
    /// The pages the step opens, in order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<String>>,
}

/// One service of an OAuth connector, one scope of its consent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorService {
    /// Its name in the registry.
    pub name: String,
    /// Its title in the request's language.
    pub title: String,
    /// Whether the stored consent grants its scope.
    pub granted: bool,
}

/// What a connector's live check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorState {
    /// The stash lacks its secret.
    NotConnected,
    /// The check passed.
    Connected,
    /// The check failed or could not run.
    Failing,
}

/// The cause of a write of a goal: exactly one of `actor` and `source`, and a reason.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AimCause {
    /// The user or the agent, when no source caused it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<AimActor>,
    /// The source `<writer>:<what>:<native id>` that caused it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Why, in words, `1` to `1000` characters.
    pub reason: String,
}

/// Who changed a goal when no source did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AimActor {
    /// The user.
    Owner,
    /// The agent.
    Agent,
}

/// The fields of a goal to create.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AimNew {
    /// The state of the world to reach.
    pub gist: String,
    /// The closing condition.
    pub done_when: String,
    /// The next step and who owns it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<AimNextStep>,
    /// The due day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<Day>,
    /// The primary sources, each `<writer>:<what>:<native id>`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
}

/// One edit of one field of a goal, named by the field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AimEdit {
    /// A new gist.
    Gist(String),
    /// A new closing condition.
    DoneWhen(String),
    /// A new next step, or `null` for none.
    NextStep(Option<AimNextStep>),
    /// A new due day, or `null` for none.
    Due(Option<Day>),
    /// New links.
    Links(Vec<String>),
}

/// A journal entry to append.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AimNewEntry {
    /// What happened.
    pub text: String,
    /// Its source `<writer>:<what>:<native id>`; an entry without one is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// A goal's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AimState {
    /// Live, confirmed or set by the user.
    Open,
    /// Live, created automatically and waiting for the user's check.
    Draft,
    /// An indirect fact suggests it is reached.
    LooksDone,
    /// Reached.
    Done,
    /// The user said it is not needed.
    Rejected,
}

/// One goal with its journal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AimGoal {
    /// Its id in the store.
    pub id: i64,
    /// The state of the world to reach.
    pub gist: String,
    /// The closing condition.
    pub done_when: String,
    /// The next step and who owns it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<AimNextStep>,
    /// The due day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<Day>,
    /// The primary sources.
    pub links: Vec<String>,
    /// Its state; `draft` is the draft mark.
    pub state: AimState,
    /// The current revision, `1` for a goal never changed.
    pub revision: i64,
    /// When it was created, Unix seconds.
    pub created_at: i64,
    /// Its journal, oldest first; the last entry is the newest.
    pub journal: Vec<AimEntry>,
}

/// One journal entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AimEntry {
    /// Its id, growing with each append.
    pub id: i64,
    /// Its goal's id.
    pub aim: i64,
    /// When, Unix seconds.
    pub at: i64,
    /// What happened.
    pub text: String,
    /// Its source.
    pub source: String,
}

/// The answer of `aims_list`: the newest goals in id order, at most `200` in 1 MiB.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AimsList {
    /// The goals.
    pub aims: Vec<AimGoal>,
    /// True when older goals were left out to keep the count or the byte bound.
    pub cut: bool,
}

/// The answer of `aims_today`: the live goals whose next step is the user's or that are due today
/// or tomorrow, the due ones first, then by the age of their next step, at most `20`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AimsToday {
    /// The goals.
    pub aims: Vec<AimToday>,
    /// True when goals were left out to keep the count or the byte bound.
    pub cut: bool,
}

/// One goal of Today.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AimToday {
    /// Its id in the store.
    pub id: i64,
    /// The state of the world to reach.
    pub gist: String,
    /// True for a draft: created automatically, waiting for the user's check.
    pub draft: bool,
    /// The next step and who owns it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<AimNextStep>,
    /// The due day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<Day>,
    /// The journal's newest entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<AimFact>,
}

/// A journal entry as Today shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AimFact {
    /// What happened.
    pub text: String,
    /// When, Unix seconds.
    pub at: i64,
    /// Its source `<writer>:<what>:<native id>`.
    pub source: String,
    /// The address the source's item opens at, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// The answer of `aim_append`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AimAppended {
    /// The new entry.
    pub entry: AimEntry,
    /// The oldest entries removed to keep the journal's limit, oldest first.
    pub removed: Vec<AimEntry>,
}

/// What a revision changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AimChange {
    /// The goal was created.
    Created,
    /// Its gist.
    Gist,
    /// Its closing condition.
    DoneWhen,
    /// Its next step.
    NextStep,
    /// Its due day.
    Due,
    /// Its links.
    Links,
    /// Its state.
    State,
}

/// One revision of a goal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AimRevision {
    /// The revision the change made.
    pub revision: i64,
    /// When, Unix seconds.
    pub at: i64,
    /// What changed.
    pub change: AimChange,
    /// The previous value as JSON, `null` for `created`.
    pub previous: serde_json::Value,
    /// Why, in words.
    pub reason: String,
    /// The source that caused it, when a source did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The actor that caused it, when no source did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<AimActor>,
}
