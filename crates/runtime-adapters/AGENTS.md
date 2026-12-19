# AGENTS.md — `paseka-runtime-adapters`

The Rust client of C6, the contract between the core and an agent runtime. The engine serves C6
itself (ADR-0009) and no foreign runtime has an adapter. Nothing released links this client: the core
and the channel have their own (ADR-0008); here it pins the wire (`tests/c6_client.rs`) and drives the
built engine over C6 (`tests/engine.rs`).

Read the root `AGENTS.md` first. Rules specific to this crate:

- The only crate allowed to know about Hermes (or any other runtime).
- `src/client.rs` follows ADR-0008 and the C6 schema; change them together.
- Talk to other modules only through `paseka-contracts` and the wire; a new dependency needs an ADR.
- Check: as the root `AGENTS.md`, "Commands", says.
