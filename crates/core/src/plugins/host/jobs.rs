//! What a source plugin needs from the host (ADR-0151): its periodic jobs, the network broker of
//! a run for the hosts of its `rights.network` and the grant of its `rights.operations`
//! (ADR-0194), and the owner's secrets its `rights.secrets` names, read from the stash `/secret`
//! fills (ADR-0128).

use std::fs;
use std::path::Path;
use std::time::Instant;

use paseka_contracts::generated::c12::{Op, Refusal, RequestFace};
use paseka_stash::connectors::Connector;
use serde_json::{Map, Value};

use super::{DEADLINE, Host, internal, lock};
use crate::connectors::broker::{Broker, Entry, Grant, Policy};
use crate::connectors::policy::Caller;
use crate::connectors::{assistant, holder};
use crate::plugins::manifest::Package;
use crate::plugins::rights;

/// The broker socket's file name in the plugin's state directory, the one place its program
/// can reach under Landlock.
pub const BROKER_SOCKET: &str = "broker.sock";

/// The `core_state` key of the last run of `job` of `plugin`.
pub(super) fn last_key(plugin: &str, job: &str) -> String {
    format!("job:{plugin}:{job}")
}

impl Host {
    /// Runs each job of an enabled plugin whose interval has passed since its last run (a job
    /// never run is due at once), and answers when the next one falls due; none without jobs.
    /// The run is recorded before it starts, so a failing source is tried once per interval,
    /// never in a loop. A job tells the owner nothing: what it finds reaches the owner only
    /// through the plugin's own views and "Waiting for you".
    pub fn run_jobs(&self, now: i64) -> Option<i64> {
        let mut next: Option<i64> = None;
        for package in self.packages() {
            let name = package.name();
            if !self.enabled(name) {
                continue;
            }
            for job in package.jobs() {
                let key = last_key(name, &job.id);
                let last = lock(&self.registry)
                    .state(&key)
                    .ok()
                    .flatten()
                    .and_then(|v| v.parse::<i64>().ok());
                let due = last.map_or(now, |l| l.saturating_add(job.every));
                if due > now {
                    next = Some(next.map_or(due, |n| n.min(due)));
                    continue;
                }
                if let Err(e) = lock(&self.registry).set_state(&key, &now.to_string()) {
                    eprintln!("paseka-plugins: job {name}:{}: {e}", job.id);
                    continue;
                }
                let outcome = self.invoke(
                    &package,
                    Op::Call,
                    Some(&job.tool),
                    Map::new(),
                    RequestFace::Host,
                    None,
                    None,
                    self.lang(),
                    Instant::now() + DEADLINE,
                    false,
                );
                match outcome {
                    Ok(response) if response.ok => {}
                    Ok(response) => eprintln!(
                        "paseka-plugins: job {name}:{}: {}",
                        job.id,
                        response.refusal.map_or_else(String::new, |r| r.message)
                    ),
                    Err(refusal) => {
                        eprintln!("paseka-plugins: job {name}:{}: {}", job.id, refusal.message);
                    }
                }
                let again = now.saturating_add(job.every);
                next = Some(next.map_or(again, |n| n.min(again)));
            }
        }
        next
    }

    /// The values of `package`'s `rights.secrets` the owner's stash holds; none when it declares
    /// none, no stash is configured or the stash cannot be read (one line to the log, never a
    /// value).
    pub(super) fn secrets_of(&self, package: &Package) -> Option<Map<String, Value>> {
        let names = package.secrets();
        if names.is_empty() {
            return None;
        }
        let dir = self.settings.stash.as_ref()?;
        let store = paseka_stash::Store::new(dir.clone());
        let mut out = Map::new();
        for name in names {
            match store.get(name) {
                Ok(Some(value)) => {
                    out.insert(name.clone(), Value::String(value));
                }
                Ok(None) => {}
                Err(e) => {
                    eprintln!("paseka-plugins: {}: the stash: {e}", package.name());
                    return None;
                }
            }
        }
        Some(out)
    }

    /// The network broker of one run of `package` in its state directory `store`, listening for
    /// its program under the hosts of `rights.network`, and calling the operations of
    /// `rights.operations` with the owner's grant as caller `plugin` (ADR-0194 section 5); none
    /// when it lists neither.
    ///
    /// # Errors
    /// The socket cannot be made, or the manifest's operations name no grant.
    pub(super) fn broker_of(
        &self,
        package: &Package,
        store: &Path,
    ) -> Result<Option<(Broker, String)>, Refusal> {
        let (listed, operations) = (package.network(), package.operations());
        if listed.is_empty() && operations.is_empty() {
            return Ok(None);
        }
        let grant = match rights::grant_of(operations).map_err(internal)? {
            Some(entry) => Some(self.plugin_grant(entry, operations)?),
            None => None,
        };
        let path = store.join(BROKER_SOCKET);
        // A socket file left by a run that was killed.
        let _ = fs::remove_file(&path);
        let policy = Policy {
            listed: listed.to_vec(),
            allow: Vec::new(),
        };
        let broker = Broker::listen(&path, policy, grant).map_err(internal)?;
        Ok(Some((broker, path.display().to_string())))
    }

    /// The grant of `entry` for a plugin that may make `operations`, with the entry's secrets
    /// from the stash, which only the holder beside this host reads.
    ///
    /// # Errors
    /// The path of this host is unknown.
    fn plugin_grant(
        &self,
        entry: &'static Connector,
        operations: &[String],
    ) -> Result<Grant, Refusal> {
        let host =
            std::env::current_exe().map_err(|e| internal(format!("the path of this host: {e}")))?;
        let names = assistant::grant_secrets(entry).unwrap_or_default();
        Ok(Grant {
            entry: Entry::Registry(entry),
            caller: Caller::Plugin(operations.to_vec()),
            secrets: assistant::read_secrets(self.settings.stash.as_deref(), &names),
            holder: host.with_file_name(holder::PROGRAM),
        })
    }
}
