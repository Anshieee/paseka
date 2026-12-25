//! The agent loop with its usual settings and a denying policy for the engine's tests. A test
//! crate uses it with `mod agent_setup;`.

#![allow(dead_code, reason = "each test crate uses its own part of the helpers")]

use std::path::Path;

use paseka_engine::agent::{Agent, DEFAULT_CONCURRENT_TOOL_TIMEOUT, Template};
use paseka_engine::gateway::Client;
use paseka_engine::policy::{Chain, Origin, Policy, Verdict};
use paseka_engine::tools::Registry;
use paseka_engine::wire::c4g::ToolCall;

/// The agent loop of a turn with the default tool timeout and the empty-answer guard, and
/// nothing optional.
pub(crate) fn agent<'a>(
    client: &'a Client,
    tools: &'a Registry,
    chain: &'a mut Chain,
    cwd: &'a Path,
    template: &'a Template,
) -> Agent<'a> {
    Agent {
        client,
        tools,
        chain,
        cwd,
        template,
        batch_timeout: Some(DEFAULT_CONCURRENT_TOOL_TIMEOUT),
        owner_budget: None,
        empty_guard: true,
        origin: Origin::Other,
        compaction: None,
        context: None,
        images: Vec::new(),
        interim: None,
        trace: None,
        steers: None,
    }
}

/// Denies calls of one tool name.
pub(crate) struct DenyTool(pub(crate) &'static str);

impl Policy for DenyTool {
    fn name(&self) -> &'static str {
        "deny-tool"
    }

    fn pre_tool(&mut self, call: &ToolCall, _cwd: &Path) -> Verdict {
        if call.name == self.0 {
            Verdict::Deny("not this tool".into())
        } else {
            Verdict::Allow
        }
    }
}
