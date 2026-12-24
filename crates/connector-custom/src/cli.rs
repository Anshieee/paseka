//! One run of the user's CLI program per page, or one for its exploration: its argv with the
//! cursor and the limit appended, a cleared environment, no stdin, and what it prints on stdout.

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
    let mut flags = Vec::new();
    if let Some(cursor) = &request.cursor {
        flags.extend([recipe.after.clone(), cursor.clone()]);
    }
    if let Some(limit) = &recipe.limit {
        flags.extend([limit.clone(), request.limit.to_string()]);
    }
    let printed = run(program, args, &flags)?;
    document(program, &printed)
}

/// The JSON document in `printed`, the whole output of `program`.
///
/// # Errors
/// `internal` when it is anything but one JSON document.
pub(crate) fn document(program: &str, printed: &[u8]) -> Result<Value, Error> {
    serde_json::from_slice(printed)
        .map_err(|e| internal(format!("{program} printed no JSON document: {e}")))
}

/// What `program` with the arguments of `args` and then `flags` prints on stdout.
///
/// # Errors
/// The read-only rule's refusal before the program starts, a program that does not start, exits
/// unsuccessfully or prints more than [`MAX_MESSAGE`] bytes.
pub(crate) fn run(program: &str, args: &Args, flags: &[String]) -> Result<Vec<u8>, Error> {
    read_only(&Call::Command {
        program,
        granted: args.granted.as_deref(),
    })?;
    let mut child = crate::child(program, &args.argv)
        .args(flags)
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
    Ok(printed)
}
