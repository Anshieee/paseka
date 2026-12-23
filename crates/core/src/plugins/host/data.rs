//! The data types between the packages that write them and those that read them (ADR-0160
//! sections 2 and 3, ADR-0167 sections 2, 4.1, 4.2, 5 to 10): the host's event namespace `data`,
//! each record checked against its C12 type or its user type's schema, a routed type's readers,
//! the filing of a kept type into the data layer under the core's primary source with its change
//! events from `core`, the host's tools `data_query` and `data_correct`, the types of a writer
//! that are subscribed, the writers' replays, and the hint of a user type that looks like a core
//! type.

use std::time::Instant;

use paseka_contracts::generated::c12::{
    CallResult, CallResultType, DataCorrect, DataQuery, DataQueryResult, DataRecord, DataSource,
    DataType, EventOut, Meal, Op, PluginClass, Refusal, RefusalCode, RequestFace, Sleep, StepsDay,
    UserRecord, Weight, Workout,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use super::{DEADLINE, Host, answer, internal, is_day, lock, now, shaped};
use crate::plugins::layer::{self, Batch, Change, Correction, Query, Select, Time, UserType};
use crate::plugins::manifest::Package;
use crate::plugins::registry::{Due, Emitted};
use crate::plugins::run::{refusal, refused_call};

/// The prefix of the host's event namespace.
pub const NAMESPACE: &str = "data.";
/// The most records one `data.<type>` event carries.
pub const MAX_RECORDS: usize = 100;
/// The longest `source_ref` an audit line quotes.
const QUOTED_REF: usize = 120;
/// The listener of a writer's event of a type the layer keeps, and the emitter of its change
/// events.
pub const LAYER: &str = "core";
/// The tool of the layer's delivery in the outbox.
const FILE: &str = "file";
/// The host's tool that reads the layer.
pub const QUERY: &str = "data_query";
/// The host's tool by which the owner corrects or deletes a record of the layer.
pub const CORRECT: &str = "data_correct";
/// The longest owner's words a `weight` record carries, in characters.
const MAX_WORDS: usize = 2_000;

/// Whether event `name` is in the namespace `data`.
pub fn in_namespace(name: &str) -> bool {
    name.starts_with(NAMESPACE)
}

/// The core type `name`, none for any other name.
pub fn core_type(name: &str) -> Option<DataType> {
    serde_json::from_value(Value::from(name)).ok()
}

/// Whether `text` is an author: `^[a-z][a-z0-9-]{0,31}$`.
pub fn is_author(text: &str) -> bool {
    let b = text.as_bytes();
    b.first().is_some_and(u8::is_ascii_lowercase)
        && b.len() <= 32
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// The author and the `<type>` of a user type `x.<author>.<type>` (ADR-0167 section 9), none
/// for a name outside that grammar.
pub fn user_type(name: &str) -> Option<(&str, &str)> {
    let (author, ty) = name.strip_prefix("x.")?.split_once('.')?;
    (is_author(author) && is_key(ty, 32)).then_some((author, ty))
}

/// Whether `name` is a data type a manifest may name: a core type or a user type.
pub fn is_type(name: &str) -> bool {
    core_type(name).is_some() || user_type(name).is_some()
}

/// The type of event `name`, none outside the namespace or for a name that is neither a core
/// type nor a user type.
pub fn data_type(name: &str) -> Option<&str> {
    name.strip_prefix(NAMESPACE).filter(|ty| is_type(ty))
}

/// Whether records of `ty` are routed to their readers' tools rather than kept by the core
/// (ADR-0167 section 2).
pub fn delivered(ty: &str) -> bool {
    matches!(core_type(ty), Some(DataType::StepsDay | DataType::Workout))
}

/// The layer's type of the core type `ty` when the layer files it; none for a type routed to
/// its readers.
fn layered(ty: DataType) -> Option<layer::Type<'static>> {
    match ty {
        DataType::Weight => Some(layer::Type::Weight),
        DataType::Meal => Some(layer::Type::Meal),
        DataType::Sleep => Some(layer::Type::Sleep),
        DataType::StepsDay | DataType::Workout => None,
    }
}

/// Whether the layer keeps records of `ty`: a kept core type or a user type.
pub fn kept(ty: &str) -> bool {
    user_type(ty).is_some() || core_type(ty).and_then(layered).is_some()
}

/// The `(listener, tool)` pairs among the enabled `packages` that take `data.<ty>` of `emitter`:
/// a writer's event of a kept type goes to the layer alone, the layer's change event to the
/// readers with a tool, a routed type's event to the readers with a tool.
pub fn routes_among(packages: &[Package], emitter: &str, ty: &str) -> Vec<(String, String)> {
    if kept(ty) && emitter != LAYER {
        return vec![(LAYER.to_owned(), FILE.to_owned())];
    }
    readers_among(packages, ty)
}

/// The `(reader, tool)` pairs among the enabled `packages` whose `[[reads]]` of `ty` names a tool.
pub fn readers_among(packages: &[Package], ty: &str) -> Vec<(String, String)> {
    packages
        .iter()
        .flat_map(|p| {
            p.reads()
                .iter()
                .filter(move |r| r.r#type == ty)
                .filter_map(move |r| Some((p.name().to_owned(), r.tool.clone()?)))
        })
        .collect()
}

/// The other names of each core type (ADR-0167 section 9): its own, its reserved ones and the
/// names C12 lists for it.
const LOOKALIKES: [(&str, &[&str]); 7] = [
    ("weight", &["weight", "body_weight", "weigh_in", "mass"]),
    (
        "sleep",
        &["sleep", "nap", "night", "sleep_night", "bedtime"],
    ),
    ("meal", &["meal", "food", "food_log", "nutrition", "intake"]),
    ("steps_day", &["steps_day"]),
    ("workout", &["workout"]),
    ("heart_rate_day", &["heart_rate_day"]),
    ("kcal_burned_day", &["kcal_burned_day"]),
];

/// `name` without `_` and without a final `s`.
fn folded(name: &str) -> String {
    let joined: String = name.chars().filter(|c| *c != '_').collect();
    joined.strip_suffix('s').unwrap_or(&joined).to_owned()
}

/// The edit distance of `a` and `b`, in characters.
fn edits(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (row[j + 1] + 1)
                .min(row[j] + 1)
                .min(diagonal + usize::from(ca != *cb));
            diagonal = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

/// The core type the user type `name` looks like (ADR-0167 section 9): its `<type>` folded
/// equals a folded other name of the core type, or is at most 2 edits from one of at least 5
/// letters; none when it looks like none.
pub fn type_hint(name: &str) -> Option<&'static str> {
    let ty = folded(user_type(name)?.1);
    LOOKALIKES.iter().find_map(|(core, names)| {
        names
            .iter()
            .map(|n| folded(n))
            .any(|n| n == ty || (n.chars().count() >= 5 && edits(&ty, &n) <= 2))
            .then_some(*core)
    })
}

/// A type the layer keeps, a user type with its schema.
pub(super) enum Kept {
    /// A kept core type.
    Core(layer::Type<'static>),
    /// A user type.
    User(UserType),
}

impl Kept {
    /// The layer's type.
    pub(super) fn ty(&self) -> layer::Type<'_> {
        match self {
            Self::Core(ty) => *ty,
            Self::User(u) => layer::Type::User(u),
        }
    }
}

/// Whether `text` is a snake case key of at most `max` bytes: `^[a-z][a-z0-9_]{0,max-1}$`.
pub(crate) fn is_key(text: &str, max: usize) -> bool {
    let b = text.as_bytes();
    b.first().is_some_and(u8::is_ascii_lowercase)
        && b.len() <= max
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// Whether `text` is C12's `SourceRef` of the connector `emitter`.
fn is_source_ref(text: &str, emitter: &str) -> bool {
    let mut parts = text.splitn(3, ':');
    let (Some(connector), Some(what), Some(id)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    connector == emitter
        && is_key(what, 32)
        && (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

/// Whether `text` is RFC 3339 with seconds and its offset.
fn is_instant(text: &str) -> bool {
    let Some(rest) = text
        .get(..19)
        .filter(|head| shaped(head, "9999-99-99T99:99:99"))
        .map(|_| &text[19..])
    else {
        return false;
    };
    let rest = match rest.strip_prefix('.') {
        Some(fraction) => {
            let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
            if !(1..=9).contains(&digits) {
                return false;
            }
            &fraction[digits..]
        }
        None => rest,
    };
    rest == "Z" || shaped(rest, "+99:99") || shaped(rest, "-99:99")
}

/// Whether `n` is at least 0 with at most one decimal.
fn tenths(n: f64) -> bool {
    let scaled = n * 10.0;
    n.is_finite() && n >= 0.0 && (scaled.round() - scaled).abs() < 1e-6
}

/// `value` as `T`, `what` it should be, or why not in words that name a field and never a value.
fn typed<T: DeserializeOwned>(value: &Value, what: &str) -> Result<T, String> {
    serde_json::from_value(value.clone()).map_err(|e| {
        let message = e.to_string();
        // A type error quotes the value; a missing or unknown field names only the field.
        if message.starts_with("missing field") || message.starts_with("unknown field") {
            message
        } else {
            format!("not {what}: a field has the wrong type")
        }
    })
}

/// Checks one record of `ty` from `emitter` against its C12 type, `UserRecord` for a user type;
/// the reason names a field, not its value.
fn check_record(ty: &str, emitter: &str, record: &Value) -> Result<(), String> {
    let what = format!("a {ty} record");
    let (source_ref, day) = match core_type(ty) {
        None => {
            let r: UserRecord = typed(record, &what)?;
            (r.source_ref, r.day)
        }
        Some(DataType::StepsDay) => {
            let r: StepsDay = typed(record, &what)?;
            (r.source_ref, r.day)
        }
        Some(DataType::Workout) => {
            let r: Workout = typed(record, &what)?;
            if !is_key(&r.sport, 64) {
                return Err("sport is not a snake case key".to_owned());
            }
            if !(1..=64).contains(&r.source_type.chars().count()) {
                return Err("source_type is not 1 to 64 characters".to_owned());
            }
            if r.title
                .as_ref()
                .is_some_and(|t| !(1..=200).contains(&t.chars().count()))
            {
                return Err("title is not 1 to 200 characters".to_owned());
            }
            if !is_instant(&r.start) {
                return Err("start is not RFC 3339 with its offset".to_owned());
            }
            if !shaped(&r.start_local, "9999-99-99 99:99") {
                return Err("start_local is not YYYY-MM-DD HH:MM".to_owned());
            }
            if r.avg_hr == Some(0) {
                return Err("avg_hr is 0".to_owned());
            }
            (r.source_ref, r.day)
        }
        Some(DataType::Weight) => {
            let r: Weight = typed(record, &what)?;
            if !is_instant(&r.at) {
                return Err("at is not RFC 3339 with its offset".to_owned());
            }
            if !shaped(&r.at_local, "9999-99-99 99:99") {
                return Err("at_local is not YYYY-MM-DD HH:MM".to_owned());
            }
            if r.weight_g == 0 {
                return Err("weight_g is 0".to_owned());
            }
            if r.source_type.as_ref().is_some_and(|t| !is_key(t, 64)) {
                return Err("source_type is not a snake case key".to_owned());
            }
            if r.words
                .as_ref()
                .is_some_and(|w| !(1..=MAX_WORDS).contains(&w.chars().count()))
            {
                return Err(format!("words is not 1 to {MAX_WORDS} characters"));
            }
            (r.source_ref, r.day)
        }
        Some(DataType::Meal) => {
            let r: Meal = typed(record, &what)?;
            if !is_instant(&r.at) {
                return Err("at is not RFC 3339 with its offset".to_owned());
            }
            if !shaped(&r.at_local, "9999-99-99 99:99") {
                return Err("at_local is not YYYY-MM-DD HH:MM".to_owned());
            }
            let amounts = [
                ("energy_kcal", r.energy_kcal),
                ("protein_g", r.protein_g),
                ("fat_g", r.fat_g),
                ("carbs_g", r.carbs_g),
            ];
            if let Some((key, _)) = amounts.iter().find(|(_, n)| !tenths(*n)) {
                return Err(format!(
                    "{key} is not a number of at least 0 with one decimal"
                ));
            }
            (r.source_ref, r.day)
        }
        Some(DataType::Sleep) => {
            let r: Sleep = typed(record, &what)?;
            check_sleep(&r)?;
            (r.source_ref, r.day)
        }
    };
    if !is_source_ref(&source_ref, emitter) {
        return Err(format!("source_ref is not {emitter}:<what>:<id>"));
    }
    if !is_day(&day) {
        return Err("day is not YYYY-MM-DD".to_owned());
    }
    Ok(())
}

/// Checks a `sleep` record's time forms, `score` and `source_type`; the layer checks its interval.
fn check_sleep(r: &Sleep) -> Result<(), String> {
    for (key, at) in [("start", &r.start), ("end", &r.end)] {
        if !is_instant(at) {
            return Err(format!("{key} is not RFC 3339 with its offset"));
        }
    }
    for (key, local) in [("start_local", &r.start_local), ("end_local", &r.end_local)] {
        if !shaped(local, "9999-99-99 99:99") {
            return Err(format!("{key} is not YYYY-MM-DD HH:MM"));
        }
    }
    if r.score.is_some_and(|s| s > 100) {
        return Err("score is above 100".to_owned());
    }
    if r.source_type.as_ref().is_some_and(|t| !is_key(t, 64)) {
        return Err("source_type is not a snake case key".to_owned());
    }
    Ok(())
}

/// The `source_ref` of a record as an audit line quotes it.
fn quoted_ref(record: &Value) -> String {
    match record.get("source_ref").and_then(Value::as_str) {
        Some(text) => format!("{:?}", text.chars().take(QUOTED_REF).collect::<String>()),
        None => "without source_ref".to_owned(),
    }
}

impl Host {
    /// The layer's type `ty`: a kept core type, or a user type with the schema of the installed
    /// package that introduces it; none for a routed type or a user type no installed package
    /// introduces.
    ///
    /// # Errors
    /// The introducing package's schema cannot be read.
    pub(super) fn kept_type(&self, ty: &str) -> Result<Option<Kept>, String> {
        if user_type(ty).is_none() {
            return Ok(core_type(ty).and_then(layered).map(Kept::Core));
        }
        for package in self.packages() {
            if let Some(introduced) = package.introduced(ty) {
                let schema = package.type_schema(introduced)?;
                return Ok(Some(Kept::User(UserType {
                    name: ty.to_owned(),
                    schema,
                })));
            }
        }
        Ok(None)
    }

    /// The outbox payload of `event`, a `data.<type>` event of `package` from its run of `face`
    /// running `tool`, with only its valid records that the run may file; none when the event is
    /// dropped. Each drop is an audit line of the emitter naming the type and the record's
    /// `source_ref`.
    pub(super) fn data_payload(
        &self,
        package: &Package,
        event: &EventOut,
        face: RequestFace,
        tool: Option<&str>,
    ) -> Option<String> {
        let emitter = package.name();
        let name = &event.name;
        let Some(ty) = data_type(name) else {
            self.audit(
                emitter,
                &format!("dropped event {name}: C12 defines no such data type"),
            );
            return None;
        };
        if !package.writes().iter().any(|w| w.r#type == ty) {
            self.audit(
                emitter,
                &format!("dropped event {name}: {emitter} does not write {ty}"),
            );
            return None;
        }
        let kept = match self.kept_type(ty) {
            Ok(None) if user_type(ty).is_some() => {
                self.audit(
                    emitter,
                    &format!("dropped event {name}: no installed package introduces {ty}"),
                );
                return None;
            }
            Ok(kept) => kept,
            Err(e) => {
                self.audit(emitter, &format!("dropped event {name}: {e}"));
                return None;
            }
        };
        let records = match event.payload.get("records") {
            Some(Value::Array(records)) if (1..=MAX_RECORDS).contains(&records.len()) => records,
            _ => {
                self.audit(
                    emitter,
                    &format!("dropped event {name}: its payload is not 1 to {MAX_RECORDS} records"),
                );
                return None;
            }
        };
        let adds = match self.may_add(package, face, tool, ty, kept.as_ref()) {
            Ok(adds) => adds,
            Err(e) => {
                self.audit(emitter, &format!("dropped event {name}: {e}"));
                return None;
            }
        };
        let mut valid = Vec::with_capacity(records.len());
        for record in records {
            let checked = check_record(ty, emitter, record)
                .and_then(|()| match &kept {
                    Some(kept) => layer::check(kept.ty(), emitter, record),
                    None => Ok(()),
                })
                .and_then(|()| {
                    if adds || self.holds(kept.as_ref(), record)? {
                        Ok(())
                    } else {
                        Err(format!("a run of face {} adds no record", face.as_str()))
                    }
                });
            match checked {
                Ok(()) => valid.push(record.clone()),
                Err(why) => self.audit(
                    emitter,
                    &format!(
                        "dropped a {ty} record {} of {emitter}: {why}",
                        quoted_ref(record)
                    ),
                ),
            }
        }
        (!valid.is_empty()).then(|| json!({ "records": valid }).to_string())
    }

    /// Whether a run of `package` of `face` running `tool` may add new records of `ty` to what
    /// the layer holds (ADR-0177 section 8): a connector's run, a run of face `agent` or `client`,
    /// or the one-time first replay of a kept type.
    ///
    /// # Errors
    /// The layer cannot tell whether that replay is done.
    fn may_add(
        &self,
        package: &Package,
        face: RequestFace,
        tool: Option<&str>,
        ty: &str,
        kept: Option<&Kept>,
    ) -> Result<bool, String> {
        if package.manifest.class == PluginClass::Connector
            || matches!(face, RequestFace::Agent | RequestFace::Client)
        {
            return Ok(true);
        }
        let replay = package
            .writes()
            .iter()
            .find(|w| w.r#type == ty)
            .and_then(|w| w.replay.as_deref());
        match (kept, tool) {
            (Some(kept), Some(tool)) if replay == Some(tool) => lock(&self.layer)
                .marked(package.name(), kept.ty())
                .map(|marked| !marked)
                .map_err(|e| e.to_string()),
            _ => Ok(false),
        }
    }

    /// Whether the layer holds `record`'s `(type, source_ref)`; never for a routed type.
    ///
    /// # Errors
    /// A store error.
    fn holds(&self, kept: Option<&Kept>, record: &Value) -> Result<bool, String> {
        let (Some(kept), Some(source_ref)) =
            (kept, record.get("source_ref").and_then(Value::as_str))
        else {
            return Ok(false);
        };
        lock(&self.layer)
            .holds(kept.ty(), source_ref)
            .map_err(|e| e.to_string())
    }

    /// The `Request.subscribed` of a run of `package`: those of the types it writes that an enabled
    /// package reads, in manifest order; none for a package that writes none.
    pub(super) fn subscribed(&self, package: &Package) -> Option<Vec<String>> {
        if package.writes().is_empty() {
            return None;
        }
        let enabled = self.enabled_packages();
        let read = |ty: &str| {
            enabled
                .iter()
                .any(|p| p.reads().iter().any(|r| r.r#type == ty))
        };
        Some(
            package
                .writes()
                .iter()
                .map(|w| w.r#type.clone())
                .filter(|ty| read(ty))
                .collect(),
        )
    }

    /// The replays due when `package` is turned on, each with face `host` and `{type}`: for a
    /// routed type it reads with a tool, each enabled writer's; for a kept type it reads and no
    /// other enabled package reads, each enabled writer's; for a routed type it writes that an
    /// enabled package reads with a tool, its own. A failure is an audit line of the writer.
    pub(super) fn replay_for(&self, package: &Package, lang: &str) {
        let enabled = self.enabled_packages();
        let mut calls: Vec<(&Package, String, &str)> = Vec::new();
        for read in package.reads() {
            let ty = read.r#type.as_str();
            let due = if kept(ty) {
                // A later reader of a kept type queries the layer: no backfill.
                !enabled
                    .iter()
                    .any(|p| p.name() != package.name() && p.reads().iter().any(|r| r.r#type == ty))
            } else {
                read.tool.is_some()
            };
            if !due {
                continue;
            }
            for writer in &enabled {
                let replay = writer
                    .writes()
                    .iter()
                    .find(|w| w.r#type == ty)
                    .and_then(|w| w.replay.clone());
                if let Some(replay) = replay {
                    calls.push((writer, replay, ty));
                }
            }
        }
        for written in package.writes() {
            // A kept type's writer replays once on its first run, not on each enable.
            if let Some(replay) = &written.replay
                && !kept(&written.r#type)
                && !readers_among(&enabled, &written.r#type).is_empty()
            {
                calls.push((package, replay.clone(), &written.r#type));
            }
        }
        for (writer, tool, ty) in calls {
            self.replay(writer, &tool, ty, package.name(), lang);
        }
    }

    /// The one-time replay of each kept type `package` writes with a `replay` and has not
    /// replayed yet, after a run of its own that is not one of those replays.
    pub(super) fn first_replays(&self, package: &Package, tool: Option<&str>, lang: &str) {
        let kept: Vec<(&str, &str)> = package
            .writes()
            .iter()
            .filter(|w| kept(&w.r#type))
            .filter_map(|w| Some((w.r#type.as_str(), w.replay.as_deref()?)))
            .collect();
        if kept.is_empty() || kept.iter().any(|(_, replay)| Some(*replay) == tool) {
            return;
        }
        for (ty, replay) in kept {
            let marked = self.kept_type(ty).and_then(|layered| match layered {
                Some(layered) => lock(&self.layer)
                    .marked(package.name(), layered.ty())
                    .map(Some)
                    .map_err(|e| e.to_string()),
                // No installed package introduces it: its records would be dropped.
                None => Ok(None),
            });
            match marked {
                Ok(Some(false)) => {}
                Ok(Some(true) | None) => continue,
                Err(e) => {
                    self.audit(package.name(), &format!("first replay of {ty}: {e}"));
                    continue;
                }
            }
            self.replay(package, replay, ty, LAYER, lang);
        }
    }

    /// Calls `writer`'s replay `tool` of `ty` for `whom` with face `host`; its audit line says
    /// how it went. A successful replay of a kept type marks the writer's one-time replay done.
    fn replay(&self, writer: &Package, tool: &str, ty: &str, whom: &str, lang: &str) {
        let mut args = Map::new();
        args.insert("type".to_owned(), Value::from(ty));
        let outcome = self
            .invoke(
                writer,
                Op::Call,
                Some(tool),
                args,
                RequestFace::Host,
                None,
                None,
                lang,
                Instant::now() + DEADLINE,
                false,
            )
            .and_then(answer);
        let what = match outcome {
            Ok(_) => match self.mark_replayed(writer, ty) {
                Err(e) => format!("replay of {ty} for {whom}; its mark failed: {e}"),
                Ok(()) => format!("replay of {ty} for {whom}"),
            },
            Err(r) => format!("replay of {ty} for {whom} failed: {}", r.message),
        };
        self.audit(writer.name(), &what);
    }

    /// Marks `writer`'s one-time replay of `ty` done when the layer keeps `ty`.
    fn mark_replayed(&self, writer: &Package, ty: &str) -> Result<(), String> {
        match self.kept_type(ty)? {
            Some(layered) => lock(&self.layer)
                .mark(writer.name(), layered.ty(), now())
                .map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    /// Files the layer's delivery `due` of a writer's `data.<type>` event as one batch, then
    /// writes the change events of what it changed to the readers with a tool, at most
    /// [`MAX_RECORDS`] records each. Filing an event again changes nothing.
    pub(super) fn file(&self, due: &Due, now: i64) -> Result<(), Refusal> {
        let data_type = data_type(&due.name)
            .ok_or_else(|| internal(format!("{}: C12 defines no such data type", due.name)))?;
        let kept = self
            .kept_type(data_type)
            .map_err(internal)?
            .ok_or_else(|| internal(format!("the layer keeps no {data_type}")))?;
        let payload: Value = serde_json::from_slice(due.payload.as_bytes())
            .map_err(|e| internal(format!("event {}: payload: {e}", due.outbox_id)))?;
        let records = payload
            .get("records")
            .and_then(Value::as_array)
            .ok_or_else(|| internal(format!("event {}: no records", due.outbox_id)))?;
        let primary = self.primary_source().map_err(internal)?;
        let batch = Batch {
            ty: kept.ty(),
            writer: &due.emitter,
            records,
            primary: primary.as_deref(),
            now,
        };
        let filed = lock(&self.layer)
            .file(&batch)
            .map_err(|e| layer_refusal(&e))?;
        self.tell_readers(kept.ty(), &filed.changed, now)
    }

    /// Writes the change events `data.<type>` from `core` of the layer's records `changed` of
    /// `ty` to the enabled readers of `ty` with a tool, at most [`MAX_RECORDS`] records each.
    fn tell_readers(&self, ty: layer::Type<'_>, changed: &[i64], now: i64) -> Result<(), Refusal> {
        let listeners = readers_among(&self.enabled_packages(), ty.as_str());
        if changed.is_empty() || listeners.is_empty() {
            return Ok(());
        }
        let name = format!("{NAMESPACE}{}", ty.as_str());
        let mut payloads = Vec::new();
        for ids in changed.chunks(MAX_RECORDS) {
            let page = lock(&self.layer)
                .query(&Query {
                    ty,
                    select: Select::Ids(ids),
                    deleted: true,
                    after: None,
                    limit: ids.len(),
                })
                .map_err(|e| layer_refusal(&e))?;
            let records = page
                .records
                .into_iter()
                .map(data_record)
                .collect::<Result<Vec<_>, _>>()?;
            payloads.push(json!({ "records": records }).to_string());
        }
        let events: Vec<Emitted<'_>> = payloads
            .iter()
            .map(|payload| Emitted {
                emitter: LAYER,
                name: &name,
                day: None,
                payload,
                at: now,
                listeners: &listeners,
            })
            .collect();
        lock(&self.registry).emit_all(&events).map_err(internal)?;
        self.notify();
        Ok(())
    }

    /// The answer to `caller`'s `Call` of [`QUERY`]: a page of the layer's records of a type
    /// `caller` reads and the layer keeps.
    pub(super) fn data_query(&self, caller: &Package, args: &Map<String, Value>) -> CallResult {
        match self.query_page(caller, args) {
            Ok(result) => CallResult {
                r#type: CallResultType::Result,
                tool: QUERY.to_owned(),
                ok: true,
                result: Some(result),
                refusal: None,
            },
            Err(r) => refused_call(QUERY, r),
        }
    }

    fn query_page(&self, caller: &Package, args: &Map<String, Value>) -> Result<Value, Refusal> {
        let invalid = |what: String| refusal(RefusalCode::Invalid, format!("{QUERY}: {what}"));
        let q: DataQuery = serde_json::from_value(Value::Object(args.clone()))
            .map_err(|e| invalid(e.to_string()))?;
        let name = q.r#type.as_str();
        if !caller.reads().iter().any(|r| r.r#type == name) {
            return Err(refusal(
                RefusalCode::NotAllowed,
                format!("{QUERY}: {} does not read {name}", caller.name()),
            ));
        }
        if !kept(name) {
            return Err(invalid(format!(
                "{name} is delivered to its readers' tools, the core keeps none"
            )));
        }
        let signed =
            |n: u64| i64::try_from(n).map_err(|_| invalid("an id is too large".to_owned()));
        let ids = q
            .ids
            .as_deref()
            .map(|ids| {
                ids.iter()
                    .map(|id| signed(*id))
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;
        let select = match (q.from.as_deref(), q.to.as_deref(), ids.as_deref()) {
            (Some(from), Some(to), None) => Select::Days { from, to },
            (None, None, Some(ids)) => Select::Ids(ids),
            _ => return Err(invalid("give from and to, or ids".to_owned())),
        };
        let Some(kept) = self.kept_type(name).map_err(internal)? else {
            // No installed package introduces the user type: its writes were dropped.
            let none = DataQueryResult {
                records: Vec::new(),
                next: None,
            };
            return serde_json::to_value(none).map_err(|e| internal(e.to_string()));
        };
        let page = lock(&self.layer)
            .query(&Query {
                ty: kept.ty(),
                select,
                deleted: q.deleted.unwrap_or(false),
                after: q.after.map(signed).transpose()?,
                limit: usize::try_from(q.limit).unwrap_or(usize::MAX),
            })
            .map_err(|e| match e {
                layer::Error::Invalid(m) => invalid(m),
                other => layer_refusal(&other),
            })?;
        let result = DataQueryResult {
            records: page
                .records
                .into_iter()
                .map(data_record)
                .collect::<Result<_, _>>()?,
            next: page
                .next
                .map(|n| u64::try_from(n).map_err(|_| internal("a negative record id")))
                .transpose()?,
        };
        serde_json::to_value(result).map_err(|e| internal(e.to_string()))
    }

    /// The answer to `caller`'s `Call` of [`CORRECT`] from a run of `face`: the owner's
    /// correction or deletion of a layer's record of a type `caller` writes, then the change
    /// event to the type's readers with a tool.
    pub(super) fn data_correct(
        &self,
        caller: &Package,
        face: RequestFace,
        args: &Map<String, Value>,
    ) -> CallResult {
        match self.correct_record(caller, face, args) {
            Ok(result) => CallResult {
                r#type: CallResultType::Result,
                tool: CORRECT.to_owned(),
                ok: true,
                result: Some(result),
                refusal: None,
            },
            Err(r) => refused_call(CORRECT, r),
        }
    }

    fn correct_record(
        &self,
        caller: &Package,
        face: RequestFace,
        args: &Map<String, Value>,
    ) -> Result<Value, Refusal> {
        let invalid = |what: String| refusal(RefusalCode::Invalid, format!("{CORRECT}: {what}"));
        let c: DataCorrect = serde_json::from_value(Value::Object(args.clone()))
            .map_err(|e| invalid(e.to_string()))?;
        let name = c.r#type.as_str();
        if !caller.writes().iter().any(|w| w.r#type == name) {
            return Err(refusal(
                RefusalCode::NotAllowed,
                format!("{CORRECT}: {} does not write {name}", caller.name()),
            ));
        }
        if !matches!(face, RequestFace::Agent | RequestFace::Client) {
            return Err(refusal(
                RefusalCode::NotAllowed,
                format!(
                    "{CORRECT}: the owner corrects in a run of face agent or client, not {}",
                    face.as_str()
                ),
            ));
        }
        if !kept(name) {
            return Err(invalid(format!(
                "{name} is delivered to its readers' tools, the core keeps none"
            )));
        }
        let kept = self.kept_type(name).map_err(internal)?.ok_or_else(|| {
            refusal(
                RefusalCode::NotFound,
                format!("{CORRECT}: no installed package introduces {name}"),
            )
        })?;
        let given = [
            ("at", c.at.map(Value::from)),
            ("at_local", c.at_local.map(Value::from)),
            ("start", c.start.map(Value::from)),
            ("start_local", c.start_local.map(Value::from)),
            ("end", c.end.map(Value::from)),
            ("end_local", c.end_local.map(Value::from)),
            ("day", c.day.map(Value::from)),
            ("weight_g", c.weight_g.map(Value::from)),
            ("kind", c.kind.map(|k| Value::from(k.as_str()))),
            ("value", c.value.map(Value::Object)),
        ];
        let fields: Map<String, Value> = given
            .into_iter()
            .filter_map(|(key, v)| Some((key.to_owned(), v?)))
            .collect();
        let change = match (c.delete == Some(true), fields.is_empty()) {
            (true, true) => Change::Delete,
            (true, false) => return Err(invalid("delete takes no corrected field".to_owned())),
            (false, _) => Change::Set(&fields),
        };
        let signed =
            |n: u64| i64::try_from(n).map_err(|_| invalid("a number is too large".to_owned()));
        let at = now();
        let record = lock(&self.layer)
            .correct(&Correction {
                ty: kept.ty(),
                id: signed(c.id)?,
                revision: c.revision.map(signed).transpose()?,
                change,
                reason: &c.reason,
                now: at,
            })
            .map_err(|e| {
                let r = layer_refusal(&e);
                refusal(r.code, format!("{CORRECT}: {}", r.message))
            })?;
        self.tell_readers(kept.ty(), &[record.id], at)?;
        let answer = data_record(record)?;
        serde_json::to_value(answer).map_err(|e| internal(e.to_string()))
    }
}

/// The refusal of a layer error.
fn layer_refusal(e: &layer::Error) -> Refusal {
    let code = match e {
        layer::Error::Invalid(_) => RefusalCode::Invalid,
        layer::Error::NotFound(_) => RefusalCode::NotFound,
        layer::Error::Stale(_) => RefusalCode::Conflict,
        layer::Error::Store(_) => RefusalCode::Internal,
    };
    refusal(code, e.to_string())
}

/// The C12 `DataRecord` of the layer's record `r`.
fn data_record(r: layer::Record) -> Result<DataRecord, Refusal> {
    let unsigned =
        |n: i64| u64::try_from(n).map_err(|_| internal("a negative number in the layer"));
    let moment = |m: &layer::Moment| (Some(m.rfc3339()), Some(m.local.clone()));
    let ((at, at_local), (start, start_local), (end, end_local)) = match &r.time {
        Time::Instant(at) => (moment(at), (None, None), (None, None)),
        Time::Interval { start, end } => ((None, None), moment(start), moment(end)),
        Time::Day(_) => ((None, None), (None, None), (None, None)),
    };
    let sources = r
        .sources
        .into_iter()
        .map(|s| {
            let Value::Object(delivered) = s.delivered else {
                return Err(internal("a delivered record is not an object"));
            };
            Ok(DataSource {
                source: s.source,
                writer: s.writer,
                source_ref: s.source_ref,
                delivered,
                last_seen: unsigned(s.last_seen)?,
                removed: s.removed,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(DataRecord {
        id: unsigned(r.id)?,
        r#type: r.ty,
        revision: unsigned(r.revision)?,
        at,
        at_local,
        start,
        start_local,
        end,
        end_local,
        day: r.day,
        value: r.value,
        corrected: r.corrected,
        deleted: r.deleted,
        sources,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_names_of_the_namespace() {
        assert_eq!(data_type("data.workout"), Some("workout"));
        assert_eq!(data_type("data.steps_day"), Some("steps_day"));
        assert_eq!(data_type("data.weight"), Some("weight"));
        assert_eq!(data_type("data.sleep"), Some("sleep"));
        assert_eq!(data_type("data.heart_rate_day"), None);
        assert_eq!(data_type("garmin.day_synced"), None);
        assert!(in_namespace("data.sleep") && !in_namespace("database.saved"));
    }

    #[test]
    fn source_refs_belong_to_their_connector() {
        assert!(is_source_ref("watch:activity:90311", "watch"));
        assert!(is_source_ref("watch:steps:2026-01-14", "watch"));
        assert!(!is_source_ref("other:steps:2026-01-14", "watch"));
        assert!(!is_source_ref("watch:steps", "watch"));
        assert!(!is_source_ref("watch:Steps:1", "watch"));
        assert!(!is_source_ref("watch:steps:a b", "watch"));
        assert!(!is_source_ref("watch:steps:a:b", "watch"));
    }

    #[test]
    fn instants_carry_their_offset() {
        for good in [
            "2026-01-14T07:05:00+03:00",
            "2026-01-14T07:05:00Z",
            "2026-01-14T07:05:00.250-05:00",
        ] {
            assert!(is_instant(good), "{good}");
        }
        for bad in [
            "2026-01-14T07:05:00",
            "2026-01-14 07:05:00Z",
            "2026-01-14T07:05:00.+03:00",
            "2026-01-14T07:05Z",
            "",
        ] {
            assert!(!is_instant(bad), "{bad}");
        }
    }

    #[test]
    fn a_record_is_refused_naming_a_field_and_never_a_value() {
        let run = json!({
            "source_ref": "watch:activity:1", "sport": "running", "source_type": "running",
            "start": "2026-01-14T07:05:00+03:00", "start_local": "2026-01-14 07:05",
            "day": "2026-01-14", "duration_s": 1800
        });
        assert_eq!(check_record("workout", "watch", &run), Ok(()));
        let mut wrong = run.clone();
        wrong["duration_s"] = json!("secret words");
        let why = check_record("workout", "watch", &wrong).unwrap_err();
        assert!(!why.contains("secret"), "{why}");
        let mut missing = run.clone();
        missing.as_object_mut().unwrap().remove("source_ref");
        let why = check_record("workout", "watch", &missing).unwrap_err();
        assert!(why.contains("source_ref"), "{why}");
        let mut sport = run;
        sport["sport"] = json!("TrailRun");
        let why = check_record("workout", "watch", &sport).unwrap_err();
        assert!(why.starts_with("sport"), "{why}");
    }

    #[test]
    fn a_weight_carries_its_offset_and_whole_grams() {
        let weigh = json!({
            "source_ref": "scale:weight:41", "at": "2026-01-14T07:12:30+02:00",
            "at_local": "2026-01-14 07:12", "day": "2026-01-14", "weight_g": 78450,
            "source_type": "index_scale"
        });
        assert_eq!(check_record("weight", "scale", &weigh), Ok(()));
        let mut local = weigh.clone();
        local["at"] = json!("2026-01-14T07:12:30");
        let why = check_record("weight", "scale", &local).unwrap_err();
        assert!(why.starts_with("at "), "{why}");
        let mut zero = weigh.clone();
        zero["weight_g"] = json!(0);
        assert!(check_record("weight", "scale", &zero).is_err());
        let mut grams = weigh.clone();
        grams["weight_g"] = json!(78450.5);
        assert!(check_record("weight", "scale", &grams).is_err());
        let mut kind = weigh.clone();
        kind["source_type"] = json!("INDEX SCALE");
        let why = check_record("weight", "scale", &kind).unwrap_err();
        assert!(why.starts_with("source_type"), "{why}");
        assert!(check_record("weight", "other", &weigh).is_err());
    }
}
