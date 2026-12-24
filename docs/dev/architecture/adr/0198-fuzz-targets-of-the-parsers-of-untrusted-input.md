# ADR-0198: The fuzz crate links the parsers of other untrusted input

Status: accepted
Date: 2026-12-24
Affects: dep:paseka-channels, dep:paseka-civil, dep:paseka-contracts, dep:paseka-https,
  dep:paseka-intake, dep:paseka-priv, dep:paseka-stash, dep:paseka-toml-subset, crates/stash
Relates to: ADR-0087 (its section "From ADR-0090": the fuzz crate), ADR-0073 (the privileged
  helper's wire), ADR-0118 section 4.1 and ADR-0136 (the TOML subset), ADR-0128 (the stash),
  ADR-0137 (intake)

## Context

The fuzz crate `fuzz/` (ADR-0087, "From ADR-0090") holds the cargo-fuzz targets of the release
Assurance workflow. Its 9 targets cover only the encoder engine and the garden's helper pipe, so
it links only `paseka-infer` and `paseka-garden`. Several other parsers read bytes from outside
the process and have no target:

- the TOML subset of the config files and its lenient reader of other programs' files;
- Telegram ingress: the update JSON and the owner's commands;
- the request line of the root daemon `paseka-priv serve`;
- the HTTP/1.1 reader and body checks of `paseka-intake`, the only reader of bytes from strangers;
- the HTTP/1.1 response parser of `paseka-https`;
- the `/secret` form payload, the sealed store and base64url of `paseka-stash`;
- the C9 decoders of `paseka-contracts` and the TZif reader of `paseka-civil`.

These are issues #895 and #1008 to #1012.

## Decision

- `fuzz/Cargo.toml` depends by path on `paseka-toml-subset`, `paseka-channels`, `paseka-priv`,
  `paseka-intake`, `paseka-https`, `paseka-stash`, `paseka-contracts` and `paseka-civil`, with
  one `[[bin]]` per target. The crate stays what ADR-0090 made it: outside the workspace, no
  module and no library, and nothing links it. Its new dependencies are workspace crates, so it
  adds no third-party crate that the workspace does not already lock.
- `paseka-stash` makes its module `b64` public, hidden from the docs, so that a target can reach
  it. It is no interface of the stash, and no module calls it.
- The fuzz matrix of `assurance.yml` runs each new target for 15 minutes on a release pull
  request. These parsers are small and fast, and the 47 minutes of the engine's targets would
  add almost 10 hours of runner time. A run by hand gives every target its `fuzz_minutes`.
  `fuzz/make_seeds.py` writes the seeds from the repository's example files and fixtures.

## Consequences

- A panic or a broken documented property in any of these parsers becomes a finding of the fuzz
  job, which opens an issue (`ci/fuzz_finding.py`). The finding then becomes a plain `#[test]` in
  the crate it concerns.
- The fuzz job's matrix grows from 9 to 24 entries, about 4 more hours of runner time at the 2
  jobs at a time of the runner budget.
- `fuzz/Cargo.lock` now also locks the TLS stack of `paseka-https` and `paseka-channels`; it is
  still updated by hand when the workspace's dependencies move.
