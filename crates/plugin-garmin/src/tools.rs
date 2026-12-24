//! The tools of the garmin connector (ADR-0151, ADR-0160): the request's context, refusals, the
//! dispatch, the status for the settings page, «sync now», the history's preview and import, its question on "Waiting
//! for you", and the replay of the stored records as `data.<type>` events.

use paseka_contracts::generated::c12::{DataType, EventOut, RefusalCode};
use paseka_https::Https;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};

use crate::data::{self, Pick};
use crate::garmin::{Activity, Trouble};
use crate::sync::{self, Fetched, Found, Source};
use crate::time::{date, local_at, parse_date};
use crate::{KEY_SECRET, garmin};

/// A refusal: its C12 code and one line for the reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail {
    /// The code.
    pub code: RefusalCode,
    /// The reason.
    pub message: String,
}

/// An `invalid` refusal.
pub fn invalid(message: impl Into<String>) -> Fail {
    Fail {
        code: RefusalCode::Invalid,
        message: message.into(),
    }
}

/// An `internal` refusal.
pub fn internal(message: impl Into<String>) -> Fail {
    Fail {
        code: RefusalCode::Internal,
        message: message.into(),
    }
}

impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Self {
        internal(format!("store: {e}"))
    }
}

/// The request's clock, day, language, key and broker as a tool sees them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ctx {
    /// The host's time, Unix seconds.
    pub now: i64,
    /// The owner's UTC offset at `now`, seconds.
    pub offset: i64,
    /// The day boundary, seconds after midnight.
    pub day_start: i64,
    /// The logical day of `now`.
    pub day: String,
    /// Whether the answer's texts are Russian.
    pub ru: bool,
    /// The owner's Personal API key from the stash, when saved.
    pub key: Option<String>,
    /// Days back the steps' history, a type's first history read and a gap fill reach (the
    /// owner's setting).
    pub history_days: i64,
    /// Whether the sync and the history read the owner's weigh-ins (the setting `weight`, on by
    /// default, ADR-0165).
    pub weight: bool,
    /// The written types an enabled package reads (`Request.subscribed`); none when the host sent
    /// none.
    pub subscribed: Option<Vec<DataType>>,
    /// The run's broker socket, when the host gave one.
    pub broker: Option<String>,
    /// The plugin's state directory (its `import/` holds files to import).
    pub store: String,
    /// The package's `locale.json`: a text by key, `{en, ru}`; empty when the package has none.
    pub words: Map<String, Value>,
}

impl Ctx {
    fn say(&self, ru: &str, en: &str) -> String {
        (if self.ru { ru } else { en }).to_owned()
    }

    /// The text of `key` from the package's `locale.json` in the asked language, else `en`.
    fn word(&self, key: &str, en: &str) -> String {
        self.word_in(key, self.ru, en)
    }

    /// The text of `key` from the package's `locale.json` in Russian when `ru`, else `en`.
    fn word_in(&self, key: &str, ru: bool, en: &str) -> String {
        let lang = if ru { "ru" } else { "en" };
        self.words
            .get(key)
            .and_then(|t| t.get(lang))
            .and_then(Value::as_str)
            .unwrap_or(en)
            .to_owned()
    }
}

/// How a run reaches the network: the broker's socket path to a client.
pub type Connect<'a> = dyn FnMut(&str) -> Result<Box<dyn Https>, String> + 'a;

type Answer = (Value, Vec<EventOut>);
/// The sync row: last try, last success, trouble code and the history's state.
type SyncRow = (Option<i64>, Option<i64>, Option<String>, Option<String>);

/// Runs `tool` with `args`.
///
/// # Errors
/// An unknown tool, invalid arguments, or a store error.
pub fn call(
    conn: &mut Connection,
    ctx: &Ctx,
    tool: &str,
    args: &Map<String, Value>,
    connect: &mut Connect<'_>,
) -> Result<Answer, Fail> {
    match tool {
        "garmin_status" => Ok((status(conn, ctx)?, Vec::new())),
        "garmin_sync" => sync_now(conn, ctx, args, connect),
        "garmin_history" => history(conn, ctx, args, connect),
        "garmin_waiting" => waiting(conn, ctx, args, connect),
        "garmin_replay" => replay(conn, args),
        other => Err(Fail {
            code: RefusalCode::UnknownTool,
            message: format!("garmin has no tool {other}"),
        }),
    }
}

/// The types a run that fetches asks Garmin for: the subscribed ones, weight only while the
/// setting `weight` is on (ADR-0167 section 8).
fn wanted(ctx: &Ctx) -> Result<Vec<DataType>, Fail> {
    let subscribed = ctx
        .subscribed
        .as_ref()
        .ok_or_else(|| invalid("a run that fetches needs the request's subscribed"))?;
    Ok(subscribed
        .iter()
        .copied()
        .filter(|ty| match ty {
            DataType::StepsDay | DataType::Workout | DataType::Sleep => true,
            DataType::Weight => ctx.weight,
            DataType::Meal => false,
        })
        .collect())
}

/// The first day a sync reads of a type and whether that read is its history: the history
/// (`history_days` back) once the owner imported theirs, else the span from `span_from`, widened
/// back to the last fetched day but no further than `history_days`. That day is read again: Garmin
/// may have added to it after its last sync, and the stores upsert by day.
fn reach(
    state: Fetched,
    imported: bool,
    span_from: i64,
    today: i64,
    history_days: i64,
) -> (i64, bool) {
    let oldest = today - history_days + 1;
    if imported && !state.history_read {
        return (span_from.min(oldest), true);
    }
    let from = state
        .last_day
        .map_or(span_from, |last| span_from.min(last.max(oldest)));
    (from, false)
}

/// The client and the key of a run that goes to Garmin.
fn client(ctx: &Ctx, connect: &mut Connect<'_>) -> Result<(Box<dyn Https>, String), Trouble> {
    let key = ctx.key.clone().ok_or(Trouble::NoKey)?;
    let path = ctx.broker.as_deref().ok_or(Trouble::NoNetwork)?;
    let https = connect(path).map_err(Trouble::Failed)?;
    Ok((https, key))
}

/// The owner's words for `trouble`.
fn words(ctx: &Ctx, trouble: &Trouble) -> String {
    match trouble {
        Trouble::NoKey => ctx.say(
            &format!(
                "Нет ключа Garmin. Создайте ключ Personal API в Garmin Connect (Настройки → Personal API, connect.garmin.com/app/settings/personalApiToken) и отправьте боту /secret: имя {KEY_SECRET}, значение — ключ."
            ),
            &format!(
                "No Garmin key. Create a Personal API key in Garmin Connect (connect.garmin.com/app/settings/personalApiToken) and send the bot /secret: name {KEY_SECRET}, value the key."
            ),
        ),
        Trouble::NoNetwork => ctx.say(
            "Сервер не дал плагину сеть (нет брокера); обновите Пасеку.",
            "The server gave the plugin no network (no broker); update Paseka.",
        ),
        Trouble::KeyRefused => ctx.say(
            "Garmin не принял ключ: он истёк, удалён или введён с ошибкой. Создайте новый в Garmin Connect и сохраните его через /secret.",
            "Garmin refused the key: it expired, was deleted or mistyped. Create a new one in Garmin Connect and save it with /secret.",
        ),
        Trouble::RateLimited => ctx.say(
            "Garmin просит подождать (слишком много запросов); следующая попытка через час.",
            "Garmin asks to wait (too many requests); the next try is in an hour.",
        ),
        Trouble::Failed(detail) => ctx.say(
            &format!("Garmin недоступен: {detail}"),
            &format!("Garmin is unreachable: {detail}"),
        ),
    }
}

/// The answer of a try that failed: recorded for the status, answered as `synced: false`.
fn failed(conn: &Connection, ctx: &Ctx, trouble: &Trouble) -> Result<Answer, Fail> {
    sync::record(conn, ctx.now, Some(trouble)).map_err(internal)?;
    Ok((
        json!({"synced": false, "trouble": trouble.code(), "message": words(ctx, trouble)}),
        Vec::new(),
    ))
}

/// `garmin_sync`: the last days (3 by default, at most 14) of the wanted types from Garmin, each
/// widened by [`reach`]; the hourly job calls it. The first sync that succeeds opens the history's
/// question with its preview.
fn sync_now(
    conn: &mut Connection,
    ctx: &Ctx,
    args: &Map<String, Value>,
    connect: &mut Connect<'_>,
) -> Result<Answer, Fail> {
    let days = match args.get("days") {
        None | Some(Value::Null) => sync::RECENT_DAYS,
        Some(v) => v
            .as_i64()
            .filter(|d| (1..=sync::MAX_SYNC_DAYS).contains(d))
            .ok_or_else(|| invalid("days is 1 to 14"))?,
    };
    let today = parse_date(&ctx.day).ok_or_else(|| invalid("context.day"))?;
    let wanted = wanted(ctx)?;
    let mut found = Found::default();
    let mut asked = false;
    if !wanted.is_empty() {
        let (mut https, key) = match client(ctx, connect) {
            Ok(pair) => pair,
            Err(t) => return failed(conn, ctx, &t),
        };
        let mut source = Source {
            https: https.as_mut(),
            key: &key,
        };
        let tx = conn.transaction()?;
        let history: Option<String> =
            tx.query_row("SELECT history FROM sync WHERE id = 1", [], |r| r.get(0))?;
        let imported = history.as_deref() == Some("imported");
        found = match read_days(&tx, ctx, &mut source, &wanted, today - days + 1, imported) {
            Ok(found) => found,
            Err(t) => {
                drop(tx);
                return failed(conn, ctx, &t);
            }
        };
        sync::record(&tx, ctx.now, None).map_err(internal)?;
        if wanted.contains(&DataType::Weight) {
            // A weigh-in's day is Garmin's calendar day: one more day covers one before `day_start`.
            let reached = sync::fetched(&tx, DataType::Weight)
                .map(|state| reach(state, imported, today - days, today, ctx.history_days))
                .map_err(internal)?;
            weigh_ins(&tx, ctx, &mut source, reached, &mut found)?;
        }
        asked = ask_history(&tx, ctx, &wanted, &mut source)?;
        tx.commit()?;
    }
    let (sent, events) = data::send_found(conn, &found)?;
    Ok((
        json!({
            "synced": true,
            "days": days,
            "step_days": found.step_days,
            "activities": found.activities,
            "weigh_ins": found.weigh_ins,
            "nights": found.nights,
            "history_asked": asked,
            "sent": sent,
        }),
        events,
    ))
}

/// Reads and stores the steps, workouts and nights a sync wants, each from its [`reach`] to
/// today, and records each as fetched.
fn read_days(
    conn: &Connection,
    ctx: &Ctx,
    source: &mut Source<'_>,
    wanted: &[DataType],
    span_from: i64,
    imported: bool,
) -> Result<Found, Trouble> {
    let today = parse_date(&ctx.day).ok_or_else(|| Trouble::Failed("context.day".to_owned()))?;
    let mut found = Found::default();
    for &ty in wanted {
        if ty == DataType::Weight {
            continue;
        }
        let state = sync::fetched(conn, ty).map_err(Trouble::Failed)?;
        let (from, history) = reach(state, imported, span_from, today, ctx.history_days);
        match ty {
            DataType::StepsDay => sync::sync_steps(conn, source, ctx.now, from, today, &mut found)?,
            DataType::Sleep => sync::sync_sleep(conn, source, ctx.now, from, today, &mut found)?,
            _ => sync::sync_activities(
                conn,
                source,
                ctx.now,
                ctx.day_start,
                from,
                today,
                &mut found,
            )?,
        }
        sync::mark_fetched(conn, ty, &ctx.day, history).map_err(Trouble::Failed)?;
    }
    Ok(found)
}

/// Reads the weigh-ins from `reached`'s first calendar day to today, or every one when `reached`
/// is the history (ADR-0165), and records weight as fetched. A failure is recorded as the
/// weigh-ins' trouble and stops nothing else.
fn weigh_ins(
    conn: &Connection,
    ctx: &Ctx,
    source: &mut Source<'_>,
    reached: (i64, bool),
    found: &mut Found,
) -> Result<(), Fail> {
    let (from, whole) = reached;
    let outcome = if whole {
        sync::all_weigh_ins(conn, source, ctx.now, &ctx.day).and_then(|list| {
            found.weigh_ins += list.len();
            sync::store_weigh_ins(conn, &list, ctx.offset, ctx.now, found).map_err(Trouble::Failed)
        })
    } else {
        sync::sync_weigh_ins(
            conn,
            source,
            ctx.now,
            ctx.offset,
            &date(from),
            &ctx.day,
            found,
        )
    };
    match outcome {
        Ok(()) => {
            sync::record_weight(conn, None).map_err(internal)?;
            sync::mark_fetched(conn, DataType::Weight, &ctx.day, whole).map_err(internal)?;
        }
        Err(t) => sync::record_weight(conn, Some(&t)).map_err(internal)?,
    }
    Ok(())
}

/// Russian names of Garmin's common types, for the preview's words.
fn type_ru(kind: &str) -> &str {
    match kind {
        "running" => "бег",
        "treadmill_running" => "бег на дорожке",
        "trail_running" => "трейл",
        "walking" => "ходьба",
        "hiking" => "хайкинг",
        "cycling" | "road_biking" => "велосипед",
        "indoor_cycling" => "велотренажёр",
        "strength_training" => "силовая",
        "pilates" => "пилатес",
        "yoga" => "йога",
        "lap_swimming" | "open_water_swimming" | "swimming" => "плавание",
        "other" => "другое",
        k => k,
    }
}

/// The preview's part about weigh-ins in English; `{n}` and `{first}` are filled in.
const WEIGH_INS_EN: &str = "; weigh-ins: {n} since {first}";

/// `template` with `{n}` and `{first}` filled in.
fn fill(template: &str, n: u64, first: &str) -> String {
    template
        .replace("{n}", &n.to_string())
        .replace("{first}", first)
}

/// The preview's words: workouts by type (the four most frequent) since the first day, and the
/// days of steps.
fn preview_words(ctx: &Ctx, preview: &Value) -> (String, String) {
    let count = preview["activities"].as_u64().unwrap_or(0);
    let mut kinds: Vec<(String, u64)> = preview["by_type"]
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.as_u64().unwrap_or(0)))
                .collect()
        })
        .unwrap_or_default();
    kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    kinds.truncate(4);
    let list = |ru: bool| {
        kinds
            .iter()
            .map(|(k, n)| format!("{} {n}", if ru { type_ru(k) } else { k.as_str() }))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let since = preview["first_day"].as_str().unwrap_or("—");
    let steps = ctx.history_days;
    let (weigh_ru, weigh_en) = match preview["weigh_ins"].as_u64() {
        Some(n) if n > 0 => {
            let first = preview["weigh_ins_since"].as_str().unwrap_or("—");
            (
                fill(
                    &ctx.word_in("history.weigh_ins", true, WEIGH_INS_EN),
                    n,
                    first,
                ),
                fill(WEIGH_INS_EN, n, first),
            )
        }
        _ => (String::new(), String::new()),
    };
    (
        format!(
            "Загрузить историю с часов Garmin в «Спорт и движение»? Тренировок: {count} ({}) с {since}; шаги за последние {steps} дн.{weigh_ru}. Повторов не будет: каждая запись с часов одна.",
            list(true)
        ),
        format!(
            "Import the Garmin history into «Sport and movement»? Workouts: {count} ({}) since {since}; steps of the last {steps} days{weigh_en}. Nothing is doubled: each record from the watch is one entry.",
            list(false)
        ),
    )
}

/// Opens the history's question once, after the first sync that succeeded; answers whether it
/// did. A preview that fails asks without its numbers.
fn ask_history(
    conn: &Connection,
    ctx: &Ctx,
    wanted: &[DataType],
    source: &mut Source<'_>,
) -> Result<bool, Fail> {
    let state: Option<String> =
        conn.query_row("SELECT history FROM sync WHERE id = 1", [], |r| r.get(0))?;
    if state.is_some() {
        return Ok(false);
    }
    let (ru, en) = match preview_of(conn, ctx, wanted, source) {
        Ok(preview) => preview_words(ctx, &preview),
        Err(_) => (
            format!(
                "Загрузить историю с часов Garmin в «Спорт и движение» (все тренировки и шаги за последние {} дн.)? Повторов не будет.",
                ctx.history_days
            ),
            format!(
                "Import the Garmin history into «Sport and movement» (every workout and the steps of the last {} days)? Nothing is doubled.",
                ctx.history_days
            ),
        ),
    };
    conn.execute(
        "INSERT INTO waiting (about, question_en, question_ru, created_at) VALUES ('history', ?1, ?2, ?3)",
        params![en, ru, ctx.now],
    )?;
    conn.execute("UPDATE sync SET history = 'asked' WHERE id = 1", [])?;
    Ok(true)
}

/// The history's preview of the wanted types: every workout Garmin lists, the days of steps the
/// import reads, and every weigh-in; the weigh-ins are left out when Garmin did not answer them.
///
/// # Errors
/// Garmin refused the key or could not be reached for the workouts.
fn preview_of(
    conn: &Connection,
    ctx: &Ctx,
    wanted: &[DataType],
    source: &mut Source<'_>,
) -> Result<Value, Trouble> {
    let list: Vec<Activity> = if wanted.contains(&DataType::Workout) {
        sync::all_activities(conn, source, ctx.now)?
    } else {
        Vec::new()
    };
    let weighs = wanted
        .contains(&DataType::Weight)
        .then(|| sync::all_weigh_ins(conn, source, ctx.now, &ctx.day).ok())
        .flatten();
    let step_days = if wanted.contains(&DataType::StepsDay) {
        ctx.history_days
    } else {
        0
    };
    Ok(sync::preview(&list, step_days, weighs.as_deref()))
}

/// Imports the history of the wanted steps, workouts and nights: the steps and the nights of the
/// last `history_days` and every workout Garmin lists; records each as fetched with its history
/// read.
fn import(
    conn: &Connection,
    ctx: &Ctx,
    wanted: &[DataType],
    source: &mut Source<'_>,
) -> Result<Found, Trouble> {
    let today = parse_date(&ctx.day).ok_or_else(|| Trouble::Failed("context.day".to_owned()))?;
    let mut found = Found::default();
    for &ty in wanted {
        match ty {
            DataType::StepsDay => sync::sync_steps(
                conn,
                source,
                ctx.now,
                today - ctx.history_days + 1,
                today,
                &mut found,
            )?,
            DataType::Workout => {
                let all = sync::all_activities(conn, source, ctx.now)?;
                found.activities = all.len();
                sync::store_activities(conn, &all, ctx.day_start, ctx.now, &mut found)
                    .map_err(Trouble::Failed)?;
            }
            DataType::Sleep => sync::sync_sleep(
                conn,
                source,
                ctx.now,
                today - ctx.history_days + 1,
                today,
                &mut found,
            )?,
            DataType::Weight | DataType::Meal => continue,
        }
        sync::mark_fetched(conn, ty, &ctx.day, true).map_err(Trouble::Failed)?;
    }
    Ok(found)
}

/// `garmin_history`: `preview` (counts, nothing stored) or `import` (once, after the owner saw
/// the preview) of the wanted types; a type not wanted now reads its history on its first sync
/// after it is.
fn history(
    conn: &mut Connection,
    ctx: &Ctx,
    args: &Map<String, Value>,
    connect: &mut Connect<'_>,
) -> Result<Answer, Fail> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("preview");
    if action == "import_files" {
        return import_files(conn, ctx);
    }
    if action != "preview" && action != "import" {
        return Err(invalid("action is preview, import or import_files"));
    }
    let wanted = wanted(ctx)?;
    let mut pair = None;
    if !wanted.is_empty() {
        match client(ctx, connect) {
            Ok(p) => pair = Some(p),
            Err(t) => return failed(conn, ctx, &t),
        }
    }
    let mut source = pair.as_mut().map(|(https, key)| Source {
        https: https.as_mut(),
        key: key.as_str(),
    });
    if action == "preview" {
        let preview = match source.as_mut() {
            Some(source) => preview_of(conn, ctx, &wanted, source),
            None => Ok(sync::preview(&[], 0, None)),
        };
        return match preview {
            Ok(preview) => {
                let (ru, en) = preview_words(ctx, &preview);
                let mut out = preview;
                out["words"] = Value::String(if ctx.ru { ru } else { en });
                Ok((out, Vec::new()))
            }
            Err(t) => failed(conn, ctx, &t),
        };
    }
    let tx = conn.transaction()?;
    let mut found = Found::default();
    if let Some(source) = source.as_mut() {
        found = match import(&tx, ctx, &wanted, source) {
            Ok(found) => found,
            Err(t) => {
                drop(tx);
                return failed(conn, ctx, &t);
            }
        };
        sync::record(&tx, ctx.now, None).map_err(internal)?;
        if wanted.contains(&DataType::Weight) {
            weigh_ins(&tx, ctx, source, (0, true), &mut found)?;
        }
    }
    tx.execute("UPDATE sync SET history = 'imported' WHERE id = 1", [])?;
    tx.execute(
        "UPDATE waiting SET answered_at = ?1, answer = 'import'
         WHERE about = 'history' AND answered_at IS NULL",
        params![ctx.now],
    )?;
    tx.commit()?;
    let (sent, events) = data::send_found(conn, &found)?;
    Ok((
        json!({
            "imported": true,
            "activities": found.activities,
            "step_days": found.step_days,
            "weigh_ins": found.weigh_ins,
            "nights": found.nights,
            "sent": sent,
        }),
        events,
    ))
}

/// `garmin_history` `import_files`: the history from Garmin's JSON put into the plugin's
/// `import/` directory (Garmin's activity objects or arrays of them, and day files with
/// `calendarDate` and `totalSteps`, alone or under `stats`, as the API answers them), stored as a
/// sync stores them: once each, by Garmin's id and the day, so a later sync changes nothing twice.
fn import_files(conn: &mut Connection, ctx: &Ctx) -> Result<Answer, Fail> {
    let dir = std::path::Path::new(&ctx.store).join(sync::IMPORT_DIR);
    let read = sync::read_import(&dir).map_err(invalid)?;
    let tx = conn.transaction()?;
    let mut found = Found {
        step_days: read.days.len(),
        activities: read.activities.len(),
        ..Found::default()
    };
    sync::store_steps(&tx, &read.days, ctx.now, &mut found).map_err(internal)?;
    sync::store_activities(&tx, &read.activities, ctx.day_start, ctx.now, &mut found)
        .map_err(internal)?;
    tx.execute("UPDATE sync SET history = 'imported' WHERE id = 1", [])?;
    tx.execute(
        "UPDATE waiting SET answered_at = ?1, answer = 'import'
         WHERE about = 'history' AND answered_at IS NULL",
        params![ctx.now],
    )?;
    tx.commit()?;
    let (sent, events) = data::send_found(conn, &found)?;
    Ok((
        json!({
            "imported": true,
            "files": read.files,
            "skipped": read.skipped,
            "activities": found.activities,
            "step_days": found.step_days,
            "sent": sent,
        }),
        events,
    ))
}

/// `garmin_replay`: every stored record of `type` (of a day on or after `from` when given) again
/// as `data.<type>` events; the host calls it when a reader of the type is turned on.
fn replay(conn: &Connection, args: &Map<String, Value>) -> Result<Answer, Fail> {
    let ty: DataType = args
        .get("type")
        .cloned()
        .and_then(|t| serde_json::from_value(t).ok())
        .ok_or_else(|| invalid("type is steps_day, workout, weight or sleep"))?;
    let from = match args.get("from") {
        None | Some(Value::Null) => None,
        Some(Value::String(d)) if parse_date(d).is_some() => Some(d.as_str()),
        Some(_) => return Err(invalid("from is YYYY-MM-DD")),
    };
    let sent = data::send(conn, ty, Pick::From(from))?;
    Ok((
        json!({
            "type": ty.as_str(),
            "sent": sent.records,
            "events": sent.events.len(),
            "defects": sent.defects,
        }),
        sent.events,
    ))
}

/// The options of a question in the request's language: yes first.
fn options(ctx: &Ctx) -> Vec<String> {
    if ctx.ru {
        vec!["Загрузить".to_owned(), "Не надо".to_owned()]
    } else {
        vec!["Import".to_owned(), "No".to_owned()]
    }
}

fn is_yes(text: &str) -> Option<bool> {
    let t = text.trim().to_lowercase();
    let yes = ["загрузить", "да", "import", "yes"];
    let no = ["не надо", "нет", "no"];
    if yes.contains(&t.as_str()) {
        Some(true)
    } else if no.contains(&t.as_str()) {
        Some(false)
    } else {
        None
    }
}

/// The open questions.
fn open(conn: &Connection, ctx: &Ctx) -> Result<Vec<Value>, Fail> {
    let mut stmt = conn.prepare(
        "SELECT id, about, question_en, question_ru, created_at FROM waiting
         WHERE answered_at IS NULL ORDER BY id",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows
        .into_iter()
        .map(|(id, about, en, ru, at)| {
            json!({
                "id": id,
                "about": about,
                "question": if ctx.ru { ru } else { en },
                "options": options(ctx),
                "created_at": at,
                "created_local": local_at(at, ctx.offset),
            })
        })
        .collect())
}

/// `garmin_waiting`: the open questions, or the owner's answer to one; the first answer counts.
/// «Загрузить» imports the history (the network is used only then).
fn waiting(
    conn: &mut Connection,
    ctx: &Ctx,
    args: &Map<String, Value>,
    connect: &mut Connect<'_>,
) -> Result<Answer, Fail> {
    let Some(answer) = args.get("answer") else {
        return Ok((json!({"open": open(conn, ctx)?}), Vec::new()));
    };
    let id = match answer.get("id") {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.parse::<i64>().ok(),
        _ => None,
    }
    .ok_or_else(|| invalid("answer.id names a question"))?;
    let said = answer
        .get("option")
        .or_else(|| answer.get("text"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let row: Option<(String, Option<i64>)> = conn
        .query_row(
            "SELECT about, answered_at FROM waiting WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((about, answered)) = row else {
        return Err(Fail {
            code: RefusalCode::NotFound,
            message: format!("no question {id}"),
        });
    };
    if answered.is_some() {
        return Err(Fail {
            code: RefusalCode::Duplicate,
            message: format!("question {id} is answered already"),
        });
    }
    if about != "history" {
        return Err(internal(format!("question {id} is about {about}")));
    }
    let yes = is_yes(said).ok_or_else(|| invalid("the answer is one of the options"))?;
    if !yes {
        conn.execute(
            "UPDATE waiting SET answered_at = ?1, answer = 'no' WHERE id = ?2",
            params![ctx.now, id],
        )?;
        conn.execute("UPDATE sync SET history = 'declined' WHERE id = 1", [])?;
        return Ok((
            json!({"answered": {"id": id, "answer": "no"}, "open": open(conn, ctx)?}),
            Vec::new(),
        ));
    }
    let mut history_args = Map::new();
    history_args.insert("action".to_owned(), Value::String("import".to_owned()));
    let (result, events) = history(conn, ctx, &history_args, connect)?;
    if result["imported"] != json!(true) {
        // The question stays open: the owner may answer again once Garmin answers.
        return Err(Fail {
            code: RefusalCode::Unavailable,
            message: result["message"].as_str().unwrap_or("garmin").to_owned(),
        });
    }
    Ok((
        json!({"answered": {"id": id, "answer": "import", "imported": result}, "open": open(conn, ctx)?}),
        events,
    ))
}

/// The settings page's note on how the plugin reaches Garmin and the key's expiry.
fn about(ctx: &Ctx) -> Value {
    json!({
        "text": ctx.say(
            "Как это работает: официальный Personal API Garmin (с октября 2026), ваш собственный ключ.",
            "How it works: Garmin's official Personal API (since October 2026) with your own key.",
        ),
        "detail": ctx.say(
            "Ключ действует от 30 дней до года; Garmin пишет на почту за неделю до срока — тогда создайте новый и сохраните его через /secret. API для частных лиц у Garmin новый и может меняться: если синхронизация сломается, здесь будет ошибка, а «Спорт и движение» продолжит работать с ручными записями.",
            "A key lasts 30 days to a year; Garmin emails a week before it ends: then create a new one and save it with /secret. Garmin's API for individuals is new and may change: if the sync breaks, the error shows here and «Sport and movement» keeps working with manual entries.",
        ),
    })
}

/// `garmin_status`: whether the key is saved, the last sync and what is stored, as fields and
/// as `items` for the settings page.
fn status(conn: &Connection, ctx: &Ctx) -> Result<Value, Fail> {
    let (try_at, ok_at, trouble, history): SyncRow = conn.query_row(
        "SELECT last_try_at, last_ok_at, trouble, history FROM sync WHERE id = 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let days: i64 = conn.query_row("SELECT count(*) FROM day", [], |r| r.get(0))?;
    let workouts: i64 = conn.query_row("SELECT count(*) FROM activity", [], |r| r.get(0))?;
    let weighs: i64 = conn.query_row("SELECT count(*) FROM weigh_in", [], |r| r.get(0))?;
    let weight_trouble: Option<String> =
        conn.query_row("SELECT weight_trouble FROM sync WHERE id = 1", [], |r| {
            r.get(0)
        })?;
    let latest: Option<String> = conn.query_row("SELECT max(day) FROM day", [], |r| r.get(0))?;
    let connected = ctx.key.is_some();
    let trouble_now = trouble.as_deref().map(|code| match code {
        "no_key" => Trouble::NoKey,
        "no_network" => Trouble::NoNetwork,
        "key_refused" => Trouble::KeyRefused,
        "rate_limited" => Trouble::RateLimited,
        _ => Trouble::Failed(
            conn.query_row("SELECT detail FROM sync WHERE id = 1", [], |r| {
                r.get::<_, Option<String>>(0)
            })
            .ok()
            .flatten()
            .unwrap_or_default(),
        ),
    });
    let mut items = Vec::new();
    items.push(if connected {
        json!({"text": ctx.say(
            &format!("Ключ сохранён через /secret ({KEY_SECRET})."),
            &format!("The key is saved with /secret ({KEY_SECRET})."),
        )})
    } else {
        json!({"text": words(ctx, &Trouble::NoKey)})
    });
    let when = |at: i64| local_at(at, ctx.offset);
    match (&trouble_now, try_at, ok_at) {
        // Without a key the first line already says what to do.
        (Some(Trouble::NoKey), _, _) if !connected => {}
        (Some(t), Some(at), _) => items.push(json!({
            "text": ctx.say(
                &format!("Синхронизация {}: ошибка.", when(at)),
                &format!("Sync {}: failed.", when(at)),
            ),
            "detail": words(ctx, t),
        })),
        (_, _, Some(at)) => items.push(json!({"text": ctx.say(
            &format!("Последняя синхронизация: {} (каждый час).", when(at)),
            &format!("Last sync: {} (every hour).", when(at)),
        )})),
        _ => items.push(json!({"text": ctx.say(
            "Синхронизаций ещё не было; первая — в течение часа после включения.",
            "No sync yet; the first runs within the hour after turning on.",
        )})),
    }
    items.push(json!({"text": ctx.say(
        &format!("Хранится: шаги за {days} дн., тренировок {workouts}, взвешиваний {weighs}."),
        &format!("Stored: steps of {days} days, {workouts} workouts, {weighs} weigh-ins."),
    )}));
    if !ctx.weight {
        items.push(json!({"text": ctx.word(
            "status.weight_off",
            "Weigh-ins are not read: the setting «Weigh-ins» is off.",
        )}));
    } else if let Some(detail) = &weight_trouble {
        items.push(json!({
            "text": ctx.word(
                "status.weight_failed",
                "Weigh-ins: the last read failed; steps and workouts go on as usual.",
            ),
            "detail": detail,
        }));
    }
    items.push(about(ctx));
    Ok(json!({
        "connected": connected,
        "key_name": KEY_SECRET,
        "last_try_at": try_at,
        "last_ok_at": ok_at,
        "trouble": trouble,
        "days": days,
        "activities": workouts,
        "weigh_ins": weighs,
        "weight": ctx.weight,
        "weight_trouble": weight_trouble,
        "latest_day": latest,
        "history": history,
        "today": date(parse_date(&ctx.day).unwrap_or(0)),
        "host": garmin::HOST,
        "items": items,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: i64 = 20_787;
    const HISTORY_DAYS: i64 = 30;

    /// The first day of a sync of the last three days, for a type last fetched on `last_day`.
    fn first_day(last_day: Option<i64>) -> i64 {
        let state = Fetched {
            last_day,
            history_read: true,
        };
        let (from, history) = reach(state, true, TODAY - 2, TODAY, HISTORY_DAYS);
        assert!(!history);
        from
    }

    #[test]
    fn a_gap_is_read_from_the_last_fetched_day_itself() {
        assert_eq!(first_day(Some(TODAY - 10)), TODAY - 10);
        assert_eq!(first_day(Some(TODAY - 3)), TODAY - 3);
    }

    #[test]
    fn a_gap_reaches_no_further_than_the_history_days() {
        let oldest = TODAY - HISTORY_DAYS + 1;
        assert_eq!(first_day(Some(oldest)), oldest);
        assert_eq!(first_day(Some(oldest - 1)), oldest);
        assert_eq!(first_day(Some(TODAY - 400)), oldest);
    }

    #[test]
    fn a_type_fetched_within_the_span_or_never_reads_the_span() {
        for last_day in [None, Some(TODAY - 2), Some(TODAY - 1), Some(TODAY)] {
            assert_eq!(first_day(last_day), TODAY - 2, "{last_day:?}");
        }
    }
}
