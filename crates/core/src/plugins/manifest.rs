//! Packages in `plugins.dir` (ADR-0126 section 2, ADR-0129 section 1): `plugin.toml` read with
//! the strict TOML subset into C12's `Manifest`, the schemas and views the package ships and its
//! sha256.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use paseka_contracts::generated::c12::{
    Introduces, Manifest, PluginClass, Reads, Schedule, SettingType, Text, Tool, ToolKind, View,
    ViewKind, Writes,
};
use paseka_toml_subset::{Entry, Value as TomlValue};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::host::data;
use super::layer::Schema;

/// The C12 version this host speaks.
pub const CONTRACT: &str = "1.2.0";
/// The `(major, minor)` of the C12 version before [`CONTRACT`] whose packages are still accepted.
/// None: the window of C12 0.5 after the break of 1.0.0 closed with v0.1.0 (ADR-0177 section 2).
pub const PREVIOUS: Option<(u64, u64)> = None;
/// The manifest's file name in a package.
pub const MANIFEST: &str = "plugin.toml";
/// The directory of a package that holds its own program (ADR-0177 section 12).
pub const PROGRAM_DIR: &str = "bin";

/// The shortest interval of a job (ADR-0151): a source is not polled more often.
pub const MIN_JOB_SECONDS: i64 = 900;

/// The seconds of an interval `<n>m`, `<n>h` or `<n>d` (`n` from 1); none for another text.
pub fn every_seconds(text: &str) -> Option<i64> {
    let unit = match text.chars().last()? {
        'm' => 60,
        'h' => 3_600,
        'd' => 86_400,
        _ => return None,
    };
    let number = &text[..text.len() - 1];
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: i64 = number.parse().ok()?;
    (n > 0).then_some(n)?.checked_mul(unit)
}

/// A periodic job of the host (ADR-0151): a `[[schedule]]` with `every` and `tool` and no
/// `cron`, `at_setting` or `text`. The host calls the tool with face `host` once per interval
/// while the plugin is on, and tells the owner nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// The schedule's id.
    pub id: String,
    /// The plugin's `write` tool it calls.
    pub tool: String,
    /// The interval in seconds.
    pub every: i64,
}

/// One installed package.
#[derive(Debug, Clone, PartialEq)]
pub struct Package {
    /// Its directory.
    pub dir: PathBuf,
    /// Its manifest.
    pub manifest: Manifest,
}

/// Whether `name` is a plugin name: `^[a-z][a-z0-9_]{0,31}$`.
pub fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && name.len() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The text of `text` in `lang` (`ru` or `en`), English when it has no such text.
pub fn text_in(text: &Text, lang: &str) -> String {
    match (&text.ru, lang) {
        (Some(ru), "ru") => ru.clone(),
        _ => text.en.clone(),
    }
}

/// Accepts the C12 version `theirs` against the host's `own`: from major 1 the own major at a
/// minor up to the own, while the own major is 0 only the own minor, and the `previous`
/// `(major, minor)` when set.
///
/// # Errors
/// One line naming both versions.
pub fn compatible(theirs: &str, own: &str, previous: Option<(u64, u64)>) -> Result<(), String> {
    let major_minor = |v: &str| -> Option<(u64, u64)> {
        let mut parts = v.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        parts.next()?.parse::<u64>().ok()?;
        parts.next().is_none().then_some((major, minor))
    };
    let accepted = match (major_minor(own), major_minor(theirs)) {
        (Some((own_major, own_minor)), Some((major, minor))) => {
            let current = major == own_major
                && if own_major == 0 {
                    minor == own_minor
                } else {
                    minor <= own_minor
                };
            current || previous == Some((major, minor))
        }
        _ => false,
    };
    if accepted {
        Ok(())
    } else {
        Err(format!("contract {theirs} is not supported by C12 {own}"))
    }
}

/// The checks of a `[[schedule]]`: one with `day_setting` (ADR-0150) names an `int` setting, its
/// time is an `at_setting` naming a `time` setting, and `days` is 1 to 7; one with `evening = true`
/// follows `check_evening`, at most one per plugin.
///
/// # Errors
/// One line naming the schedule and what is wrong.
pub fn check_schedules(manifest: &Manifest) -> Result<(), String> {
    let settings = manifest.setting.as_deref().unwrap_or_default();
    let typed =
        |key: &str, ty: SettingType| settings.iter().any(|s| s.key == key && s.r#type == ty);
    let mut evening: Option<&str> = None;
    for schedule in manifest.schedule.as_deref().unwrap_or_default() {
        let id = &schedule.id;
        if schedule.evening == Some(true) {
            check_evening(manifest, schedule)?;
            if let Some(first) = evening.replace(id) {
                return Err(format!(
                    "schedule {id}: a plugin has one evening schedule, and {first} is one"
                ));
            }
            continue;
        }
        if let Some(days) = schedule.days
            && (schedule.day_setting.is_none() || !(1..=7).contains(&days))
        {
            return Err(format!(
                "schedule {id}: days is 1 to 7 and goes with day_setting"
            ));
        }
        let Some(day) = &schedule.day_setting else {
            continue;
        };
        if !typed(day, SettingType::Int) {
            return Err(format!(
                "schedule {id}: day_setting {day} is not an int setting of the plugin"
            ));
        }
        if schedule.cron.is_some() || schedule.every.is_some() {
            return Err(format!("schedule {id}: day_setting takes no cron or every"));
        }
        match &schedule.at_setting {
            Some(at) if typed(at, SettingType::Time) => {}
            _ => {
                return Err(format!(
                    "schedule {id}: day_setting needs an at_setting naming a time setting"
                ));
            }
        }
    }
    Ok(())
}

/// The rules of a `[[schedule]]` with `evening = true` (ADR-0177 section 1): it names `tool`, a
/// `read` tool of the plugin, and none of `cron`, `every`, `at_setting`, `day_setting`, `days` and
/// `text`; a `connector` has none.
fn check_evening(manifest: &Manifest, schedule: &Schedule) -> Result<(), String> {
    let id = &schedule.id;
    if manifest.class == PluginClass::Connector {
        return Err(format!(
            "schedule {id}: a connector has no evening schedule"
        ));
    }
    let foreign = [
        (schedule.cron.is_some(), "cron"),
        (schedule.every.is_some(), "every"),
        (schedule.at_setting.is_some(), "at_setting"),
        (schedule.day_setting.is_some(), "day_setting"),
        (schedule.days.is_some(), "days"),
        (schedule.text.is_some(), "text"),
    ];
    if let Some((_, key)) = foreign.iter().find(|(has, _)| *has) {
        return Err(format!("schedule {id}: an evening schedule takes no {key}"));
    }
    let tools = manifest.tool.as_deref().unwrap_or_default();
    match &schedule.tool {
        Some(tool)
            if tools
                .iter()
                .any(|t| t.name == *tool && t.kind == ToolKind::Read) =>
        {
            Ok(())
        }
        Some(tool) => Err(format!(
            "schedule {id}: evening tool {tool} is not a read tool of the plugin"
        )),
        None => Err(format!(
            "schedule {id}: an evening schedule names its read tool in tool"
        )),
    }
}

/// The data type rules (ADR-0160 section 1, ADR-0167 sections 5 and 9): a `connector` writes at
/// least one type and has no tab view (`has_tab`), `[goals]`, `[days]` (ADR-0187), `[[uses]]` or
/// `[[reads]]`; each type a core type or `x.<author>.<type>`, at most once per table; each `tool`
/// and `replay` is its tool; a delivered type's reader names a `tool`, and a connector's or a
/// delivered type's writer a `replay`; `[[introduces]]` only of the manifest's `author`.
///
/// # Errors
/// One line naming what is wrong.
pub fn check_data(manifest: &Manifest, has_tab: bool) -> Result<(), String> {
    let reads = manifest.reads.as_deref().unwrap_or_default();
    let writes = manifest.writes.as_deref().unwrap_or_default();
    let connector = manifest.class == PluginClass::Connector;
    if connector {
        let foreign = [
            (has_tab, "tab view views/web.json"),
            (manifest.goals.is_some(), "[goals]"),
            (manifest.days.is_some(), "[days]"),
            (
                manifest.uses.as_ref().is_some_and(|u| !u.is_empty()),
                "[[uses]]",
            ),
            (!reads.is_empty(), "[[reads]]"),
        ];
        if let Some((_, what)) = foreign.iter().find(|(has, _)| *has) {
            return Err(format!("a connector has no {what}"));
        }
        if writes.is_empty() {
            return Err("a connector writes at least one data type in [[writes]]".to_owned());
        }
    }
    let tools = manifest.tool.as_deref().unwrap_or_default();
    let declared = |name: &str| tools.iter().any(|t| t.name == name);
    let sides = reads
        .iter()
        .map(|r| ("[[reads]]", &r.r#type, "tool", r.tool.as_deref(), false))
        .chain(writes.iter().map(|w| {
            (
                "[[writes]]",
                &w.r#type,
                "replay",
                w.replay.as_deref(),
                connector,
            )
        }));
    let mut seen = Vec::new();
    for (table, name, key, tool, connector_writes) in sides {
        let name = name.as_str();
        type_name(table, name)?;
        if seen.contains(&(table, name)) {
            return Err(format!("{table} {name} twice"));
        }
        seen.push((table, name));
        match tool {
            Some(tool) if !declared(tool) => {
                return Err(format!(
                    "{table} {name} {key} {tool} is not a tool of the plugin"
                ));
            }
            None if data::delivered(name) => {
                return Err(format!(
                    "{table} {name} names no {key}: {name} is a delivered type"
                ));
            }
            None if connector_writes => {
                return Err(format!(
                    "{table} {name} names no {key}: a connector replays each type it writes"
                ));
            }
            _ => {}
        }
    }
    check_introduces(manifest)
}

/// Checks that `name` of `table` is a core type of C12's list or a user type.
fn type_name(table: &str, name: &str) -> Result<(), String> {
    if data::is_type(name) {
        Ok(())
    } else if name.contains('.') {
        Err(format!(
            "{table} {name}: a user type is x.<author>.<type>, <author> [a-z][a-z0-9-] and \
             <type> [a-z][a-z0-9_], each at most 32"
        ))
    } else {
        Err(format!("{table} {name}: {name} is not a core type of C12"))
    }
}

/// The rules of `[[introduces]]` (ADR-0167 section 9): the top-level `author`, each type
/// `x.<author>.<type>` of that author and at most once.
fn check_introduces(manifest: &Manifest) -> Result<(), String> {
    let introduces = manifest.introduces.as_deref().unwrap_or_default();
    if let Some(author) = &manifest.author
        && !data::is_author(author)
    {
        return Err(format!(
            "author {author:?} is not [a-z][a-z0-9-], at most 32"
        ));
    }
    let Some(first) = introduces.first() else {
        return Ok(());
    };
    let Some(author) = &manifest.author else {
        return Err(format!(
            "[[introduces]] {} needs the top-level key author",
            first.r#type
        ));
    };
    for (i, introduced) in introduces.iter().enumerate() {
        let ty = &introduced.r#type;
        match data::user_type(ty) {
            None => {
                return Err(format!(
                    "[[introduces]] {ty}: a package introduces only a user type x.<author>.<type>"
                ));
            }
            Some((theirs, _)) if theirs != author => {
                return Err(format!(
                    "[[introduces]] {ty}: author {author} introduces only x.{author}.<type>"
                ));
            }
            Some(_) => {}
        }
        if introduces[..i].iter().any(|t| t.r#type == *ty) {
            return Err(format!("[[introduces]] {ty} twice"));
        }
    }
    Ok(())
}

/// Refuses `package` when another of the installed `packages` introduces a type it introduces
/// or its `[connector]` declares a secret that `package`'s `[connector]` declares.
///
/// # Errors
/// One line naming the type or the secret and the other package.
pub fn check_introduced(package: &Package, packages: &[Package]) -> Result<(), String> {
    fn secrets(package: &Package) -> &[String] {
        package
            .manifest
            .connector
            .as_ref()
            .map(|c| c.secrets.as_slice())
            .unwrap_or_default()
    }
    let others = || packages.iter().filter(|p| p.name() != package.name());
    for introduced in package.introduces() {
        let other = others().find(|p| p.introduced(&introduced.r#type).is_some());
        if let Some(other) = other {
            return Err(format!(
                "[[introduces]] {}: the installed package {} introduces it",
                introduced.r#type,
                other.name()
            ));
        }
    }
    for secret in secrets(package) {
        if let Some(other) = others().find(|p| secrets(p).contains(secret)) {
            return Err(format!(
                "[connector] secrets entry {secret}: the installed package {} declares it",
                other.name()
            ));
        }
    }
    Ok(())
}

/// The JSON value of one TOML value.
fn json_of(value: &TomlValue) -> Value {
    match value {
        TomlValue::Str(s) => Value::String(s.clone()),
        TomlValue::Int(n) => Value::from(*n),
        TomlValue::Bool(b) => Value::Bool(*b),
        TomlValue::Strs(items) => Value::Array(items.iter().cloned().map(Value::String).collect()),
        TomlValue::Ints(items) => Value::Array(items.iter().map(|n| Value::from(*n)).collect()),
        // `paseka_toml_subset::parse` refuses floats: a manifest holds none.
        TomlValue::Float(n) => Value::from(*n),
    }
}

/// The JSON object of a table's entries: `<key>_en` and `<key>_ru` become the object `<key>`.
fn object_of(entries: &[Entry]) -> Map<String, Value> {
    let mut out = Map::new();
    for entry in entries {
        let value = json_of(&entry.value);
        let split = entry
            .key
            .rsplit_once('_')
            .filter(|(stem, lang)| !stem.is_empty() && (*lang == "en" || *lang == "ru"));
        if let Some((stem, lang)) = split {
            let slot = out
                .entry(stem.to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(texts) = slot {
                texts.insert(lang.to_owned(), value);
            }
            continue;
        }
        out.insert(entry.key.clone(), value);
    }
    out
}

/// Where a key C12 removed sits in a manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place<'a> {
    /// A table, or a top-level key, of this name.
    Table(&'a str),
    /// The key `.1` of a table named `.0`.
    Key(&'a str, &'a str),
}

/// The keys C12 removed, each with the line that refuses it in any contract version.
const REMOVED: &[(Place<'static>, &str)] = &[
    (
        Place::Table("budget"),
        "`[budget]` is removed in C12 1.0; delete it",
    ),
    (
        Place::Table("input"),
        "`[[input]]` is removed in C12 1.0; describe inputs in the tool descriptions",
    ),
    (
        Place::Key("uses", "events"),
        "`[[uses]] events` went with `[[on]]`; delete it",
    ),
    (
        Place::Table("evening"),
        "`[evening]` is removed in C12 1.0; use a `[[schedule]]` with `evening = true` naming a \
         read tool whose run emits one `notify`",
    ),
    (
        Place::Table("prompt"),
        "`[[prompt]]` is removed in C12 1.0; use a `[[setting]]` of type `text_long`",
    ),
    (
        Place::Table("event"),
        "`[[event]]` is removed in C12 1.0; use an own type `x.<author>.<type>` written by one \
         package and read with `[[reads]]`, its change event `data.<type>`",
    ),
    (
        Place::Table("on"),
        "`[[on]]` is removed in C12 1.0; read an own type's change event `data.<type>` with \
         `[[reads]]`",
    ),
];

/// The line of `place` when it holds a removed key.
fn removed_line(place: Place<'_>) -> Option<&'static str> {
    REMOVED
        .iter()
        .find(|(removed, _)| *removed == place)
        .map(|(_, line)| *line)
}

/// The line of the first removed key of `doc` in the order of the text.
fn removed_key(doc: &paseka_toml_subset::Document) -> Option<&'static str> {
    let root = doc.root.iter().map(|e| Place::Table(&e.key));
    let tables = doc.tables.iter().flat_map(|t| {
        let keys = t.entries.iter().map(move |e| Place::Key(&t.name, &e.key));
        std::iter::once(Place::Table(&t.name)).chain(keys)
    });
    root.chain(tables).find_map(removed_line)
}

/// The manifest of a `plugin.toml` text.
///
/// # Errors
/// The text is outside the subset, holds a key C12 removed, or its JSON form is not a C12
/// `Manifest`; one line.
pub fn parse(text: &str) -> Result<Manifest, String> {
    let doc =
        paseka_toml_subset::parse(text).map_err(|e| format!("line {}: {}", e.line, e.reason))?;
    if let Some(line) = removed_key(&doc) {
        return Err(line.to_owned());
    }
    let mut root = object_of(&doc.root);
    for table in &doc.tables {
        let value = Value::Object(object_of(&table.entries));
        if table.array {
            let slot = root
                .entry(table.name.clone())
                .or_insert_with(|| Value::Array(Vec::new()));
            match slot {
                Value::Array(items) => items.push(value),
                _ => {
                    return Err(format!(
                        "line {}: [[{}]] is also a key",
                        table.line, table.name
                    ));
                }
            }
        } else {
            root.insert(table.name.clone(), value);
        }
    }
    serde_json::from_value(Value::Object(root)).map_err(|e| format!("not a C12 manifest: {e}"))
}

impl Package {
    /// The package in `dir`, its manifest checked: its name is the directory's and not the
    /// reserved name of the host's data layer, its contract compatible, its tool names unique
    /// and none the host's.
    ///
    /// # Errors
    /// One line naming what is wrong.
    pub fn load(dir: &Path) -> Result<Self, String> {
        Self::read(dir, true)
    }

    /// The package in `dir` checked as [`Package::load`] does, except that its name only follows
    /// the grammar of a plugin name, whatever the directory is named.
    ///
    /// # Errors
    /// One line naming what is wrong.
    pub fn check(dir: &Path) -> Result<Self, String> {
        Self::read(dir, false)
    }

    fn read(dir: &Path, named_as_dir: bool) -> Result<Self, String> {
        let path = dir.join(MANIFEST);
        let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let manifest = parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if !is_name(&manifest.name) || (named_as_dir && manifest.name != dir_name) {
            return Err(format!(
                "{}: name {:?} is not the directory's name or not a plugin name",
                path.display(),
                manifest.name
            ));
        }
        if manifest.name == super::host::data::LAYER {
            return Err(format!(
                "{}: name {:?} is reserved: the host's data layer listens and emits under it",
                path.display(),
                manifest.name
            ));
        }
        compatible(&manifest.contract, CONTRACT, PREVIOUS)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let tools = manifest.tool.as_deref().unwrap_or_default();
        for (i, tool) in tools.iter().enumerate() {
            if tools[..i].iter().any(|t| t.name == tool.name) {
                return Err(format!("{}: tool {} twice", path.display(), tool.name));
            }
            if [super::host::data::QUERY, super::host::data::CORRECT].contains(&tool.name.as_str())
            {
                return Err(format!(
                    "{}: tool {} is the host's own tool",
                    path.display(),
                    tool.name
                ));
            }
        }
        if let Some(goals) = &manifest.goals
            && !tools
                .iter()
                .any(|t| t.name == goals.tool && t.kind == ToolKind::Read)
        {
            return Err(format!(
                "{}: [goals] tool {} is not a read tool of the plugin",
                path.display(),
                goals.tool
            ));
        }
        if let Some(days) = &manifest.days
            && !tools
                .iter()
                .any(|t| t.name == days.tool && t.kind == ToolKind::Read)
        {
            return Err(format!(
                "{}: [days] tool {} is not a read tool of the plugin",
                path.display(),
                days.tool
            ));
        }
        check_schedules(&manifest).map_err(|e| format!("{}: {e}", path.display()))?;
        super::rights::check_connector(&manifest)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        // No package carries the own mark yet.
        super::rights::check(&manifest, false).map_err(|e| format!("{}: {e}", path.display()))?;
        let has_tab = dir.join("views").join("web.json").is_file();
        check_data(&manifest, has_tab).map_err(|e| format!("{}: {e}", path.display()))?;
        for schedule in manifest.schedule.as_deref().unwrap_or_default() {
            let job = schedule.cron.is_none()
                && schedule.at_setting.is_none()
                && schedule.text.is_none()
                && schedule.tool.is_some();
            let (Some(every), Some(tool), true) = (&schedule.every, &schedule.tool, job) else {
                continue;
            };
            if every_seconds(every).is_none_or(|s| s < MIN_JOB_SECONDS) {
                return Err(format!(
                    "{}: [[schedule]] {} every {every:?} is not an interval of at least 15m",
                    path.display(),
                    schedule.id
                ));
            }
            if !tools
                .iter()
                .any(|t| t.name == *tool && t.kind == ToolKind::Write)
            {
                return Err(format!(
                    "{}: [[schedule]] {} tool {tool} is not a write tool of the plugin",
                    path.display(),
                    schedule.id
                ));
            }
        }
        let package = Self {
            dir: dir.to_path_buf(),
            manifest,
        };
        for introduced in package.introduces() {
            package
                .type_schema(introduced)
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(package)
    }

    /// The user types it introduces.
    pub fn introduces(&self) -> &[Introduces] {
        self.manifest.introduces.as_deref().unwrap_or_default()
    }

    /// Its `[[introduces]]` of `ty`.
    pub fn introduced(&self, ty: &str) -> Option<&Introduces> {
        self.introduces().iter().find(|i| i.r#type == ty)
    }

    /// The schema of its `introduced` type, read from the package.
    ///
    /// # Errors
    /// The file is outside the package, missing or not of the flat form; one line naming the
    /// type, the file and what is wrong.
    pub fn type_schema(&self, introduced: &Introduces) -> Result<Schema, String> {
        let (ty, file) = (&introduced.r#type, &introduced.schema);
        let at = |why: String| format!("[[introduces]] {ty} schema {file}: {why}");
        let inside = Path::new(file)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
        if !inside {
            return Err(at("it is not a path inside the package".to_owned()));
        }
        let text = fs::read_to_string(self.dir.join(file)).map_err(|e| at(e.to_string()))?;
        Schema::parse(&text).map_err(at)
    }

    /// Its periodic jobs (ADR-0151), each checked by [`Package::load`].
    pub fn jobs(&self) -> Vec<Job> {
        self.manifest
            .schedule
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|s| s.cron.is_none() && s.at_setting.is_none() && s.text.is_none())
            .filter_map(|s| {
                Some(Job {
                    id: s.id.clone(),
                    tool: s.tool.clone()?,
                    every: every_seconds(s.every.as_deref()?)?,
                })
            })
            .collect()
    }

    /// The read tool of its `[[schedule]]` with `evening = true`, checked by [`Package::load`].
    pub fn evening_tool(&self) -> Option<&str> {
        self.manifest
            .schedule
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|s| s.evening == Some(true))
            .and_then(|s| s.tool.as_deref())
    }

    /// The `host:port` entries of its `rights.network`.
    pub fn network(&self) -> &[String] {
        self.manifest
            .rights
            .as_ref()
            .and_then(|r| r.network.as_deref())
            .unwrap_or_default()
    }

    /// The registry operations of its `rights.operations` (ADR-0194 section 5).
    pub fn operations(&self) -> &[String] {
        self.manifest
            .rights
            .as_ref()
            .and_then(|r| r.operations.as_deref())
            .unwrap_or_default()
    }

    /// The names of its `rights.secrets`.
    pub fn secrets(&self) -> &[String] {
        self.manifest
            .rights
            .as_ref()
            .and_then(|r| r.secrets.as_deref())
            .unwrap_or_default()
    }

    /// The data types it reads.
    pub fn reads(&self) -> &[Reads] {
        self.manifest.reads.as_deref().unwrap_or_default()
    }

    /// The data types it writes.
    pub fn writes(&self) -> &[Writes] {
        self.manifest.writes.as_deref().unwrap_or_default()
    }

    /// The plugin's name.
    pub fn name(&self) -> &str {
        &self.manifest.name
    }

    /// The file of its program, none without one: `bin/<program>` in the package when that file
    /// is there, as an own plugin installed with `paseka plugin install` has it (ADR-0177 section
    /// 12), else `<program>` in `bin_dir`, the host's own directory (ADR-0129 section 5).
    pub fn program_path(&self, bin_dir: &Path) -> Option<PathBuf> {
        let program = self.manifest.program.as_deref()?;
        let own = self.dir.join(PROGRAM_DIR).join(program);
        Some(if own.is_file() {
            own
        } else {
            bin_dir.join(program)
        })
    }

    /// Its tools.
    pub fn tools(&self) -> &[Tool] {
        self.manifest.tool.as_deref().unwrap_or_default()
    }

    /// Its tool `name`.
    pub fn tool(&self, name: &str) -> Option<&Tool> {
        self.tools().iter().find(|t| t.name == name)
    }

    /// The JSON Schema a `<file>#<pointer>` reference of the package names.
    ///
    /// # Errors
    /// The file is outside the package, unreadable, not JSON, or the pointer names nothing.
    pub fn schema(&self, reference: &str) -> Result<Value, String> {
        let (file, pointer) = reference.split_once('#').unwrap_or((reference, ""));
        if file.is_empty() || file.starts_with('/') || file.split('/').any(|p| p == "..") {
            return Err(format!("schema {reference}: not a path in the package"));
        }
        let path = self.dir.join(file);
        let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let doc: Value = serde_json::from_slice(text.as_bytes())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        doc.pointer(pointer)
            .cloned()
            .ok_or_else(|| format!("{}: no {pointer}", path.display()))
    }

    /// The input schema of a tool, an open object schema when the package's reference fails.
    pub fn input_schema(&self, tool: &Tool) -> Value {
        self.schema(&tool.input).unwrap_or_else(|e| {
            eprintln!("paseka-plugins: {}: {e}", self.name());
            serde_json::json!({"type": "object"})
        })
    }

    /// The view `kind` the package ships, none when it has none.
    ///
    /// # Errors
    /// The file exists but is not a C12 `View`.
    pub fn view(&self, kind: ViewKind) -> Result<Option<View>, String> {
        let path = self
            .dir
            .join("views")
            .join(format!("{}.json", kind.as_str()));
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        serde_json::from_slice(text.as_bytes())
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Whether a tool is a `write` tool.
    pub fn is_write_tool(&self, tool: &str) -> bool {
        self.tool(tool).is_some_and(|t| t.kind == ToolKind::Write)
    }

    /// The sha256 of the package: of the sorted lines `<relative path> <sha256 of the file>`.
    ///
    /// # Errors
    /// A file cannot be read.
    pub fn sha256(&self) -> Result<String, String> {
        let mut files = Vec::new();
        walk(&self.dir, &mut files)?;
        files.sort();
        let mut list = String::new();
        for file in &files {
            let bytes = fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
            let rel = file.strip_prefix(&self.dir).unwrap_or(file);
            let _ = writeln!(list, "{} {}", rel.display(), hex(&Sha256::digest(&bytes)));
        }
        Ok(hex(&Sha256::digest(list.as_bytes())))
    }
}

/// Lower-case hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if kind.is_dir() {
            walk(&path, out)?;
        } else if kind.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

/// The packages of `dir` by name, and the directory name and the one line of each package that
/// fails to load. A directory whose name starts with a dot is not a package: `paseka plugin
/// install` stages a package there before it renames it into place.
pub fn discover(dir: &Path) -> (Vec<Package>, Vec<(String, String)>) {
    let mut packages = Vec::new();
    let mut refused = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return (packages, refused);
    };
    let mut dirs: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .filter(|(name, path)| !name.starts_with('.') && path.join(MANIFEST).is_file())
        .collect();
    dirs.sort();
    for (name, dir) in dirs {
        match Package::load(&dir) {
            Ok(package) => packages.push(package),
            Err(line) => refused.push((name, line)),
        }
    }
    (packages, refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOML: &str = r#"
name = "example"
version = "0.1.0"
contract = "1.0.0"
class = "product"
default_enabled = false
title_en = "Example"
title_ru = "Пример"
summary_en = "Keeps a ledger."
program = "paseka-plugin-example"

[rights]
network = ["example.invalid:443"]
hive = true

[[tool]]
name = "example_add"
kind = "write"
faces = ["agent", "client"]
description_en = "Adds."
input = "schema/tools.json#/example_add/input"

[[tool]]
name = "example_day"
kind = "read"
faces = ["client"]
description_en = "A day."
input = "schema/tools.json#/example_day/input"
"#;

    #[test]
    fn a_manifest_reads_into_c12_with_texts_and_arrays_of_tables() {
        let m = parse(TOML).unwrap();
        assert_eq!(m.name, "example");
        assert_eq!(m.title.ru.as_deref(), Some("Пример"));
        assert_eq!(m.summary.ru, None);
        assert_eq!(m.tool.as_ref().map(Vec::len), Some(2));
        assert_eq!(text_in(&m.summary, "ru"), "Keeps a ledger.");
        assert!(parse("name = \"x\"\nunknown = 1\n").is_err());
        assert!(parse("name = 1.5\n").is_err());
    }

    #[test]
    fn a_connector_table_reads_its_flat_keys_with_folded_texts_and_guide() {
        const CONNECTOR: &str = r#"
[connector]
secrets = ["EXAMPLE_KEY"]
hosts = ["api.example.invalid:443"]
check_what_en = "the signed-in user"
check_what_ru = "the signed-in user (ru)"
check_method = "GET"
check_path = "/v1/me"
check_header = "Authorization"
check_prefix = "Bearer "
check_body = ""
check_accept = "application/json"
guide_en = ["Open the key page.", "Send the key with /secret."]
guide_ru = ["Step one (ru).", "Step two (ru)."]
guide_links = ["https://example.invalid/keys", ""]
"#;
        let c = parse(&format!("{TOML}{CONNECTOR}"))
            .unwrap()
            .connector
            .unwrap();
        assert_eq!(c.secrets, ["EXAMPLE_KEY"]);
        assert_eq!(c.hosts, ["api.example.invalid:443"]);
        let what = c.check_what.unwrap();
        assert_eq!(what.en, "the signed-in user");
        assert_eq!(what.ru.as_deref(), Some("the signed-in user (ru)"));
        assert_eq!(c.check_method.as_deref(), Some("GET"));
        assert_eq!(c.check_path.as_deref(), Some("/v1/me"));
        assert_eq!(c.check_header.as_deref(), Some("Authorization"));
        assert_eq!(c.check_prefix.as_deref(), Some("Bearer "));
        assert_eq!(c.check_body.as_deref(), Some(""));
        assert_eq!(c.check_accept.as_deref(), Some("application/json"));
        let guide = c.guide.unwrap();
        assert_eq!(
            guide.en,
            ["Open the key page.", "Send the key with /secret."]
        );
        assert_eq!(guide.ru.unwrap(), ["Step one (ru).", "Step two (ru)."]);
        assert_eq!(c.guide_links.unwrap(), ["https://example.invalid/keys", ""]);
    }

    #[test]
    fn a_connector_table_needs_no_check_and_refuses_an_unknown_key() {
        let bare =
            "\n[connector]\nsecrets = [\"EXAMPLE_KEY\"]\nhosts = [\"api.example.invalid:443\"]\n";
        let c = parse(&format!("{TOML}{bare}")).unwrap().connector.unwrap();
        assert_eq!(c.secrets, ["EXAMPLE_KEY"]);
        assert_eq!(c.check_what, None);
        assert_eq!(c.check_method, None);
        assert_eq!(c.guide, None);
        assert!(parse(&format!("{TOML}{bare}check_timeout = 5\n")).is_err());
        assert_eq!(parse(TOML).unwrap().connector, None);
    }

    #[test]
    fn names_and_contract_versions() {
        assert!(is_name("nutrition") && is_name("a_b1"));
        assert!(
            !is_name("Nutrition")
                && !is_name("1a")
                && !is_name("")
                && !is_name(&"a".repeat(33))
                && !is_name("a-b")
        );
        let own = |theirs: &str| compatible(theirs, "0.5.1", None).is_ok();
        assert!(own("0.5.0") && own("0.5.7"));
        assert!(!own("0.4.2") && !own("0.6.0") && !own("1.5.0"));
        assert!(!own("0.3") && !own("0.5.x"));
    }

    #[test]
    fn from_major_one_an_older_minor_and_the_previous_version_in_the_window_are_accepted() {
        assert!(compatible("1.1.0", "1.0.0", None).is_err());
        assert!(compatible("1.0.4", "1.1.0", None).is_ok());
        assert!(compatible("1.1.9", "1.1.0", None).is_ok());
        assert!(compatible("1.0.0", "1.2.0", None).is_ok());
        assert!(compatible("1.1.4", "1.2.0", None).is_ok());
        assert!(compatible("1.3.0", "1.2.0", None).is_err());
        assert!(compatible("0.5.0", "1.0.0", Some((0, 5))).is_ok());
        assert!(compatible("0.5.0", "1.0.0", None).is_err());
        assert!(compatible("0.4.0", "1.0.0", Some((0, 5))).is_err());
        assert_eq!(
            compatible("2.0.0", "1.0.0", Some((0, 5))),
            Err("contract 2.0.0 is not supported by C12 1.0.0".to_owned())
        );
    }

    #[test]
    fn a_removed_key_is_refused_with_its_line_before_the_manifest_is_read() {
        let budget = "`[budget]` is removed in C12 1.0; delete it";
        let input = "`[[input]]` is removed in C12 1.0; describe inputs in the tool descriptions";
        let events = "`[[uses]] events` went with `[[on]]`; delete it";
        let evening = "`[evening]` is removed in C12 1.0; use a `[[schedule]]` with \
                       `evening = true` naming a read tool whose run emits one `notify`";
        let prompt = "`[[prompt]]` is removed in C12 1.0; use a `[[setting]]` of type `text_long`";
        let event = "`[[event]]` is removed in C12 1.0; use an own type `x.<author>.<type>` \
                     written by one package and read with `[[reads]]`, its change event \
                     `data.<type>`";
        let on = "`[[on]]` is removed in C12 1.0; read an own type's change event `data.<type>` \
                  with `[[reads]]`";
        let uses = "\n[[uses]]\nplugin = \"other\"\nversion = \"^0.1\"\nrequired = false\n";
        let cases = [
            ("\n[budget]\nmodel_calls_per_day = 5\n".to_owned(), budget),
            ("\n[[input]]\nname = \"photo\"\n".to_owned(), input),
            (format!("{uses}events = [\"other.done\"]\n"), events),
            ("\n[evening]\ntool = \"example_day\"\n".to_owned(), evening),
            ("\n[[prompt]]\nid = \"reply\"\n".to_owned(), prompt),
            ("\n[[event]]\nname = \"example.added\"\n".to_owned(), event),
            (
                "\n[[on]]\nevent = \"example.added\"\ntool = \"example_add\"\n".to_owned(),
                on,
            ),
            (
                "\n[[input]]\nname = \"photo\"\n\n[budget]\nmodel_calls_per_day = 5\n".to_owned(),
                input,
            ),
        ];
        for (tail, line) in cases {
            for contract in ["0.5.0", "9.0.0"] {
                let text = format!("{TOML}{tail}").replace("\"1.0.0\"", &format!("\"{contract}\""));
                assert_eq!(parse(&text), Err(line.to_owned()), "{tail}");
            }
        }
        assert!(parse(&format!("{TOML}{uses}")).is_ok());
    }

    #[test]
    fn intervals_of_jobs() {
        assert_eq!(every_seconds("15m"), Some(900));
        assert_eq!(every_seconds("1h"), Some(3_600));
        assert_eq!(every_seconds("2d"), Some(172_800));
        for bad in ["", "h", "0h", "-1h", "1.5h", "1w", "60", "1 h"] {
            assert_eq!(every_seconds(bad), None, "{bad}");
        }
    }

    fn package_with(schedule: &str) -> Result<Package, String> {
        let root = std::env::temp_dir().join(format!(
            "paseka-manifest-job-{}-{}",
            std::process::id(),
            sha2::Sha256::digest(schedule.as_bytes())[0]
        ));
        let dir = root.join("example");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(MANIFEST), format!("{TOML}\n{schedule}")).unwrap();
        let loaded = Package::load(&dir);
        let _ = fs::remove_dir_all(&root);
        loaded
    }

    #[test]
    fn a_job_is_every_and_a_write_tool_of_at_least_fifteen_minutes() {
        let job = package_with("[[schedule]]\nid = \"sync\"\nevery = \"1h\"\ntool = \"example_add\"\nquiet_hours = true\n")
            .unwrap();
        assert_eq!(
            job.jobs(),
            vec![Job {
                id: "sync".into(),
                tool: "example_add".into(),
                every: 3_600
            }]
        );
        assert_eq!(job.network(), ["example.invalid:443"]);
        assert_eq!(job.secrets(), Vec::<String>::new());
        let fast = package_with(
            "[[schedule]]\nid = \"sync\"\nevery = \"5m\"\ntool = \"example_add\"\nquiet_hours = true\n",
        );
        assert!(fast.unwrap_err().contains("at least 15m"));
        let read = package_with(
            "[[schedule]]\nid = \"sync\"\nevery = \"1h\"\ntool = \"example_day\"\nquiet_hours = true\n",
        );
        assert!(read.unwrap_err().contains("not a write tool"));
        // A reminder with a text is not a job: the hive's series carry it, not the host.
        let reminder = package_with("[[schedule]]\nid = \"ask\"\ncron = \"0 9 * * *\"\ntext_en = \"Hi\"\ntool = \"example_day\"\nquiet_hours = true\n")
            .unwrap();
        assert_eq!(reminder.jobs(), Vec::<Job>::new());
    }

    const EVENING: &str = "[[schedule]]\nid = \"evening\"\nevening = true\ntool = \"example_day\"\nquiet_hours = true\n";

    #[test]
    fn an_evening_schedule_names_one_read_tool_and_no_time() {
        let package = |schedule: &str| Package {
            dir: PathBuf::new(),
            manifest: parse(&format!("{TOML}\n{schedule}")).unwrap(),
        };
        assert_eq!(package(EVENING).evening_tool(), Some("example_day"));
        assert_eq!(package(EVENING).jobs(), Vec::<Job>::new());
        assert_eq!(check_schedules(&package(EVENING).manifest), Ok(()));
        let checked =
            |schedule: &str| check_schedules(&parse(&format!("{TOML}\n{schedule}")).unwrap());
        let refused = [
            (
                EVENING.replace("example_day", "example_add"),
                "schedule evening: evening tool example_add is not a read tool of the plugin",
            ),
            (
                EVENING.replace("tool = \"example_day\"\n", ""),
                "schedule evening: an evening schedule names its read tool in tool",
            ),
            (
                EVENING.replace("quiet_hours", "every = \"1h\"\nquiet_hours"),
                "schedule evening: an evening schedule takes no every",
            ),
            (
                EVENING.replace("quiet_hours", "cron = \"0 21 * * *\"\nquiet_hours"),
                "schedule evening: an evening schedule takes no cron",
            ),
            (
                EVENING.replace("quiet_hours", "text_en = \"Hi\"\nquiet_hours"),
                "schedule evening: an evening schedule takes no text",
            ),
            (
                format!(
                    "{EVENING}\n{}",
                    EVENING.replace("id = \"evening\"", "id = \"late\"")
                ),
                "schedule late: a plugin has one evening schedule, and evening is one",
            ),
        ];
        for (schedule, line) in refused {
            assert_eq!(checked(&schedule), Err(line.to_owned()), "{schedule}");
        }
        let connector =
            parse(&format!("{TOML}\n{EVENING}").replace("\"product\"", "\"connector\""));
        assert_eq!(
            check_schedules(&connector.unwrap()),
            Err("schedule evening: a connector has no evening schedule".to_owned())
        );
        let off = EVENING.replace("evening = true", "evening = false");
        assert_eq!(package(&off).evening_tool(), None);
    }
}
