//! One run of the user's CLI program per page: its argv with the cursor and the limit appended, a
//! cleared environment, no stdin, and the one JSON document it prints on stdout.

use std::io::Read as _;
use std::process::Stdio;

use paseka_contracts::generated::c11::{Error, Request};
use serde_json::Value;

use crate::read_only::{Call, read_only};
use crate::recipe::Recipe;
use crate::{Args, MAX_MESSAGE, internal, unavailable};

/// The JSON document `program` with the arguments of `args` prints for the entries after the
/// request's cursor.
///
/// # Errors
/// The read-only rule's refusal before the program starts, a program that does not start, exits
/// unsuccessfully or prints more than [`MAX_MESSAGE`] bytes or no JSON.
pub(crate) fn list(
    program: &str,
    args: &Args,
    recipe: &Recipe,
    request: &Request,
) -> Result<Value, Error> {
    read_only(&Call::Command {
        program,
        granted: args.granted.as_deref(),
    })?;
    let mut command = crate::child(program, &args.argv);
    if let Some(cursor) = &request.cursor {
        command.arg(&recipe.after).arg(cursor);
    }
    if let Some(limit) = &recipe.limit {
        command.arg(limit).arg(request.limit.to_string());
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| internal(format!("{program}: {e}")))?;
    let Some(stdout) = child.stdout.take() else {
        return Err(internal(format!("no pipe from {program}")));
    };
    let mut printed = Vec::new();
    let read = stdout.take(MAX_MESSAGE + 1).read_to_end(&mut printed);
    let over = u64::try_from(printed.len()).unwrap_or(u64::MAX) > MAX_MESSAGE;
    if over {
        // A program still writing would block the wait.
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|e| unavailable(format!("{program}: {e}")))?;
    read.map_err(|e| unavailable(format!("{program}'s stdout: {e}")))?;
    if over {
        return Err(unavailable(format!(
            "{program} printed over {MAX_MESSAGE} bytes"
        )));
    }
    if !status.success() {
        return Err(unavailable(format!("{program} ended with {status}")));
    }
    serde_json::from_slice(&printed)
        .map_err(|e| internal(format!("{program} printed no JSON document: {e}")))
}
