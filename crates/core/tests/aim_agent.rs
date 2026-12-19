//! The core's goals in the secretary's owner turn (ADR-0189, amendment of 2026-12-19): the
//! `<goals-live>` block that `goals_context` carries lists only live goals, and the MCP face's
//! tools `aim_close`, `aim_update` and `aim_step` write as the owner. Synthetic data only.

#![allow(missing_docs, clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::thread;

use common::{Scratch, aim_ok, create_request, packages};
use paseka_contracts::generated::c12::RefusalCode;
use paseka_contracts::plugin_client::{AimActor, AimGoal, AimRevision, AimState, AimsList};
use paseka_core::plugins::host::aim_agent::{AIM_CLOSE, AIM_STEP, AIM_UPDATE};
use paseka_core::plugins::{Host, client, mcp};
use serde_json::{Map, Value, json};

/// A host on its client socket, the host itself kept for the MCP face.
fn host(scratch: &Scratch) -> (std::path::PathBuf, Arc<Host>) {
    let settings = packages::settings(scratch);
    let socket = settings.socket.clone();
    let listener = client::bind(&socket).unwrap();
    let host = Arc::new(Host::open(settings).unwrap());
    let served = Arc::clone(&host);
    thread::spawn(move || client::serve(&served, &listener));
    (socket, host)
}

fn args(value: &Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

fn block(socket: &std::path::Path) -> Option<String> {
    let context: Value = aim_ok(socket, &json!({"op": "goals_context"}));
    context["aims"].as_str().map(str::to_owned)
}

#[test]
fn the_face_lists_the_goal_tools_and_the_block_shows_only_live_goals() {
    let scratch = Scratch::new();
    let (socket, host) = host(&scratch);
    let face = mcp::Server::new(Arc::clone(&host), "token".to_owned());
    let names: Vec<String> = face.list()["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect();
    for name in [AIM_CLOSE, AIM_UPDATE, AIM_STEP] {
        assert!(names.contains(&name.to_owned()), "{names:?}");
    }
    assert_eq!(block(&socket), None, "no goal, no block");

    let extra = json!({"next_step": {"text": "send the synthetic form", "owner": "owner"},
                       "due": "2030-03-18"});
    let visa: AimGoal = aim_ok(
        &socket,
        &create_request("a synthetic visa is issued", "open", &extra),
    );
    let gym: AimGoal = aim_ok(
        &socket,
        &create_request("a synthetic gym is joined", "draft", &json!({})),
    );
    let done: AimGoal = aim_ok(
        &socket,
        &create_request("a synthetic loan is repaid", "open", &json!({})),
    );
    let closed = host
        .agent_aim(
            AIM_CLOSE,
            &args(&json!({"goal": done.id, "state": "done", "text": "the bank confirmed it"})),
        )
        .unwrap();
    assert_eq!(closed["state"], "done");

    let text = block(&socket).unwrap();
    assert!(text.starts_with("<goals-live>\n"), "{text}");
    let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("- ")).collect();
    assert_eq!(
        lines,
        [
            format!(
                "- goal {} [open]: a synthetic visa is issued | next step (the owner): send the \
                 synthetic form | due 2030-03-18",
                visa.id
            ),
            format!("- goal {} [draft]: a synthetic gym is joined", gym.id),
        ],
        "a done goal is never offered as live"
    );
}

#[test]
fn the_goal_tools_write_as_the_owner_and_refuse_what_they_cannot_do() {
    let scratch = Scratch::new();
    let (socket, host) = host(&scratch);
    let id = aim_ok::<AimGoal>(
        &socket,
        &create_request("a synthetic visa is issued", "open", &json!({})),
    )
    .id;

    let step = host
        .agent_aim(
            AIM_STEP,
            &args(&json!({"goal": id, "text": "the owner\nsent the synthetic form"})),
        )
        .unwrap();
    assert_eq!(step["recorded"], "the owner sent the synthetic form");

    let updated = host
        .agent_aim(
            AIM_UPDATE,
            &args(&json!({"goal": id, "due": "2030-04-01",
                          "next_step": {"text": "wait for the consulate", "owner": "third_party"},
                          "text": "the consulate moved the date"})),
        )
        .unwrap();
    assert_eq!(updated["changed"], json!(["next_step", "due"]));
    let again = host
        .agent_aim(AIM_UPDATE, &args(&json!({"goal": id, "due": "2030-04-01"})))
        .unwrap();
    assert_eq!(
        (again["changed"].clone(), again["unchanged"].clone()),
        (json!([]), json!(["due"]))
    );

    let wrong_day = host
        .agent_aim(AIM_UPDATE, &args(&json!({"goal": id, "due": "01.04.2030"})))
        .unwrap_err();
    assert_eq!(wrong_day.code, RefusalCode::Invalid);
    let reopen = host
        .agent_aim(
            AIM_CLOSE,
            &args(&json!({"goal": id, "state": "open", "text": "x"})),
        )
        .unwrap_err();
    assert_eq!(reopen.code, RefusalCode::Invalid);
    let missing = host
        .agent_aim(AIM_STEP, &args(&json!({"goal": 999, "text": "x"})))
        .unwrap_err();
    assert_eq!(missing.code, RefusalCode::NotFound, "{}", missing.message);

    host.agent_aim(
        AIM_CLOSE,
        &args(&json!({"goal": id, "state": "done", "text": "the visa is in hand"})),
    )
    .unwrap();
    let listed: AimsList = aim_ok(&socket, &json!({"op": "aims_list"}));
    let goal = &listed.aims[0];
    assert_eq!(goal.state, AimState::Done);
    let journal: Vec<(&str, bool)> = goal
        .journal
        .iter()
        .map(|e| (e.text.as_str(), e.source.starts_with("chat:owner_tool:")))
        .collect();
    assert_eq!(
        journal,
        [
            ("the owner sent the synthetic form", true),
            ("the visa is in hand", true)
        ]
    );
    let history: Vec<AimRevision> = aim_ok(&socket, &json!({"op": "aim_history", "aim": id}));
    let last = history.last().unwrap();
    assert_eq!(last.actor, Some(AimActor::Owner));
    assert_eq!(
        last.reason, "the owner said in chat: the visa is in hand",
        "{history:?}"
    );
    assert_eq!(block(&socket), None, "the closed goal leaves the block");
}
