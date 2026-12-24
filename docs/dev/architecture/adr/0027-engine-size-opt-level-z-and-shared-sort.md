# ADR-0027: `ulei-engine` size: opt-level "z" for its package and one shared sort

Status: accepted
Date: 2026-11-18
Affects: crates/engine, crates/api, crates/backup, crates/channels, crates/connector-custom, crates/connector-google, crates/connector-test, crates/core, crates/feedback, crates/garden, crates/hive-mcp, crates/intake, crates/memory, crates/plugin-activity, crates/plugin-finances, crates/plugin-garmin, crates/plugin-nutrition, crates/priv, crates/stash
Takes over: ADR-0053, ADR-0132, ADR-0164 (the last section).

## Context

The static musl `ulei-engine` measured 2,530,048 B against its 2,621,440 B budget (ADR-0010
section 4), 91,392 B of room, with idle VmHWM 2,764 kB of 4,096 kB and 0 idle wake-ups. The
C6 server over the ADR-0008 wire still has to land in this binary. Limits are not raised to
make room (ADR-0001), so the room comes from size-neutral changes that keep behaviour and every
model-visible text as they are.

## Decision

### 1. Opt-level "z" for the package `ulei-engine`

`Cargo.toml` sets `[profile.release.package.ulei-engine] opt-level = "z"` and repeats
`strip = true`. The rest of the release profile of ADR-0001 stays.

- Under fat LTO with one codegen unit, the merged module of a binary is optimised and
  generated at the opt-level of the package that links it. Profile-wide "z" with
  `ulei-engine` held at "s" builds 2,505,904 B, the size of "s" everywhere, while "z" for the
  package alone builds 2,319,800 B. The override therefore governs both binaries of the
  package, `ulei-engine` and `ulei-web`; `ulei` and `ulei-inbox` are unchanged to the byte.
- A package override resets `strip` to cargo's default for its package (`debuginfo`), which
  keeps the symbol table: 2,868,448 B without the repeated `strip = true`.
- `ulei-engine` has no CPU or latency budget; its work waits on the gateway, the tools and the
  journal.
- `paseka-api` and `paseka-plugin-activity` have the same override, each for its one binary.
  `paseka-api` waits on its sockets and keeps the ready, RSS and idle wake-up budgets of ADR-0130
  section 7; `paseka-plugin-activity` runs once per call and has a size budget only.
- `paseka-garden` has it too, the lever ADR-0047 section 7 names for its size budget. It governs
  the daemon and `garden-eval`; the daemon keeps the ready, RSS, write and latency budgets of that
  section, which `ci/budgets.sh` measures without an embedder.

### 2. Shared sort and map building

- Stable sorts of the crate go through `crate::sort` (`sort`, `sort_by`): one instantiation of
  the slice sort over indices with a `dyn` comparator, then an in-place permutation. Each
  direct slice-sort call site, and each `BTreeSet` or `serde_json::Map` built by `collect`,
  instantiates its own sort of 3 to 6 KB. Every replaced unstable sort compares whole values
  or unique keys, so its order is the stable order.
- `serde_json::Map` values are rewritten in place (`values_mut`) or inserted in a loop instead
  of collected from a mapped iterator.

### 3. Measurements

Release profile of ADR-0001, rustc 1.100.0, `x86_64-unknown-linux-gnu` stripped, measured as
in ADR-0010 section 3 (`--target x86_64-unknown-linux-gnu`); symbols from the same build with
`strip = false`. C1 is the map building, C2 the shared sort.

| Build of `ulei-engine` | Size | Delta |
|---|---|---|
| Base, "s" | 2,490,296 B | |
| "z" for the package | 2,319,800 B | -170,496 B |
| "z" for the whole profile | 2,307,768 B | -182,528 B |
| "z" for the whole profile, package at "s" | 2,505,904 B | +15,608 B |
| `-C force-unwind-tables=no` | 2,490,296 B | 0 B |
| C1, "s" | 2,462,904 B | -27,392 B |
| C2, "s" | 2,430,264 B | -60,032 B |
| C1 and C2, "s" | 2,401,336 B | -88,960 B |
| C1, "z" | 2,295,864 B | -194,432 B |
| C2, "z" | 2,266,424 B | -223,872 B |
| Adopted: "z", C1 and C2 | 2,241,080 B | -249,216 B |

| Other binary | Base | "z" for the package (adopted) | "z" for the whole profile |
|---|---|---|---|
| `ulei-web` | 1,794,584 B | 1,790,944 B | 1,766,192 B |
| `ulei` | 312,184 B | 312,184 B | 311,288 B |
| `ulei-inbox` | 1,251,952 B | 1,251,952 B | 1,242,096 B |

From base to the adopted build, `.text` shrinks by 297,504 B; `.eh_frame` and
`.eh_frame_hdr` grow by 42,232 B, the frame entries of functions "z" no longer inlines. The
largest symbol deltas: `search::Request::run` -16,658 B, `Redactor::sensitive_text`
-16,185 B, `mcp::connect` -12,495 B, `tools` -11,625 B, `main` -10,117 B,
`Compressor::compress` -8,307 B, against `turn` +54,446 B, which "s" inlines into its
callers. The slice-sort symbols outside std and `regex-lite` fall from 86,781 B to 4,895 B,
one `usize` sort in place of about 20, among them the five `(String, Value)` sorts of the
collected maps (22,118 B).

### 4. Not adopted

| Lever | Measured | Why not |
|---|---|---|
| "z" for the whole profile | `ulei-engine` -12,032 B beyond the package, `ulei` -896 B, `ulei-inbox` -9,856 B, `ulei-web` -24,752 B | Puts the cold start, syscall, publish p99 and ready budgets of `ulei` and `ulei-inbox` at stake for binaries that need no room. |
| `-C force-unwind-tables=no` | 0 B, byte-identical | Under fat LTO the frame entries stay; the remaining Rust entries go only with a rebuilt std (nightly). |
| `#[inline(never)]` on the compressor's `summary_window`, `prune_old_tool_results`, `tail_cut`, `generate_summary` and `assemble` | +512 B at "s", +384 B at "z" | Each has one call site. |
| Hand-written `Debug` for the engine's error types | at most 1,963 B, every engine `Debug` symbol | `std::error::Error` needs `Debug`; a shorter one saves less. |
| One copy of the shared sentence of the two masking notes of `terminal` | about 150 B | The only engine text duplicated in `.rodata`; equal literals are already merged. |
| The std backtrace symbolizer (`gimli`, `addr2line`, `rustc_demangle`, `miniz_oxide`) | 166,269 B of symbols | Reached from the default panic hook; only nightly `panic = "immediate-abort"` drops it. |
| `--remap-path-prefix` | 11,708 B of source paths in panic locations | Shortens, does not remove; CI's global `RUSTFLAGS` overrides target rustflags. |
| `-C relocation-model=static` (no PIE) | -88,576 B on the adopted build (`.rela.dyn` 88,848 B to 3,720 B) | Gives up ASLR of the engine and needs a rustflag. |

### 5. Reductions known and not applied

A study of the static musl build at main `d5b7d89` (2,620,544 B) found these; "cand" is the build
with R1 and R2. The engine is at 3,866,368 B of its 4,194,304 B on main on 2026-12-15, so the next
one needed is a change of its own, measured again first. The full study, with the bytes by section,
crate and merge, is `git show 71cfaa33:docs/dev/architecture/engine-size.md`.

| Reduction | Saving | Risk |
|---|---|---|
| R1, applied by the amendment of 2026-12-21. Packed relative relocations: the build script `crates/pack_relocs.rs` of section 6, for musl (a build script survives CI's global `RUSTFLAGS`) | 98,232 B | Low: GNU ld 2.38 or later, and a musl that applies `DT_RELR` (1.2.4 or later; Rust's own is 1.2.5) |
| R2, applied in `crates/engine`, `crates/core` and `crates/stash`. One JSON reader: `serde_json::from_slice(text.as_bytes())` in place of every `serde_json::from_str` outside tests. `clippy.toml` disallows `serde_json::from_str`, and the crate roots turn `clippy::disallowed_methods` on outside tests. `crates/core/src/connectors/mcp.rs` alone streams through `Deserializer::from_reader`, to bound memory | 16,384 B in the engine | Low: the same value or error |
| R3. `-C relocation-model=static`, no PIE | 102,904 B, or 4,672 B after R1 | No ASLR for the engine; a rustflag in every build of the release. The owner's reserve |
| R4. No unwind tables, by a linker script without `.eh_frame` | 213,000 B | `RUST_BACKTRACE` shows no frames; the script follows one binutils version. The owner's reserve |
| R5. The MCP client in a helper process, as `ulei-web` is | 75,000 to 85,000 B, estimated | A second process, wire and failure mode, and a deviation from the reference. The owner's reserve |
| R6. Twelve more `SQLITE_OMIT_*` and similar options in `LIBSQLITE3_FLAGS` | 12,416 B | SQLite does not support most of them in the amalgamation; they reach the inbox and the garden too. `SQLITE_OMIT_INCRBLOB` does not link |
| R7. "z" for the whole profile | 12,288 B | The cold start and latency budgets of the other binaries (section 4). The owner's reserve |
| R8. Tool schemas from one static JSON text each, in place of `json!` | at most 20,979 B, estimated | A malformed schema fails when the tool registers, not at compile time |
| R9. No backtrace symbolizer | about 166,269 B, estimated | Needs nightly `panic = "immediate-abort"` |

File sizes move in steps of 4,096 B, so a change smaller than a page can measure as 0 B.

### 6. Amendment of 2026-12-21: R1 applied, for the idle RSS

`crates/pack_relocs.rs` links every binary of a package for musl with
`-Wl,-z,pack-relative-relocs` (`cargo::rustc-link-arg-bins`) when the Rust that builds it brings a
musl that applies `DT_RELR`. Every package with a shipped binary names it as its build script
(`build = "../pack_relocs.rs"`), except the binary package `paseka-garden-embed`, which has none
(ADR-0104). For the engine the reason is the RSS budget of
ADR-0010 section 4 more than the size: the start code reads the whole `.rela.dyn` (153,048 B,
6,377 `R_X86_64_RELATIVE` entries) before `main`, so it stayed resident for the life of the
process; packed, it is a `.relr.dyn` of 1,928 B. Code, addresses and ASLR are unchanged.

Measured in the `budgets-1` job against main `8eb5752d`:

| Figure | Main | R1 |
|---|---|---|
| `paseka-engine` size | 4,185,856 B | 4,034,376 B |
| `paseka-web` size | 2,700,496 B | 2,553,112 B |
| `paseka-aims` size | 1,741,568 B | 1,684,296 B |
| `run` idle VmHWM, lowest of 3 rounds | 3,980 kB (3,980, 3,980, 3,984) | 3,916 kB (4,008, 3,916, 4,136) |
| `serve` idle VmHWM, lowest of 3 rounds | 3,792 kB | 3,600 kB |

`run` gains less than the table it no longer holds: 89 to 92 % of `.text` is resident (smaps of `run` blocked on the fake gateway) at the turn
request whatever code ran, as each fault maps the cached file pages around it, and the shorter
first segment moves the code by 148 KiB, so a different set of those windows is mapped. The
engine's idle RSS therefore follows its `.text` size closely: every 100 KB of code costs about
90 kB of idle RSS.

## Consequences

- The musl `ulei-engine` measures 2,276,096 B in the `budgets` job, leaving 345,344 B
  (337 KiB) of its budget for the C6 server.
- A new sort in `crates/engine` goes through `crate::sort` (crate `AGENTS.md`).

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0053: `ulei-engine` static size limit

- By the owner's decision of 2026-12-21 (ADR-0001, "From ADR-0010") the static size limit of
  `ulei-engine` is 5,242,880 B (5 MiB), the default of `ULEI_ENGINE_MAX_BINARY_BYTES` in
  `ci/budgets.sh`, in place of the 2.5 MiB daemon row of ADR-0001. Its idle RSS (4,096
  kB) and idle wake-up (0) limits stay, as does every other binary's row. A raise of a
  budget is the owner's word, never a way to make CI green.

### From ADR-0132: `paseka-tg` size: opt-level "z" for the package `paseka-channels`

- `[profile.release.package.paseka-channels]` has `opt-level = "z"` and repeats `strip = true`, for
  the reason of section 1 above: the package that links a binary governs its codegen. `paseka-tg`
  waits on `getUpdates`, the C6 socket and the owner, and has no CPU or latency budget; its RSS and
  idle wake-up budgets (ADR-0017 section 4) stay.
- Every binary carries the C9 key catalogue, so each new `paseka.toml` section grows `paseka-tg`. A
  section that steps it over its budget needs a size-neutral change of its own. Rejected: keys kept
  out of C9 (it would split the contract), and a denser catalogue (about 2 KiB, for a change of the
  generator and every reader).

### From ADR-0164: `paseka-tg` size: opt-level "z" for the package `rustls`

- `[profile.release.package.rustls]` has `opt-level = "z"` too. Under fat LTO a dependency is
  optimised at its own package's level before the merged module is generated, so the "z" of the
  linking package does not reach `rustls`, the largest dependency of `paseka-tg`. It took 12,288 B
  from `paseka-tg`, 16,384 B from `paseka-feedback-upload` and 8,192 B from `paseka-web`; every
  package that links it is size-first or has no latency budget on a TLS path.
- Tried and worse: `paseka-stash` at "z" (one page over, and it reaches binaries that are at "s")
  and `ureq` at "z" (13,248 B more unwind tables than the code it saves).
- A binary grows by whole 4 KiB pages, so a few bytes can step several segments at once; measure
  the static musl file, not `.text`.
