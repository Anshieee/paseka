# ADR-0183: ring stays the TLS provider under ureq 3.6, set explicitly per agent

Status: accepted, archived: ADR-0015, "From ADR-0183"
Date: 2026-12-15
Affects: crates/channels, crates/engine, crates/feedback, crates/plugin-garmin, dep:ureq, dep:rustls, Cargo.toml, Cargo.lock, docs/dev/architecture/module-map.md
Relates to: ADR-0015 (the ureq, rustls and ring stack), ADR-0137 (paseka-feedback-upload), ADR-0151 (plugin-garmin's TLS), ADR-0164 (size budgets)

## Context

- ureq 3.6.0 changed its `rustls` feature to `rustls-no-provider`, `_aws-lc-rs` and `rustls-webpki-roots`, and
  falls back to aws-lc-rs when no provider is set. Through that feature our three ureq users would link
  aws-lc-rs and its C build (aws-lc-sys, cmake), against ADR-0015 and the budgets of ADR-0164.
- rustls 0.23.48 deprecates `rustls::crypto::ring::default_provider` because ring has no post-quantum key
  exchange; with `-D warnings` the call fails the build.
- The owner decided to keep ring for now (2026-12-15). The move to aws-lc-rs, which brings the hybrid
  X25519MLKEM768 key exchange, is pasekahq/paseka#826.

## Decision

1. `crates/channels`, `crates/engine` (feature `web`) and `crates/feedback` take `ureq` with
   `default-features = false, features = ["rustls-no-provider", "rustls-webpki-roots"]` and depend on `rustls`
   0.23 directly with `default-features = false, features = ["ring", "std", "tls12"]`, as plugin-garmin does.
2. Every ureq agent sets `TlsConfig::builder().unversioned_rustls_crypto_provider(ring::default_provider())`;
   without it ureq panics at the first TLS connection, so no agent silently gets another provider.
3. Each call of the deprecated `rustls::crypto::ring::default_provider` carries `#[allow(deprecated)]` and a
   note pointing to #826. No workspace-wide allow.

## Consequences

- Cargo.lock holds no aws-lc-rs, aws-lc-sys or cmake; the binaries keep the sizes of ADR-0015.
- TLS key exchange stays X25519, SECP256R1 and SECP384R1: no hybrid post-quantum group until #826. This is the
  same as before the update.
- A new ureq agent must set the provider (decision 2); the panic message of ureq names the fix.
