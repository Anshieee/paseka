//! A plugin's `notify` into the owner inbox (ADR-0177 section 14) with the real inbox store and
//! socket: at most 6 events per plugin in any hour, the rest folded into one event once the
//! window has room, each plugin's limit its own, a long text cut, the packet untrusted data; and
//! the `notify` of an agent, client or job run delivered through the outbox under its outbox id,
//! retried while the inbox is down, dropped with an audit line from a relayed call, without an
//! inbox or once its plugin is off. Fixture packages run by the scripted `paseka-plugin-fake`.

#![allow(missing_docs, clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};

use common::Scratch;
use common::inbox::{inbox_down, inbox_event, serve_inbox};
use common::packages::{audit, head, settings, stage, tool, write_package};
use paseka_contracts::generated::c12::Face;
use paseka_core::plugins::host::notify::{MAX_REF, MAX_TEXT, Notified, WINDOW};
use paseka_core::plugins::host::now;
use paseka_core::plugins::{Host, Settings};
use serde_json::{Map, Value, json};

/// An in-process host under `scratch` publishing to the inbox served at `inbox`.
fn host(scratch: &Scratch, inbox: (PathBuf, PathBuf)) -> Host {
    Host::open(Settings {
        inbox: Some(inbox),
        ..settings(scratch)
    })
    .unwrap()
}

/// The payload of the stored inbox event `id` as JSON, and its packet.
fn stored(root: &Path, id: &str) -> (Value, Value) {
    let packet = inbox_event(root, id).0.unwrap_or_else(|| panic!("no {id}"));
    let payload = serde_json::from_str(packet["payload"].as_str().unwrap()).unwrap();
    (payload, packet)
}

#[test]
fn seven_notifies_in_an_hour_give_six_events_and_one_fold_after_the_window() {
    let scratch = Scratch::new();
    let (root, socket) = serve_inbox(&scratch.0);
    let host = host(&scratch, (root.clone(), socket));
    let t = now();

    for (n, at) in (1..=6).zip((t + 10..).step_by(10)) {
        assert_eq!(
            host.plugin_notify("watcher", n, &format!("change {n}"), None, at),
            Ok(Notified::Published(format!("plugin:watcher:notify:{n}")))
        );
    }
    let (payload, packet) = stored(&root, "plugin:watcher:notify:1");
    assert_eq!(
        payload,
        serde_json::json!({"source": "plugin", "plugin": "watcher", "text": "change 1"})
    );
    assert_eq!(packet["kind"], "plugin_notify");
    assert_eq!(packet["trust"], "untrusted-source-data");

    // A retry after a lost answer keeps its id and its place: no seventh event, no fold.
    assert_eq!(
        host.plugin_notify("watcher", 3, "change 3", None, t + 70),
        Ok(Notified::Published("plugin:watcher:notify:3".to_owned()))
    );
    assert_eq!(inbox_event(&root, "").1, 6);

    assert_eq!(
        host.plugin_notify("watcher", 7, "change 7", None, t + 80),
        Ok(Notified::Folded)
    );
    assert_eq!(inbox_event(&root, "").1, 6);

    // Another plugin's limit is its own.
    assert_eq!(
        host.plugin_notify("tracker", 1, "due", Some("ticket-12"), t + 90),
        Ok(Notified::Published("plugin:tracker:notify:1".to_owned()))
    );
    let (payload, _) = stored(&root, "plugin:tracker:notify:1");
    assert_eq!(payload["ref"], "ticket-12");
    assert_eq!(inbox_event(&root, "").1, 7);

    // The fold waits for room: the first event leaves the window an hour after it.
    assert_eq!(host.notify_folds(t + 100), Some(t + 10 + WINDOW));
    assert_eq!(inbox_event(&root, "").1, 7);
    assert_eq!(host.notify_folds(t + 10 + WINDOW), None);
    let (payload, packet) = stored(&root, "plugin:watcher:notify:7");
    assert_eq!(
        payload,
        serde_json::json!({"source": "plugin", "plugin": "watcher", "folded": 1})
    );
    assert_eq!(packet["trust"], "untrusted-source-data");
    assert_eq!(inbox_event(&root, "").1, 8);
    assert_eq!(host.notify_folds(t + 20 + WINDOW), None);
    assert_eq!(inbox_event(&root, "").1, 8);
}

#[test]
fn a_text_over_the_limit_is_cut_to_its_first_characters() {
    let scratch = Scratch::new();
    let (root, socket) = serve_inbox(&scratch.0);
    let host = host(&scratch, (root.clone(), socket));
    let long = "\u{e9}".repeat(MAX_TEXT + 20);

    host.plugin_notify("watcher", 1, &long, None, now())
        .unwrap();
    let (payload, packet) = stored(&root, "plugin:watcher:notify:1");
    assert_eq!(payload["text"], "\u{e9}".repeat(MAX_TEXT));
    assert_eq!(packet["trust"], "untrusted-source-data");
}

/// The package `watcher`: its write tool `fake_data` for the agent and the client answers the
/// events of its arguments, and its hourly job runs it with those of its store's `events.json`.
fn watcher() -> String {
    head("watcher", "product")
        + "\n[[tool]]\nname = \"fake_data\"\nkind = \"write\"\nfaces = [\"agent\", \"client\"]\n\
           description_en = \"Answers its events.\"\ninput = \"schema/tools.json#/any\"\n\
           \n[[schedule]]\nid = \"poll\"\nevery = \"1h\"\ntool = \"fake_data\"\nquiet_hours = true\n"
}

/// A host over `packages` (name, `plugin.toml`) in `scratch`, all enabled, publishing to `inbox`.
fn with_packages(
    scratch: &Scratch,
    packages: &[(&str, String)],
    inbox: Option<(PathBuf, PathBuf)>,
) -> Host {
    let mut settings = settings(scratch);
    for (name, toml) in packages {
        write_package(&settings.dir, name, toml);
    }
    settings.inbox = inbox;
    let host = Host::open(settings).unwrap();
    for (name, _) in packages {
        host.enable(name, "en").unwrap();
    }
    host
}

fn notify(text: &str) -> Value {
    json!({"name": "notify", "payload": {"text": text}})
}

/// The arguments of a `fake_data` run answering `events`.
fn events(events: Value) -> Map<String, Value> {
    let mut args = Map::new();
    args.insert("events".to_owned(), events);
    args
}

/// The outbox ids of the `notify` events in the registry of `scratch`, in order.
fn notify_ids(scratch: &Scratch) -> Vec<i64> {
    let conn = rusqlite::Connection::open(scratch.0.join("state/host.sqlite")).unwrap();
    let mut rows = conn
        .prepare("SELECT id FROM outbox WHERE name = 'notify' ORDER BY id")
        .unwrap();
    rows.query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn a_notify_of_an_agent_client_or_job_run_is_published_once_under_its_outbox_id() {
    let scratch = Scratch::new();
    let (root, socket) = serve_inbox(&scratch.0);
    let host = with_packages(
        &scratch,
        &[("watcher", watcher())],
        Some((root.clone(), socket)),
    );
    let long = json!({"name": "notify", "payload": {
        "text": "t".repeat(MAX_TEXT + 5), "ref": "r".repeat(MAX_REF + 5),
    }});
    host.call(
        "watcher",
        "fake_data",
        events(json!([long])),
        Face::Client,
        "en",
    )
    .unwrap();
    let agent = json!([notify("From the agent."), {"name": "notify", "payload": {"ref": "x"}}]);
    host.call("watcher", "fake_data", events(agent), Face::Agent, "en")
        .unwrap();
    stage(&scratch, "watcher", &json!([notify("From the job.")]));
    let t = now();
    assert_eq!(host.run_jobs(t), Some(t + 3_600));
    // The notify without a text is dropped at once.
    assert!(audit(&host, "watcher").contains(&"notify without a text dropped".to_owned()));
    let ids = notify_ids(&scratch);
    assert_eq!(ids.len(), 3);

    assert_eq!(host.deliver_due(t), 3);
    let payload = |n: i64| stored(&root, &format!("plugin:watcher:notify:{n}")).0;
    assert_eq!(
        payload(ids[0]),
        json!({
            "source": "plugin", "plugin": "watcher",
            "text": "t".repeat(MAX_TEXT), "ref": "r".repeat(MAX_REF),
        })
    );
    assert_eq!(
        payload(ids[1]),
        json!({"source": "plugin", "plugin": "watcher", "text": "From the agent."})
    );
    assert_eq!(payload(ids[2])["text"], "From the job.");
    let (_, packet) = stored(&root, &format!("plugin:watcher:notify:{}", ids[2]));
    assert_eq!(packet["kind"], "plugin_notify");
    assert_eq!(packet["trust"], "untrusted-source-data");

    // Once: every delivery is done.
    assert_eq!(host.next_due(), None);
    assert_eq!(host.deliver_due(t + 3_600), 0);
    assert_eq!(inbox_event(&root, "").1, 3);
}

#[test]
fn with_the_inbox_down_a_notify_is_retried_and_published_under_the_same_id() {
    let scratch = Scratch::new();
    let (root, socket) = inbox_down(&scratch.0);
    let host = with_packages(
        &scratch,
        &[("watcher", watcher())],
        Some((root.clone(), socket)),
    );
    host.call(
        "watcher",
        "fake_data",
        events(json!([notify("Build 41 failed.")])),
        Face::Client,
        "en",
    )
    .unwrap();
    let [n] = notify_ids(&scratch)[..] else {
        panic!("one notify in the outbox");
    };
    let t = now();

    assert_eq!(host.deliver_due(t), 0);
    let failed = format!("delivery of event {n} notify failed: ");
    assert_eq!(
        audit(&host, "watcher")
            .iter()
            .filter(|line| line.starts_with(&failed))
            .count(),
        1
    );
    assert_eq!(host.next_due(), Some(t + 60));

    serve_inbox(&scratch.0);
    assert_eq!(host.deliver_due(t + 59), 0);
    assert_eq!(host.deliver_due(t + 60), 1);
    let (payload, _) = stored(&root, &format!("plugin:watcher:notify:{n}"));
    assert_eq!(payload["text"], "Build 41 failed.");
    assert_eq!(inbox_event(&root, "").1, 1);
    assert_eq!(host.next_due(), None);
    assert_eq!(host.deliver_due(t + 3_600), 0);
    assert_eq!(inbox_event(&root, "").1, 1);
}

#[test]
fn notifies_over_the_hourly_limit_are_folded_and_count_as_delivered() {
    let scratch = Scratch::new();
    let (root, socket) = serve_inbox(&scratch.0);
    let host = with_packages(
        &scratch,
        &[("watcher", watcher())],
        Some((root.clone(), socket)),
    );
    let seven: Vec<Value> = (1..=7).map(|i| notify(&format!("change {i}"))).collect();
    host.call(
        "watcher",
        "fake_data",
        events(json!(seven)),
        Face::Client,
        "en",
    )
    .unwrap();
    let ids = notify_ids(&scratch);
    assert_eq!(ids.len(), 7);
    let t = now();

    assert_eq!(host.deliver_due(t), 7);
    assert_eq!(host.next_due(), None);
    assert_eq!(inbox_event(&root, "").1, 6);
    let last = format!("plugin:watcher:notify:{}", ids[6]);
    assert_eq!(inbox_event(&root, &last).0, None);

    // The seventh comes back as the fold event under its own id once the window has room.
    assert_eq!(host.notify_folds(t), Some(t + WINDOW));
    assert_eq!(host.notify_folds(t + WINDOW), None);
    let (payload, _) = stored(&root, &last);
    assert_eq!(
        payload,
        json!({"source": "plugin", "plugin": "watcher", "folded": 1})
    );
    assert_eq!(inbox_event(&root, "").1, 7);
}

#[test]
fn a_notify_of_a_relayed_call_is_dropped_with_an_audit_line() {
    let scratch = Scratch::new();
    let (root, socket) = serve_inbox(&scratch.0);
    let lister = head("lister", "product") + &tool("fake_data", "read");
    let asker = head("asker", "product")
        + &tool("fake_call", "read")
        + "\n[[uses]]\nplugin = \"lister\"\nversion = \"^0.1\"\ntools = [\"fake_data\"]\nrequired = false\n";
    let host = with_packages(
        &scratch,
        &[("lister", lister), ("asker", asker)],
        Some((root.clone(), socket)),
    );
    let mut args = Map::new();
    args.insert("tool".to_owned(), json!("fake_data"));
    args.insert("args".to_owned(), json!({"events": [notify("Relayed.")]}));

    let relayed = host
        .call("asker", "fake_call", args, Face::Client, "en")
        .unwrap();
    assert_eq!(relayed["ok"], json!(true), "{relayed}");
    assert_eq!(
        audit(&host, "lister")
            .iter()
            .filter(|line| *line == "notify of a relayed call dropped")
            .count(),
        1
    );
    assert_eq!(notify_ids(&scratch), Vec::<i64>::new());
    assert_eq!(host.deliver_due(now()), 0);
    assert_eq!(inbox_event(&root, "").1, 0);
}

#[test]
fn without_an_inbox_a_notify_is_dropped_with_an_audit_line() {
    let scratch = Scratch::new();
    let host = with_packages(&scratch, &[("watcher", watcher())], None);
    host.call(
        "watcher",
        "fake_data",
        events(json!([notify("Nobody reads this.")])),
        Face::Client,
        "en",
    )
    .unwrap();

    assert!(audit(&host, "watcher").contains(&"notify dropped: no inbox is configured".to_owned()));
    assert_eq!(notify_ids(&scratch), Vec::<i64>::new());
    assert_eq!(host.next_due(), None);
}

#[test]
fn a_notify_of_a_plugin_turned_off_before_its_delivery_is_dropped() {
    let scratch = Scratch::new();
    let (root, socket) = inbox_down(&scratch.0);
    let host = with_packages(
        &scratch,
        &[("watcher", watcher())],
        Some((root.clone(), socket)),
    );
    host.call(
        "watcher",
        "fake_data",
        events(json!([notify("Build 42 failed.")])),
        Face::Client,
        "en",
    )
    .unwrap();
    let [n] = notify_ids(&scratch)[..] else {
        panic!("one notify in the outbox");
    };
    let t = now();
    assert_eq!(host.deliver_due(t), 0);
    host.disable("watcher", "en").unwrap();
    serve_inbox(&scratch.0);

    assert_eq!(host.deliver_due(t + 60), 1);
    assert!(audit(&host, "watcher").contains(&format!("notify {n} dropped: the plugin is off")));
    assert_eq!(host.next_due(), None);
    assert_eq!(inbox_event(&root, "").1, 0);
}
