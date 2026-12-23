//! The stored types (ADR-0167 sections 2, 4 and 9): each type's time form and value, the
//! record's own `day`, when a new path joins a record, what a record shows, and which fields the
//! owner may correct. A user type's form and fields come from its [`Schema`].

use serde_json::{Map, Value};

use crate::plugins::host::data::is_key;
use crate::plugins::host::{date_of_days, parse_hhmm};

/// The `source` of the owner's own entries: a `source_ref` whose `<what>` is `hand`.
pub const HAND: &str = "hand";
/// How far apart in time two paths of one weight may be.
const WEIGHT_JOIN_SECONDS: i64 = 3 * 3_600;
/// How far apart in grams two paths of one weight may be.
const WEIGHT_JOIN_GRAMS: i64 = 500;
/// The longest sleep interval.
const MAX_INTERVAL_SECONDS: i64 = 24 * 3_600;
/// The longest text of a user type's field or unit, in characters.
const MAX_TEXT: usize = 200;
/// The most fields a user type's schema declares.
const MAX_FIELDS: usize = 64;

/// The measures a sleep path may have; a path with none of them has no measures.
const SLEEP_MEASURES: [&str; 6] = ["asleep_s", "deep_s", "light_s", "rem_s", "awake_s", "score"];

/// A stored type: a core type, or a user type with its schema.
#[derive(Debug, Clone, Copy)]
pub enum Type<'a> {
    /// A weigh-in at an instant.
    Weight,
    /// A night or a nap over an interval.
    Sleep,
    /// A meal's totals at an instant, never merged.
    Meal,
    /// A user type `x.<author>.<type>`, never merged.
    User(&'a UserType),
}

impl<'a> Type<'a> {
    /// The type's C12 name.
    pub fn as_str(self) -> &'a str {
        match self {
            Self::Weight => "weight",
            Self::Sleep => "sleep",
            Self::Meal => "meal",
            Self::User(u) => &u.name,
        }
    }
}

/// A type is its name.
impl PartialEq for Type<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Type<'_> {}

/// A user type: its name `x.<author>.<type>` and the introducing package's schema.
#[derive(Debug, Clone, PartialEq)]
pub struct UserType {
    /// The name.
    pub name: String,
    /// The schema.
    pub schema: Schema,
}

/// The time form of a user type's records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// `at` and `at_local`.
    Instant,
    /// `start`, `start_local`, `end` and `end_local`.
    Interval,
    /// Only `day`.
    Day,
}

/// The value type of a user type's field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldType {
    /// A whole number.
    Integer,
    /// A number.
    Decimal,
    /// A text of at most `MAX_TEXT` characters.
    Text,
    /// True or false.
    Bool,
}

/// One field of a user type.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// The field's key.
    pub name: String,
    /// Its value type.
    pub ty: FieldType,
    /// Every record has it.
    pub required: bool,
    /// Its unit, if any.
    pub unit: Option<String>,
    /// The least number it may be.
    pub min: Option<f64>,
    /// The greatest number it may be.
    pub max: Option<f64>,
}

/// A user type's schema in its flat form (ADR-0167 section 9): `time` and `fields`.
#[derive(Debug, Clone, PartialEq)]
pub struct Schema {
    /// The time form.
    pub time: Form,
    /// The fields in the file's order.
    pub fields: Vec<Field>,
}

impl Schema {
    /// The schema of the JSON `text`, or one line naming what is wrong.
    ///
    /// # Errors
    /// Not an object of `time` and `fields`, an unknown key, a form or field type outside the
    /// flat form, a missing `required`, `min` or `max` on a text or bool or above each other, a
    /// unit that is not a text of 1 to 200 characters.
    pub fn parse(text: &str) -> Result<Self, String> {
        let doc: Value =
            serde_json::from_slice(text.as_bytes()).map_err(|_| "it is not JSON".to_owned())?;
        let doc = doc.as_object().ok_or("it is not an object")?;
        if let Some(key) = doc
            .keys()
            .find(|k| !matches!(k.as_str(), "time" | "fields"))
        {
            return Err(format!("{key} is not a key of the schema"));
        }
        let time = match doc.get("time").and_then(Value::as_str) {
            Some("instant") => Form::Instant,
            Some("interval") => Form::Interval,
            Some("day") => Form::Day,
            _ => return Err("time is not instant, interval or day".to_owned()),
        };
        let declared = doc
            .get("fields")
            .and_then(Value::as_object)
            .filter(|f| (1..=MAX_FIELDS).contains(&f.len()))
            .ok_or_else(|| format!("fields is not an object of 1 to {MAX_FIELDS} fields"))?;
        let fields = declared
            .iter()
            .map(|(name, field)| Field::parse(name, field))
            .collect::<Result<_, _>>()?;
        Ok(Self { time, fields })
    }

    fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// `value` checked against the fields: every required one, no other, each of its type
    /// within its range.
    fn value(&self, value: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        if let Some(key) = value.keys().find(|k| self.field(k).is_none()) {
            return Err(format!("{key} is not a field of the type"));
        }
        let mut out = Map::new();
        for f in &self.fields {
            match field(value, &f.name) {
                None if f.required => return Err(format!("{} is missing", f.name)),
                None => {}
                Some(v) => {
                    f.check(v)?;
                    out.insert(f.name.clone(), v.clone());
                }
            }
        }
        Ok(out)
    }
}

impl Field {
    fn parse(name: &str, field: &Value) -> Result<Self, String> {
        if !is_key(name, 32) {
            return Err(format!("field {name:?} is not a snake case key"));
        }
        let field = field
            .as_object()
            .ok_or_else(|| format!("field {name} is not an object"))?;
        if let Some(key) = field
            .keys()
            .find(|k| !matches!(k.as_str(), "type" | "required" | "unit" | "min" | "max"))
        {
            return Err(format!("field {name}: {key} is not a key of a field"));
        }
        let ty = match field.get("type").and_then(Value::as_str) {
            Some("integer") => FieldType::Integer,
            Some("decimal") => FieldType::Decimal,
            Some("text") => FieldType::Text,
            Some("bool") => FieldType::Bool,
            _ => {
                return Err(format!(
                    "field {name}: type is not integer, decimal, text or bool"
                ));
            }
        };
        let required = field
            .get("required")
            .and_then(Value::as_bool)
            .ok_or_else(|| format!("field {name}: required is not true or false"))?;
        let unit = match field.get("unit") {
            None => None,
            Some(v) => Some(
                v.as_str()
                    .filter(|u| (1..=MAX_TEXT).contains(&u.chars().count()))
                    .ok_or_else(|| {
                        format!("field {name}: unit is not a text of 1 to {MAX_TEXT} characters")
                    })?
                    .to_owned(),
            ),
        };
        let bound = |key: &str| match field.get(key) {
            None => Ok(None),
            Some(_) if !matches!(ty, FieldType::Integer | FieldType::Decimal) => Err(format!(
                "field {name}: {key} is only for an integer or a decimal"
            )),
            Some(v) => v
                .as_f64()
                .filter(|n| n.is_finite())
                .map(Some)
                .ok_or_else(|| format!("field {name}: {key} is not a number")),
        };
        let (min, max) = (bound("min")?, bound("max")?);
        if let (Some(lo), Some(hi)) = (min, max)
            && lo > hi
        {
            return Err(format!("field {name}: min is above max"));
        }
        Ok(Self {
            name: name.to_owned(),
            ty,
            required,
            unit,
            min,
            max,
        })
    }

    /// Checks one value of the field; the reason names the field, never the value.
    fn check(&self, v: &Value) -> Result<(), String> {
        let name = &self.name;
        let number = match self.ty {
            FieldType::Integer => Some(
                v.as_i64()
                    .and(v.as_f64())
                    .ok_or_else(|| format!("{name} is not an integer"))?,
            ),
            FieldType::Decimal => Some(
                v.as_f64()
                    .filter(|n| n.is_finite())
                    .ok_or_else(|| format!("{name} is not a number"))?,
            ),
            FieldType::Text => {
                let text = v.as_str().ok_or_else(|| format!("{name} is not a text"))?;
                if text.chars().count() > MAX_TEXT {
                    return Err(format!("{name} is longer than {MAX_TEXT} characters"));
                }
                None
            }
            FieldType::Bool => {
                if !v.is_boolean() {
                    return Err(format!("{name} is not true or false"));
                }
                None
            }
        };
        if let Some(n) = number
            && (self.min.is_some_and(|lo| n < lo) || self.max.is_some_and(|hi| n > hi))
        {
            return Err(format!("{name} is outside its min and max"));
        }
        Ok(())
    }
}

/// One moment: Unix seconds, its offset east of UTC in seconds and its local `YYYY-MM-DD HH:MM`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moment {
    /// Unix seconds.
    pub unix: i64,
    /// The offset from UTC in seconds, east positive.
    pub offset: i64,
    /// The local time `YYYY-MM-DD HH:MM`.
    pub local: String,
}

impl Moment {
    /// RFC 3339 with seconds and the offset.
    pub fn rfc3339(&self) -> String {
        let local = self.unix + self.offset;
        let secs = local.rem_euclid(86_400);
        let sign = if self.offset < 0 { '-' } else { '+' };
        let off = self.offset.abs() / 60;
        format!(
            "{}T{:02}:{:02}:{:02}{sign}{:02}:{:02}",
            date_of_days(local.div_euclid(86_400)),
            secs / 3_600,
            secs % 3_600 / 60,
            secs % 60,
            off / 60,
            off % 60
        )
    }
}

/// A record's time in its type's form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Time {
    /// `at` and `at_local`.
    Instant(Moment),
    /// `start`, `start_local`, `end` and `end_local`.
    Interval {
        /// The start.
        start: Moment,
        /// The end, after the start and at most 24 hours later.
        end: Moment,
    },
    /// Only the day `YYYY-MM-DD` of a user type of the form `day`.
    Day(String),
}

/// What a record shows: its time and its value.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Shown {
    pub(super) time: Time,
    pub(super) value: Map<String, Value>,
}

/// One live path of a record as the rules read it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Path {
    pub(super) source: String,
    pub(super) shown: Shown,
}

/// Days since the epoch of `YYYY-MM-DD`.
fn date(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let number = |range: std::ops::Range<usize>| {
        let part = text.get(range)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse::<i64>().ok())?
    };
    let (y, m, d) = (number(0..4)?, number(5..7)?, number(8..10)?);
    ((1..=12).contains(&m) && (1..=paseka_civil::month_len(y, m)).contains(&d))
        .then(|| paseka_civil::days_from_civil(y, m, d))
}

/// Whether `text` is a date `YYYY-MM-DD`.
pub(in crate::plugins) fn is_date(text: &str) -> bool {
    date(text).is_some()
}

/// Days since the epoch of the date `YYYY-MM-DD`; none when `text` is not one.
pub(in crate::plugins) fn date_days(text: &str) -> Option<i64> {
    date(text)
}

/// Local seconds since the epoch of `YYYY-MM-DD HH:MM`.
fn local_seconds(text: &str) -> Option<i64> {
    if text.len() != 16 || text.as_bytes()[10] != b' ' {
        return None;
    }
    let days = date(text.get(..10)?)?;
    let minutes = parse_hhmm(text.get(11..)?)?;
    Some(days * 86_400 + i64::from(minutes) * 60)
}

/// Unix seconds and offset of RFC 3339 with seconds and its offset; a fraction is dropped.
fn instant(text: &str) -> Option<(i64, i64)> {
    if text.as_bytes().get(10) != Some(&b'T') || text.as_bytes().get(16) != Some(&b':') {
        return None;
    }
    let days = date(text.get(..10)?)?;
    let minutes = parse_hhmm(text.get(11..16)?)?;
    let seconds = text.get(17..19)?;
    if !seconds.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let seconds: i64 = seconds.parse().ok().filter(|s| *s < 60)?;
    let mut rest = text.get(19..)?;
    if let Some(fraction) = rest.strip_prefix('.') {
        let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=9).contains(&digits) {
            return None;
        }
        rest = &fraction[digits..];
    }
    let offset = if rest == "Z" {
        0
    } else {
        let sign = match rest.as_bytes().first()? {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        sign * i64::from(parse_hhmm(rest.get(1..)?)?) * 60
    };
    let local = days * 86_400 + i64::from(minutes) * 60 + seconds;
    Some((local - offset, offset))
}

/// The moment of the fields `key` and `<key>_local` of `record`.
fn moment(record: &Map<String, Value>, key: &str) -> Result<Moment, String> {
    let (unix, offset) = record
        .get(key)
        .and_then(Value::as_str)
        .and_then(instant)
        .ok_or_else(|| format!("{key} is not RFC 3339 with seconds and its offset"))?;
    let local_key = format!("{key}_local");
    let local = record
        .get(&local_key)
        .and_then(Value::as_str)
        .filter(|l| local_seconds(l).is_some())
        .ok_or_else(|| format!("{local_key} is not YYYY-MM-DD HH:MM"))?;
    Ok(Moment {
        unix,
        offset,
        local: local.to_owned(),
    })
}

/// The time fields of each form.
const FORM_KEYS: [(Form, &[&str]); 3] = [
    (Form::Instant, &["at", "at_local"]),
    (
        Form::Interval,
        &["start", "start_local", "end", "end_local"],
    ),
    (Form::Day, &["day"]),
];

/// The time of `record` in the form `form`.
fn time_of(form: Form, record: &Map<String, Value>) -> Result<Time, String> {
    match form {
        Form::Instant => Ok(Time::Instant(moment(record, "at")?)),
        Form::Interval => interval(moment(record, "start")?, moment(record, "end")?),
        Form::Day => record
            .get("day")
            .and_then(Value::as_str)
            .filter(|d| is_date(d))
            .map(|d| Time::Day(d.to_owned()))
            .ok_or_else(|| "day is not YYYY-MM-DD".to_owned()),
    }
}

/// The time of `record` in the form of `ty`; a user type's record has no time field of another
/// form.
fn time(ty: Type, record: &Map<String, Value>) -> Result<Time, String> {
    match ty {
        Type::Weight | Type::Meal => time_of(Form::Instant, record),
        Type::Sleep => time_of(Form::Interval, record),
        Type::User(u) => {
            let form = u.schema.time;
            let foreign = FORM_KEYS
                .iter()
                .filter(|(f, _)| *f != form && *f != Form::Day)
                .flat_map(|(_, keys)| keys.iter())
                .find(|k| record.contains_key(**k));
            if let Some(key) = foreign {
                return Err(format!("{key} is not a time field of {}", u.name));
            }
            time_of(form, record)
        }
    }
}

fn interval(start: Moment, end: Moment) -> Result<Time, String> {
    if end.unix <= start.unix {
        return Err("end is not after start".to_owned());
    }
    if end.unix - start.unix > MAX_INTERVAL_SECONDS {
        return Err("end is more than 24 hours after start".to_owned());
    }
    Ok(Time::Interval { start, end })
}

/// The field `key` of `record`, absent when missing or null.
fn field<'a>(record: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    record.get(key).filter(|v| !v.is_null())
}

/// Copies the integer `key` within `range` into `value`; `required` refuses its absence.
fn integer(
    record: &Map<String, Value>,
    key: &str,
    range: std::ops::RangeInclusive<i64>,
    required: bool,
    value: &mut Map<String, Value>,
) -> Result<(), String> {
    match field(record, key) {
        None if required => Err(format!("{key} is missing")),
        None => Ok(()),
        Some(v) => {
            let n = v.as_i64().filter(|n| range.contains(n)).ok_or_else(|| {
                format!(
                    "{key} is not an integer from {} to {}",
                    range.start(),
                    range.end()
                )
            })?;
            value.insert(key.to_owned(), Value::from(n));
            Ok(())
        }
    }
}

/// Copies the optional text `source_type` into `value`.
fn source_type(record: &Map<String, Value>, value: &mut Map<String, Value>) -> Result<(), String> {
    if let Some(v) = field(record, "source_type") {
        let text = v.as_str().ok_or("source_type is not text")?;
        value.insert("source_type".to_owned(), Value::from(text));
    }
    Ok(())
}

/// The value of `record` in the form of `ty`: only the type's value fields.
fn value(ty: Type, record: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let mut value = Map::new();
    match ty {
        Type::Weight => {
            integer(record, "weight_g", 1..=i64::MAX, true, &mut value)?;
            source_type(record, &mut value)?;
        }
        Type::Sleep => {
            let kind = field(record, "kind")
                .and_then(Value::as_str)
                .filter(|k| matches!(*k, "night" | "nap"))
                .ok_or("kind is not night or nap")?;
            value.insert("kind".to_owned(), Value::from(kind));
            for key in ["asleep_s", "deep_s", "light_s", "rem_s", "awake_s"] {
                integer(record, key, 0..=MAX_INTERVAL_SECONDS, false, &mut value)?;
            }
            integer(record, "score", 0..=100, false, &mut value)?;
            source_type(record, &mut value)?;
        }
        Type::Meal => {
            for key in ["energy_kcal", "protein_g", "fat_g", "carbs_g"] {
                let n = field(record, key)
                    .filter(|v| v.as_f64().is_some_and(|n| n.is_finite() && n >= 0.0))
                    .ok_or_else(|| format!("{key} is not a number of at least 0"))?;
                value.insert(key.to_owned(), n.clone());
            }
            let estimate = field(record, "estimate")
                .filter(|v| v.is_boolean())
                .ok_or("estimate is not true or false")?;
            value.insert("estimate".to_owned(), estimate.clone());
        }
        Type::User(u) => {
            let given = record
                .get("value")
                .and_then(Value::as_object)
                .ok_or("value is not an object")?;
            value = u.schema.value(given)?;
        }
    }
    Ok(value)
}

/// The time and value of a delivered record of `ty`, or why not in words that name a field and
/// never a value.
pub(super) fn parse(ty: Type, record: &Map<String, Value>) -> Result<Shown, String> {
    Ok(Shown {
        time: time(ty, record)?,
        value: value(ty, record)?,
    })
}

/// The record's own `day`: the logical day of `at_local` under `day_start` (seconds after
/// midnight) for an instant, the local date of `end_local` for an interval, the day itself for
/// the form `day`.
pub(super) fn day(time: &Time, day_start: i64) -> Result<String, String> {
    let (local, shift) = match time {
        Time::Instant(at) => (&at.local, day_start),
        Time::Interval { end, .. } => (&end.local, 0),
        Time::Day(day) => return Ok(day.clone()),
    };
    let seconds = local_seconds(local).ok_or("a local time is not YYYY-MM-DD HH:MM")?;
    Ok(date_of_days((seconds - shift).div_euclid(86_400)))
}

/// The Unix range a record must touch to be a candidate for a new path at `time`, none for a
/// type that never merges.
pub(super) fn reach(ty: Type, time: &Time) -> Option<(i64, i64)> {
    match (ty, time) {
        (Type::Weight, Time::Instant(at)) => {
            Some((at.unix - WEIGHT_JOIN_SECONDS, at.unix + WEIGHT_JOIN_SECONDS))
        }
        (Type::Sleep, Time::Interval { start, end }) => Some((start.unix, end.unix)),
        _ => None,
    }
}

fn grams(value: &Map<String, Value>) -> Option<i64> {
    value.get("weight_g").and_then(Value::as_i64)
}

fn kind(value: &Map<String, Value>) -> Option<&str> {
    value.get("kind").and_then(Value::as_str)
}

/// How well a new path `path` fits record `record` under the rule of `ty`, lower nearer; none
/// when it does not join.
pub(super) fn fit(ty: Type, path: &Shown, record: &Shown) -> Option<i64> {
    match (ty, &path.time, &record.time) {
        (Type::Weight, Time::Instant(a), Time::Instant(b)) => {
            let apart = (a.unix - b.unix).abs();
            let grams_apart = (grams(&path.value)? - grams(&record.value)?).abs();
            (apart <= WEIGHT_JOIN_SECONDS && grams_apart <= WEIGHT_JOIN_GRAMS).then_some(apart)
        }
        (
            Type::Sleep,
            Time::Interval { start: s1, end: e1 },
            Time::Interval { start: s2, end: e2 },
        ) => {
            if kind(&path.value)? != kind(&record.value)? {
                return None;
            }
            let overlap = e1.unix.min(e2.unix) - s1.unix.max(s2.unix);
            let shorter = (e1.unix - s1.unix).min(e2.unix - s2.unix);
            (overlap > 0 && overlap * 2 >= shorter).then_some(-overlap)
        }
        _ => None,
    }
}

/// The first of `paths` from `source`.
fn of<'a>(paths: &'a [Path], source: Option<&str>) -> Option<&'a Path> {
    source.and_then(|name| paths.iter().find(|p| p.source == name))
}

/// The first connector's path among `paths`.
fn connector(paths: &[Path]) -> Option<&Path> {
    paths.iter().find(|p| p.source != HAND)
}

fn has_measures(p: &Path) -> bool {
    SLEEP_MEASURES
        .iter()
        .any(|k| p.shown.value.contains_key(*k))
}

/// What a record of `ty` shows from its live `paths` in link order under the `primary` source,
/// with the owner's correction `owner` when the record is corrected; none when nothing is left
/// to show.
pub(super) fn shown(
    ty: Type,
    paths: &[Path],
    primary: Option<&str>,
    owner: Option<&Shown>,
) -> Option<Shown> {
    match ty {
        Type::Weight => owner.cloned().or_else(|| {
            of(paths, primary)
                .or_else(|| connector(paths))
                .or_else(|| paths.first())
                .map(|p| p.shown.clone())
        }),
        Type::Sleep => {
            let interval = match owner {
                Some(o) => o,
                None => {
                    &of(paths, Some(HAND))
                        .or_else(|| of(paths, primary))
                        .or_else(|| connector(paths))?
                        .shown
                }
            };
            let (time, kind) = (interval.time.clone(), interval.value.get("kind").cloned());
            let mut value = Map::new();
            if let Some(kind) = kind {
                value.insert("kind".to_owned(), kind);
            }
            let measured = of(paths, primary)
                .filter(|p| p.source != HAND && has_measures(p))
                .or_else(|| paths.iter().find(|p| p.source != HAND && has_measures(p)));
            if let Some(p) = measured {
                for key in SLEEP_MEASURES.iter().chain(&["source_type"]) {
                    if let Some(v) = p.shown.value.get(*key) {
                        value.insert((*key).to_owned(), v.clone());
                    }
                }
            }
            Some(Shown { time, value })
        }
        Type::Meal | Type::User(_) => owner
            .cloned()
            .or_else(|| paths.first().map(|p| p.shown.clone())),
    }
}

/// `current` with the owner's `fields` set: for weight `at` with `at_local` and `weight_g`; for
/// sleep `start` with `start_local`, `end` with `end_local` and `kind`; for a user type the time
/// fields of its form and `value`, the given value fields over the current ones, checked against
/// its schema. A meal is corrected by its writer, never here.
pub(super) fn correct(
    ty: Type,
    current: &Shown,
    fields: &Map<String, Value>,
) -> Result<Shown, String> {
    if fields.is_empty() {
        return Err("a correction names a field".to_owned());
    }
    let allowed: &[&str] = match ty {
        Type::Weight => &["at", "at_local", "weight_g"],
        Type::Sleep => &["start", "start_local", "end", "end_local", "kind"],
        Type::Meal => return Err("a meal is corrected by its writer".to_owned()),
        Type::User(_) => &[
            "at",
            "at_local",
            "start",
            "start_local",
            "end",
            "end_local",
            "day",
            "value",
        ],
    };
    if let Some(key) = fields.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(format!("{key} cannot be corrected"));
    }
    let mut next = current.clone();
    let given =
        |key: &str| fields.contains_key(key) || fields.contains_key(&format!("{key}_local"));
    match (ty, &mut next.time) {
        (Type::Weight, Time::Instant(at)) => {
            if given("at") {
                *at = moment(fields, "at")?;
            }
            let mut value = Map::new();
            integer(fields, "weight_g", 1..=i64::MAX, false, &mut value)?;
            next.value.extend(value);
        }
        (Type::Sleep, Time::Interval { start, end }) => {
            let start = if given("start") {
                moment(fields, "start")?
            } else {
                start.clone()
            };
            let end = if given("end") {
                moment(fields, "end")?
            } else {
                end.clone()
            };
            next.time = interval(start, end)?;
            if let Some(v) = fields.get("kind") {
                let kind = v
                    .as_str()
                    .filter(|k| matches!(*k, "night" | "nap"))
                    .ok_or("kind is not night or nap")?;
                next.value.insert("kind".to_owned(), Value::from(kind));
            }
        }
        (Type::User(u), _) => return correct_user(u, current, fields),
        _ => return Err(format!("a {} record has the wrong time form", ty.as_str())),
    }
    Ok(next)
}

/// `current` of user type `u` with the owner's time fields of its form and value fields set.
fn correct_user(
    u: &UserType,
    current: &Shown,
    fields: &Map<String, Value>,
) -> Result<Shown, String> {
    let mut given = super::time_json(&current.time);
    if let Time::Day(day) = &current.time {
        given.insert("day".to_owned(), Value::from(day.as_str()));
    }
    for (key, v) in fields.iter().filter(|(k, _)| *k != "value") {
        if !given.contains_key(key) {
            return Err(format!("{key} is not a time field of {}", u.name));
        }
        given.insert(key.clone(), v.clone());
    }
    let mut value = current.value.clone();
    if let Some(v) = fields.get("value") {
        let set = v.as_object().ok_or("value is not an object")?;
        value.extend(set.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    given.insert("value".to_owned(), Value::Object(value));
    parse(Type::User(u), &given)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_read_their_offset_and_print_back() {
        assert_eq!(instant("1970-01-01T02:00:00+02:00"), Some((0, 7_200)));
        assert_eq!(
            instant("1970-01-01T00:00:01.250-01:00"),
            Some((3_601, -3_600))
        );
        for bad in [
            "1970-01-01 00:00:00Z",
            "1970-01-01T00:00:00",
            "1970-02-30T00:00:00Z",
            "1970-01-01T00:00:00.Z",
        ] {
            assert_eq!(instant(bad), None, "{bad}");
        }
        let m = Moment {
            unix: 0,
            offset: -9_000,
            local: String::new(),
        };
        assert_eq!(m.rfc3339(), "1969-12-31T21:30:00-02:30");
    }

    #[test]
    fn an_instant_belongs_to_its_logical_day() {
        let at = |local: &str| {
            Time::Instant(Moment {
                unix: 0,
                offset: 0,
                local: local.to_owned(),
            })
        };
        assert_eq!(
            day(&at("2026-03-02 03:59"), 4 * 3_600).unwrap(),
            "2026-03-01"
        );
        assert_eq!(
            day(&at("2026-03-02 04:00"), 4 * 3_600).unwrap(),
            "2026-03-02"
        );
    }
}
