# AGENTS.md: `paseka-connector-google`

The Google source connectors of C11 (ADR-0191), one binary each: `paseka-connector-gmail` puts
the owner's Gmail messages into the archive. They share the run's key and its token refresh
(`google`), the dial through the runner's broker (`broker`), the read-only guard (`guard`) and
the C11 lines (`stdio`).

Read the root `AGENTS.md` first. Rules specific to this crate:

- Speak only C11: one `Request` line on stdin, `Line`s on stdout built from the generated
  `paseka_contracts::generated::c11` types, each item followed by its checkpoint, `done` or
  `error` last; free text on stderr.
- Read only. Every request goes through `guard::ReadOnly`, the one place that lists what may be
  called: `POST` of the token refresh, and `GET` of the read paths of each Google API. A new
  call is a new line there, with the test of `tests/guard.rs`; never call a client around it.
- The network is the broker's fd 3 only (ADR-0056 section 5.3), TLS through `paseka-https`. The
  feature `loopback-http` with `--loopback 127.0.0.1:PORT` is for tests only; a release build
  never enables it.
- The key comes only from the run's key file: `GOOGLE_OAUTH_CLIENT` and `GOOGLE_OAUTH_TOKEN`,
  one `NAME=<JSON string>` line each, parsed by `paseka-stash`. No secret, access token, message
  text or Google error message reaches an error, stderr or an item's cursor; errors name the
  secret, the call and the HTTP and Google status words only.
- Test builders live only in `tests/common/mod.rs`.
- Dependencies are `paseka-contracts`, `serde_json`, `rustix`, `listenfd`, `paseka-https` and
  `paseka-stash` (ADR-0191); a new one needs an ADR.
- Check: as the root `AGENTS.md`, "Commands", says.
