//! The program of the nutrition product plugin (ADR-0126 section 11, ADR-0133): one C12
//! `Request` in, the host's tools called through [`tools::Calls`] while the request may call, one
//! `Response` out; the store, its migrations and seed, and the tools.

#![forbid(unsafe_code)]

mod catalogue;
mod days;
mod dish;
pub mod layer;
mod meal;
mod replay;
mod report;
pub mod store;
pub mod time;
pub mod tools;
pub mod values;
mod waiting;
pub mod weight;

use std::path::Path;

use paseka_contracts::generated::c12::{Op, Refusal, RefusalCode, Request, Response, ResponseType};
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

fn answered(result: Value, events: Vec<paseka_contracts::generated::c12::EventOut>) -> Response {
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
    let dated = request
        .dated
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|d| (d.key.clone(), d.valid_from.clone(), d.value.clone()))
        .collect();
    Ok(Ctx {
        now: i64::try_from(c.now).unwrap_or(i64::MAX),
        offset: c.utc_offset,
        day_start,
        day: c.day.clone(),
        settings: request.settings.clone(),
        dated,
        ru: matches!(c.lang, paseka_contracts::generated::c12::ContextLang::Ru),
        words: locale(Path::new(&request.package)),
    })
}

/// The texts of the package's `locale.json` by key; none when it is missing or not an object.
fn locale(package: &Path) -> Map<String, Value> {
    std::fs::read(package.join("locale.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Map<String, Value>>(&bytes).ok())
        .unwrap_or_default()
}

/// The response to `request`; its tools call the host's through `host` while the request may
/// call.
pub fn handle(request: &Request, host: &mut Calls<'_>) -> Response {
    match run(request, host) {
        Ok((result, events)) => answered(result, events),
        Err(fail) => refused(fail),
    }
}

fn run(
    request: &Request,
    host: &mut Calls<'_>,
) -> Result<(Value, Vec<paseka_contracts::generated::c12::EventOut>), Fail> {
    let ctx = context(request)?;
    let mut conn = store::open(Path::new(&request.store)).map_err(tools::internal)?;
    let package = Path::new(&request.package);
    match request.op {
        Op::Migrate => {
            let (before, after) = store::migrate(&mut conn, package).map_err(tools::internal)?;
            Ok((json!({"from": before, "to": after}), Vec::new()))
        }
        Op::Seed => {
            let added = store::seed(&mut conn, package, ctx.now).map_err(tools::internal)?;
            Ok((json!({"products_added": added}), Vec::new()))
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
            let host = request.may_call.then_some(host);
            let done = tools::call(&mut conn, &ctx, host, tool, &args)?;
            Ok((done.result, done.events))
        }
    }
}
