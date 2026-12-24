# ADR-0200: paseka-feedback checks the engine's uid with rustix

Status: accepted
Date: 2026-12-24
Affects: crates/feedback, dep:rustix
Relates to: ADR-0008 (the C6 transport), ADR-0134 (the drafted bug report), ADR-0007 (rustix for
  `SO_PEERCRED`)

## Context

C6 has each side refuse a peer whose `SO_PEERCRED` uid differs from its own effective uid, and the
client checks before it sends any byte (`x-transport.peer_check`). `paseka-feedback` sends the owner's
words of a bug report to the engine's socket and trusts the drafted story, and it did not check
(issue #877). The standard library has no stable call for `SO_PEERCRED`, and the workspace denies
`unsafe`.

## Decision

`paseka-feedback` links `rustix`, features `net` and `process`: `socket_peercred` on the connection and
`geteuid` for its own uid. It is the crate and the call of the other C6 clients, locked in the
workspace since ADR-0007. A server of another uid is an error before a byte is sent, and the report is
then made without a drafted story, as when the engine does not answer.

## Consequences

- No new third-party crate in `Cargo.lock`.
- An engine run as another uid than `paseka-feedback` no longer drafts; C6 never allowed that.
