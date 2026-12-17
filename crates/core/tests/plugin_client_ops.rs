//! The plugin host's client socket ops and plugin names: an op the socket does not serve is
//! refused as an invalid request, and a package whose name holds `-` is refused.
//! Fixture packages run by the scripted `paseka-plugin-fake`. Fictional data only.

#![allow(missing_docs, clippy::unwrap_used)]

mod common;

use common::packages::{head, tool, write_package};
use common::{Scratch, ask, serve};
use paseka_contracts::generated::c12::RefusalCode;
use paseka_core::plugins::manifest::discover;

/// A product package `name` with one read tool.
fn product(name: &str) -> String {
    head(name, "product") + &tool("fake_context", "read")
}

#[test]
fn the_plugin_prompt_ops_are_refused_as_unknown() {
    let scratch = Scratch::new();
    write_package(&scratch.0.join("plugins"), "notes", &product("notes"));
    let socket = serve(&scratch);
    for op in ["prompts", "prompt", "prompt_set", "prompt_restore"] {
        let answer = ask(&socket, &format!(r#"{{"op": "{op}", "plugin": "notes"}}"#));
        assert!(!answer.ok, "{op}");
        let refusal = answer.refusal.unwrap();
        assert_eq!(refusal.code, RefusalCode::Invalid, "{op}");
        assert!(
            refusal.message.contains(&format!("unknown variant `{op}`")),
            "{}",
            refusal.message
        );
    }
    let listed = ask(&socket, r#"{"op": "plugins"}"#);
    assert!(listed.ok, "{:?}", listed.refusal);
}

#[test]
fn a_package_named_with_a_dash_is_refused_and_one_with_an_underscore_is_installed() {
    let scratch = Scratch::new();
    let dir = scratch.0.join("plugins");
    write_package(&dir, "a-b", &product("a-b"));
    write_package(&dir, "a_b", &product("a_b"));
    let (packages, refused) = discover(&dir);
    let names: Vec<&str> = packages.iter().map(|p| p.manifest.name.as_str()).collect();
    assert_eq!(names, ["a_b"]);
    assert_eq!(refused.len(), 1, "{refused:?}");
    let (name, line) = &refused[0];
    assert_eq!(name, "a-b");
    assert_eq!(line.lines().count(), 1, "{line}");
    assert!(
        line.ends_with("name \"a-b\" is not the directory's name or not a plugin name"),
        "{line}"
    );

    let socket = serve(&scratch);
    let listed = ask(&socket, r#"{"op": "plugins"}"#).result.unwrap();
    let listed: Vec<(&str, bool)> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["name"].as_str().unwrap(), p.get("refused").is_some()))
        .collect();
    assert_eq!(listed, [("a-b", true), ("a_b", false)]);
    let refused = ask(&socket, r#"{"op": "settings", "plugin": "a-b"}"#);
    assert_eq!(refused.refusal.unwrap().code, RefusalCode::UnknownPlugin);
}
