//! The program of the finances product plugin "Finances" (ADR-0142, ADR-0144): one C12 `Request`
//! in, one `Response` out; the store, its migrations and seed, and the tools.

#![forbid(unsafe_code)]

pub mod days;
pub mod import;
pub mod money;
pub mod payday;
pub mod record;
pub mod report;
mod russian;
pub mod store;
pub mod time;
pub mod tools;

use std::path::Path;

use paseka_contracts::generated::c12::{
    ContextLang, EventOut, Op, Refusal, RefusalCode, Request, Response, ResponseType,
};
use serde_json::{Map, Value, json};

use tools::{Ctx, Fail};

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
/// The request's `day_start` is not `HH:MM`.
pub fn context(request: &Request) -> Result<Ctx, Fail> {
    let c = &request.context;
    let day_start = time::parse_hhmm(&c.day_start)
        .ok_or_else(|| tools::invalid("context.day_start is not HH:MM"))?;
    Ok(Ctx {
        now: i64::try_from(c.now).unwrap_or(i64::MAX),
        offset: c.utc_offset,
        day_start,
        day: c.day.clone(),
        settings: request.settings.clone(),
        dated: request
            .dated
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|d| (d.key.clone(), d.valid_from.clone(), d.value.clone()))
            .collect(),
        ru: matches!(c.lang, ContextLang::Ru),
        words: locale(Path::new(&request.package)),
    })
}

/// The texts of the package's `locale.json` by key. A missing file gives none, the English
/// defaults; a file that does not parse or is not an object of `{en, ru}` texts gives none too,
/// with one line on stderr naming the package and the error.
fn locale(package: &Path) -> Map<String, Value> {
    read_locale(package).unwrap_or_else(|error| {
        eprintln!(
            "paseka-plugin-finances: {}: {error}; the texts stay English",
            package.join("locale.json").display()
        );
        Map::new()
    })
}

/// The texts of the package's `locale.json` by key, none when the file is missing.
fn read_locale(package: &Path) -> Result<Map<String, Value>, String> {
    let bytes = match std::fs::read(package.join("locale.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(e.to_string()),
    };
    let words: Map<String, Value> =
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

/// The response to `request`.
pub fn handle(request: &Request) -> Response {
    match run(request) {
        Ok((result, events)) => answered(result, events),
        Err(fail) => refused(fail),
    }
}

fn run(request: &Request) -> Result<(Value, Vec<EventOut>), Fail> {
    let ctx = context(request)?;
    let mut conn = store::open(Path::new(&request.store)).map_err(tools::internal)?;
    let package = Path::new(&request.package);
    match request.op {
        Op::Migrate => {
            let (before, after) = store::migrate(&mut conn, package).map_err(tools::internal)?;
            Ok((json!({"from": before, "to": after}), Vec::new()))
        }
        Op::Seed => {
            let added =
                store::seed(&mut conn, package, ctx.now, ctx.ru).map_err(tools::internal)?;
            Ok((json!({"categories_added": added}), Vec::new()))
        }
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
            let done = tools::call(&mut conn, &ctx, tool, &args)?;
            Ok((done.result, done.events))
        }
    }
}

#[cfg(test)]
mod locale_tests {
    use std::path::{Path, PathBuf};

    use super::read_locale;

    /// A scratch package directory with `text` as its `locale.json`, none when `None`.
    fn package(tag: &str, text: Option<&str>) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "paseka-finances-locale-{tag}-{}",
            std::process::id()
        ));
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
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/finances");
        assert!(read_locale(&shipped).is_ok_and(|words| !words.is_empty()));
    }
}
