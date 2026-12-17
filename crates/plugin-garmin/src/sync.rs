//! The sync (ADR-0151, ADR-0167 sections 8 and 10): Garmin's requests of steps, workouts,
//! weigh-ins and nights over given days, what changed stored and named for `data.<type>` events (ADR-0160), and each
//! written type's fetch state: the last day fetched and whether its history was read.

use std::collections::BTreeSet;

use paseka_contracts::generated::c12::DataType;
use paseka_https::Https;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::garmin::{self, Activity, DaySteps, Night, PAGE, STEPS_SPAN, Trouble, WeighIn};
use crate::store::sql;
use crate::time::{date, day_of_start, parse_date};

/// Days the hourly job reads: today and the two before (a watch synced late).
pub const RECENT_DAYS: i64 = 3;
/// The most days of one «sync now».
pub const MAX_SYNC_DAYS: i64 = 14;
/// Days back the steps' history, a type's first history read and a gap fill reach unless the
/// owner's setting says otherwise.
pub const HISTORY_DAYS: i64 = 60;
/// The most days back of `history_days`.
pub const MAX_HISTORY_DAYS: i64 = 365;
/// The directory under the plugin's state directory whose JSON files `import_files` reads.
pub const IMPORT_DIR: &str = "import";
/// The most files and the largest file `import_files` reads.
pub const MAX_IMPORT_FILES: usize = 20_000;
/// The largest file `import_files` reads, bytes.
pub const MAX_IMPORT_BYTES: u64 = 8 * 1024 * 1024;

/// The most pages of workouts the history reads (100 each).
pub const MAX_PAGES: u32 = 30;

/// An activity's stored fields: day, type, name, duration, distance, steps, start, average heart
/// rate, elevation gain, kcal and UTC offset.
type Stored = (
    String,
    String,
    String,
    i64,
    Option<i64>,
    Option<i64>,
    String,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
);

/// The source as one run sees it: its client and the owner's key.
pub struct Source<'a> {
    /// The HTTPS client through the broker.
    pub https: &'a mut dyn Https,
    /// The owner's Personal API key.
    pub key: &'a str,
}

/// What a sync found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// The days whose stored steps row was added or changed in any field.
    pub new_steps: BTreeSet<String>,
    /// The Garmin ids of the workouts added or changed in any stored field.
    pub new_workouts: BTreeSet<String>,
    /// Days of steps read.
    pub step_days: usize,
    /// Workouts read.
    pub activities: usize,
    /// The Garmin ids of the weigh-ins added or changed in any stored field (ADR-0165).
    pub new_weigh_ins: BTreeSet<String>,
    /// Weigh-ins read.
    pub weigh_ins: usize,
    /// The calendar dates of the nights added or changed in any stored field.
    pub new_nights: BTreeSet<String>,
    /// Nights read.
    pub nights: usize,
}

/// The token of the key: the stored one while it has an hour left, else a new one.
///
/// # Errors
/// Garmin refused the key or could not be reached.
fn token(conn: &Connection, source: &mut Source<'_>, now: i64) -> Result<String, Trouble> {
    let stored: Option<(String, i64)> = conn
        .query_row(
            "SELECT value, expires_at FROM token WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| Trouble::Failed(sql(&e)))?;
    if let Some((value, expires)) = stored
        && expires - now > garmin::TOKEN_MARGIN
    {
        return Ok(value);
    }
    let (value, expires) = garmin::new_token(source.https, source.key, now)?;
    conn.execute(
        "INSERT INTO token (id, value, expires_at) VALUES (1, ?1, ?2)
         ON CONFLICT(id) DO UPDATE SET value = ?1, expires_at = ?2",
        params![value, expires],
    )
    .map_err(|e| Trouble::Failed(sql(&e)))?;
    Ok(value)
}

/// The JSON of `path`; a token Garmin no longer accepts is replaced once.
fn fetch(
    conn: &Connection,
    source: &mut Source<'_>,
    now: i64,
    path: &str,
) -> Result<Value, Trouble> {
    let first = token(conn, source, now)?;
    match garmin::get(source.https, &first, path) {
        Err(Trouble::KeyRefused) => {
            conn.execute("DELETE FROM token", [])
                .map_err(|e| Trouble::Failed(sql(&e)))?;
            let second = token(conn, source, now)?;
            garmin::get(source.https, &second, path)
        }
        other => other,
    }
}

/// Stores `days` and adds to `found` the days whose row was added or changed.
///
/// # Errors
/// A database error.
pub fn store_steps(
    conn: &Connection,
    days: &[DaySteps],
    now: i64,
    found: &mut Found,
) -> Result<(), String> {
    for d in days {
        let before: Option<(i64, Option<i64>, Option<i64>)> = conn
            .query_row(
                "SELECT steps, distance_m, goal FROM day WHERE day = ?1",
                params![d.day],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| sql(&e))?;
        conn.execute(
            "INSERT INTO day (day, steps, distance_m, goal, synced_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(day) DO UPDATE SET steps = ?2, distance_m = ?3, goal = ?4, synced_at = ?5",
            params![d.day, d.steps, d.distance_m, d.goal, now],
        )
        .map_err(|e| sql(&e))?;
        if before != Some((d.steps, d.distance_m, d.goal)) {
            found.new_steps.insert(d.day.clone());
        }
    }
    Ok(())
}

/// Stores `list` under the logical day of each start and adds to `found` the workouts added or
/// changed in any stored field.
///
/// # Errors
/// A database error.
pub fn store_activities(
    conn: &Connection,
    list: &[Activity],
    day_start: i64,
    now: i64,
    found: &mut Found,
) -> Result<(), String> {
    for a in list {
        let Some(day) = day_of_start(&a.start_local, day_start) else {
            continue;
        };
        let before: Option<Stored> = conn
            .query_row(
                "SELECT day, kind, name, duration_s, distance_m, steps, start_local, avg_hr,
                        elevation_gain_m, kcal, utc_offset
                 FROM activity WHERE id = ?1",
                params![a.id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                        r.get(10)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| sql(&e))?;
        let now_row = (
            day.clone(),
            a.kind.clone(),
            a.name.clone(),
            a.duration_s,
            a.distance_m,
            a.steps,
            a.start_local.clone(),
            a.avg_hr,
            a.elevation_gain_m,
            a.kcal,
            a.utc_offset,
        );
        conn.execute(
            "INSERT INTO activity
               (id, day, kind, name, start_local, duration_s, distance_m, steps, kcal, synced_at,
                avg_hr, elevation_gain_m, utc_offset)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(id) DO UPDATE SET day = ?2, kind = ?3, name = ?4, start_local = ?5,
               duration_s = ?6, distance_m = ?7, steps = ?8, kcal = ?9, synced_at = ?10,
               avg_hr = ?11, elevation_gain_m = ?12, utc_offset = ?13",
            params![
                a.id,
                day,
                a.kind,
                a.name,
                a.start_local,
                a.duration_s,
                a.distance_m,
                a.steps,
                a.kcal,
                now,
                a.avg_hr,
                a.elevation_gain_m,
                a.utc_offset
            ],
        )
        .map_err(|e| sql(&e))?;
        if before.as_ref() != Some(&now_row) {
            found.new_workouts.insert(a.id.clone());
        }
    }
    Ok(())
}

/// Stores `list`, each by its id, with `offset` for a weigh-in whose own offset is unknown, and
/// adds to `found` the weigh-ins added or changed.
///
/// # Errors
/// A database error.
pub fn store_weigh_ins(
    conn: &Connection,
    list: &[WeighIn],
    offset: i64,
    now: i64,
    found: &mut Found,
) -> Result<(), String> {
    for w in list {
        let row = (
            w.day.clone(),
            w.at,
            w.utc_offset.unwrap_or(offset),
            w.grams,
            w.source_type.clone(),
        );
        let before: Option<(String, i64, i64, i64, Option<String>)> = conn
            .query_row(
                "SELECT day, at, utc_offset, grams, source_type FROM weigh_in WHERE id = ?1",
                params![w.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(|e| sql(&e))?;
        // A weigh-in stored with the owner's offset keeps it while Garmin still gives none.
        let row = match (&before, w.utc_offset) {
            (Some(b), None) => (row.0, row.1, b.2, row.3, row.4),
            _ => row,
        };
        conn.execute(
            "INSERT INTO weigh_in (id, day, at, utc_offset, grams, source_type, synced_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET day = ?2, at = ?3, utc_offset = ?4, grams = ?5,
               source_type = ?6, synced_at = ?7",
            params![w.id, row.0, row.1, row.2, row.3, row.4, now],
        )
        .map_err(|e| sql(&e))?;
        if before.as_ref() != Some(&row) {
            found.new_weigh_ins.insert(w.id.clone());
        }
    }
    Ok(())
}

/// A night's stored fields after its date: start, its offset, end, its offset, the measures and
/// the score.
type NightRow = (
    i64,
    i64,
    i64,
    i64,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
);

/// Stores `night` by its calendar date and adds it to `found` when added or changed.
///
/// # Errors
/// A database error.
pub fn store_night(
    conn: &Connection,
    night: &Night,
    now: i64,
    found: &mut Found,
) -> Result<(), String> {
    let row: NightRow = (
        night.start,
        night.start_offset,
        night.end,
        night.end_offset,
        night.asleep_s,
        night.deep_s,
        night.light_s,
        night.rem_s,
        night.awake_s,
        night.score,
    );
    let before: Option<NightRow> = conn
        .query_row(
            "SELECT start_at, start_offset, end_at, end_offset, asleep_s, deep_s, light_s, rem_s,
                    awake_s, score
             FROM night WHERE day = ?1",
            params![night.day],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                ))
            },
        )
        .optional()
        .map_err(|e| sql(&e))?;
    conn.execute(
        "INSERT INTO night (day, start_at, start_offset, end_at, end_offset, asleep_s, deep_s,
                            light_s, rem_s, awake_s, score, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(day) DO UPDATE SET start_at = ?2, start_offset = ?3, end_at = ?4,
           end_offset = ?5, asleep_s = ?6, deep_s = ?7, light_s = ?8, rem_s = ?9, awake_s = ?10,
           score = ?11, synced_at = ?12",
        params![
            night.day, row.0, row.1, row.2, row.3, row.4, row.5, row.6, row.7, row.8, row.9, now
        ],
    )
    .map_err(|e| sql(&e))?;
    if before != Some(row) {
        found.new_nights.insert(night.day.clone());
    }
    Ok(())
}

/// Reads the night of each calendar date `from` to `to` (day counts), one request per date, and
/// stores each; a date without a night stores nothing.
///
/// # Errors
/// Garmin refused the key, could not be reached, or the store failed.
pub fn sync_sleep(
    conn: &Connection,
    source: &mut Source<'_>,
    now: i64,
    from: i64,
    to: i64,
    found: &mut Found,
) -> Result<(), Trouble> {
    for day in from..=to {
        let answer = fetch(conn, source, now, &garmin::sleep_path(&date(day)))?;
        if let Some(night) = garmin::parse_night(&answer) {
            found.nights += 1;
            store_night(conn, &night, now, found).map_err(Trouble::Failed)?;
        }
    }
    Ok(())
}

/// Reads the weigh-ins of the calendar days `from` to `to` and stores them.
///
/// # Errors
/// Garmin refused the key, could not be reached, or the store failed.
pub fn sync_weigh_ins(
    conn: &Connection,
    source: &mut Source<'_>,
    now: i64,
    offset: i64,
    from: &str,
    to: &str,
    found: &mut Found,
) -> Result<(), Trouble> {
    let list = garmin::parse_weigh_ins(&fetch(conn, source, now, &garmin::weight_path(from, to))?);
    found.weigh_ins += list.len();
    store_weigh_ins(conn, &list, offset, now, found).map_err(Trouble::Failed)
}

/// Every weigh-in Garmin keeps, read from [`garmin::WEIGHT_HISTORY_FROM`] to `today`.
///
/// # Errors
/// Garmin refused the key or could not be reached.
pub fn all_weigh_ins(
    conn: &Connection,
    source: &mut Source<'_>,
    now: i64,
    today: &str,
) -> Result<Vec<WeighIn>, Trouble> {
    let path = garmin::weight_path(garmin::WEIGHT_HISTORY_FROM, today);
    Ok(garmin::parse_weigh_ins(&fetch(conn, source, now, &path)?))
}

/// Reads the steps of the days `from` to `to` (inclusive, day counts) in requests of at most
/// [`STEPS_SPAN`] days and stores them.
///
/// # Errors
/// Garmin refused the key, could not be reached, or the store failed.
pub fn sync_steps(
    conn: &Connection,
    source: &mut Source<'_>,
    now: i64,
    from: i64,
    to: i64,
    found: &mut Found,
) -> Result<(), Trouble> {
    let mut start = from;
    while start <= to {
        let end = (start + STEPS_SPAN - 1).min(to);
        let answer = fetch(
            conn,
            source,
            now,
            &garmin::steps_path(&date(start), &date(end)),
        )?;
        let days = garmin::parse_steps(&answer);
        found.step_days += days.len();
        store_steps(conn, &days, now, found).map_err(Trouble::Failed)?;
        start = end + 1;
    }
    Ok(())
}

/// Reads the workouts of the logical days `from` to `to` (inclusive, day counts), page by page,
/// and stores them.
///
/// # Errors
/// Garmin refused the key, could not be reached, or the store failed.
pub fn sync_activities(
    conn: &Connection,
    source: &mut Source<'_>,
    now: i64,
    day_start: i64,
    from: i64,
    to: i64,
    found: &mut Found,
) -> Result<(), Trouble> {
    // A workout just after midnight belongs to the day before under `day_start`.
    let list = activity_pages(conn, source, now, Some(&date(from - 1)), Some(&date(to)))?;
    found.activities += list.len();
    let in_span: Vec<Activity> = list
        .into_iter()
        .filter(|a| {
            day_of_start(&a.start_local, day_start)
                .and_then(|d| parse_date(&d))
                .is_some_and(|d| (from..=to).contains(&d))
        })
        .collect();
    store_activities(conn, &in_span, day_start, now, found).map_err(Trouble::Failed)
}

/// Every workout Garmin lists, page by page (at most [`MAX_PAGES`]), newest first.
///
/// # Errors
/// Garmin refused the key or could not be reached.
pub fn all_activities(
    conn: &Connection,
    source: &mut Source<'_>,
    now: i64,
) -> Result<Vec<Activity>, Trouble> {
    activity_pages(conn, source, now, None, None)
}

/// The workouts Garmin lists between the dates when given, page by page (at most [`MAX_PAGES`]).
fn activity_pages(
    conn: &Connection,
    source: &mut Source<'_>,
    now: i64,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<Vec<Activity>, Trouble> {
    let mut out = Vec::new();
    for page in 0..MAX_PAGES {
        let answer = fetch(
            conn,
            source,
            now,
            &garmin::activities_path(page * PAGE, PAGE, from, to),
        )?;
        let count = answer.as_array().map_or(0, Vec::len);
        out.extend(garmin::parse_activities(&answer));
        if count < usize::try_from(PAGE).unwrap_or(usize::MAX) {
            break;
        }
    }
    Ok(out)
}

/// What the store keeps of fetching one written type (ADR-0167 section 8).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Fetched {
    /// The logical day of the last run that fetched the type, day count; none when never fetched.
    pub last_day: Option<i64>,
    /// Whether the type's history was read.
    pub history_read: bool,
}

/// The fetch state of `ty`.
///
/// # Errors
/// A database error, or a stored day that is not `YYYY-MM-DD`.
pub fn fetched(conn: &Connection, ty: DataType) -> Result<Fetched, String> {
    let row: Option<(String, bool)> = conn
        .query_row(
            "SELECT last_day, history_read FROM fetched WHERE type = ?1",
            params![ty.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| sql(&e))?;
    let Some((day, history_read)) = row else {
        return Ok(Fetched::default());
    };
    let last_day =
        parse_date(&day).ok_or_else(|| format!("store: {} fetched on {day}", ty.as_str()))?;
    Ok(Fetched {
        last_day: Some(last_day),
        history_read,
    })
}

/// Records that `ty` was fetched up to `day`, and that its history was read when `history`.
///
/// # Errors
/// A database error.
pub fn mark_fetched(
    conn: &Connection,
    ty: DataType,
    day: &str,
    history: bool,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO fetched (type, last_day, history_read) VALUES (?1, ?2, ?3)
         ON CONFLICT(type) DO UPDATE SET last_day = ?2, history_read = max(history_read, ?3)",
        params![ty.as_str(), day, history],
    )
    .map(|_| ())
    .map_err(|e| sql(&e))
}

/// The preview of the history's import: workouts by type with the first date, the days of
/// steps it would read, and, when they were read, the weigh-ins with the day of the first.
pub fn preview(list: &[Activity], step_days: i64, weigh_ins: Option<&[WeighIn]>) -> Value {
    let mut by_kind: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for a in list {
        *by_kind.entry(a.kind.as_str()).or_default() += 1;
    }
    let first = list
        .iter()
        .filter_map(|a| a.start_local.get(..10))
        .min()
        .map(str::to_owned);
    let mut out = json!({
        "activities": list.len(),
        "by_type": by_kind,
        "first_day": first,
        "step_days": step_days,
    });
    if let Some(weighs) = weigh_ins {
        out["weigh_ins"] = json!(weighs.len());
        out["weigh_ins_since"] = json!(weighs.iter().map(|w| w.day.as_str()).min());
    }
    out
}

/// Records the outcome of a weigh-in request: its trouble as one line, or none.
///
/// # Errors
/// A database error.
pub fn record_weight(conn: &Connection, trouble: Option<&Trouble>) -> Result<(), String> {
    conn.execute(
        "UPDATE sync SET weight_trouble = ?1 WHERE id = 1",
        params![trouble.map(Trouble::detail)],
    )
    .map(|_| ())
    .map_err(|e| sql(&e))
}

/// Records the outcome of a sync try.
///
/// # Errors
/// A database error.
pub fn record(conn: &Connection, now: i64, trouble: Option<&Trouble>) -> Result<(), String> {
    match trouble {
        None => conn.execute(
            "UPDATE sync SET last_try_at = ?1, last_ok_at = ?1, trouble = NULL, detail = NULL
             WHERE id = 1",
            params![now],
        ),
        Some(t) => conn.execute(
            "UPDATE sync SET last_try_at = ?1, trouble = ?2, detail = ?3 WHERE id = 1",
            params![now, t.code(), t.detail()],
        ),
    }
    .map(|_| ())
    .map_err(|e| sql(&e))
}

/// What `import_files` read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Read {
    /// Days of steps.
    pub days: Vec<DaySteps>,
    /// Workouts.
    pub activities: Vec<Activity>,
    /// JSON files read.
    pub files: usize,
    /// Files that are neither (too large, not JSON, another shape).
    pub skipped: usize,
}

/// The day of a day file: `calendarDate` and `totalSteps`, alone or under `stats`, the distance
/// as `totalDistanceMeters` or `totalDistance`, the goal as `dailyStepGoal` or `stepGoal`.
fn day_of_file(value: &Value) -> Option<DaySteps> {
    let stats = value
        .get("stats")
        .filter(|s| s.is_object())
        .unwrap_or(value);
    let day = stats.get("calendarDate")?.as_str()?;
    let steps = garmin::whole(stats.get("totalSteps")?)?;
    let pick = |a: &str, b: &str| {
        stats
            .get(a)
            .or_else(|| stats.get(b))
            .and_then(garmin::whole)
    };
    let parsed = garmin::parse_steps(&json!([{
        "calendarDate": day,
        "totalSteps": steps,
        "totalDistance": pick("totalDistanceMeters", "totalDistance"),
        "stepGoal": pick("dailyStepGoal", "stepGoal"),
    }]));
    parsed.into_iter().next()
}

/// The `*.json` files of `d` into `files`; answers its subdirectories. A missing `d` has none.
fn walk(
    d: &std::path::Path,
    files: &mut Vec<std::path::PathBuf>,
) -> Result<Vec<std::path::PathBuf>, String> {
    let mut subdirs = Vec::new();
    let entries = match std::fs::read_dir(d) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(subdirs),
        Err(e) => return Err(format!("{}: {e}", d.display())),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            subdirs.push(path);
        } else if path.extension().is_some_and(|x| x == "json") {
            files.push(path);
        }
    }
    Ok(subdirs)
}

/// Every `*.json` of `dir` (and of its subdirectories, one level), read as Garmin's workouts or
/// days; none when the directory does not exist.
///
/// # Errors
/// The directory cannot be read, or holds more than [`MAX_IMPORT_FILES`] files.
pub fn read_import(dir: &std::path::Path) -> Result<Read, String> {
    let mut files = Vec::new();
    for sub in walk(dir, &mut files)? {
        walk(&sub, &mut files)?;
    }
    if files.len() > MAX_IMPORT_FILES {
        return Err(format!(
            "more than {MAX_IMPORT_FILES} files in {}",
            dir.display()
        ));
    }
    files.sort();
    let mut out = Read::default();
    for path in files {
        let size = std::fs::metadata(&path).map_or(u64::MAX, |m| m.len());
        let value: Option<Value> = (size <= MAX_IMPORT_BYTES)
            .then(|| std::fs::read(&path).ok())
            .flatten()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        out.files += 1;
        let Some(value) = value else {
            out.skipped += 1;
            continue;
        };
        if value.get("activityId").is_some() {
            out.activities
                .extend(garmin::parse_activities(&json!([value])));
        } else if value.is_array() {
            out.activities.extend(garmin::parse_activities(&value));
        } else if let Some(day) = day_of_file(&value) {
            out.days.push(day);
        } else {
            out.skipped += 1;
        }
    }
    Ok(out)
}
