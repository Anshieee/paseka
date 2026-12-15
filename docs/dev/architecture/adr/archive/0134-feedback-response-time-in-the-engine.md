# ADR-0134: feedback phase 1 in the engine and the channel: response time and the signals the engine sees

Status: accepted, archived: ADR-0127, "From ADR-0134"
Date: 2026-11-30
Affects: crates/engine, crates/channels, crates/feedback
Relates to: ADR-0127 (feedback, accepted; its sections 2 to 4), ADR-0131 (the crate `paseka-feedback`), ADR-0116 (the event journal)

## Context

ADR-0127 section 3 asks the engine to journal the response time the owner feels and section 2 the
engine-side signals (`rephrased`, `reset_after_reply`, `stopped`). ADR-0131 made `paseka-feedback
collect` read those fields when they appear. This records how the engine and `paseka-tg` give them.

## Decision

1. C6 0.16.0, additive: `SubmitTurnRequest.received_at` and `stt_ms`. `paseka-tg` sets
   `received_at` to the Telegram date of the turn's first message (seconds, as milliseconds), so
   the time includes the Bot API's delivery; an internal wake-up has none. `stt_ms` stays unset
   until the channel times its transcription.
2. The engine's `turn` line gains `queue_ms` (from `received_at` to the turn's start), `stt_ms`,
   `similar_to_previous` and `gap_s`. The engine keeps, per session key and in memory only, the
   character trigrams of the owner's previous prompt (at most 1,024) and when its reply ended
   (`src/feedback.rs`); a prompt with a Jaccard similarity of at least 0.5 is similar.
3. Deviation from ADR-0127 section 3.2: `first_visible_ms`, `total_ms` and `reply_chars` are a
   journal line of their own, `timing`, written right after `turn_end`, because `turn_end` is
   written inside the agent loop before the turn's reply is handed over. First visible is the
   first interim, else the reply.
4. `/new` is journaled as a `reset` line with `gap_s` (since the session's last reply) when the
   first turn of the new session starts; `stopped` comes from a turn that ended `interrupted`, so
   no separate `interrupt` kind is written.
5. `paseka-tg` answers `/bug [words]` (a `bug` mark, then `paseka-feedback draft latest`, the
   report shown as it will leave), `/feedback` (`digest`), `/feedback send <hash>` (`approve`,
   then `export`: the file as a document and, for a report, the link of the public issue),
   `/feedback no <hash>` (`reject`) and `/insights [days]` by running `paseka-feedback` from its own
   directory on a thread of its own, never as a turn; its unit gets `paseka/feedback` as a state
   directory. A `/bug` attaches to the newest turn before it (the reply-to target is a gap).
6. C6 `draft_bug_report` (ADR-0127 section 8.3): `paseka-feedback draft` asks the engine over
   its C6 Unix socket (`engine.c6_socket`; local IPC, no network) with the case's journal session,
   the owner's words, `feedback.bug_window` and `feedback.bug_route`. The engine reads that
   session's last messages from its journal (the window is the session's last `window + 1`
   messages with text, at most 2,000 characters each and 24,000 in all, not cut at the turn),
   wraps them as a record of data, and sends one request with no tools and at most 800 output
   tokens, retried once; the answer must hold a JSON story, else the report is "not drafted". It
   journals nothing and sends nothing to the channel. The window comes back for the quote guard;
   the guard's exact names are the owner's MCP servers and route aliases, which `paseka-feedback`
   reads from `paseka.toml` itself (the host's secret values are a gap until the stash hands them
   over). Offered drafts, edits and [Add messages] are gaps of phase 1.
7. An owner's emoji reaction on one of the bot's messages (the channel's sent-message texts say
   whose it is) is also a mark: `paseka-tg` runs `paseka-feedback mark --reaction <emoji> --at
   <the reaction's Telegram date>`, which sorts it into `feedback.negative_reactions` or
   `feedback.positive_reactions` or ignores it; `collect` attaches it to the newest turn before
   it. The reaction still wakes the agent as before (ADR-0088). The reacted message's own turn is
   a gap, as for `/bug`.
8. The journal's allowlist (`events::project`) and `paseka-feedback`'s `outward.rs` both name the
   new fields and kinds, numbers and booleans only.

## Consequences

- `slow`, `rephrased`, `reset_after_reply` and `stopped` become real signals; the insights and
  batches carry response-time percentiles.
- The trigram memory is lost on a restart of the engine: the first turn after one is never
  `rephrased`.
