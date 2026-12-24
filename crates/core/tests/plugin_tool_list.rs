//! The `tools/list` of the plugins' host over the four first-party packages, one of them off:
//! byte for byte the `agent` tools of the enabled ones in order, each with its description and
//! input schema, before the host's own.

#![allow(missing_docs, clippy::unwrap_used)]

mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use common::Scratch;
use common::packages::settings;
use paseka_contracts::generated::c12::Face;
use paseka_core::plugins::manifest::{discover, text_in};
use paseka_core::plugins::registry::Registry;
use paseka_core::plugins::{Host, Settings, mcp};
use serde_json::json;

#[test]
fn the_tool_list_holds_every_agent_tool_of_the_enabled_packages_byte_for_byte() {
    let scratch = Scratch::new();
    let settings = Settings {
        dir: PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins")),
        ..settings(&scratch)
    };
    let (packages, refused) = discover(&settings.dir);
    assert_eq!((packages.len(), refused.len()), (4, 0));
    fs::create_dir_all(&settings.state).unwrap();
    let registry = Registry::open(&settings.state.join("host.sqlite")).unwrap();
    for p in &packages {
        registry
            .set_plugin(p.name(), "0.0.0", "", p.name() != "garmin")
            .unwrap();
    }
    drop(registry);

    let mut expected = Vec::new();
    for p in packages.iter().filter(|p| p.name() != "garmin") {
        for tool in p.tools().iter().filter(|t| t.faces.contains(&Face::Agent)) {
            expected.push(
                json!({
                    "name": tool.name,
                    "description": text_in(&tool.description, settings.lang),
                    "inputSchema": p.input_schema(tool),
                })
                .to_string(),
            );
        }
    }
    assert!(expected.len() > 20, "{}", expected.len());
    drop(packages);
    let host = Arc::new(Host::open(settings).unwrap());
    let server = mcp::Server::new(host, "token".to_owned());
    let listed = server.list().to_string();
    assert!(
        listed.starts_with(&format!("{{\"tools\":[{},", expected.join(","))),
        "{listed}"
    );
}
