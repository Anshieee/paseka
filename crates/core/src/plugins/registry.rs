//! The registry `<plugins.state>/host.sqlite` (ADR-0129 section 4): installed plugins, their
//! flags, settings, prompt overrides, audit lines, the event outbox and its deliveries, the
//! plugins' last goal states, the goal-nudge offers with their items and each core goal's
//! reminder state (ADR-0143). Only the process holding `host.lock` opens it.

use std::path::Path;

use paseka_contracts::plugin_client::RemovedRows;
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};

pub(super) const PRAGMAS: &str =
    "PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;";
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS plugin (
  name TEXT PRIMARY KEY,
  version TEXT NOT NULL,
  sha256 TEXT NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 0,
  schema_version INTEGER NOT NULL DEFAULT 0,
  seeded INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS setting (
  plugin TEXT NOT NULL,
  key TEXT NOT NULL,
  valid_from TEXT NOT NULL,
  value TEXT NOT NULL,
  PRIMARY KEY (plugin, key, valid_from)
);
CREATE TABLE IF NOT EXISTS prompt_override (
  plugin TEXT NOT NULL,
  id TEXT NOT NULL,
  text TEXT NOT NULL,
  factory_sha256 TEXT NOT NULL,
  PRIMARY KEY (plugin, id)
);
CREATE TABLE IF NOT EXISTS audit (
  id INTEGER PRIMARY KEY,
  at INTEGER NOT NULL,
  plugin TEXT NOT NULL,
  what TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS outbox (
  id INTEGER PRIMARY KEY,
  emitter TEXT NOT NULL,
  name TEXT NOT NULL,
  day TEXT,
  payload TEXT NOT NULL,
  at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS delivery (
  outbox_id INTEGER NOT NULL REFERENCES outbox(id),
  listener TEXT NOT NULL,
  tool TEXT NOT NULL,
  attempts INTEGER NOT NULL DEFAULT 0,
  next_at INTEGER NOT NULL,
  done INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (outbox_id, listener)
);
CREATE TABLE IF NOT EXISTS core_state (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS series (
  plugin TEXT NOT NULL,
  schedule TEXT NOT NULL,
  cron TEXT NOT NULL,
  card TEXT NOT NULL,
  PRIMARY KEY (plugin, schedule)
);
CREATE TABLE IF NOT EXISTS goal_state (
  plugin TEXT PRIMARY KEY,
  day TEXT NOT NULL,
  state TEXT NOT NULL,
  fetched_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS goal_offer (
  id TEXT PRIMARY KEY,
  day TEXT NOT NULL,
  at INTEGER NOT NULL,
  outcome TEXT,
  settled_at INTEGER,
  reported INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS goal_offer_item (
  offer_id TEXT PRIMARY KEY,
  items TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS aim_reminder (
  aim_id INTEGER PRIMARY KEY,
  anchor INTEGER NOT NULL,
  next INTEGER NOT NULL,
  due_for TEXT,
  due_on TEXT,
  seen_entry INTEGER NOT NULL,
  last_used INTEGER NOT NULL,
  asked INTEGER NOT NULL DEFAULT 0,
  asked_at INTEGER NOT NULL DEFAULT 0,
  reported INTEGER NOT NULL DEFAULT 0
);
";

/// One row of `plugin`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRow {
    /// The plugin's name.
    pub name: String,
    /// The version last enabled.
    pub version: String,
    /// The package sha256 last seen.
    pub sha256: String,
    /// Whether it is on.
    pub enabled: bool,
    /// Whether its seed has been loaded.
    pub seeded: bool,
}

/// One event for [`Registry::emit_all`]: who emitted it, its name, day and payload, when, and
/// the `(listener, tool)` pairs that take it.
#[derive(Debug, Clone, Copy)]
pub struct Emitted<'a> {
    /// The emitting plugin, or `core`.
    pub emitter: &'a str,
    /// The event's name.
    pub name: &'a str,
    /// Its logical day, if any.
    pub day: Option<&'a str>,
    /// Its payload as JSON text.
    pub payload: &'a str,
    /// When it was emitted (Unix seconds); its deliveries are due then.
    pub at: i64,
    /// The `(listener, tool)` pairs that take it.
    pub listeners: &'a [(String, String)],
}

/// One delivery due: an outbox event and the listener that has not taken it yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Due {
    /// The outbox id.
    pub outbox_id: i64,
    /// The listening plugin.
    pub listener: String,
    /// Its tool.
    pub tool: String,
    /// Failed attempts so far.
    pub attempts: i64,
    /// The emitter, a plugin or `core`.
    pub emitter: String,
    /// The event's name.
    pub name: String,
    /// The event's day.
    pub day: Option<String>,
    /// The payload as JSON text.
    pub payload: String,
    /// When it was emitted, Unix seconds.
    pub at: i64,
}

/// One row of `series`: a plugin's schedule and the hive series that carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesRow {
    /// The plugin.
    pub plugin: String,
    /// The schedule's id.
    pub schedule: String,
    /// The cron expression the series was made with.
    pub cron: String,
    /// The hive card of the series.
    pub card: String,
}

/// The open registry.
#[derive(Debug)]
pub struct Registry {
    conn: Connection,
}

/// A registry error as one line.
fn sql(e: &rusqlite::Error) -> String {
    format!("host.sqlite: {e}")
}

/// Whose rows [`Registry::owned`] and [`Registry::remove`] take: a package with its jobs' key
/// prefix in `core_state`, and the layer's pending filings of the events `events`.
#[derive(Debug, Clone, Copy)]
pub struct Owner<'a> {
    /// The package.
    pub plugin: &'a str,
    /// The prefix of its jobs' keys in `core_state`.
    pub jobs: &'a str,
    /// The listener that files records into the data layer.
    pub layer: &'a str,
    /// The names `data.<type>` of the types it introduces.
    pub events: &'a [String],
}

/// The rows of `owner` in each table of [`RemovedRows`] as `(table, condition, values)`.
fn owned_rows(owner: &Owner<'_>) -> [(&'static str, String, Vec<Sql>); 6] {
    let text = |t: &str| Sql::Text(t.to_owned());
    let plugin = || vec![text(owner.plugin)];
    let mut values = plugin();
    let delivery = if owner.events.is_empty() {
        "done = 0 AND listener = ?1".to_owned()
    } else {
        let names = (3..3 + owner.events.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        values.push(text(owner.layer));
        values.extend(owner.events.iter().map(|e| text(e)));
        format!(
            "done = 0 AND (listener = ?1 OR (listener = ?2 AND outbox_id IN \
             (SELECT id FROM outbox WHERE name IN ({names}))))"
        )
    };
    [
        ("plugin", "name = ?1".to_owned(), plugin()),
        ("setting", "plugin = ?1".to_owned(), plugin()),
        ("prompt_override", "plugin = ?1".to_owned(), plugin()),
        ("goal_state", "plugin = ?1".to_owned(), plugin()),
        (
            "core_state",
            "substr(key, 1, length(?1)) = ?1".to_owned(),
            vec![text(owner.jobs)],
        ),
        ("delivery", delivery, values),
    ]
}

/// Counts, or deletes when `delete`, the rows of `owner` on `conn`.
fn owned_on(conn: &Connection, owner: &Owner<'_>, delete: bool) -> rusqlite::Result<RemovedRows> {
    let unsigned = |n: Result<u64, std::num::TryFromIntError>| {
        n.map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
    };
    let mut counts = [0_u64; 6];
    for (count, (table, condition, values)) in counts.iter_mut().zip(owned_rows(owner)) {
        *count = if delete {
            let rows = conn.execute(
                &format!("DELETE FROM {table} WHERE {condition}"),
                params_from_iter(values),
            )?;
            unsigned(u64::try_from(rows))?
        } else {
            let rows: i64 = conn.query_row(
                &format!("SELECT count(*) FROM {table} WHERE {condition}"),
                params_from_iter(values),
                |r| r.get(0),
            )?;
            unsigned(u64::try_from(rows))?
        };
    }
    let [
        plugin,
        setting,
        prompt_override,
        goal_state,
        core_state,
        delivery,
    ] = counts;
    Ok(RemovedRows {
        plugin,
        setting,
        prompt_override,
        goal_state,
        core_state,
        delivery,
    })
}

impl Registry {
    /// Opens (creating) the registry at `path`.
    ///
    /// # Errors
    /// The file cannot be opened or its schema created.
    pub fn open(path: &Path) -> Result<Self, String> {
        let conn = Connection::open(path).map_err(|e| sql(&e))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| sql(&e))?;
        conn.execute_batch(PRAGMAS).map_err(|e| sql(&e))?;
        conn.execute_batch(SCHEMA).map_err(|e| sql(&e))?;
        Ok(Self { conn })
    }

    /// The row of `name`, none when it was never enabled.
    ///
    /// # Errors
    /// A database error.
    pub fn plugin(&self, name: &str) -> Result<Option<PluginRow>, String> {
        self.conn
            .query_row(
                "SELECT name, version, sha256, enabled, seeded FROM plugin WHERE name = ?1",
                params![name],
                |r| {
                    Ok(PluginRow {
                        name: r.get(0)?,
                        version: r.get(1)?,
                        sha256: r.get(2)?,
                        enabled: r.get(3)?,
                        seeded: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(|e| sql(&e))
    }

    /// Whether `name` is on.
    ///
    /// # Errors
    /// A database error.
    pub fn enabled(&self, name: &str) -> Result<bool, String> {
        Ok(self.plugin(name)?.is_some_and(|row| row.enabled))
    }

    /// Records `name` at `version` and `sha256`, on or off.
    ///
    /// # Errors
    /// A database error.
    pub fn set_plugin(
        &self,
        name: &str,
        version: &str,
        sha256: &str,
        enabled: bool,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO plugin (name, version, sha256, enabled) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(name) DO UPDATE SET version = ?2, sha256 = ?3, enabled = ?4",
                params![name, version, sha256, enabled],
            )
            .map(|_| ())
            .map_err(|e| sql(&e))
    }

    /// Marks `name` seeded.
    ///
    /// # Errors
    /// A database error.
    pub fn set_seeded(&self, name: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE plugin SET seeded = 1 WHERE name = ?1",
                params![name],
            )
            .map(|_| ())
            .map_err(|e| sql(&e))
    }

    /// Appends one audit line.
    ///
    /// # Errors
    /// A database error.
    pub fn audit(&self, at: i64, plugin: &str, what: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO audit (at, plugin, what) VALUES (?1, ?2, ?3)",
                params![at, plugin, what],
            )
            .map(|_| ())
            .map_err(|e| sql(&e))
    }

    /// The audit lines of `plugin`, oldest first, as `(at, what)`.
    ///
    /// # Errors
    /// A database error.
    pub fn audit_lines(&self, plugin: &str) -> Result<Vec<(i64, String)>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT at, what FROM audit WHERE plugin = ?1 ORDER BY id")
            .map_err(|e| sql(&e))?;
        let rows = stmt
            .query_map(params![plugin], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| sql(&e))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| sql(&e))
    }

    /// Every stored value of `plugin`'s settings as `(key, valid_from, value)`, by key and day.
    ///
    /// # Errors
    /// A database error.
    pub fn settings(&self, plugin: &str) -> Result<Vec<(String, String, String)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT key, valid_from, value FROM setting WHERE plugin = ?1
                 ORDER BY key, valid_from",
            )
            .map_err(|e| sql(&e))?;
        let rows = stmt
            .query_map(params![plugin], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| sql(&e))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| sql(&e))
    }

    /// Stores `value` of `plugin`'s `key` from `valid_from` on; an undated setting keeps one row.
    ///
    /// # Errors
    /// A database error.
    pub fn set_setting(
        &self,
        plugin: &str,
        key: &str,
        valid_from: &str,
        value: &str,
        dated: bool,
    ) -> Result<(), String> {
        let tx = self.conn.unchecked_transaction().map_err(|e| sql(&e))?;
        if !dated {
            tx.execute(
                "DELETE FROM setting WHERE plugin = ?1 AND key = ?2",
                params![plugin, key],
            )
            .map_err(|e| sql(&e))?;
        }
        tx.execute(
            "INSERT INTO setting (plugin, key, valid_from, value) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(plugin, key, valid_from) DO UPDATE SET value = ?4",
            params![plugin, key, valid_from, value],
        )
        .map_err(|e| sql(&e))?;
        tx.commit().map_err(|e| sql(&e))
    }

    /// Writes `events` to the outbox, each with its deliveries, in one transaction: one commit
    /// (one fsync) for a response however many days it changed; answers their ids in order.
    ///
    /// # Errors
    /// A database error; then none of them is written.
    pub fn emit_all(&mut self, events: &[Emitted<'_>]) -> Result<Vec<i64>, String> {
        let tx = self.conn.transaction().map_err(|e| sql(&e))?;
        let mut ids = Vec::with_capacity(events.len());
        {
            let mut outbox = tx
                .prepare(
                    "INSERT INTO outbox (emitter, name, day, payload, at) VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .map_err(|e| sql(&e))?;
            let mut delivery = tx
                .prepare(
                    "INSERT INTO delivery (outbox_id, listener, tool, next_at) VALUES (?1, ?2, ?3, ?4)",
                )
                .map_err(|e| sql(&e))?;
            for e in events {
                let id = outbox
                    .insert(params![e.emitter, e.name, e.day, e.payload, e.at])
                    .map_err(|e| sql(&e))?;
                for (listener, tool) in e.listeners {
                    delivery
                        .execute(params![id, listener, tool, e.at])
                        .map_err(|e| sql(&e))?;
                }
                ids.push(id);
            }
        }
        tx.commit().map_err(|e| sql(&e))?;
        Ok(ids)
    }

    /// The deliveries due at `now`, in outbox order.
    ///
    /// # Errors
    /// A database error.
    pub fn due(&self, now: i64) -> Result<Vec<Due>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT d.outbox_id, d.listener, d.tool, d.attempts, o.emitter, o.name, o.day,
                        o.payload, o.at
                 FROM delivery d JOIN outbox o ON o.id = d.outbox_id
                 WHERE d.done = 0 AND d.next_at <= ?1 ORDER BY d.outbox_id, d.listener",
            )
            .map_err(|e| sql(&e))?;
        let rows = stmt
            .query_map(params![now], |r| {
                Ok(Due {
                    outbox_id: r.get(0)?,
                    listener: r.get(1)?,
                    tool: r.get(2)?,
                    attempts: r.get(3)?,
                    emitter: r.get(4)?,
                    name: r.get(5)?,
                    day: r.get(6)?,
                    payload: r.get(7)?,
                    at: r.get(8)?,
                })
            })
            .map_err(|e| sql(&e))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| sql(&e))
    }

    /// The earliest time a delivery is due, none when nothing waits.
    ///
    /// # Errors
    /// A database error.
    pub fn next_due(&self) -> Result<Option<i64>, String> {
        self.conn
            .query_row(
                "SELECT MIN(next_at) FROM delivery WHERE done = 0",
                [],
                |r| r.get(0),
            )
            .map_err(|e| sql(&e))
    }

    /// Marks a delivery done (`next_at` none) or due again at `next_at` after one more attempt.
    ///
    /// # Errors
    /// A database error.
    pub fn delivered(
        &self,
        outbox_id: i64,
        listener: &str,
        next_at: Option<i64>,
    ) -> Result<(), String> {
        let done = match next_at {
            None => self.conn.execute(
                "UPDATE delivery SET done = 1 WHERE outbox_id = ?1 AND listener = ?2",
                params![outbox_id, listener],
            ),
            Some(at) => self.conn.execute(
                "UPDATE delivery SET attempts = attempts + 1, next_at = ?3
                 WHERE outbox_id = ?1 AND listener = ?2",
                params![outbox_id, listener, at],
            ),
        };
        done.map(|_| ()).map_err(|e| sql(&e))
    }

    /// Drops the open deliveries to `listener` (it was turned off: nothing is queued for it).
    ///
    /// # Errors
    /// A database error.
    pub fn drop_deliveries(&self, listener: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE delivery SET done = 1 WHERE listener = ?1 AND done = 0",
                params![listener],
            )
            .map(|_| ())
            .map_err(|e| sql(&e))
    }

    /// The rows of `owner` by table.
    ///
    /// # Errors
    /// A database error.
    pub fn owned(&self, owner: &Owner<'_>) -> Result<RemovedRows, String> {
        owned_on(&self.conn, owner, false).map_err(|e| sql(&e))
    }

    /// Deletes the rows of `owner` and appends the audit line `what` of its plugin at `at`, in
    /// one transaction; answers the rows deleted by table. Its earlier audit lines stay.
    ///
    /// # Errors
    /// A database error; then nothing is deleted.
    pub fn remove(
        &mut self,
        owner: &Owner<'_>,
        at: i64,
        what: impl FnOnce(&RemovedRows) -> String,
    ) -> Result<RemovedRows, String> {
        let tx = self.conn.transaction().map_err(|e| sql(&e))?;
        let removed = owned_on(&tx, owner, true).map_err(|e| sql(&e))?;
        tx.execute(
            "INSERT INTO audit (at, plugin, what) VALUES (?1, ?2, ?3)",
            params![at, owner.plugin, what(&removed)],
        )
        .map_err(|e| sql(&e))?;
        tx.commit().map_err(|e| sql(&e))?;
        Ok(removed)
    }

    /// A value of `core_state`.
    ///
    /// # Errors
    /// A database error.
    pub fn state(&self, key: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT value FROM core_state WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| sql(&e))
    }

    /// Sets a value of `core_state`.
    ///
    /// # Errors
    /// A database error.
    pub fn set_state(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO core_state (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = ?2",
                params![key, value],
            )
            .map(|_| ())
            .map_err(|e| sql(&e))
    }

    /// Removes a value of `core_state`; a key that is not there is no error.
    ///
    /// # Errors
    /// A database error.
    pub fn drop_state(&self, key: &str) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM core_state WHERE key = ?1", params![key])
            .map(|_| ())
            .map_err(|e| sql(&e))
    }

    /// Every series the host made and has not stopped.
    ///
    /// # Errors
    /// A database error.
    pub fn series(&self) -> Result<Vec<SeriesRow>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT plugin, schedule, cron, card FROM series ORDER BY plugin, schedule")
            .map_err(|e| sql(&e))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SeriesRow {
                    plugin: r.get(0)?,
                    schedule: r.get(1)?,
                    cron: r.get(2)?,
                    card: r.get(3)?,
                })
            })
            .map_err(|e| sql(&e))?;
        rows.collect::<Result<_, _>>().map_err(|e| sql(&e))
    }

    /// Records the series `card` of `plugin`'s `schedule` made with `cron`.
    ///
    /// # Errors
    /// A database error.
    pub fn set_series(
        &self,
        plugin: &str,
        schedule: &str,
        cron: &str,
        card: &str,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO series (plugin, schedule, cron, card) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(plugin, schedule) DO UPDATE SET cron = ?3, card = ?4",
                params![plugin, schedule, cron, card],
            )
            .map(|_| ())
            .map_err(|e| sql(&e))
    }

    /// Forgets the series of `plugin`'s `schedule` (it was stopped).
    ///
    /// # Errors
    /// A database error.
    pub fn drop_series(&self, plugin: &str, schedule: &str) -> Result<(), String> {
        self.conn
            .execute(
                "DELETE FROM series WHERE plugin = ?1 AND schedule = ?2",
                params![plugin, schedule],
            )
            .map(|_| ())
            .map_err(|e| sql(&e))
    }

    /// Stores the goal state `state` (JSON) of `plugin` for `day`, fetched at `at`.
    ///
    /// # Errors
    /// A database error.
    pub fn set_goal_state(
        &self,
        plugin: &str,
        day: &str,
        state: &str,
        at: i64,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO goal_state (plugin, day, state, fetched_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(plugin) DO UPDATE SET day = ?2, state = ?3, fetched_at = ?4",
                params![plugin, day, state, at],
            )
            .map(|_| ())
            .map_err(|e| sql(&e))
    }

    /// Forgets the goal state of `plugin` (it has no `[goals]` any more).
    ///
    /// # Errors
    /// A database error.
    pub fn drop_goal_state(&self, plugin: &str) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM goal_state WHERE plugin = ?1", params![plugin])
            .map(|_| ())
            .map_err(|e| sql(&e))
    }

    /// The goal states of `day` as `(plugin, state JSON)`, in plugin order.
    ///
    /// # Errors
    /// A database error.
    pub fn goal_states(&self, day: &str) -> Result<Vec<(String, String)>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT plugin, state FROM goal_state WHERE day = ?1 ORDER BY plugin")
            .map_err(|e| sql(&e))?;
        let rows = stmt
            .query_map(params![day], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| sql(&e))?;
        rows.collect::<Result<_, _>>().map_err(|e| sql(&e))
    }

    /// Records the offer `id` given at `at` in the logical `day`, not reported yet.
    ///
    /// # Errors
    /// A database error.
    pub fn add_offer(&self, id: &str, day: &str, at: i64) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO goal_offer (id, day, at) VALUES (?1, ?2, ?3)",
                params![id, day, at],
            )
            .map(|_| ())
            .map_err(|e| sql(&e))
    }

    /// Counts every offer given at or before `cutoff` and not reported as skipped at its
    /// `at + timeout`, and forgets offers older than `forget_before`.
    ///
    /// # Errors
    /// A database error.
    pub fn expire_offers(
        &self,
        cutoff: i64,
        timeout: i64,
        forget_before: i64,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE goal_offer SET outcome = 'skipped', settled_at = at + ?2
                 WHERE outcome IS NULL AND at <= ?1",
                params![cutoff, timeout],
            )
            .and_then(|_| {
                self.conn.execute(
                    "DELETE FROM goal_offer WHERE at < ?1",
                    params![forget_before],
                )
            })
            .and_then(|_| {
                self.conn.execute(
                    "DELETE FROM goal_offer_item
                     WHERE offer_id NOT IN (SELECT id FROM goal_offer)",
                    [],
                )
            })
            .map(|_| ())
            .map_err(|e| sql(&e))
    }

    /// The offers' record: used offers of `day`, the last used and the last skipped time, and
    /// the time of the latest offer not settled yet.
    ///
    /// # Errors
    /// A database error.
    pub fn offer_ledger(&self, day: &str) -> Result<OfferLedger, String> {
        self.conn
            .query_row(
                "SELECT
                   (SELECT COUNT(*) FROM goal_offer WHERE outcome = 'used' AND day = ?1),
                   (SELECT MAX(settled_at) FROM goal_offer WHERE outcome = 'used'),
                   (SELECT MAX(settled_at) FROM goal_offer WHERE outcome = 'skipped'),
                   (SELECT MAX(at) FROM goal_offer WHERE outcome IS NULL)",
                params![day],
                |r| {
                    Ok(OfferLedger {
                        used_today: r.get(0)?,
                        last_used: r.get(1)?,
                        last_skipped: r.get(2)?,
                        pending_since: r.get(3)?,
                    })
                },
            )
            .map_err(|e| sql(&e))
    }

    /// Settles the offer `id` as reported at `at`: `used` or skipped. A second report changes
    /// nothing. Answers the offer's outcome and whether this report settled it, none for an
    /// unknown id.
    ///
    /// # Errors
    /// A database error.
    pub fn report_offer(
        &self,
        id: &str,
        used: bool,
        at: i64,
    ) -> Result<Option<(String, bool)>, String> {
        let outcome = if used { "used" } else { "skipped" };
        let settled = self
            .conn
            .execute(
                "UPDATE goal_offer SET outcome = ?2, settled_at = ?3, reported = 1
                 WHERE id = ?1 AND reported = 0",
                params![id, outcome, at],
            )
            .map_err(|e| sql(&e))?;
        let outcome: Option<String> = self
            .conn
            .query_row(
                "SELECT outcome FROM goal_offer WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| sql(&e))?;
        Ok(outcome.map(|o| (o, settled > 0)))
    }

    /// Keeps the items (JSON) of the offer `id`.
    ///
    /// # Errors
    /// A database error.
    pub fn set_offer_items(&self, id: &str, items: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO goal_offer_item (offer_id, items) VALUES (?1, ?2)
                 ON CONFLICT(offer_id) DO UPDATE SET items = ?2",
                params![id, items],
            )
            .map(|_| ())
            .map_err(|e| sql(&e))
    }

    /// The items (JSON) of the offer `id`, none when they were not kept.
    ///
    /// # Errors
    /// A database error.
    pub fn offer_items(&self, id: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT items FROM goal_offer_item WHERE offer_id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| sql(&e))
    }

    /// The id and the items (JSON) of each offer of the logical `day` reported used.
    ///
    /// # Errors
    /// A database error.
    pub fn used_offer_items(&self, day: &str) -> Result<Vec<(String, String)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT o.id, i.items FROM goal_offer o JOIN goal_offer_item i ON i.offer_id = o.id
                 WHERE o.day = ?1 AND o.outcome = 'used' ORDER BY o.at",
            )
            .map_err(|e| sql(&e))?;
        let rows = stmt
            .query_map(params![day], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| sql(&e))?;
        rows.collect::<Result<_, _>>().map_err(|e| sql(&e))
    }

    /// The reminder state of every core goal the reminders have seen, by the goal's id.
    ///
    /// # Errors
    /// A database error.
    pub fn aim_marks(&self) -> Result<Vec<AimMark>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT aim_id, anchor, next, due_for, due_on, seen_entry, last_used, asked,
                   asked_at, reported
                 FROM aim_reminder ORDER BY aim_id",
            )
            .map_err(|e| sql(&e))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(AimMark {
                    aim: r.get(0)?,
                    anchor: r.get(1)?,
                    next: r.get(2)?,
                    due_for: r.get(3)?,
                    due_on: r.get(4)?,
                    seen_entry: r.get(5)?,
                    last_used: r.get(6)?,
                    asked: r.get(7)?,
                    asked_at: r.get(8)?,
                    reported: r.get(9)?,
                })
            })
            .map_err(|e| sql(&e))?;
        rows.collect::<Result<_, _>>().map_err(|e| sql(&e))
    }

    /// Stores the reminder state `mark` of its goal.
    ///
    /// # Errors
    /// A database error.
    pub fn set_aim_mark(&self, mark: &AimMark) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO aim_reminder
                   (aim_id, anchor, next, due_for, due_on, seen_entry, last_used, asked,
                    asked_at, reported)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(aim_id) DO UPDATE SET anchor = ?2, next = ?3, due_for = ?4,
                   due_on = ?5, seen_entry = ?6, last_used = ?7, asked = ?8, asked_at = ?9,
                   reported = ?10",
                params![
                    mark.aim,
                    mark.anchor,
                    mark.next,
                    mark.due_for,
                    mark.due_on,
                    mark.seen_entry,
                    mark.last_used,
                    mark.asked,
                    mark.asked_at,
                    mark.reported
                ],
            )
            .map(|_| ())
            .map_err(|e| sql(&e))
    }
}

/// A core goal's reminder state, kept from its last used reminder, or from the first time the
/// reminders saw the goal (ADR-0143, "Core goals in the channel").
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AimMark {
    /// The goal's id in the aims' store.
    pub aim: i64,
    /// The time its step was set or last moved when the reminder was used.
    pub anchor: i64,
    /// The index of the next step reminder after `anchor`.
    pub next: i64,
    /// The due day of the last due reminder used.
    pub due_for: Option<String>,
    /// The logical day that reminder was used on.
    pub due_on: Option<String>,
    /// The id of the journal's newest entry then, 0 for none.
    pub seen_entry: i64,
    /// When the last reminder was used, Unix seconds.
    pub last_used: i64,
    /// The `still_needed` asks used of a draft.
    pub asked: i64,
    /// When the last of them was used, 0 for none.
    pub asked_at: i64,
    /// The revision of the last closure reported, 0 for none.
    pub reported: i64,
}

/// The goal-nudge offers' record the gate reads (ADR-0143 section 5).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OfferLedger {
    /// Used offers of the logical day.
    pub used_today: i64,
    /// When the last used offer was reported.
    pub last_used: Option<i64>,
    /// When the last skipped offer was reported or timed out.
    pub last_skipped: Option<i64>,
    /// When the latest offer not reported yet was given.
    pub pending_since: Option<i64>,
}
