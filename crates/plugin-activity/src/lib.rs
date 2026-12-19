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

/// The texts of the package's `locale.json` by key; none when it is missing or not an object.
fn locale(package: &Path) -> Map<String, Value> {
    std::fs::read(package.join("locale.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Map<String, Value>>(&bytes).ok())
        .unwrap_or_default()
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
