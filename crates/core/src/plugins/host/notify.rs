//! A plugin's `notify` into the owner inbox (ADR-0177 section 14): the `notify` of a run of face
//! `agent`, `client` or `host` but the evening one goes through the outbox to the listener
//! [`INBOX`], whose delivery publishes it as one C1 `plugin_notify` numbered by its outbox id, at
//! most [`LIMIT`] events per plugin in any [`WINDOW`], the notifies over it folded into one event
//! that counts them once the plugin's window has room again.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use paseka_contracts::generated::c1::Kind;
use paseka_contracts::generated::c12::{EventOut, Refusal, RequestFace};
use serde_json::{Map, Value, json};

use super::{Host, internal, lock};
use crate::inbox::publish_event;
use crate::plugins::manifest;
use crate::plugins::registry::Due;

/// The most events of one plugin published in any [`WINDOW`], its fold events included.
pub const LIMIT: usize = 6;
/// The window of the limit in seconds.
pub const WINDOW: i64 = 3_600;
/// The most characters of a notify's text; the host cuts a longer one.
pub const MAX_TEXT: usize = 280;
/// The most characters of a notify's reference; the host cuts a longer one.
pub const MAX_REF: usize = 200;
/// Seconds before a failed fold event is tried again.
const RETRY: i64 = 60;
/// The listener of a plugin's `notify` in the outbox, the owner inbox: not a plugin name, so it
/// never takes a package's delivery.
pub const INBOX: &str = "core:inbox";

/// What became of one notify.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notified {
    /// Published as the inbox event of this id.
    Published(String),
    /// Over the limit: counted into the plugin's next fold event.
    Folded,
}

/// The notify counters of every plugin. They live in the host process only: a restart starts
/// them empty, so the hour of a restart may carry up to [`LIMIT`] more events of a plugin.
#[derive(Debug, Default)]
pub struct Limits(Mutex<HashMap<String, Window>>);

#[derive(Debug, Default)]
struct Window {
    /// The number and publish time of each event of the last [`WINDOW`].
    sent: VecDeque<(u64, i64)>,
    /// How many notifies went over the limit since the last fold.
    over: u64,
    /// The number of the last of them, which names their fold event.
    last: u64,
    /// The fold event being published until the inbox takes it.
    fold: Option<Fold>,
}

#[derive(Debug, Clone, Copy)]
struct Fold {
    n: u64,
    count: u64,
    /// When to try it (again).
    at: i64,
}

impl Window {
    /// Drops the events that left the window at `now` and answers whether one more fits.
    fn room(&mut self, now: i64) -> bool {
        while self.sent.front().is_some_and(|&(_, at)| at <= now - WINDOW) {
            self.sent.pop_front();
        }
        self.sent.len() < LIMIT
    }

    /// When this window next needs the fold step: none while it holds no count.
    fn due(&mut self, now: i64) -> Option<i64> {
        if let Some(fold) = self.fold {
            return Some(fold.at);
        }
        if self.over == 0 {
            return None;
        }
        if self.room(now) {
            return Some(now);
        }
        self.sent.front().map(|&(_, at)| at + WINDOW)
    }
}

/// The C1 id of event `n` of `plugin`.
fn event_id(plugin: &str, n: u64) -> String {
    format!("plugin:{plugin}:notify:{n}")
}

/// The first `max` characters of `text`.
fn cut(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

impl Host {
    /// Publishes notify `n` of `plugin` at `now` as one C1 `plugin_notify` with `text` (cut to
    /// [`MAX_TEXT`] characters) and `reference` (cut to [`MAX_REF`]), or counts it into the fold
    /// when the plugin's window is full. `n` is the caller's number of this notify, unique for
    /// the plugin; a retry with the same `n` reuses its id and its place in the window.
    ///
    /// # Errors
    /// `plugin` is not a plugin name, no inbox is configured, or the publish failed (the notify
    /// keeps its place, so a retry publishes it).
    pub fn plugin_notify(
        &self,
        plugin: &str,
        n: u64,
        text: &str,
        reference: Option<&str>,
        now: i64,
    ) -> Result<Notified, String> {
        if !manifest::is_name(plugin) {
            return Err(format!("{plugin:?} is not a plugin name"));
        }
        let (root, socket) = self
            .settings
            .inbox
            .clone()
            .ok_or("no inbox is configured")?;
        {
            let mut windows = lock(&self.notices.0);
            let window = windows.entry(plugin.to_owned()).or_default();
            let retry = window.sent.iter().any(|&(m, _)| m == n);
            if !retry && !window.room(now) {
                window.over += 1;
                window.last = n;
                drop(windows);
                self.notify();
                return Ok(Notified::Folded);
            }
            if !retry {
                window.sent.push_back((n, now));
            }
        }
        let mut payload = Map::new();
        payload.insert("source".into(), json!("plugin"));
        payload.insert("plugin".into(), json!(plugin));
        payload.insert("text".into(), json!(cut(text, MAX_TEXT)));
        if let Some(reference) = reference {
            payload.insert("ref".into(), json!(cut(reference, MAX_REF)));
        }
        let id = event_id(plugin, n);
        publish_event(
            &root,
            &socket,
            Kind::PluginNotify,
            &id,
            &json!(payload).to_string(),
        )?;
        Ok(Notified::Published(id))
    }

    /// The outbox payload of `event`, a `notify` of `plugin`'s run of `face` that is not its
    /// evening run: `text` cut to [`MAX_TEXT`] characters and `ref` to [`MAX_REF`]. None, with an
    /// audit line of the plugin, for the notify of a relayed call (face `plugin`), one without a
    /// text, and any while no inbox is configured, which would only retry it for a day.
    pub(super) fn notify_payload(
        &self,
        plugin: &str,
        event: &EventOut,
        face: RequestFace,
    ) -> Option<String> {
        let field = |key: &str| event.payload.get(key).and_then(Value::as_str);
        let text = field("text").filter(|text| !text.is_empty());
        let dropped = if face == RequestFace::Plugin {
            Some("notify of a relayed call dropped")
        } else if self.settings.inbox.is_none() {
            Some("notify dropped: no inbox is configured")
        } else if text.is_none() {
            Some("notify without a text dropped")
        } else {
            None
        };
        if let Some(why) = dropped {
            self.audit(plugin, why);
            return None;
        }
        let mut payload = Map::new();
        payload.insert("text".into(), json!(cut(text?, MAX_TEXT)));
        if let Some(reference) = field("ref") {
            payload.insert("ref".into(), json!(cut(reference, MAX_REF)));
        }
        Some(Value::Object(payload).to_string())
    }

    /// Delivers the outbox's notify `due` to the inbox at `now` through [`Host::plugin_notify`]
    /// with its outbox id as `n`, so each retry reuses its C1 id; a folded notify counts as
    /// delivered. One of a plugin turned off since it was written, or written while an inbox was
    /// configured and delivered under a config without one, is dropped with an audit line.
    ///
    /// # Errors
    /// The publish failed: the outbox tries it again.
    pub(super) fn publish_notify(&self, due: &Due, now: i64) -> Result<(), Refusal> {
        let plugin = due.emitter.as_str();
        let n = due.outbox_id;
        if !self.enabled(plugin) {
            self.audit(plugin, &format!("notify {n} dropped: the plugin is off"));
            return Ok(());
        }
        if self.settings.inbox.is_none() {
            self.audit(
                plugin,
                &format!("notify {n} dropped: no inbox is configured"),
            );
            return Ok(());
        }
        let payload: Map<String, Value> = serde_json::from_slice(due.payload.as_bytes())
            .map_err(|e| internal(format!("notify {n}: payload: {e}")))?;
        let field = |key: &str| payload.get(key).and_then(Value::as_str);
        let text = field("text").ok_or_else(|| internal(format!("notify {n}: no text")))?;
        let number = u64::try_from(n).map_err(|e| internal(format!("notify {n}: {e}")))?;
        self.plugin_notify(plugin, number, text, field("ref"), now)
            .map(|_| ())
            .map_err(internal)
    }

    /// Publishes one fold event (`folded`, the count) for each plugin with notifies over the
    /// limit once its window has room again, and answers when to look again: none while no
    /// count is held or no inbox is configured. A failed one is tried again a minute later.
    pub fn notify_folds(&self, now: i64) -> Option<i64> {
        let (root, socket) = self.settings.inbox.clone()?;
        let mut tries = Vec::new();
        {
            let mut windows = lock(&self.notices.0);
            for (plugin, window) in windows.iter_mut() {
                if window.fold.is_none() && window.over > 0 && window.room(now) {
                    window.fold = Some(Fold {
                        n: window.last,
                        count: window.over,
                        at: now,
                    });
                    window.sent.push_back((window.last, now));
                    window.over = 0;
                }
                if let Some(fold) = window.fold.filter(|f| f.at <= now) {
                    tries.push((plugin.clone(), fold));
                }
            }
        }
        for (plugin, fold) in tries {
            let payload = json!({"source": "plugin", "plugin": plugin, "folded": fold.count});
            let id = event_id(&plugin, fold.n);
            let outcome = publish_event(
                &root,
                &socket,
                Kind::PluginNotify,
                &id,
                &payload.to_string(),
            );
            if let Err(e) = &outcome {
                eprintln!("paseka-plugins: fold event {id}: {e}");
            }
            if let Some(window) = lock(&self.notices.0).get_mut(&plugin) {
                window.fold = match outcome {
                    Ok(()) => None,
                    Err(_) => Some(Fold {
                        at: now + RETRY,
                        ..fold
                    }),
                };
            }
        }
        let mut windows = lock(&self.notices.0);
        windows.retain(|_, w| {
            w.room(now);
            !w.sent.is_empty() || w.over > 0 || w.fold.is_some()
        });
        windows.values_mut().filter_map(|w| w.due(now)).min()
    }
}
