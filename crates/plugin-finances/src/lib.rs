//! The program of the finances product plugin "Finances" (ADR-0142, ADR-0144): one C12 `Request`
//! in, one `Response` out; the store, its migrations and seed, and the tools.

#![forbid(unsafe_code)]

pub mod days;
pub mod import;
pub mod money;
pub mod payday;
pub mod record;
pub mod report;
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

/// The texts of the package's `locale.json` by key; none when it is missing or not an object.
fn locale(package: &Path) -> Map<String, Value> {
    std::fs::read(package.join("locale.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Map<String, Value>>(&bytes).ok())
        .unwrap_or_default()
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
