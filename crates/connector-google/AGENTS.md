# AGENTS.md: `paseka-connector-google`

The Google source connectors of C11 (ADR-0191), one binary each: `paseka-connector-gmail` puts
the owner's Gmail messages into the archive. They share the calls through the runner's broker
(`broker`) and the C11 lines (`stdio`).

Read the root `AGENTS.md` first. Rules specific to this crate:

- Speak only C11: one `Request` line on stdin, `Line`s on stdout built from the generated
  `paseka_contracts::generated::c11` types, each item or `too_large` line followed by its
  checkpoint, `done` or `error` last; free text on stderr.
- No credential and no connection of its own. Every request is a `BrokerCall` on the broker's
  fd 3 (`broker::Broker::call`); the broker holds the owner's grant, sends only the operations
  the registry's `google` entry declares and the caller's policy allows, and answers the
  response or a `BrokerCallError`. A new call is an operation of that entry in `paseka-stash`,
  with its tag; a write is never sent by a scheduled run.
- No message text, subject or Google error message reaches an error, stderr or an item's
  cursor; errors name the call and the HTTP and Google status words, or carry the broker's
  message, which holds no secret.
- Test builders live only in `tests/common/mod.rs`.
- Dependencies are `paseka-contracts`, `serde_json`, `rustix`, `listenfd` and `paseka-stash`
  (ADR-0191); a new one needs an ADR.
- Check: as the root `AGENTS.md`, "Commands", says.
