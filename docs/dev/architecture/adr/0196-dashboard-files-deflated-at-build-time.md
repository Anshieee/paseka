# ADR-0196: The dashboard's files are deflated at build time in their own library crate

Status: accepted
Date: 2026-12-23
Affects: crates/dashboard, crates/api, xtask, dep:paseka-dashboard, dep:miniz_oxide
Relates to: ADR-0130 (section 5, the web client), ADR-0146 (gzip and versioned files), ADR-0072 (library crates), ADR-0027 (section 6, the shared build script)

## Context

`paseka-api` embeds the web client: 354,605 B of text that deflates to about 97 KB. Almost every
client takes gzip, so the plain bytes in the binary serve only to be compressed at run time.
Cargo runs one build script per package, and the one of `paseka-api` is the shared
`crates/pack_relocs.rs`.

## Decision

1. **The crate.** `crates/dashboard`, package `paseka-dashboard`, class `"lib"`, `users =
   ["paseka-api"]`, owns the client's files (`src/web/`) and their list `ASSETS`: request path,
   content type and raw deflate stream. It has no dependency.
2. **The build script.** `crates/dashboard/build.rs` deflates each file at level 9 with
   `miniz_oxide`, its only build dependency and already the deflate of `paseka-api`. The build fails
   on a file that gzip does not make smaller, so every embedded file has one form.
3. **Serving.** `paseka-api` inflates each file once, on the first request for any of them, for its
   `ETag`, CRC-32 and the client's version, and keeps only those. A client that takes gzip gets the
   stored stream in the gzip frame; a client that does not gets the file inflated for that answer.
   `index.html` carries the version in its links, so the daemon writes and deflates it at run time,
   once.
4. **Library crates may have a build script.** It reads its own crate's files and writes `OUT_DIR`.
   `cargo xtask arch` holds `build.rs` to the bans of a library's `src/`, except reading the
   environment, where Cargo passes `OUT_DIR`. This amends ADR-0072 section 4.

## Why not a build script in `paseka-api`

It would need the relocation packing as a build-support library that all the packages with a
shipped binary depend on: an edited manifest and script for each of them, and a library that
reads the environment and runs `rustc`, which ADR-0072 forbids. The crate above leaves the packing
and its users as they are.

## Consequences

- The released `paseka-api` holds no plain copy of a client file.
- The first request for a file inflates all of them; a client without gzip costs an inflation per
  answer.
- A change of the client's files rebuilds `paseka-dashboard` and `paseka-api` only.
