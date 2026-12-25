//! The host's operations (ADR-0129): a tool call through a face, the relay of calls between
//! plugins, the outbox and its deliveries, turning a plugin on and off, the
//! owner's settings, the core's settings (`core_settings`) with its one evening summary
//! (`evening`, ADR-0139), the goal nudges (`goals`, ADR-0143) with their lone
//! evening message (`lone`, ADR-0143 section 8), a plugin's `notify` into the owner inbox
//! under its hourly limit (`notify`, ADR-0177 section 14), the cached list of the plugins' open questions
//! (`waiting`), the connectors' live state (`connectors`, ADR-0159 section 6), the core data
//! types from their writers to their readers (`data`, ADR-0160, ADR-0167), the removal of a
//! package with its types (`remove`, ADR-0167 section 9), the plugins' days of the
//! dashboard's calendar (`days`, ADR-0187), and the client ops of the core's goals (`aim_ops`,
//! ADR-0189 section 3).

pub mod aim_agent;
pub mod aim_feed;
pub mod aim_ops;
pub mod connectors;
pub mod core_settings;
pub mod data;
pub mod days;
pub mod evening;
pub mod goals;
pub mod important;
pub mod jobs;
pub mod lone;
pub mod notify;
pub mod remove;
pub mod waiting;

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use paseka_contracts::generated::c12::{
    Call, CallResult, CallResultType, Context, ContextLang, DatedValue, Event, Face, Op,
    PluginClass, Refusal, RefusalCode, Request, RequestFace, RequestType, Response, SettingType,
    Tool, View, ViewKind,
};
use paseka_contracts::plugin_client::{PluginEntry, SettingEntry, TypeHint};
use serde_json::{Map, Value, json};

use super::Settings;
use super::aims::{self, Aims};
use super::layer::{Layer, is_date};
use super::manifest::{self, Package, text_in};
use super::registry::{Emitted, Registry};
use super::run::{self, DEADLINE, Program, refusal, refused_call};
use super::series::{self, Wanted};
use paseka_civil::{Zone, civil_from_days};

/// The `core_state` key of the last logical day whose end the host handled.
const LAST_CLOSED: &str = "last_closed_day";
/// The prefix of the `core_state` key `declined:<plugin>`, the time the owner turned the plugin
/// off or declined the agent's offer of it (ADR-0129, amendment of 2026-12-06).
const DECLINED: &str = "declined:";
/// The host's own `agent` tool: an enabled plugin's settings, read and set as the owner asks in
/// the chat (ADR-0129 section 6, amendment of 2026-11-30).
pub const SETTINGS_TOOL: &str = "plugin_settings";
/// A failed delivery is dropped after this many seconds.
const DELIVERY_LIFETIME: i64 = 86_400;
/// The longest wait between two attempts of one delivery.
const MAX_BACKOFF: i64 = 3_600;
/// The event a plugin's run emits to wake the agent or, from its evening run, to give its block
/// of the evening summary (ADR-0177 section 14).
pub const NOTIFY: &str = "notify";
/// The most characters of a `text` setting's one line.
pub const TEXT_MAX: usize = 200;
/// The most characters of a `text_long` setting.
pub const TEXT_LONG_MAX: usize = 4_000;

/// The host: its settings, the owner's zone, the registry, the data layer, the core's goals, one
/// lock per plugin, the OAuth consents waiting for their state and the plugins' notify counters.
#[derive(Debug)]
pub struct Host {
    settings: Settings,
    zone: Zone,
    registry: Mutex<Registry>,
    layer: Mutex<Layer>,
    aims: Mutex<Aims>,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    runs: AtomicU64,
    wake: (Mutex<bool>, Condvar),
    waiting: waiting::Cache,
    consents: connectors::Consents,
    notices: notify::Limits,
}

/// The current Unix time in seconds.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// `YYYY-MM-DD` of a day count since 1970-01-01.
pub fn date_of_days(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn internal(message: impl Into<String>) -> Refusal {
    refusal(RefusalCode::Internal, message)
}

/// Whether `value` is a valid value of a setting of `ty` (the empty text unsets it).
pub fn valid_setting(ty: SettingType, options: &[String], value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    let number = |v: &str| v.trim().parse::<f64>().is_ok_and(f64::is_finite);
    match ty {
        SettingType::Int => value.parse::<i64>().is_ok(),
        SettingType::Decimal => number(value),
        SettingType::Bool => value == "true" || value == "false",
        SettingType::Time => parse_hhmm(value).is_some(),
        SettingType::Enum => options.iter().any(|o| o == value),
        SettingType::Set => value
            .split(',')
            .map(str::trim)
            .all(|v| options.iter().any(|o| o == v)),
        SettingType::Range => value.split_once('-').is_some_and(|(lo, hi)| {
            (lo.is_empty() || number(lo))
                && (hi.is_empty() || number(hi))
                && !(lo.is_empty() && hi.is_empty())
        }),
        SettingType::Text => value.chars().count() <= TEXT_MAX && !value.contains(['\n', '\r']),
        SettingType::TextLong => value.chars().count() <= TEXT_LONG_MAX,
    }
}

/// The line refusing a value of the setting `key` of `ty` that [`valid_setting`] refuses.
pub fn setting_line(key: &str, ty: SettingType) -> String {
    match ty {
        SettingType::Text => format!("{key} must be one line of at most {TEXT_MAX} characters"),
        SettingType::TextLong => format!("{key} must be at most {TEXT_LONG_MAX} characters"),
        _ => format!("{key} must be a {} value", ty.as_str()),
    }
}

/// Whether `text` has the shape `shape`: `9` a digit, any other byte itself.
fn shaped(text: &str, shape: &str) -> bool {
    text.len() == shape.len()
        && text.bytes().zip(shape.bytes()).all(|(c, s)| {
            if s == b'9' {
                c.is_ascii_digit()
            } else {
                c == s
            }
        })
}

/// Whether `text` is `YYYY-MM-DD`.
fn is_day(text: &str) -> bool {
    shaped(text, "9999-99-99")
}

/// Minutes after midnight of `HH:MM`.
pub fn parse_hhmm(text: &str) -> Option<u32> {
    let (h, m) = text.split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Whether `version` (`x.y.z`) is in the range `range`: `^x.y` (or `^x.y.z`), `x.y.z`, or `*`.
pub fn in_range(version: &str, range: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> { v.split('.').filter_map(|p| p.parse().ok()).collect() };
    let have = parts(version);
    if range == "*" {
        return true;
    }
    if let Some(caret) = range.strip_prefix('^') {
        let want = parts(caret);
        return match (want.first(), have.first()) {
            (Some(0), Some(0)) => want.get(1) == have.get(1) && have >= want,
            (Some(w), Some(h)) => w == h && have >= want,
            _ => false,
        };
    }
    parts(range) == have
}

impl Host {
    /// Opens the host of `settings`: its state directory (0700), its registry, its data layer,
    /// the core's goals' store and the owner's zone (UTC, said on stderr, when the zone cannot
    /// be read).
    ///
    /// # Errors
    /// The state directory, the registry, the data layer or the goals' store cannot be made.
    pub fn open(settings: Settings) -> Result<Self, String> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&settings.state)
            .map_err(|e| format!("{}: {e}", settings.state.display()))?;
        let registry = Registry::open(&settings.state.join("host.sqlite"))?;
        let layer = Layer::open(&settings.state.join("data.sqlite"), settings.day_start)
            .map_err(|e| e.to_string())?;
        let aims = Aims::open(&settings.state.join("aims.sqlite"), aims::JOURNAL_LIMIT)
            .map_err(|e| e.to_string())?;
        let dirs: Vec<&Path> = paseka_civil::ZONEINFO_DIRS.iter().map(Path::new).collect();
        let zone = match settings.timezone.as_deref() {
            Some(name) => Zone::named(name, &dirs),
            None => Zone::from_file(Path::new("/etc/localtime")),
        }
        .unwrap_or_else(|e| {
            eprintln!("paseka-plugins: time zone: {e}; using UTC");
            Zone::utc()
        });
        Ok(Self {
            settings,
            zone,
            registry: Mutex::new(registry),
            layer: Mutex::new(layer),
            aims: Mutex::new(aims),
            locks: Mutex::new(HashMap::new()),
            runs: AtomicU64::new(0),
            wake: (Mutex::new(false), Condvar::new()),
            waiting: waiting::Cache::default(),
            consents: connectors::Consents::default(),
            notices: notify::Limits::default(),
        })
    }

    /// How many program runs the host has started so far.
    pub fn runs(&self) -> u64 {
        self.runs.load(Ordering::Relaxed)
    }

    /// The host's settings.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The logical day of Unix time `t`: the local date of `t - engine.day_start`.
    pub fn day_of(&self, t: i64) -> String {
        let local = t + self.zone.offset_at(t) - i64::from(self.settings.day_start) * 60;
        date_of_days(local.div_euclid(86_400))
    }

    /// The first Unix time after `t` at which the logical day changes.
    pub fn next_boundary(&self, t: i64) -> i64 {
        let offset = self.zone.offset_at(t);
        let start = i64::from(self.settings.day_start) * 60;
        let local = t + offset - start;
        (local.div_euclid(86_400) + 1) * 86_400 - offset + start
    }

    /// The context of a request at `now` in `lang`.
    pub fn context(&self, now: i64, lang: &str) -> Context {
        let start = self.settings.day_start;
        Context {
            day: self.day_of(now),
            now: u64::try_from(now).unwrap_or(0),
            tz: self.settings.timezone.clone().unwrap_or_default(),
            utc_offset: self.zone.offset_at(now),
            day_start: format!("{:02}:{:02}", start / 60, start % 60),
            lang: if lang == "ru" {
                ContextLang::Ru
            } else {
                ContextLang::En
            },
        }
    }

    /// The installed packages, the line of each refused one said on stderr.
    pub fn packages(&self) -> Vec<Package> {
        let (packages, refused) = manifest::discover(&self.settings.dir);
        for (_, line) in refused {
            eprintln!("paseka-plugins: {line}");
        }
        packages
    }

    /// The installed package `name`.
    ///
    /// # Errors
    /// `unknown_plugin` when no valid package has that name.
    pub fn package(&self, name: &str) -> Result<Package, Refusal> {
        self.load(name, RefusalCode::UnknownPlugin)
    }

    /// The installed package `name`; one that fails to load is refused with `refused` and its
    /// line, and a missing one as `unknown_plugin`.
    fn load(&self, name: &str, refused: RefusalCode) -> Result<Package, Refusal> {
        if !manifest::is_name(name) {
            return Err(refusal(RefusalCode::UnknownPlugin, "not a plugin name"));
        }
        let dir = self.settings.dir.join(name);
        if !dir.join(manifest::MANIFEST).is_file() {
            return Err(refusal(
                RefusalCode::UnknownPlugin,
                format!("no plugin {name} is installed"),
            ));
        }
        Package::load(&dir).map_err(|e| refusal(refused, e))
    }

    /// Whether `name` is on; a registry error counts as off.
    pub fn enabled(&self, name: &str) -> bool {
        lock(&self.registry).enabled(name).unwrap_or(false)
    }

    /// Whether the owner turned `name` off or declined the agent's offer of it since it was last
    /// on; a registry error counts as not declined.
    pub fn declined(&self, name: &str) -> bool {
        lock(&self.registry)
            .state(&format!("{DECLINED}{name}"))
            .is_ok_and(|at| at.is_some())
    }

    /// The store directory of `name`.
    pub fn store_dir(&self, name: &str) -> PathBuf {
        self.settings.state.join(name)
    }

    /// Wakes the daemon's loop: an event waits or a day boundary moved.
    pub fn notify(&self) {
        let (flag, cond) = &self.wake;
        *lock(flag) = true;
        cond.notify_all();
    }

    /// Waits until [`Host::notify`] or `timeout`, whichever is first.
    pub fn wait(&self, timeout: std::time::Duration) {
        let (flag, cond) = &self.wake;
        let guard = lock(flag);
        let (mut guard, _) = cond
            .wait_timeout_while(guard, timeout, |woken| !*woken)
            .unwrap_or_else(PoisonError::into_inner);
        *guard = false;
    }

    /// The entry of `package` in `lang`.
    pub fn entry(&self, package: &Package, lang: &str) -> PluginEntry {
        let m = &package.manifest;
        let tabs = [ViewKind::Web, ViewKind::Card, ViewKind::Settings]
            .into_iter()
            .filter(|kind| {
                package
                    .dir
                    .join("views")
                    .join(format!("{}.json", kind.as_str()))
                    .is_file()
            })
            .collect();
        PluginEntry {
            name: m.name.clone(),
            version: m.version.clone(),
            class: m.class,
            enabled: self.enabled(&m.name),
            title: text_in(&m.title, lang),
            summary: text_in(&m.summary, lang),
            has_program: m.program.is_some(),
            tabs,
            settings_count: u64::try_from(m.setting.as_ref().map_or(0, Vec::len)).unwrap_or(0),
            reads: package.reads().iter().map(|r| r.r#type.clone()).collect(),
            writes: package.writes().iter().map(|w| w.r#type.clone()).collect(),
            type_hints: Some(type_hints(package)).filter(|hints| !hints.is_empty()),
            declined: self.declined(&m.name).then_some(true),
            refused: None,
        }
    }

    /// The entry of the package in the directory `name` that fails to load with `line`: off
    /// whatever the registry says, its title the name, with nothing read from its manifest.
    fn refused_entry(&self, name: String, line: String) -> PluginEntry {
        PluginEntry {
            version: String::new(),
            class: PluginClass::Product,
            enabled: false,
            title: name.clone(),
            summary: String::new(),
            has_program: false,
            tabs: Vec::new(),
            settings_count: 0,
            reads: Vec::new(),
            writes: Vec::new(),
            type_hints: None,
            declined: self.declined(&name).then_some(true),
            refused: Some(line),
            name,
        }
    }

    /// Every installed plugin's entry in `lang` by name, a refused package's included.
    pub fn entries(&self, lang: &str) -> Vec<PluginEntry> {
        let (packages, refused) = manifest::discover(&self.settings.dir);
        let mut entries: Vec<PluginEntry> = packages.iter().map(|p| self.entry(p, lang)).collect();
        entries.extend(
            refused
                .into_iter()
                .map(|(name, line)| self.refused_entry(name, line)),
        );
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        entries
    }

    /// What `each` makes of each `agent` tool of the enabled plugins and its package, in order.
    pub fn agent_tools<T>(&self, mut each: impl FnMut(&Package, &Tool) -> T) -> Vec<T> {
        let mut out = Vec::new();
        for package in self.packages() {
            if !self.enabled(package.name()) {
                continue;
            }
            for tool in package.tools() {
                if tool.faces.contains(&Face::Agent) {
                    out.push(each(&package, tool));
                }
            }
        }
        out
    }

    /// The enabled plugin serving `tool`.
    pub fn owner_of(&self, tool: &str) -> Option<Package> {
        self.packages()
            .into_iter()
            .find(|p| p.tool(tool).is_some() && self.enabled(p.name()))
    }

    /// Calls `tool` of `plugin` through `face` with `args` in `lang`; answers its result.
    ///
    /// # Errors
    /// `unknown_plugin`, `off`, `unknown_tool`, `face`, a run's refusal or the program's own.
    pub fn call(
        &self,
        plugin: &str,
        tool: &str,
        args: Map<String, Value>,
        face: Face,
        lang: &str,
    ) -> Result<Value, Refusal> {
        let package = self.package(plugin)?;
        if !self.enabled(plugin) {
            return Err(refusal(
                RefusalCode::Off,
                format!("the plugin {plugin} is off; its data is kept"),
            ));
        }
        let Some(spec) = package.tool(tool) else {
            return Err(refusal(
                RefusalCode::UnknownTool,
                format!("{plugin} has no tool {tool}"),
            ));
        };
        if !spec.faces.contains(&face) {
            return Err(refusal(
                RefusalCode::Face,
                format!("{tool} is not served to the {}", face.as_str()),
            ));
        }
        let request_face = match face {
            Face::Agent => RequestFace::Agent,
            Face::Client => RequestFace::Client,
        };
        let deadline = Instant::now() + DEADLINE;
        let response = self.invoke(
            &package,
            Op::Call,
            Some(tool),
            args,
            request_face,
            None,
            None,
            lang,
            deadline,
            false,
        )?;
        self.notify();
        if response.ok && package.is_write_tool(tool) {
            // The goal state changes only through writes (ADR-0143 section 2).
            self.refresh_goals(&package);
        }
        answer(response)
    }

    /// Delivers `event` to `listener`'s tool `tool` (a `[[reads]]` row) and answers its result;
    /// the listener's tool is idempotent on the event's id.
    ///
    /// # Errors
    /// The listener is off or missing, or its run refused.
    pub fn deliver(&self, listener: &str, tool: &str, event: Event) -> Result<Value, Refusal> {
        let package = self.package(listener)?;
        if !self.enabled(listener) {
            return Err(refusal(RefusalCode::Off, format!("{listener} is off")));
        }
        let response = self.invoke(
            &package,
            Op::Call,
            Some(tool),
            Map::new(),
            RequestFace::Host,
            Some(event),
            None,
            self.lang(),
            Instant::now() + DEADLINE,
            false,
        )?;
        if response.ok {
            self.refresh_goals(&package);
        }
        answer(response)
    }

    fn lang(&self) -> &str {
        self.settings.lang
    }

    /// One run of `package`'s program: the request, the relay, and the events of a successful
    /// response into the outbox; `evening` marks the run of its evening schedule, whose `notify`
    /// the caller reads from the response.
    #[allow(clippy::too_many_arguments)]
    fn invoke(
        &self,
        package: &Package,
        op: Op,
        tool: Option<&str>,
        args: Map<String, Value>,
        face: RequestFace,
        event: Option<Event>,
        on_behalf_of: Option<&str>,
        lang: &str,
        deadline: Instant,
        evening: bool,
    ) -> Result<Response, Refusal> {
        let name = package.name().to_owned();
        let Some(program_path) = package.program_path(&self.settings.bin_dir) else {
            return Err(refusal(
                RefusalCode::Unavailable,
                format!("{name} has no program"),
            ));
        };
        let store = self.store_dir(&name);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&store)
            .map_err(|e| internal(format!("{}: {e}", store.display())))?;
        let now = now();
        let context = self.context(now, lang);
        let (settings, dated) = self.request_settings(package, &context.day);
        let seq = self.runs.fetch_add(1, Ordering::Relaxed);
        let may_call = on_behalf_of.is_none();
        // A relayed call reads the callee's store only: no network and no secret (ADR-0151).
        let secrets = if may_call {
            self.secrets_of(package)
        } else {
            None
        };
        let subscribed = self.subscribed(package);
        let one = self.plugin_lock(&name);
        let held = lock(&one);
        let broker = if may_call {
            self.broker_of(package, &store)?
        } else {
            None
        };
        let request = Request {
            r#type: RequestType::Request,
            id: format!("{name}-{now}-{seq}"),
            op,
            tool: tool.map(str::to_owned),
            args: (op == Op::Call).then_some(args),
            context,
            package: package.dir.display().to_string(),
            store: store.display().to_string(),
            settings,
            dated: Some(dated),
            face,
            event,
            on_behalf_of: on_behalf_of.map(str::to_owned),
            may_call,
            broker: broker.as_ref().map(|(_, path)| path.clone()),
            secrets,
            subscribed,
        };
        let program = Program {
            launcher: &self.settings.launcher,
            name: &name,
            program: &program_path,
            package: &package.dir,
            store: &store,
        };
        let response = {
            let mut relay = |call: &Call| self.relay(package, face, call, lang, deadline);
            let response = run::run(&program, &request, deadline, &mut relay);
            drop(broker);
            drop(held);
            response?
        };
        if response.ok {
            self.take_events(package, &response, face, tool, evening, now);
            if may_call {
                self.first_replays(package, tool, lang);
            }
        }
        if on_behalf_of.is_none() && waiting::may_change(package, op, tool, request.args.as_ref()) {
            self.waiting_changed();
        }
        Ok(response)
    }

    fn plugin_lock(&self, name: &str) -> Arc<Mutex<()>> {
        Arc::clone(
            lock(&self.locks)
                .entry(name.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    /// The settings of `package` on `day` (key to text) and the history of its dated ones.
    fn request_settings(
        &self,
        package: &Package,
        day: &str,
    ) -> (Map<String, Value>, Vec<DatedValue>) {
        let rows = lock(&self.registry)
            .settings(package.name())
            .unwrap_or_default();
        let mut values = Map::new();
        let mut dated = Vec::new();
        for setting in package.manifest.setting.as_deref().unwrap_or_default() {
            let mine: Vec<&(String, String, String)> =
                rows.iter().filter(|(k, _, _)| *k == setting.key).collect();
            let current = mine
                .iter()
                .rfind(|(_, from, _)| from.as_str() <= day)
                .map_or_else(|| setting.default.clone(), |(_, _, v)| v.clone());
            values.insert(setting.key.clone(), Value::String(current));
            if setting.dated {
                for (key, from, value) in mine {
                    dated.push(DatedValue {
                        key: key.clone(),
                        valid_from: from.clone(),
                        value: value.clone(),
                    });
                }
            }
        }
        (values, dated)
    }

    /// The answer to a `Call` of `caller` from its run of `face` (ADR-0129 section 7).
    fn relay(
        &self,
        caller: &Package,
        face: RequestFace,
        call: &Call,
        lang: &str,
        deadline: Instant,
    ) -> CallResult {
        let tool = call.tool.as_str();
        if tool == data::QUERY {
            return self.data_query(caller, &call.args);
        }
        if tool == data::CORRECT {
            return self.data_correct(caller, face, &call.args);
        }
        let uses = caller.manifest.uses.as_deref().unwrap_or_default();
        let Some(wanted) = uses.iter().find(|u| {
            u.tools
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(|t| t == tool)
        }) else {
            return refused_call(
                tool,
                refusal(
                    RefusalCode::NotAllowed,
                    format!("{tool} is not in the [[uses]] of {}", caller.name()),
                ),
            );
        };
        let Ok(package) = self.package(&wanted.plugin) else {
            return refused_call(
                tool,
                refusal(RefusalCode::NotInstalled, "unavailable: not_installed"),
            );
        };
        if !self.enabled(&wanted.plugin) {
            return refused_call(tool, refusal(RefusalCode::Off, "unavailable: off"));
        }
        if !in_range(&package.manifest.version, &wanted.version) {
            return refused_call(
                tool,
                refusal(
                    RefusalCode::Version,
                    format!(
                        "unavailable: version {} is not {}",
                        package.manifest.version, wanted.version
                    ),
                ),
            );
        }
        match package.tool(tool) {
            None => {
                return refused_call(
                    tool,
                    refusal(
                        RefusalCode::UnknownTool,
                        format!("{} has no tool {tool}", wanted.plugin),
                    ),
                );
            }
            Some(_) if package.is_write_tool(tool) => {
                return refused_call(
                    tool,
                    refusal(
                        RefusalCode::NotAllowed,
                        format!("{tool} is a write tool; writes never cross plugins"),
                    ),
                );
            }
            Some(_) => {}
        }
        let outcome = self.invoke(
            &package,
            Op::Call,
            Some(tool),
            call.args.clone(),
            RequestFace::Plugin,
            None,
            Some(caller.name()),
            lang,
            deadline,
            false,
        );
        match outcome.and_then(answer) {
            Ok(result) => CallResult {
                r#type: CallResultType::Result,
                tool: tool.to_owned(),
                ok: true,
                result: Some(result),
                refusal: None,
            },
            Err(refusal) => refused_call(tool, refusal),
        }
    }

    /// The installed packages that are enabled now: one discovery of the manifests and one
    /// registry read per package, so a caller with many events asks once, not once per event.
    fn enabled_packages(&self) -> Vec<Package> {
        self.packages()
            .into_iter()
            .filter(|p| self.enabled(p.name()))
            .collect()
    }

    /// Writes the `data.<type>` events of a successful response of `package`'s run of `face`
    /// running `tool`, with the valid records that run may file, and its `notify` events, each
    /// to the listener [`notify::INBOX`], to the outbox in one transaction: an answer that files
    /// a hundred days is one commit, not a hundred (each a few fsyncs). A `notify` of the
    /// `evening` run belongs to the evening summary and is not written; one of a relayed call,
    /// or any while no inbox is configured, is dropped with an audit line
    /// (`Host::notify_payload`); an event of another name is dropped.
    fn take_events(
        &self,
        package: &Package,
        response: &Response,
        face: RequestFace,
        tool: Option<&str>,
        evening: bool,
        now: i64,
    ) {
        let mut kept = Vec::new();
        let mut payloads = Vec::new();
        let mut notices = Vec::new();
        for event in response.events.as_deref().unwrap_or_default() {
            if event.name == NOTIFY {
                if !evening && let Some(payload) = self.notify_payload(package.name(), event, face)
                {
                    notices.push((event, payload));
                }
                continue;
            }
            if !data::in_namespace(&event.name) {
                eprintln!(
                    "paseka-plugins: {}: dropped event {}",
                    package.name(),
                    event.name
                );
                continue;
            }
            let Some(payload) = self.data_payload(package, event, face, tool) else {
                continue;
            };
            payloads.push(payload);
            kept.push(event);
        }
        if kept.is_empty() && notices.is_empty() {
            return;
        }
        // The readers of each type once per response, not once per event: an answer that files
        // a hundred days would read every manifest a hundred times (seconds under a slow disk).
        let enabled = if kept.is_empty() {
            Vec::new()
        } else {
            self.enabled_packages()
        };
        let mut listeners: HashMap<&str, Vec<(String, String)>> = HashMap::new();
        for e in &kept {
            listeners.entry(e.name.as_str()).or_insert_with(|| {
                data::data_type(&e.name)
                    .map(|ty| data::routes_among(&enabled, package.name(), ty))
                    .unwrap_or_default()
            });
        }
        let inbox = [(notify::INBOX.to_owned(), NOTIFY.to_owned())];
        let notices = notices.iter().map(|(e, payload)| (*e, payload, &inbox[..]));
        let events: Vec<Emitted<'_>> = kept
            .iter()
            .zip(&payloads)
            .map(|(e, payload)| (*e, payload, &listeners[e.name.as_str()][..]))
            .chain(notices)
            .map(|(e, payload, listeners)| Emitted {
                emitter: package.name(),
                name: &e.name,
                day: e.day.as_deref(),
                payload,
                at: now,
                listeners,
            })
            .collect();
        let written = lock(&self.registry).emit_all(&events);
        match written {
            Ok(_) => self.notify(),
            Err(e) => eprintln!("paseka-plugins: {e}"),
        }
    }

    /// Runs the deliveries due at `now`; answers how many succeeded.
    pub fn deliver_due(&self, now: i64) -> usize {
        let due = match lock(&self.registry).due(now) {
            Ok(due) => due,
            Err(e) => {
                eprintln!("paseka-plugins: {e}");
                return 0;
            }
        };
        let mut done = 0;
        for d in due {
            let payload = serde_json::from_slice::<Map<String, Value>>(d.payload.as_bytes())
                .unwrap_or_default();
            let event = Event {
                id: d.outbox_id.to_string(),
                name: d.name.clone(),
                emitter: d.emitter.clone(),
                day: d.day.clone(),
                at: u64::try_from(d.at).unwrap_or(0),
                payload,
            };
            let outcome = if d.listener == data::LAYER {
                self.file(&d, now)
            } else if d.listener == notify::INBOX {
                self.publish_notify(&d, now)
            } else if self.enabled(&d.listener) {
                self.deliver(&d.listener, &d.tool, event).map(|_| ())
            } else {
                Ok(())
            };
            let registry = lock(&self.registry);
            let next = match &outcome {
                Err(_) if now - d.at < DELIVERY_LIFETIME => {
                    let shift = u32::try_from(d.attempts.clamp(0, 6)).unwrap_or(6);
                    Some(now + (60_i64 << shift).min(MAX_BACKOFF))
                }
                _ => None,
            };
            if let Err(refused) = &outcome {
                let what = if next.is_none() {
                    format!(
                        "dropped event {} {} after a day: {}",
                        d.outbox_id, d.name, refused.message
                    )
                } else {
                    format!(
                        "delivery of event {} {} failed: {}",
                        d.outbox_id, d.name, refused.message
                    )
                };
                // A notify's lines are its plugin's: the inbox is no plugin.
                let owner = if d.listener == notify::INBOX {
                    &d.emitter
                } else {
                    &d.listener
                };
                let _ = registry.audit(now, owner, &what);
            } else {
                done += 1;
            }
            if let Err(e) = registry.delivered(d.outbox_id, &d.listener, next) {
                eprintln!("paseka-plugins: {e}");
            }
        }
        done
    }

    /// The next time a delivery is due.
    pub fn next_due(&self) -> Option<i64> {
        lock(&self.registry).next_due().ok().flatten()
    }

    /// Handles the end of the logical day before `now` once: records that day and refreshes the
    /// stored goal states.
    ///
    /// # Errors
    /// A registry error.
    pub fn close_days(&self, now: i64) -> Result<(), String> {
        let ended = self.day_of(self.next_boundary(now) - 86_400 - 1);
        let last = lock(&self.registry).state(LAST_CLOSED)?;
        if last.is_some_and(|last| last.as_str() >= ended.as_str()) {
            return Ok(());
        }
        lock(&self.registry).set_state(LAST_CLOSED, &ended)?;
        // A new logical day: the stored goal states are of the day that ended (ADR-0143).
        self.refresh_all_goals();
        Ok(())
    }

    fn audit(&self, plugin: &str, what: &str) {
        if let Err(e) = lock(&self.registry).audit(now(), plugin, what) {
            eprintln!("paseka-plugins: {e}");
        }
    }

    /// The audit lines of `plugin`.
    pub fn audit_lines(&self, plugin: &str) -> Vec<(i64, String)> {
        lock(&self.registry).audit_lines(plugin).unwrap_or_default()
    }

    /// Refuses `package` when its `[[uses]]` close a cycle among the installed packages.
    fn check_cycles(&self, package: &Package) -> Result<(), Refusal> {
        let packages = self.packages();
        let uses_of = |name: &str| -> Vec<String> {
            let found = if name == package.name() {
                Some(package)
            } else {
                packages.iter().find(|p| p.name() == name)
            };
            found
                .and_then(|p| p.manifest.uses.as_ref())
                .map(|u| u.iter().map(|u| u.plugin.clone()).collect())
                .unwrap_or_default()
        };
        let mut stack = uses_of(package.name());
        let mut seen: Vec<String> = Vec::new();
        while let Some(next) = stack.pop() {
            if next == package.name() {
                return Err(refusal(
                    RefusalCode::Invalid,
                    format!("the [[uses]] of {} close a cycle", package.name()),
                ));
            }
            if seen.contains(&next) {
                continue;
            }
            stack.extend(uses_of(&next));
            seen.push(next);
        }
        Ok(())
    }

    /// Turns `name` on (ADR-0129 section 9) and answers its entry in `lang`.
    ///
    /// # Errors
    /// `unknown_plugin` for a missing package, `invalid` with its line for one that fails to load;
    /// also when its uses close a cycle or its migration or seed failed. The plugin then stays as
    /// it was.
    pub fn enable(&self, name: &str, lang: &str) -> Result<PluginEntry, Refusal> {
        let package = self.load(name, RefusalCode::Invalid)?;
        self.check_cycles(&package)?;
        manifest::check_introduced(&package, &self.packages())
            .map_err(|e| refusal(RefusalCode::Invalid, e))?;
        let sha = package.sha256().map_err(internal)?;
        let before = lock(&self.registry).plugin(name).map_err(internal)?;
        let was_on = before.as_ref().is_some_and(|row| row.enabled);
        let version = &package.manifest.version;
        if before.is_none() {
            lock(&self.registry)
                .set_plugin(name, version, &sha, false)
                .map_err(internal)?;
        }
        if package.manifest.program.is_some() {
            let deadline = Instant::now() + DEADLINE;
            self.invoke(
                &package,
                Op::Migrate,
                None,
                Map::new(),
                RequestFace::Host,
                None,
                None,
                lang,
                deadline,
                false,
            )
            .and_then(answer)
            .map_err(|r| {
                self.audit(name, &format!("migration failed: {}", r.message));
                refusal(r.code, format!("migration failed: {}", r.message))
            })?;
            let seeded = before.as_ref().is_some_and(|row| row.seeded);
            if !seeded && package.dir.join("seed").is_dir() {
                let deadline = Instant::now() + DEADLINE;
                self.invoke(
                    &package,
                    Op::Seed,
                    None,
                    Map::new(),
                    RequestFace::Host,
                    None,
                    None,
                    lang,
                    deadline,
                    false,
                )
                .and_then(answer)
                .map_err(|r| refusal(r.code, format!("seed failed: {}", r.message)))?;
                lock(&self.registry).set_seeded(name).map_err(internal)?;
                self.audit(name, "seeded");
            }
        }
        self.install_skills(&package).map_err(internal)?;
        lock(&self.registry)
            .set_plugin(name, version, &sha, true)
            .map_err(internal)?;
        if before.as_ref().is_some_and(|row| row.sha256 != sha) {
            self.audit(name, &format!("package changed to {version} {sha}"));
        }
        if !was_on {
            self.audit(name, &format!("enabled {version} {sha}"));
            self.replay_for(&package, lang);
        }
        self.refresh_goals(&package);
        if let Err(e) = lock(&self.registry).drop_state(&format!("{DECLINED}{name}")) {
            eprintln!("paseka-plugins: {e}");
        }
        Ok(self.entry(&package, lang))
    }

    /// Turns `name` off and answers its entry in `lang`; its store is kept. The plugin counts as
    /// declined until it is turned on again, also when it was already off: the owner said no to
    /// the agent's offer of it, so the agent does not offer it again (ADR-0129, amendment of
    /// 2026-12-06).
    ///
    /// # Errors
    /// The package is missing, or the registry failed.
    pub fn disable(&self, name: &str, lang: &str) -> Result<PluginEntry, Refusal> {
        let package = self.package(name)?;
        let before = lock(&self.registry).plugin(name).map_err(internal)?;
        if let Some(row) = before.filter(|row| row.enabled) {
            lock(&self.registry)
                .set_plugin(name, &row.version, &row.sha256, false)
                .map_err(internal)?;
            lock(&self.registry)
                .drop_deliveries(name)
                .map_err(internal)?;
            self.remove_skills(name).map_err(internal)?;
            self.waiting_changed();
            self.refresh_goals(&package);
            self.audit(name, &format!("disabled {}", row.version));
        }
        if !self.declined(name) {
            lock(&self.registry)
                .set_state(&format!("{DECLINED}{name}"), &now().to_string())
                .map_err(internal)?;
            self.audit(name, "declined: the agent does not offer it");
        }
        Ok(self.entry(&package, lang))
    }

    /// `name` on or off.
    ///
    /// # Errors
    /// As [`Host::enable`] and [`Host::disable`].
    pub fn toggle(&self, name: &str, on: bool, lang: &str) -> Result<PluginEntry, Refusal> {
        let entry = if on {
            self.enable(name, lang)
        } else {
            self.disable(name, lang)
        };
        // The plugin's schedules start or stop with it: the daemon's loop brings the series in line.
        self.notify();
        entry
    }

    /// The schedules of the enabled plugins that should be hive series now: each `[[schedule]]`
    /// with a `cron`, each with an `at_setting` whose value today is a time (ADR-0129
    /// section 9), and each with a `day_setting` too whose value is a day of the month from 1 to
    /// 28, on that day and its `days` - 1 days after (ADR-0150). A schedule with only `every`
    /// makes none yet.
    pub fn wanted_series(&self) -> Vec<Wanted> {
        let lang = self.settings.lang;
        let mut out = Vec::new();
        for package in self.packages() {
            let name = package.name();
            if !self.enabled(name) {
                continue;
            }
            let values = self.settings_of(name, lang).unwrap_or_default();
            let title = text_in(&package.manifest.title, lang);
            for schedule in package.manifest.schedule.as_deref().unwrap_or_default() {
                let value = |key: &str| {
                    values
                        .iter()
                        .find(|s| s.key == key)
                        .map(|s| s.value.trim().to_owned())
                };
                let at = schedule
                    .at_setting
                    .as_deref()
                    .map(|key| value(key).as_deref().and_then(parse_hhmm));
                let cron = match (&schedule.day_setting, at, &schedule.cron) {
                    (Some(key), Some(Some(minutes)), _) => value(key)
                        .and_then(|v| v.parse::<u32>().ok())
                        .and_then(|day| {
                            let days = schedule.days.map_or(1, |d| d.clamp(1, 7));
                            series::monthly(minutes, day, u32::try_from(days).unwrap_or(1))
                        }),
                    (None, Some(minutes), _) => minutes.map(series::daily),
                    (None, None, Some(cron)) => Some(cron.clone()),
                    (Some(_), _, _) | (None, None, None) => None,
                };
                let Some(cron) = cron else {
                    continue;
                };
                let text = schedule
                    .text
                    .as_ref()
                    .map_or_else(|| schedule.id.clone(), |t| text_in(t, lang));
                out.push(Wanted {
                    plugin: name.to_owned(),
                    schedule: schedule.id.clone(),
                    cron,
                    title: format!("{title}: {text}"),
                    text,
                    tool: schedule.tool.clone(),
                });
            }
        }
        out
    }

    /// Brings the hive series in line with [`Host::wanted_series`]: stops each series whose
    /// schedule is off or changed, then makes each one missing; answers how many changed. Without
    /// `hive_mcp` it does nothing.
    ///
    /// # Errors
    /// The hive's CLI or the registry failed; what was done before stays recorded, and the next
    /// call goes on from there.
    pub fn sync_series(&self) -> Result<usize, String> {
        let Some(cli) = self.settings.hive.as_ref() else {
            return Ok(0);
        };
        let wanted = self.wanted_series();
        let mut changed = 0;
        let rows = lock(&self.registry).series()?;
        for row in rows {
            let keep = wanted.iter().any(|w| {
                w.plugin == row.plugin && w.schedule == row.schedule && w.cron == row.cron
            });
            if keep {
                continue;
            }
            series::stop(cli, &row.card)?;
            lock(&self.registry).drop_series(&row.plugin, &row.schedule)?;
            self.audit(
                &row.plugin,
                &format!("schedule {} stopped: series {}", row.schedule, row.card),
            );
            changed += 1;
        }
        let rows = lock(&self.registry).series()?;
        for w in wanted {
            if rows
                .iter()
                .any(|r| r.plugin == w.plugin && r.schedule == w.schedule)
            {
                continue;
            }
            let card = series::create(cli, &w, self.settings.timezone.as_deref(), now())?;
            lock(&self.registry).set_series(&w.plugin, &w.schedule, &w.cron, &card)?;
            self.audit(
                &w.plugin,
                &format!("schedule {} at {:?}: series {card}", w.schedule, w.cron),
            );
            changed += 1;
        }
        Ok(changed)
    }

    fn skills_target(&self, name: &str) -> Option<PathBuf> {
        self.settings
            .skills_dir
            .as_ref()
            .map(|dir| dir.join(format!("plugin-{name}")))
    }

    fn install_skills(&self, package: &Package) -> Result<(), String> {
        let source = package.dir.join("skills");
        let Some(target) = self.skills_target(package.name()) else {
            return Ok(());
        };
        if !source.is_dir() {
            return Ok(());
        }
        if target.exists() {
            fs::remove_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
        }
        copy_tree(&source, &target)
    }

    fn remove_skills(&self, name: &str) -> Result<(), String> {
        match self.skills_target(name) {
            Some(target) if target.exists() => {
                fs::remove_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))
            }
            _ => Ok(()),
        }
    }

    /// The view `kind` of `plugin`.
    ///
    /// # Errors
    /// `unknown_plugin`, `off`, `not_found` when the package has no such view.
    pub fn view(&self, plugin: &str, kind: ViewKind) -> Result<View, Refusal> {
        let package = self.package(plugin)?;
        if !self.enabled(plugin) {
            return Err(refusal(
                RefusalCode::Off,
                format!("the plugin {plugin} is off; its data is kept"),
            ));
        }
        package.view(kind).map_err(internal)?.ok_or_else(|| {
            refusal(
                RefusalCode::NotFound,
                format!("{plugin} has no {} view", kind.as_str()),
            )
        })
    }

    /// The settings of `plugin` in `lang` with their values in force today.
    ///
    /// # Errors
    /// `unknown_plugin`.
    pub fn settings_of(&self, plugin: &str, lang: &str) -> Result<Vec<SettingEntry>, Refusal> {
        let package = self.package(plugin)?;
        let today = self.day_of(now());
        let rows = lock(&self.registry).settings(plugin).map_err(internal)?;
        let mut out = Vec::new();
        for setting in package.manifest.setting.as_deref().unwrap_or_default() {
            let current = rows
                .iter()
                .rfind(|(k, from, _)| *k == setting.key && from.as_str() <= today.as_str());
            out.push(SettingEntry {
                key: setting.key.clone(),
                r#type: setting.r#type,
                value: current.map_or_else(|| setting.default.clone(), |(_, _, v)| v.clone()),
                default: setting.default.clone(),
                label: text_in(&setting.label, lang),
                dated: setting.dated,
                valid_from: current
                    .filter(|_| setting.dated)
                    .map(|(_, from, _)| from.clone()),
                options: setting.options.clone(),
                option_labels: setting.option_labels.as_ref().map(|labels| {
                    match (&labels.ru, lang) {
                        (Some(ru), "ru") => ru.clone(),
                        _ => labels.en.clone(),
                    }
                }),
                unit: setting.unit.clone(),
            });
        }
        Ok(out)
    }

    /// Sets `plugin`'s `key` to `value` (from `valid_from` on, today by default, when dated) and
    /// answers the setting.
    ///
    /// # Errors
    /// `unknown_plugin`, `not_found` for an unknown key, `invalid` for a value of another type.
    pub fn set_setting(
        &self,
        plugin: &str,
        key: &str,
        value: &str,
        valid_from: Option<&str>,
        lang: &str,
    ) -> Result<SettingEntry, Refusal> {
        let package = self.package(plugin)?;
        let Some(setting) = package
            .manifest
            .setting
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|s| s.key == key)
        else {
            return Err(refusal(
                RefusalCode::NotFound,
                format!("{plugin} has no setting {key}"),
            ));
        };
        let options = setting.options.clone().unwrap_or_default();
        if !valid_setting(setting.r#type, &options, value) {
            return Err(refusal(
                RefusalCode::Invalid,
                setting_line(key, setting.r#type),
            ));
        }
        let today = self.day_of(now());
        let from = valid_from.unwrap_or(&today);
        if !is_date(from) {
            return Err(refusal(
                RefusalCode::Invalid,
                "valid_from must be YYYY-MM-DD",
            ));
        }
        // An undated setting holds one value, in force now: a date ahead cannot defer it.
        let from = if setting.dated { from } else { today.as_str() };
        lock(&self.registry)
            .set_setting(plugin, key, from, value, setting.dated)
            .map_err(internal)?;
        self.audit(plugin, &format!("setting {key} = {value:?} from {from}"));
        // A plugin's questions may hang on its settings (a salary day, a goal).
        self.waiting_changed();
        // A schedule's time may have changed: the daemon's loop brings the series in line.
        self.notify();
        // A target may have changed: so may the goal state (ADR-0143 section 2).
        self.refresh_goals(&package);
        self.settings_of(plugin, lang)?
            .into_iter()
            .find(|s| s.key == key)
            .ok_or_else(|| internal("the setting vanished"))
    }

    /// The tool [`SETTINGS_TOOL`]: the settings of the enabled plugin `args.plugin` with their
    /// values in force today, after the values of `args.set` (key to text, number or bool) are
    /// stored, the dated ones from `args.valid_from` (today by default). Every value is checked
    /// before any is stored.
    ///
    /// # Errors
    /// `invalid` arguments, `unknown_plugin`, `off`, `not_found` for an unknown key, `invalid` for
    /// a value of another type.
    pub fn agent_settings(&self, args: &Map<String, Value>, lang: &str) -> Result<Value, Refusal> {
        let bad = |m: &str| refusal(RefusalCode::Invalid, m);
        let plugin = args
            .get("plugin")
            .and_then(Value::as_str)
            .ok_or_else(|| bad("plugin names an enabled plugin"))?;
        let package = self.package(plugin)?;
        if !self.enabled(plugin) {
            return Err(refusal(
                RefusalCode::Off,
                format!("the plugin {plugin} is off; its data is kept"),
            ));
        }
        let valid_from = match args.get("valid_from") {
            None | Some(Value::Null) => None,
            Some(Value::String(day)) => Some(day.as_str()),
            Some(_) => return Err(bad("valid_from is YYYY-MM-DD")),
        };
        let mut values = Vec::new();
        match args.get("set") {
            None | Some(Value::Null) => {}
            Some(Value::Object(set)) => {
                for (key, value) in set {
                    let text = match value {
                        Value::String(text) => text.trim().to_owned(),
                        Value::Number(n) => n.to_string(),
                        Value::Bool(b) => b.to_string(),
                        _ => return Err(bad("a setting's value is a text, a number or a bool")),
                    };
                    let Some(setting) = package
                        .manifest
                        .setting
                        .as_deref()
                        .unwrap_or_default()
                        .iter()
                        .find(|s| s.key == *key)
                    else {
                        return Err(refusal(
                            RefusalCode::NotFound,
                            format!("{plugin} has no setting {key}"),
                        ));
                    };
                    let options = setting.options.clone().unwrap_or_default();
                    if !valid_setting(setting.r#type, &options, &text) {
                        return Err(refusal(
                            RefusalCode::Invalid,
                            setting_line(key, setting.r#type),
                        ));
                    }
                    values.push((key.clone(), text));
                }
            }
            Some(_) => return Err(bad("set maps setting keys to values")),
        }
        for (key, text) in &values {
            self.set_setting(plugin, key, text, valid_from, lang)?;
        }
        let changed: Vec<&String> = values.iter().map(|(key, _)| key).collect();
        let settings = self.settings_of(plugin, lang)?;
        Ok(json!({"plugin": plugin, "changed": changed, "settings": settings}))
    }
}

/// The hints of the user types `package` introduces that look like a core type, in manifest
/// order.
fn type_hints(package: &Package) -> Vec<TypeHint> {
    package
        .introduces()
        .iter()
        .filter_map(|i| {
            Some(TypeHint {
                r#type: i.r#type.clone(),
                core: data::type_hint(&i.r#type)?.to_owned(),
            })
        })
        .collect()
}

/// The result of a successful response, the refusal of a failed one.
fn answer(response: Response) -> Result<Value, Refusal> {
    if response.ok {
        Ok(response.result.unwrap_or(Value::Null))
    } else {
        Err(response
            .refusal
            .unwrap_or_else(|| internal("the program refused without a reason")))
    }
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let entries = fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", from.display()))?;
        let kind = entry
            .file_type()
            .map_err(|e| format!("{}: {e}", entry.path().display()))?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target).map_err(|e| format!("{}: {e}", target.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_values_are_checked_by_type() {
        let none: Vec<String> = Vec::new();
        assert!(valid_setting(SettingType::Int, &none, "25"));
        assert!(!valid_setting(SettingType::Int, &none, "2.5"));
        assert!(valid_setting(SettingType::Decimal, &none, "2.5"));
        assert!(valid_setting(SettingType::Range, &none, "1800-2200"));
        assert!(valid_setting(SettingType::Range, &none, "-2200"));
        assert!(!valid_setting(SettingType::Range, &none, "-"));
        assert!(valid_setting(SettingType::Time, &none, "21:30"));
        assert!(!valid_setting(SettingType::Time, &none, "24:00"));
        assert!(valid_setting(SettingType::Bool, &none, "true"));
        let options = vec!["fixed".to_owned()];
        assert!(valid_setting(SettingType::Enum, &options, "fixed"));
        assert!(!valid_setting(SettingType::Enum, &options, "expenditure"));
        assert!(valid_setting(SettingType::Int, &none, ""));
    }

    #[test]
    fn a_text_is_one_short_line_and_a_long_text_keeps_its_lines_up_to_its_limit() {
        let none: Vec<String> = Vec::new();
        let long = |n: usize| "é".repeat(n);
        assert!(valid_setting(SettingType::Text, &none, &long(TEXT_MAX)));
        assert!(!valid_setting(
            SettingType::Text,
            &none,
            &long(TEXT_MAX + 1)
        ));
        assert!(!valid_setting(SettingType::Text, &none, "one\ntwo"));
        assert!(valid_setting(SettingType::TextLong, &none, "one\ntwo"));
        assert!(valid_setting(
            SettingType::TextLong,
            &none,
            &long(TEXT_LONG_MAX)
        ));
        assert!(!valid_setting(
            SettingType::TextLong,
            &none,
            &long(TEXT_LONG_MAX + 1)
        ));
        assert_eq!(
            setting_line("reply_prompt", SettingType::TextLong),
            "reply_prompt must be at most 4000 characters"
        );
    }

    #[test]
    fn version_ranges() {
        assert!(in_range("0.1.3", "^0.1"));
        assert!(!in_range("0.2.0", "^0.1"));
        assert!(in_range("1.4.0", "^1.2"));
        assert!(!in_range("1.1.0", "^1.2"));
        assert!(in_range("0.1.0", "0.1.0") && in_range("9.9.9", "*"));
    }

    #[test]
    fn shapes_of_days_and_times() {
        assert!(is_day("2026-12-01") && !is_day("2026-1-01") && !is_day("today"));
        assert!(shaped("2026-01-14 07:05", "9999-99-99 99:99"));
        assert!(!shaped("2026-01-14T07:05", "9999-99-99 99:99"));
    }

    #[test]
    fn dates_of_day_counts() {
        assert_eq!(date_of_days(0), "1970-01-01");
        assert_eq!(date_of_days(20_467), "2026-01-14");
    }
}
