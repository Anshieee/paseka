//! Finished turns in a journal and the search over it for the engine's tests. A test crate uses
//! it with `mod fake_gateway; mod journal_turns;`.

#![allow(dead_code, reason = "each test crate uses its own part of the helpers")]

use paseka_engine::agent::{Ended, Outcome};
use paseka_engine::journal::search::{Search, Sort};
use paseka_engine::journal::{Journal, Turn};
use paseka_engine::wire::c4g::{Message, Role, StopReason};

use crate::fake_gateway::text_block;

/// A message of `role` with the one block `text`.
pub(crate) fn text(role: Role, text: &str) -> Message {
    Message {
        role,
        content: vec![text_block(text)],
    }
}

/// Appends the next turn of `session`, ended at `at`: `prompt` and the reply `reply`.
pub(crate) fn append_turn(
    journal: &mut Journal,
    session: u64,
    prompt: &str,
    reply: &str,
    at: i64,
) -> Turn {
    let turn = journal.next_turn(session).unwrap();
    let out = Outcome {
        messages: vec![text(Role::Assistant, reply)],
        steps: vec![],
        ended: Ended::Stopped(StopReason::End),
        compacted: None,
    };
    journal
        .append(turn, &[text(Role::User, prompt)], &out, at)
        .unwrap();
    turn
}

/// A search for `query` in every session, the 50 best hits.
pub(crate) fn find(query: &str) -> Search<'_> {
    Search {
        query,
        roles: &[],
        session: None,
        since: None,
        until: None,
        sort: Sort::Rank,
        limit: 50,
    }
}
