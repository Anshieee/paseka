//! Every stored meal sent to the core data layer again.

use rusqlite::Connection;
use serde::Deserialize;
use serde_json::json;

use crate::layer;
use crate::tools::{Done, Fail, invalid};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReplayArgs {
    r#type: String,
}

/// `nutrition_replay`: every stored meal again as `data.meal` events of at most
/// [`layer::BATCH`] records; the host calls it with `{type}`.
pub(crate) fn replay(conn: &Connection, args: &ReplayArgs) -> Result<Done, Fail> {
    if args.r#type != "meal" {
        return Err(invalid(format!(
            "nutrition writes only meal, not {}",
            args.r#type
        )));
    }
    let records = layer::records(conn, None)?;
    let events = layer::events(&records)?;
    Ok(Done {
        result: json!({"type": "meal", "sent": records.len(), "events": events.len()}),
        events,
    })
}
