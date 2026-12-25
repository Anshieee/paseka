//! The program of the activity product plugin "Sport and movement" (ADR-0141, ADR-0147): one C12
//! `Request` in, the host's tools called through [`tools::Calls`] while the request may call, one
//! `Response` out; the store, its migrations, and the tools.

#![forbid(unsafe_code)]

pub mod amount;
pub mod days;
pub mod entry;
pub mod kind;
pub mod layer;
pub mod report;
mod russian;
pub mod sleep;
pub mod source;
pub mod store;
pub mod time;
pub mod tools;
pub mod weight;

use std::path::Path;

use paseka_contracts::generated::c12::{
    ContextLang, EventOut, Op, Refusal, RefusalCode, Request, Response, ResponseType,
};
use serde_json::{Map, Value, json};

use tools::{Calls, Ctx, Fail};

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
/// The request's `day_start` is not `HH:MM`, or its day is not `YYYY-MM-DD`.
pub fn context(request: &Request) -> Result<Ctx, Fail> {
    let c = &request.context;
    let day_start = time::parse_hhmm(&c.day_start)
        .ok_or_else(|| tools::invalid("context.day_start is not HH:MM"))?;
    if time::parse_date(&c.day).is_none() {
        return Err(tools::invalid("context.day is not YYYY-MM-DD"));
    }
    Ok(Ctx {
        now: i64::try_from(c.now).unwrap_or(i64::MAX),
        offset: c.utc_offset,
        day_start,
        day: c.day.clone(),
        ru: matches!(c.lang, ContextLang::Ru),
        words: locale(Path::new(&request.package)),
        primary_source: request
            .settings
            .get("primary_source")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
        settings: request.settings.clone(),
        dated: request
            .dated
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|d| (d.key.clone(), d.valid_from.clone(), d.value.clone()))
            .collect(),
    })
}

/// The texts of the package's `locale.json` by key. A missing file gives none, the English
/// defaults; a file that does not parse or is not an object of `{en, ru}` texts gives none too,
/// with one line on stderr naming the package and the error.
fn locale(package: &Path) -> Map<String, Value> {
    read_locale(package).unwrap_or_else(|error| {
        eprintln!(
            "paseka-plugin-activity: {}: {error}; the texts stay English",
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

/// The response to `request`; its tools call the host's through `host`, and a run that may not
/// call is refused each call.
pub fn handle(request: &Request, host: &mut Calls<'_>) -> Response {
    let mut calls = |tool: &str, args: Value| {
        if request.may_call {
            host(tool, args)
        } else {
            Err(Fail {
                code: RefusalCode::NotAllowed,
                message: format!("{tool}: a relayed run may not call the host"),
            })
        }
    };
    match run(request, &mut calls) {
        Ok((result, events)) => answered(result, events),
        Err(fail) => refused(fail),
    }
}

fn run(request: &Request, host: &mut Calls<'_>) -> Result<(Value, Vec<EventOut>), Fail> {
    let ctx = context(request)?;
    let mut conn = store::open(Path::new(&request.store)).map_err(tools::internal)?;
    let package = Path::new(&request.package);
    match request.op {
        Op::Migrate => {
            let (before, after) = store::migrate(&mut conn, package).map_err(tools::internal)?;
            Ok((json!({"from": before, "to": after}), Vec::new()))
        }
        // The package ships no kind (ADR-0141 section 2): the owner creates his own.
        Op::Seed => Ok((json!({"kinds_added": 0}), Vec::new())),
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
            source::follow_primary(&mut conn, &ctx)?;
            let done = if tool == source::DATA_TOOL {
                source::consume(&mut conn, &ctx, request.event.as_ref())?
            } else {
                tools::call(&mut conn, &ctx, host, tool, &args)?
            };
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
            "paseka-activity-locale-{tag}-{}",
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
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/activity");
        assert!(read_locale(&shipped).is_ok_and(|words| !words.is_empty()));
    }
}
