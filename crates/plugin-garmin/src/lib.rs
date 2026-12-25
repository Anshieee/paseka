//! The program of the garmin connector (ADR-0151, ADR-0160, ADR-0165, ADR-0167): one C12
//! `Request` in, one `Response` out; the store, its migrations, the sync through Garmin's Personal
//! API over the host's broker, and the `steps_day`, `workout`, `weight` and `sleep` records.

#![forbid(unsafe_code)]

pub mod data;
pub mod garmin;
pub mod net;
mod russian;
pub mod store;
pub mod sync;
pub mod time;
pub mod tools;

use std::path::Path;

use paseka_contracts::generated::c12::{
    ContextLang, DataType, EventOut, Op, Refusal, RefusalCode, Request, Response, ResponseType,
};
use paseka_https::Https;
use serde_json::{Value, json};

use tools::{Ctx, Fail};

/// The stash's name of the owner's Personal API key (`rights.secrets`).
pub const KEY_SECRET: &str = "GARMIN_API_KEY";

fn refused(fail: Fail) -> Response {
    Response {
        r#type: ResponseType::Response,
        ok: false,
        result: None,
        refusal: Some(Refusal {
            code: fail.code,
            message: fail.message,
        }),
        events: None,
    }
}

fn answered(result: Value, events: Vec<EventOut>) -> Response {
    Response {
        r#type: ResponseType::Response,
        ok: true,
        result: Some(result),
        refusal: None,
        events: (!events.is_empty()).then_some(events),
    }
}

/// The tool context of `request`.
///
/// # Errors
/// The request's `day_start` is not `HH:MM`, its day is not `YYYY-MM-DD`, or its `subscribed`
/// names a type that is not a core type.
pub fn context(request: &Request) -> Result<Ctx, Fail> {
    let c = &request.context;
    let day_start = time::parse_hhmm(&c.day_start)
        .ok_or_else(|| tools::invalid("context.day_start is not HH:MM"))?;
    if time::parse_date(&c.day).is_none() {
        return Err(tools::invalid("context.day is not YYYY-MM-DD"));
    }
    let key = request
        .secrets
        .as_ref()
        .and_then(|s| s.get(KEY_SECRET))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(str::to_owned);
    let setting = |name: &str| {
        request
            .settings
            .get(name)
            .and_then(Value::as_str)
            .and_then(|v| v.trim().parse::<i64>().ok())
    };
    Ok(Ctx {
        now: i64::try_from(c.now).unwrap_or(i64::MAX),
        offset: c.utc_offset,
        day_start,
        day: c.day.clone(),
        ru: matches!(c.lang, ContextLang::Ru),
        key,
        // On unless the owner turned it off (ADR-0165).
        weight: request
            .settings
            .get("weight")
            .and_then(Value::as_str)
            .is_none_or(|v| v.trim() != "false"),
        subscribed: request
            .subscribed
            .as_ref()
            .map(|names| {
                names
                    .iter()
                    .map(|n| serde_json::from_value(Value::from(n.as_str())))
                    .collect::<Result<Vec<DataType>, _>>()
            })
            .transpose()
            .map_err(|_| tools::invalid("subscribed names a type garmin does not write"))?,
        history_days: setting("history_days")
            .unwrap_or(sync::HISTORY_DAYS)
            .clamp(1, sync::MAX_HISTORY_DAYS),
        broker: request.broker.clone(),
        store: request.store.clone(),
        words: locale(Path::new(&request.package)),
    })
}

/// The texts of the package's `locale.json` by key. A missing file gives none, the English
/// defaults; a file that does not parse or is not an object of `{en, ru}` texts gives none too,
/// with one line on stderr naming the package and the error.
fn locale(package: &Path) -> serde_json::Map<String, Value> {
    read_locale(package).unwrap_or_else(|error| {
        eprintln!(
            "paseka-plugin-garmin: {}: {error}; the texts stay English",
            package.join("locale.json").display()
        );
        serde_json::Map::new()
    })
}

/// The texts of the package's `locale.json` by key, none when the file is missing.
fn read_locale(package: &Path) -> Result<serde_json::Map<String, Value>, String> {
    let bytes = match std::fs::read(package.join("locale.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(serde_json::Map::new()),
        Err(e) => return Err(e.to_string()),
    };
    let words: serde_json::Map<String, Value> =
        serde_json::from_slice(&bytes).map_err(|e| format!("does not parse: {e}"))?;
    let bad = words
        .iter()
        .find(|(_, text)| !is_text(text))
        .map(|(key, _)| key.clone());
    match bad {
        Some(key) => Err(format!(
            "entry {key:?} is not an object of an en and a ru text"
        )),
        None => Ok(words),
    }
}

/// Whether `text` is an entry of `locale.json`: an object of an `en` and a `ru` string.
fn is_text(text: &Value) -> bool {
    text.as_object().is_some_and(|t| {
        t.len() == 2
            && ["en", "ru"]
                .iter()
                .all(|lang| t.get(*lang).is_some_and(Value::is_string))
    })
}

/// The response to `request`, reaching Garmin through the run's broker.
pub fn handle(request: &Request) -> Response {
    let mut connect = |path: &str| -> Result<Box<dyn Https>, String> {
        net::connect(path).map(|b| Box::new(b) as Box<dyn Https>)
    };
    handle_with(request, &mut connect)
}

/// The response to `request`, reaching the network through `connect` (the broker's socket path
/// to a client); the tests pass a scripted one.
pub fn handle_with(request: &Request, connect: &mut tools::Connect<'_>) -> Response {
    match run(request, connect) {
        Ok((result, events)) => answered(result, events),
        Err(fail) => refused(fail),
    }
}

fn run(
    request: &Request,
    connect: &mut tools::Connect<'_>,
) -> Result<(Value, Vec<EventOut>), Fail> {
    let ctx = context(request)?;
    let mut conn = store::open(Path::new(&request.store)).map_err(tools::internal)?;
    let package = Path::new(&request.package);
    match request.op {
        Op::Migrate => {
            let (before, after) = store::migrate(&mut conn, package).map_err(tools::internal)?;
            Ok((json!({"from": before, "to": after}), Vec::new()))
        }
        Op::Seed => Ok((json!({}), Vec::new())),
        Op::Call => {
            let tool = request
                .tool
                .as_deref()
                .ok_or_else(|| tools::invalid("a call names its tool"))?;
            if store::version(&conn).map_err(tools::internal)? == 0 {
                return Err(Fail {
                    code: RefusalCode::Unavailable,
                    message: "the store is not migrated; enable the plugin again".to_owned(),
                });
            }
            store::current(&conn).map_err(|message| Fail {
                code: RefusalCode::Unavailable,
                message,
            })?;
            let args = request.args.clone().unwrap_or_default();
            tools::call(&mut conn, &ctx, tool, &args, connect)
        }
    }
}

#[cfg(test)]
mod locale_tests {
    use std::path::{Path, PathBuf};

    use super::read_locale;

    /// A scratch package directory with `text` as its `locale.json`, none when `None`.
    fn package(tag: &str, text: Option<&str>) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("paseka-garmin-locale-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        if let Some(text) = text {
            std::fs::write(dir.join("locale.json"), text).unwrap();
        }
        dir
    }

    #[test]
    fn a_missing_locale_is_the_english_default() {
        let dir = package("missing", None);
        assert_eq!(read_locale(&dir).map(|words| words.len()), Ok(0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_malformed_locale_is_an_error_not_a_silent_english() {
        for (tag, text) in [
            ("json", "{"),
            ("array", "[]"),
            ("string", r#"{"k": "text"}"#),
            ("no_ru", r#"{"k": {"en": "text"}}"#),
            ("number", r#"{"k": {"en": "text", "ru": 1}}"#),
        ] {
            let dir = package(tag, Some(text));
            assert!(read_locale(&dir).is_err(), "{tag}: {text}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn the_shipped_locale_reads() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/garmin");
        assert!(read_locale(&shipped).is_ok_and(|words| !words.is_empty()));
    }
}
