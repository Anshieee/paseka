//! The assistant's socket (ADR-0194 section 3): `<connectors.run_dir>/assistant.sock`, on which
//! the engine forwards each call of its mail and calendar tools as one C11 `AssistantCall` line
//! and reads one `AssistantReply` line. The runner runs the tool (`connectors::tools`) against a
//! broker of caller `assistant`, whose grant is the registry entry `google` with its stash
//! secrets; it never leaves the runner and its holder. An operation the policy gates waits for
//! the owner's one-time confirmation (section 4).

use std::collections::BTreeMap;
use std::fs::{self, Permissions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use paseka_contracts::generated::c11::{AssistantCall, AssistantReply};
use paseka_stash::connectors::{Check, Connector};

use super::broker::{self, Entry, Gate, Grant};
use super::policy::Caller;
use super::tools;

/// The socket's file name in `connectors.run_dir`.
pub const SOCKET: &str = "assistant.sock";
/// The registry entry whose grant the assistant calls with.
const ENTRY: &str = "google";
/// Bytes of an `AssistantCall` line, newline included.
const MAX_CALL: u64 = 1024 * 1024;
/// How long the engine may take to write its call line.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// The stash names of `entry`'s grant: its client and the grant it writes; none for an entry
/// without OAuth.
pub(crate) fn grant_secrets(entry: &Connector) -> Option<[&'static str; 2]> {
    match &entry.check {
        Check::OAuth(oauth) => Some([entry.secret(), oauth.grant]),
        Check::Header(_) => None,
    }
}

/// The values the stash in `stash` holds of `names`; a missing or unreadable one is left out,
/// which the holder then answers `key_unreadable` with its name.
pub(crate) fn read_secrets(stash: Option<&Path>, names: &[&str]) -> BTreeMap<String, String> {
    let Some(dir) = stash else {
        return BTreeMap::new();
    };
    let store = paseka_stash::Store::new(dir.to_path_buf());
    names
        .iter()
        .filter_map(|name| match store.get(name) {
            Ok(Some(value)) => Some(((*name).to_owned(), value)),
            _ => None,
        })
        .collect()
}

/// The socket while it listens; dropping it removes the file. Its thread ends with the process.
pub struct Listening {
    path: PathBuf,
}

impl Drop for Listening {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Listens on `run_dir/assistant.sock`, mode 0600, a file left by an earlier runner replaced,
/// and serves each connection on its own thread as caller `assistant` with the grant read from
/// the stash `stash` when it connects, through the holder `holder`, under one gate.
///
/// # Errors
/// The socket cannot be bound or its mode set; the text names the path.
pub fn listen(
    run_dir: &Path,
    stash: Option<PathBuf>,
    holder: PathBuf,
) -> Result<Listening, String> {
    let path = run_dir.join(SOCKET);
    let failed = |e: io::Error| format!("assistant socket {}: {e}", path.display());
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).map_err(failed)?;
    if let Err(e) = fs::set_permissions(&path, Permissions::from_mode(0o600)) {
        let _ = fs::remove_file(&path);
        return Err(failed(e));
    }
    let entry = paseka_stash::connectors::find(ENTRY)
        .ok_or_else(|| format!("the registry has no {ENTRY}"))?;
    let gate = Arc::new(Gate::default());
    thread::Builder::new()
        .name("assistant".into())
        .spawn(move || accept(&listener, entry, stash.as_deref(), &holder, &gate))
        .map_err(failed)?;
    Ok(Listening { path })
}

/// Accepts connections until the listener fails.
fn accept(
    listener: &UnixListener,
    entry: &'static Connector,
    stash: Option<&Path>,
    holder: &Path,
    gate: &Arc<Gate>,
) {
    for conn in listener.incoming() {
        let Ok(conn) = conn else {
            continue;
        };
        let grant = assistant_grant(entry, stash, holder);
        let gate = Arc::clone(gate);
        // A thread that cannot start drops the connection, which the engine reads as a failure.
        let _ = thread::Builder::new()
            .name("assistant-call".into())
            .spawn(move || {
                answer(&conn, |runner| {
                    broker::serve_assistant(runner, grant, &gate);
                });
            });
    }
}

/// Reads the one `AssistantCall` of `conn`, runs its tool against the broker `serve` serves, and
/// writes the one `AssistantReply`; a line out of contract is answered with its `error`.
pub(super) fn answer(conn: &UnixStream, serve: impl FnOnce(&UnixStream) + Send) {
    let reply = match read_call(conn) {
        Ok(call) => tools::run(&call, serve),
        Err(why) => tools::failure(why),
    };
    // The engine reads a closed connection without a line as a failure.
    let _ = write_reply(conn, &reply);
}

/// The call line of `conn`.
fn read_call(conn: &UnixStream) -> Result<AssistantCall, String> {
    conn.set_read_timeout(Some(CALL_TIMEOUT))
        .map_err(|e| format!("the call: {e}"))?;
    let mut line = Vec::new();
    BufReader::new(conn)
        .take(MAX_CALL)
        .read_until(b'\n', &mut line)
        .map_err(|e| format!("the call: {e}"))?;
    let line = line
        .strip_suffix(b"\n")
        .ok_or("the call is not one line of at most 1 MiB")?;
    serde_json::from_slice(line).map_err(|e| format!("the call is out of contract: {e}"))
}

/// Writes `reply` as one line on `conn`.
fn write_reply(conn: &UnixStream, reply: &AssistantReply) -> io::Result<()> {
    let mut line = serde_json::to_vec(reply)?;
    line.push(b'\n');
    let mut writer = conn;
    writer.write_all(&line)?;
    writer.flush()
}

/// The assistant's grant of `entry` with the secrets the stash holds now.
fn assistant_grant(entry: &'static Connector, stash: Option<&Path>, holder: &Path) -> Grant {
    let names = grant_secrets(entry).unwrap_or_default();
    Grant {
        entry: Entry::Registry(entry),
        caller: Caller::Assistant,
        secrets: read_secrets(stash, &names),
        holder: holder.to_path_buf(),
    }
}
