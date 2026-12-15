# ADR-0119: `paseka-toml-subset` is the library crate of the strict TOML subset

Status: accepted
Date: 2026-11-29
Affects: crates/toml-subset, crates/priv, dep:paseka-toml-subset, Cargo.toml, Cargo.lock, docs/dev/architecture/module-map.md, AGENTS.md
Amended by: ADR-0136 (`parse_lenient`, which reads every TOML form and keeps only the values of `Value`, floats included, for the qb gateway config of `paseka doctor`; `parse` unchanged)
Takes over: ADR-0136 (the last section).
Relates to: ADR-0118 section 4.1 (the subset and its reader), ADR-0073 section 2 (the policy of `paseka-priv`), ADR-0072 (library crates)

## Context

ADR-0118 section 4.1 decides that the strict TOML reader of `crates/priv/src/policy.rs` moves into
a library crate and gains booleans, `[table]` headers and arrays across lines, so that
`paseka-priv` and `paseka-backup` read one grammar. The ADR gate counts only the ADRs a change
adds, so this record names the crate and the dependency of its first step.

## Decision

1. The library crate `crates/toml-subset`, package `paseka-toml-subset`, class `"lib"`, holds the
   reader of ADR-0118 section 4.1. It has no dependency.
2. Its `users` is `paseka-priv`. `paseka-backup` adds itself when its crate exists (ADR-0118
   step 2): `cargo xtask arch` refuses a user that is not a workspace package.
3. `paseka-priv` depends on it (`dep:paseka-toml-subset`) and holds no TOML parsing of its own;
   its policy checks stay in `policy.rs` and give the same results on every policy the old reader
   accepted.

## Consequences

- One copy of the grammar. A policy of `paseka-priv` may now hold an array across lines; a
  `[table]` header or a boolean there is refused by the policy's own checks as before.

## Amendment 2026-11-30 (ADR-0136)

The crate also gives `parse_lenient`, so that `paseka doctor` reads qb's gateway config with its
float spend caps and prices and every other TOML form (the last section). `parse` keeps refusing
floats, so `paseka-priv`, `paseka-backup` and the plugin manifests read the same grammar and give
the same errors as before.

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0136: `paseka-toml-subset` reads floats and every TOML form for `paseka doctor`'s qb gateway config

- Why: `paseka doctor` reads qb's gateway config, a file of another program that qb parses with a
  full TOML reader. Its floats, quoted and dotted table names, inline tables and octal modes are
  outside the subset, and each of them failed the check on a live install.
- Decision 2: `parse` is unchanged and refuses all of them. The policy of `paseka-priv`,
  `backup.toml` and the manifests keep the grammar and the error lines of ADR-0118 section 4.1, and
  no file of paseka changes meaning.
- Section 5: `parse_lenient` is the crate's second entry point, for files of other programs. It
  reads every TOML form and keeps only the entries whose value `Value` holds. Keys quoted or
  dotted, in headers and in entries, become one name joined by `.`, a key that is not bare written
  as a quoted basic string. Literal and multi-line strings and every escape are `Value::Str`; a
  decimal float outside an array is `Value::Float`.
- It reads to their end and skips, without an entry, the values `Value` does not hold: inline
  tables, nested or mixed arrays, arrays of floats or booleans, other integer forms, `inf`, `nan`,
  dates and times. A skipped entry is absent from the `Document`, so a caller cannot mistake it for
  one it reads. Add no `Value` variant for a skipped form.
- A text that is no TOML is still refused with its line: an unterminated string, array or table, a
  bad escape, an unknown bare value, a malformed float, a key twice in one table, a `[name]` twice.
  TOML's other rules on defining tables are the other program's to check.
- Section 6: doctor still reads only the `name` and `credentials` of each `[[logins]]` and the
  `alias` and `logins` of each `[[routes]]`. A file whose logins lack one of them, or that is no
  TOML, fails the check naming its line or login. Doctor checks the credentials, not qb's config,
  which qb validates at its start.
- Sections 1, 3 and 7 had a separate entry point that added only floats; it is gone, since
  `parse_lenient` covers its one caller.
