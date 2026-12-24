# ADR-0087: Encoder engine for embedders: one parameterised BERT / XLM-R encoder in Rust, int8 weights by mmap, SIMD kernels per instruction set, in place of the ONNX Runtime helper

Status: accepted
Date: 2026-11-24
Affects: crates/garden, crates/infer, dep:serde_json, dep:ulei-infer, dep:rustix, contract:C7, contract:C9
Amended by: ADR-0096 (section 8: a failed content check puts the facts whose hints came from the
dropped vectors back in the queue and undoes no decision), ADR-0178 (section 6.1: the daemon's size
limit is 5,242,880 B).
Takes over: ADR-0090, ADR-0091 (the last section).
Not built: step E7, the removal of ONNX Runtime; `garden.embedder.ort_library` is still required by
the config though the released helper does not read it (open question 13).
Amends: ADR-0047 section 2 (section 8 below: a corrupted weight file starts the daemon
lexical-only; C9 0.11.0. Section 9: the helper's query and indexing lanes on its pipe).
Amended by: ADR-0104 (section 6.1 and open question 19: the helper is built in its own package
`ulei-garden-embed` at opt-level 3 and released as the static musl `native` build; `ulei-garden`
is held to ADR-0001's 2.5 MiB row).

## Context

- **The ONNX helper** `ulei-garden-embed` (ADR-0047 section 1, A3) is a dynamic glibc binary that
  `dlopen`s ONNX Runtime, the one exception to the static musl rule of ADR-0001 section 8. A fresh
  process takes 25.3 s to load and warm bge-m3; on the pilot host's class bge-m3 int8 peaks at
  891 MB RSS and e5-small int8 at 295 MB, all anonymous memory held while the process lives.
- **What an own engine buys** (ADR-0091 section 9.4; the model choice is in "From ADR-0091"
  below): clean, evictable, shared weight pages; start-up by a mapping, not a load; a static
  binary. Not indexing speed: ONNX Runtime's kernels are at least as fast. The page win needs
  section 2's row order: 15.9 MB of ru+en Wikipedia (MIRACL) touches 41 549 ids and, in checkpoint
  row order, pages in 69.9 of 91.6 MiB of the e5-small table (76 %) and 115 of 244 MiB at bge-m3's
  row size (2026-11-24, pilot host).
- **The reference method**, a pure-Go GigaAM CTC engine (gitlab.com/asvedr/earworm, ROADMAP M0 to
  M8): golden tests layer by layer, int8 per-channel weights in an mmap'd own format, one int8 GEMM
  kernel per instruction set (NEON SDOT, AVX2) dispatched at run time, a fuzz test proving each
  bit-equal to the portable one. Result: 3.4 MB binary, 256 MB peak RSS of which 22 MB dirty, WER
  equal to the original (7.86 %); RTF 0.86 on one thread on the pilot host (Skylake, AVX2), 0.34
  on Apple M3 Pro (SDOT).
- **One architecture family**: BERT / XLM-RoBERTa encoders with one 250 002-token SentencePiece
  Unigram vocabulary. The ONNX helper tokenises in Rust (`embed/tokenizer.rs`) by the checkpoint's
  `tokenizer.json` pipeline (precompiled character map through `spm_precompiled`, spaces
  collapsed, Metaspace, own Viterbi; byte-prefix cut, 1024-byte word windows, literal special
  tokens not split out; raw text for bge-m3), not the golden dumps' pipeline (open question 10).

| Model | Layers × width, heads | FFN | LayerNorm eps | Positions | Pooling | Input prefixes | int8 ONNX file |
|---|---|---|---|---|---|---|---|
| multilingual-e5-small | 12 × 384, 12 | 1536 | 1e-12 | from 0, 512 (BERT) | mean over mask | `query: ` / `passage: ` | 118 MB |
| multilingual-e5-base | 12 × 768, 12 | 3072 | 1e-5 | from 2, 514 | mean over mask | as e5-small | 279 MB |
| bge-m3 | 24 × 1024, 16 | 4096 | 1e-5 | from 2, 8194 (used to 512) | CLS | none | 570 MB |

The values are read from each checkpoint's `config.json` at conversion and verified against the
golden dumps; the table is what the conversion expects.

## Decision

### 1. One engine, models as configuration

- `crates/infer` (`ulei-infer`, the library class of ADR-0072: no workspace dependency, linked
  only by the modules in its `users`, today `ulei-garden`) is the one library of the inference
  stack, lower layers once per CPU architecture and models as feature-gated modules:
  - `kernels`: the matrix kernels and their run-time dispatch (section 5), the only kernel code;
  - `weights`: the tensor container and the weight format (section 2);
  - `ops`: model-agnostic fp32 operations (LayerNorm, softmax, GELU, L2 normalisation);
  - `text` (feature `text`, enabled by `bert`; from E2): an own SentencePiece Unigram tokenizer
    of the XLM-RoBERTa family reproducing the reference's ids, data read in place from the weight
    file. It replaces `crates/garden/src/embed/tokenizer.rs` at E6; that file and
    `spm_precompiled` stay for the ONNX helper until E7;
  - `bert` (feature `bert`): embeddings, self-attention, FFN with GELU, post-LayerNorm, pooling
    (CLS or masked mean), text in through `text`.
- A new model is a new feature-gated module; a new kernel goes into `kernels` only. The speech port
  (ADR-0091 open question 3) would be a second model module (`conformer`) adding its module crate
  to `users` by its own ADR. A model is a config (the columns above) plus a weight file, with no
  model-specific code paths. Inference only, at most 512 tokens per input (ADR-0047).
- **Target platforms (owner's statement, 2026-11-26).** Linux on x86_64 is the platform of the
  measurements and the release. macOS on Apple Silicon is a target as a small always-on server box
  (Mac mini or Studio class), not a laptop, not first priority: **deferred until after the
  release** (section 5.4). Linux on `aarch64` is not verified. A CPU without AVX2 (x86_64) or the
  `aarch64` kernel runs the portable kernel, 8 to 12× slower (E10r): a limitation, not a supported
  way to index. Cross-encoder rerankers (XLM-R) are a later use, not part of this decision.

### 2. Weight format and conversion

- One file per model: a header (config, tensor table, SHA-256 of the source checkpoint) and
  64-byte aligned blobs, opened by `mmap` read-only. Linear weights (Q, K, V, O, FFN in and out)
  are int8 with a per-output-channel fp32 scale; LayerNorm parameters, biases and position
  embeddings are fp32.
- The token table is int8 with a per-row scale, read row by row. On a read fault of a file mapping
  Linux also maps the cached pages of the surrounding 64 KiB (`fault_around_bytes`), so at E4,
  after 116 inputs, the rows read need 6.6 MiB but 21.7 MiB are resident (clean, reclaimable).
  `MADV_RANDOM` does not change it (kernel 6.8); the knob is host-wide and root-only.
- Rows are stored in descending token frequency with an id → row map (250 037 × 4 bytes, about
  1 MB); each row's scale sits with it or in an array in the same order. The frequency list comes
  from a fixed public ru+en sample recorded with the converter (open question 8), so the output is
  deterministic; e5-small and bge-m3 share all 250 002 ids, so one list serves both. Resident
  table pages (4 KiB) on the held-out half of the Wikipedia sample, order from a separate MIRACL
  sample (2026-11-24, pilot host); the pages serving 99 % of occurrences shrink from 46.2 to 13.0
  MiB (384 bytes) and from 74.1 to 32.1 MiB (1024 bytes):

| Row size | Checkpoint order | Frequency order | Floor (seen rows packed) |
|---|---|---|---|
| 384 bytes (e5-small) | 66.6 MiB | 32.7 MiB | 13.5 MiB |
| 1024 bytes (bge-m3) | 105.5 MiB | 56.4 MiB | 35.9 MiB |

- **The tokenizer section (from E2)**, from the checkpoint's `tokenizer.json`, so one file and one
  digest identify model and tokenizer: `tokenizer.charsmap.trie` (`u32`, the darts-clone double
  array as shipped) and `.strings` (`u8`, NUL-ended); `tokenizer.pieces.bytes` (`u8`), `.offsets`
  (`u32`, n + 1), `.ids` (`u32`) and `.scores` (`f64`; 65 856 scores are not `f32` values), the
  250 002 pieces sorted by bytes and searched in place by narrowing a range byte by byte;
  `meta.tokenizer` (format, pipeline, vocabulary size, `unk` / `<s>` / `</s>` ids, the lowest
  score's bits, truncation length 512, added tokens). Nothing is built at load; binding checks the
  arrays' lengths and end offsets and every later index read is checked, so a corrupt section is
  an error, never a panic. `meta.source` holds the SHA-256 of `tokenizer.json`. +6 820 176 bytes.
- **The input prefixes (from E6, open question 11).** `meta.prefixes` = `{"query": ..., "passage":
  ...}` from `--query-prefix` / `--passage-prefix` (both required, empty for none; e5: `query: ` /
  `passage: `), so the helper names no model and the digest covers them.
- **The content digest (from E6c, open question 12).** Weight file version 3, BERT format
  `ulei-infer/bert-int8/4`: a 64-byte preamble (24 before) with, after the JSON header's length,
  the file's total length (`u64`) and a 32-byte digest, the SHA-256 of every byte from 0 to the
  length with the digest's 32 bytes read as zeros. It covers every byte that changes the output
  (preamble: magic, version, both lengths; header: `meta` with config, pooling, prefixes, block
  size, tokenizer object, the tensor table; padding; every blob). The converter writes with the
  digest zeroed, hashes while writing, puts the digest in and renames the file into place.
  `ulei-infer` has no SHA-256 (it offers `file::canonical` and `file::seal`); the hash is the
  garden's `sha2`. Versions 1 and 2 (BERT formats `/1` to `/3`) are refused with "convert the model
  again", another model family with its own reason. Header end and blobs stay 64-byte aligned.
  e5-small: 127 294 800 bytes; bge-m3: 602 605 584 (earlier sizes: open question 9).
- Every int8 value the converter writes is in [−127, 127] (`kernels::quantize` clamps; tested on
  its output). No kernel relies on it: the AVX2 kernel is exact for any weight byte, −128
  included, and the token table is no matrix operand, so a foreign file holding −128 is memory-safe
  with the same numbers. Nothing scans the mapped file at load (that would page in all of it).
- `ulei-garden-embed convert` reads the model's original `safetensors` checkpoint and quantises in
  Rust; no Python in the runtime or build. The output is deterministic, so its content digest is
  the model identity of ADR-0047 section 2 (from E6c; before, the SHA-256 of the whole file at
  every start). `ulei-garden-embed verify FILE` hashes the file again against the digest.

### 3. Activations

- Activations are quantised to int8 per Linear layer with one scale per token row and per block of
  B input channels: integer GEMM inside a block (int32 accumulation), block sums scaled by their
  activation scale and combined in fp32, then by the weight's output-channel scale. Cost: one fp32
  multiply-add per row, block and output, K / 32 = 12 per output (48 for FFN out) on e5-small, 32
  (128) on bge-m3, instead of 1.
- **B = 32 for both models**, one kernel: one AVX2 register, two NEON registers, half an AVX-512
  register (ggml's Q8_0 block). B is a header field written by the converter (default 32), not a
  compile-time constant. Simulated 2026-11-24 on the pilot host (addendum to the E3 simulation
  report), min pooled cosine against PyTorch fp32; e5-small's worst texts are short queries (mean
  pooling averages the error over long inputs); on bge-m3 B = 32 gains 0.0009 at the worst
  text over B = 64, B = 16 only 0.0004 more:

| Model, texts | B = 64 | B = 32 | B = 16 |
|---|---|---|---|
| e5-small, 664 texts up to 203 tokens | 0.99950 | 0.99960 | not run |
| e5-small, 144 texts of exactly 256 / 384 / 512 tokens | 0.99968 | 0.99973 | not run |
| bge-m3, 72 texts (60 up to 203 tokens, 12 of 512) | 0.99707 | 0.99799 | 0.99838 |

- **Why blocks**: one scale per row misses section 4's 0.999 bound. Simulated 2026-11-24, exact
  integer arithmetic, e5-small, 664 ru/en texts, pooled cosine against PyTorch fp32:

| Scheme | Min | Median | Texts below 0.999 |
|---|---|---|---|
| int8 weights only (per output channel) | 0.99978 | 0.99987 | 0 |
| int8 token table only (per row) | 0.99999 | 1.00000 | 0 |
| weights + table + activations, one scale per row | 0.99830 | 0.99904 | 301 of 664 |
| as above, scale per row and per 64-channel block | 0.99950 | 0.99970 | 0 |
| as above, scale per row and per 32-channel block | 0.99960 | 0.99978 | 0 |
| published ONNX int8 export on ONNX Runtime, for comparison | 0.99128 | 0.99600 | 664 of 664 |

  The Linear inputs have fixed outlier channels (LayerNorm outputs: channel 146 in layers 1 to 4,
  15 in layers 5 to 10, the row maximum in 20 to 89 % of rows; GELU outputs feeding FFN out reach
  max/rms 11 to 17); a block isolates them. Rejected (min cosine): clipping at the 99.9th
  percentile 0.932 (never clip), one scale per weight matrix 0.979, one activation scale per
  sequence 0.972. No layer needs fp32 (layer 0 or 11 in fp32 moves the min by at most 0.0003).
- **bge-m3** (same addendum, 72 texts, CLS pooling; the worst texts are the 512-token ones): per-row
  activation scales give min 0.976, no better than the ONNX int8 export (0.975), so block scales are
  mandatory; B = 32: min 0.99799, median 0.99872. No tested int8 scheme reaches 0.999 everywhere
  (int8 weights alone: min 0.99865); weight scales per 32-channel input block reach min 0.99880,
  median 0.99933 (11 of 72 texts, 9 of the 12 long ones, below 0.999) for about 19 MB of fp16 scales
  (38 MB fp32), not needed. Per-text values jitter about ±3·10⁻⁴ from accumulation order. The
  checkpoint is published as `pytorch_model.bin` only (no `model.safetensors`). Bound: open
  question 7.
- Attention scores, softmax, LayerNorm and GELU run in fp32, with SIMD only where the profile shows
  them (the reference's profile: GEMM 87 %).
- **GELU of the int8 path** (from E5; the exact `erf` in `f64` was 41 % of the forward pass):
  `ops::gelu_f32`. With `z = x · (1/√2)` (the `f32` constant), `a = |z|`, every operation an `f32`
  multiply, add, divide or compare in the order written, no fused multiply-add, no library call:
  - `a < 2`: `(0.5 x) · (1 + z P₁(z²) / Q₁(z²))`, P₁, Q₁ of degree 3 in `z²` (approximating
    `erf z`);
  - `2 ≤ a < 4`: `c = P₂(a − 2) / Q₂(a − 2)` (degree 4 each, approximating `erfc a`), `h = (0.5 x)
    · c`; the result is `x − h` for `x > 0`, `h` otherwise;
  - `a ≥ 4`: `x` for `x > 0`, `0 · x` otherwise.
  Coefficients: the `f32` constants in `ops` (2026-11-25, weighted Lawson iteration on the absolute
  error). Largest absolute error over every finite `f32`: 6.1·10⁻⁷ (x = 2.77; an ignored test
  sweeps all). Portable, AVX2 and NEON builds of this source give the same bits (fuzz test over
  every `f32` bit pattern). The fp32 reference path (E1) keeps the exact GELU as the checking tool.
- **Softmax of the int8 path** (from E5c): `ops::exp_f32` in place of `expf`, same rules (`f32`
  multiply, add, compare, bit moves in order). With `c = x` clamped to `[−87.5, 88.375]`: `k` the
  nearest integer to `c · log₂e` (adding and subtracting `1.5 · 2²³`); `r = (c − k · ln2_hi) − k ·
  ln2_lo`, `ln2_hi` with 15 significant bits; `p = (r² · P(r) + r) + 1`, `P` of degree 5 (Cephes
  `expf` coefficients rounded to `f32`); result `p · 2^k`, `2^k` from its exponent bits. Below
  −87.5 it gives 0, above 88.375 `+∞`, `NaN` stays `NaN`; largest relative error on `[−87.33, 0]`
  (all softmax sees): 8.1·10⁻⁸. `ops::softmax_f32` takes the row maximum over eight running maxima
  and sums in dot-product order (eight running sums), so AVX2 gives the same bits (fuzz test over
  every `f32` bit pattern and random rows). The fp32 reference path keeps `expf`. See section 5.3.
- **Activation buffers** (done at E6b; as gitlab.com/asvedr/gemucs `internal/kernels/pool.go`):
  `bert::Workspace` with `kernels::Scratch`, kept by the caller; buffers grow to the longest input
  and never shrink (`Workspace::release` frees them), so no layer allocates at steady state. The
  helper keeps one per lane (section 9), released after a call that left it above 16 MiB
  (passages, the idle row of section 6) or 2 MiB (queries).

### 4. Milestones and acceptance, in order; none starts before the previous one is green

| Step | Content | Accepted when |
|---|---|---|
| E0 Reference | Golden dumps from the reference (PyTorch fp32 and ONNX Runtime int8) on a fixed ru/en text set: token ids, embedding output, every layer's output, pooled vector. Generated outside the repository (pasekahq/paseka-evals); the repository holds their SHA-256 and a skip when absent. PyTorch fp32 is the reference of every accuracy check; the ONNX Runtime run is only the baseline the engine must not be worse than | the dump script is reproducible; the SHA-256 of the dumps and of the checkpoint are recorded in the repository (still to do) |
| E1 Naive fp32 | Portable Rust forward pass, fp32 weights | every layer max abs diff ≤ 1e-4 against PyTorch fp32; pooled cosine ≥ 0.99999 |
| E2 Configs | e5 mean pooling and prefixes, bge CLS; tokenizer in the crate (module `text`, data in the weight file) | e5-small and bge-m3 both pass E1; token ids equal to the reference's on every text checked |
| E3 int8 | Format of section 2, activation quantisation of section 3 | e5-small: pooled cosine against PyTorch fp32 ≥ 0.999 on every text of the fixed set, including 512-token inputs (bge-m3 and other 24-layer models: min ≥ 0.997 and median ≥ 0.998, open question 7); on the ADR-0091 section 9.2 sets, the paired-bootstrap 95 % interval of the recall@3 difference against fp32 lies within ±2 points, and the engine is not below the ONNX Runtime int8 run by more than that interval |
| E4 Memory and start | mmap, buffer pool | dirty RSS and clean RSS measured per model (targets in section 6); ready within 100 ms of start with a warm page cache. "Ready" means the model is bound and able to take input; the time to the first vector is recorded beside it |
| E5 Kernels | Section 5 | each kernel passes the bit-equality fuzz test on real hardware with its flag; speed recorded per host class |
| E6 Helper swap | `ulei-garden-embed` built on the encoder as a static musl binary; same pipe protocol and model identity | the helper's budget row (section 6) holds in CI; `garden-onnx` replaced by an encoder job |
| E7 Removal | `ort` and `spm_precompiled` dropped | its own ADR, after E6 has run on the reference hosts of ADR-0091 section 5 |

e5-small went through E0 to E6 first, bge-m3 then E0 to E4 on the same code. Every milestone's
dated result (E0 to E7k, E10r, E11m, ...), with sections 4.1 (bge-m3 through E1 to E4) and 4.2
(bge-m3 against e5-small on the garden), is in [the milestone log](../encoder/milestones.md).
PyTorch fp32 is the reference because an ONNX Runtime vector is neither exact nor reproducible:
the int8 export on 1.32.0 gives min 0.9913 / median 0.9960 against fp32 on 664 texts (min 0.9927
up to 512 tokens), and 1.28.0 and 1.32.0 disagree down to 0.9967 on the same ids. Recall is bound
at ±2, not ±0.5 points: on the 170-question set one question is 0.59 points and the paired 95 %
intervals are 1 to 6 points wide (1 to 3 simulated int8, about 6 ONNX int8; open question 6).

### 5. Kernels per instruction set

The int8 GEMM (int8 × int8 → int32) is the hot spot: one portable implementation and one kernel
per instruction set, the best picked once at start by run-time feature detection. The binaries keep
the baseline ISA (ADR-0091 section 2).

| Kernel | Instruction | CPUs | Status and order |
|---|---|---|---|
| portable | plain Rust | all | E1; the reference of every fuzz test |
| AVX2 | `VPABSB` + `VPSIGNB` + `VPMADDUBSW`, then `VPMADDWD` by ones (from the E5 follow-up) | x86_64 of the last decade, the x86 baseline | 1, done: enabled at E5, fuzz-tested and measured on the pilot host |
| NEON SDOT | `SDOT`, and an exact widening path without `dotprod` | Apple M1+, Neoverse N1 (Ampere), Graviton 2+ | 1, done on the owner's Apple M3 Pro (E11m, bit-identical); **the default on `aarch64`** (open question 17); Linux `aarch64` and a CPU without `dotprod` not run natively |
| AVX-512 VNNI / AVX-VNNI | `VPDPBUSD` (512 or 256 bit) | Cascade Lake, Ice Lake and later Xeons; AMD Zen 4+; Intel Alder Lake+ (AVX-VNNI) | 3, not built: the largest gain over AVX2 on many VPS hosts; waits for an hourly host with the flag (card 7; E10r: none of four rented machines nor the pilot host) |
| AVX-512BW without VNNI | `VPMADDWD` on 512-bit registers | Skylake-SP (the pilot host's class) | 2, not built: a 512-bit variant of a first AVX2 draft ran slower than that draft; measure before enabling |
| arm64 i8mm | `SMMLA` | Graviton 3+, Neoverse V1/N2; Apple per generation, to verify | 4, or 2 since the M3 Pro reports `hw.optional.arm.FEAT_I8MM = 1` (E11m); deferred, section 5.4 |

Rules:
- **Bit-equal.** Every kernel computes the portable kernel's int32 sums, proven by a fuzz test over
  random shapes, tails (k not a multiple of the vector width) and extreme values (the reference ran
  7.4 million cases), in CI under emulation where possible and on real hardware with the flag
  before the kernel is enabled.
- **AVX2 signedness.** `VPMADDUBSW` multiplies unsigned by signed bytes, adding pairs into `i16`
  with saturation. The weights' magnitudes (`VPABSB`; −128 becomes an exact 128) are the unsigned
  operand, the activations given the weights' signs (`VPSIGNB`) the signed one. Exact for
  activations in [−127, 127] (run-time quantisation guarantees it): a product is at most 128 · 127
  = 16 256, a pair at most 32 512 < 32 767. Each `i16` goes straight to `i32` (`VPMADDWD` by
  ones). The kernel checks per call that no activation is −128 and that the block size is a
  multiple of 4, else runs the portable kernel. The fuzz tests put every pair of extremes (±127,
  −128, 0) in every byte position of every lane.
- **VNNI signedness.** `VPDPBUSD` is unsigned × signed: the kernel adds 128 to the activations and
  subtracts 128 × (column sum of the weights), precomputed per output channel at load; the fuzz
  test covers the −128 edge.
- **Testable first; no hardware, no kernel.** Order of verification: the pilot host (Intel Skylake:
  AVX2, AVX-512F/BW, no VNNI), the owner's Apple M3 Pro, then hosts rented by the hour (the
  BitLaunch account of the codegen stand; CPU models recorded first, card 7; paid, ADR-0091
  section 5). A kernel is enabled only after a run on a host with its flag; without one it waits.
- **Threads.** A query runs on one thread; batch indexing splits GEMM rows across the threads the
  profile grants. The kernels are not encoder-specific: a speech port (ADR-0091 open question 3)
  reuses them as a second model module of this crate (open question 1).

`unsafe` is denied workspace-wide (AGENTS.md); kernels need intrinsics or inline assembly and the
read-only `mmap` (without which the weights are heap copies and section 6's memory win is lost)
needs `unsafe`. The crate lifts the denial for two modules only, each by one
`#[allow(unsafe_code)]` on its `mod` line, every `unsafe` block with a `// SAFETY:` comment:
`kernels`, under the fuzz rule, and the private `weights::map` (the `mmap` and `munmap` of the
weight file, an anonymous read-only mapping for files not on disk, the in-place view of the mapped
bytes as `f32`, `u32` and `i8`, the mapping's `Send` / `Sync`; only safe functions exposed).

### 5.1 Fused attention, later

Attention (Q·Kᵀ, fp32) gets a SIMD kernel only above 15 % of the profile (5 % in the reference).
Done in the E5 follow-up at 26 % (52 % at 512 tokens): `kernels::attention` takes a sequence's
whole multi-head attention; the portable per-query loop (scores, softmax, weighted sum) is the
reference. AVX2 transposes each head's keys once, so one pass gives eight scores, each with the
portable dot product's eight running sums and final sum in the same order; the weighted sums of
two queries (head width 32) or one (width 64) stay in registers. Same operations in the same
order, so bit-identical (fuzz test; the 116 probe vectors byte for byte). Measured: −6 % in total,
−14 % at 512 tokens (weighted sum 45 % faster, scores 8 %, softmax unchanged with a `libm` `expf`
per score). Faster scores would change the order and the outputs; the own `exp` came at E5c.

### 5.2 Build profile of `ulei-infer`: opt-level 3

The release profile is size-first (`opt-level = "s"`, ADR-0001 section 8); `ulei-infer` builds at
opt-level 3 (`[profile.release.package.ulei-infer]` in the workspace `Cargo.toml`, repeating
`strip = true` as the `ulei-engine` override does), binaries linking it keep `"s"` for their own
code. Measured 2026-11-25, pilot host (kernel 6.8.0-149, rustc 1.100.0,
`x86_64-unknown-linux-gnu`, fat LTO, one codegen unit, AVX2, one thread), 16 golden inputs, median
of 3 rounds after a warm-up, total per round:

| Binary that runs the forward pass | `"s"` everywhere | `ulei-infer` at 3 | whole package at 3 |
|---|---|---|---|
| a `ulei-garden` example (the helper's situation under fat LTO) | 15.07 s | 9.92 s (1.52× faster) | 9.37 s (`ulei-garden` at 3) |
| a `ulei-infer` example (the probe) | 15.09 s | 6.27 s (2.41× faster) | same |

- Under fat LTO the vectorisers run only at link time, at the opt-level of the binary's package:
  a binary of a package at `"s"` runs the engine's auto-vectorised loops as scalar code (E6b: the
  helper 1.6× the probe; without fat LTO or with its package at 3, equal) [inferred, measured
  around it]. Hence the helper's own package `ulei-garden-embed` at 3 (open question 14,
  ADR-0104), equal to the probe; all of `ulei-garden` at 3 gains 6 % more and grows the daemon.
- Size, release gnu, `--features onnx`: `ulei-garden-embed` 620 200 → 658 400 B (+38 200 B,
  budget 2 MiB); the daemon 2 023 096 B, unchanged; the forward-pass binary 417 928 → 455 368 B
  (+37 440 B). Outputs bit-identical under both profiles (E4's 116 pooled vectors).

### 5.3 Where the remaining speed is

In [the performance notes](../encoder/perf.md).

### 5.4 Apple Silicon, after the release

A backlog for after the release (owner's statement of 2026-11-26, section 1), as known from E11m:

- NEON as the default kernel is decided and done before the release (open question 17); left
  here: Linux `aarch64` (Graviton, Ampere) and an `aarch64` CPU without `dotprod` natively (only
  the forced widening path ran on the M3 Pro), with `kernels::fuzz`, `fuzz_long` and the golden
  test.
- A NEON attention under section 5.1's rule: portable attention is 46 % of a NEON layer at 512
  tokens (17 % at 128); NEON's gain over portable falls from 3.2× to 2.2× with length.
- NEON linear throughput: about 34·10⁹ multiply-adds/s, flat over length, roughly 13 % of a
  P-core's `SDOT` peak [inferred]; more token rows per weight load (as E7k on AVX2) or `i8mm`
  (`SMMLA`, `FEAT_I8MM` 1); bit-equality holds because block sums are exact integers.
- Single-thread PyTorch fp32 is 2 to 12× faster than int8 NEON on the M3 Pro ([inferred]:
  Accelerate, AMX); the comparison that matters is against a runtime without AMX or the engine
  calling Accelerate, across which bit-equality would not hold. ONNX Runtime on the Mac was not
  timed (section 6's ratio has no Apple value).
- On macOS only `ulei-infer`, `ulei-contracts`, `ulei-hive`, `ulei-glue` and
  `ulei-connector-mcp-example` build; the rest fails on Linux-only APIs (`SO_PEERCRED`
  (`socket_peercred`), `landlock`, socket flags); `ulei-garden --features native` only on
  `socket_peercred`. Idle and energy on macOS are not measured (E11m ran on a busy work laptop).

### 6. Budgets (targets; replaced by E4 to E6 measurements before acceptance)

| Model | Weight file | Dirty RSS while embedding | Clean RSS while embedding | RSS idle after 10 min (no pressure) | Ready after start | Passage embed time vs ONNX Runtime on the same host |
|---|---|---|---|---|---|---|
| e5-small | ≤ 130 MB (owner's decision, open question 9; E6c: 127.29·10⁶ bytes with the tokenizer section) | ≤ 60 MB (E6: 3.3 MiB; E6b: 10.4 MiB, the buffers kept; E7k: 10.5 MiB; section 9, a 512-token passage and a 512-token query at once: 18.9 MiB) | ≤ 100 MB (E6: 53.0 MiB) | clean pages may stay; dirty ≤ 20 MB (E6: 3.3 MiB, 0 wake-ups in 600 s; E6b: 9.8 MiB; section 9, both lanes' buffers at their most kept: 11.6 MiB, 0 wake-ups in 600 s) | ≤ 100 ms (E6: bound in about 10 ms, ready line after 0.78 s, the identity hash; E6c: ready line 3.3 ms warm, 11 to 12 ms cold, section 4) | ≤ 1.5× (provisional, owner's decision; measured 2.84× after the E5 follow-up, section 4; 2.41× after E5c in a later session, section 5.3; 3.52× in the helper at E6, under load; E6b, quiet host: 2.31× the engine alone, 3.60× the static musl helper, section 4; `ulei-garden` at opt-level 3, open question 14: helper 2.22× glibc, 2.38× static musl; E7k, one session: engine 1.99× glibc, 1.79× static musl, helper 2.04× / 1.94×) |
| bge-m3 | ≤ 580 MB | ≤ 150 MB (E6b: 26.6 MiB; E7k: 26.7 MiB; section 9, two 512-token inputs at once: 49.6 MiB) | ≤ 350 MB | as above (E6b: the 24.4 MiB of buffers released after a long input; section 9, both lanes' buffers at their most kept: 18.3 MiB = 19.2 MB) | ≤ 100 ms (before E6c: 3.5 to 4.6 s, the identity hash; E6c: 3.5 to 4.4 ms warm, 10 to 12 ms cold) | ≤ 1.5× (E6b: 2.5 to 2.8×, engine alone; E7k: 2.31× glibc, 2.19× static musl) |

- "Ready after start": process start until the model is bound and can take input, warm page
  cache; the time to the first vector beside it (E4: 2.3 to 3.9 ms ready, about 250 ms to the
  first vector of an 8-token query before E5). "RSS idle" is measured on the E6 helper. Clean RSS
  assumes section 2's row order and is measured, not derived (fault-around). Every speed figure
  names its build: profile, opt-level, target and any `-C` flags. The weight file column is in
  10⁶ bytes (e5-small: 127.3 MB); bge-m3's unit and size are open (open question 9).
- The speed column bounds the regression; the engine is not chosen for speed (ADR-0091 section
  9.4), but indexing time is a profile cost. "≤ 1.5×" is provisional: the Go reference ran 2.5×
  slower on this host's AVX2 (RTF 0.86) than on Apple SDOT (0.34); E5 measured 5.1×, its follow-up
  2.84×. Owner's decisions: the number is not changed (2026-11-25); work towards it is parked after
  E7k, the line to be revisited, possibly as a constant (2026-11-26). The ratio depends on the
  hardware (E10r: 1.4 to 2.4× over five CPUs, end of section 5.3), an argument for an absolute
  budget. Further speed ideas: the backlog at the end of section 5.3.

### 6.1 The daemon's static size limit

The static musl `ulei-garden` daemon is held to its row in `ci/budgets.sh`
(`ULEI_GARDEN_MAX_BINARY_BYTES`): 5,242,880 B, raised by the owner for the split of an entity
(ADR-0178) and later garden work.
The helper builds at opt-level 3 in its own package `ulei-garden-embed` (open question 19,
ADR-0104), so the package `ulei-garden` and its daemon build at the release profile's `"s"`; the 3
MiB exception the daemon had while it shared the helper's package at opt-level 3 is withdrawn.

### 7. Not decided here

Removing ONNX Runtime from the build (E7, its own ADR); the speech-to-text port (ADR-0091 open
question 3); rerankers on the same engine; inputs longer than 512 tokens.

### 8. The garden and a corrupted weight file (open question 15; amends ADR-0047 section 2, C9 0.11.0)

Since E6c the helper's start reads only the preamble, length and header, so a changed blob byte is
seen only by hashing the whole file (`ulei-garden-embed verify`).

- **The helper hashes, as the daemon's child.** With the `native` backend (`model.ulei-infer` in
  the model directory) the worker runs `<garden.embedder.helper> verify
  <model_dir>/model.ulei-infer` (`embed::check`), killed after 300 s. The daemon links no
  weight-format code and adds no buffer (dirty memory and size independent of the file). The child
  reads with `pread` into a small buffer, so the file enters the page cache as clean, evictable
  pages. The ONNX backend has no check (its start hashes its files).
- **Exit codes and a refusal class, never message text.** `verify` exits 0 with `OK FILE: content
  sha256 <hex>, ...`; 3 corrupted (digest or length mismatch, malformed preamble, header or tensor
  table, never sealed); 1 older format ("convert the model again") or unreadable; 2 bad usage. A
  helper refusing its start on a corrupted file writes `{"error": <reason>, "class": "corrupted"}`
  and exits 3; the daemon reads `StartError::Corrupt`.
- **When.** At the worker's first tick after start (after the ready line and the bind), then every
  `garden.schedule.verify_interval` seconds (C9 0.11.0, default 86 400), and at once when a helper
  restart is refused as corrupted. After a check that does not pass (corrupted, unusable, no
  result) the next comes 1 minute later, doubling up to 1 hour, never past the interval (review
  E13r, finding 3). It is one more deadline of the worker's sleep (ADR-0047 section 6: no timer,
  no polling), on the worker thread, so no passage is in flight while a verdict is applied;
  queries keep using the helper.
- **Schema (ADR-0044, migration 16).** `fact_vectors.computed_at` (INTEGER NOT NULL DEFAULT 0;
  vectors from before the migration are 0, "before any check", trusted; a version's copy keeps its
  vector's time) and the one-row table `model_checks` (start and digest of the last passed check;
  start and reason of a failed one since).
- **States** (`embed::supervisor`; the last verdict persisted in `model_checks`):

| State | Entered by | Helper | `health` | `search`, `pointers` | Background embedding |
|---|---|---|---|---|---|
| ok | a passed check (the store records its start and digest) | ready, restarted after a fall with the backoff of ADR-0047 | `dense: ready` | hybrid | runs |
| corrupted | a corrupted verdict; a restart refused as corrupted (then checked at once); at start, a refusal as corrupted or a failed check on record | stopped, never restarted (`Due::Off`) | `dense: down`, `dense_error` "model file corrupted: FILE: ..." | lexical, `lexical_only: true` | paused |
| recovering | a passed check while corrupted | restarted at once, first pause again | `down` until the ready line, then `ready` | lexical, then hybrid | the facts whose vectors were dropped |

  On a corrupted verdict the store records the failure and, in one unit of work, deletes the
  vectors computed at or after the start of the last passed check (all models; every vector with a
  time when no check ever passed); the rest of the index stays. Two stderr lines: `garden:
  embedder: down: <reason>` and the count dropped.
- **Decisions made from the dropped vectors (review E13r, finding 2)**: ADR-0096 section 6. The
  facts whose dense hints came since the last passed check go back to `waiting`; judged facts stay
  judged (the judge read texts). It replaced the withdrawal of reconciliation items.
- **Recovery and the identity path.** A passed check while corrupted ends the hold. Same digest:
  same model id, kept vectors stay, only the dropped facts are embedded again. Another digest: the
  restarted helper names another model id and `drop_other_vectors` (ADR-0047 section 6) re-embeds
  every fact. A passed check whose digest differs from the ready helper's identity (a file renamed
  over the mapped one) restarts the helper on the new file at once.
- **Start (amends ADR-0047 section 2 and C9's description of `garden.embedder.enabled`).** With
  `native` the daemon starts lexical-only, `dense: down` with the reason and the stderr line
  `garden: embedder: starting lexical-only, dense down until the model file verifies again:
  <reason>`, when the helper refuses with the class `corrupted` or `model_checks` records a failure
  and no passed check since (the started helper is stopped before the bind); the first tick's check
  looks for recovery. Every other refusal stops the start as before: a missing weight file, an
  older format, a bad config, any ONNX backend failure, and a `corrupted` refusal without the
  engine's file in the model directory (no check could end it).
- **Residual window: at most one period** (`verify_interval`, 24 h by default) of facts embedded
  by a broken model, dropped by the check that finds it and embedded again after recovery. A vector
  computed in the same second as a passed check's start is dropped with the later ones. A daemon
  restart checks at once and a check without result is retried within minutes, so neither extends
  the window.
- **Measured** (pilot host, kernel 6.8.0-149, 3 vCPU Skylake, 7.9 GiB; release gnu at `opt-level`
  3; another job used about one vCPU, load average 2.0 to 3.3, steal 0 to 1 %; page cache not
  controlled). Daemon binary (gnu, before c57435b → after): 2 325 304 → 2 275 640 B (−49 664 B,
  text −49.7 KB, likely LTO inlining); helper 735 360 → 735 728 B; the static musl daemon is
  measured by CI's budgets job (it does not link on the pilot host).

| | e5-small (127.3 MB) | bge-m3 (602.6 MB) |
|---|---|---|
| ready line after start | 19 ms | 19 ms |
| check wall time (child spawn to exit, sampled every 5 ms) | 0.90 s | 4.08 s (one run) |
| daemon dirty memory before → during the check | 828 → 912 KiB | 764 → 912 KiB |
| `verify` child: dirty peak / RSS | 1.5 MiB / 4.1 MiB | 1.8 MiB / 4.3 MiB |
| idle after the check, 300 s: context switches of the daemon / the helper | 0 / 0 | not run |

### 9. A query lane in the helper (open question 16; amends ADR-0047 section 2)

**Before.** The daemon serves C7 connections one at a time on its main thread
(`serve::Server::run`) beside the worker thread (ADR-0047 section 6), both on one
`embed::pipe::Helper` through the supervisor. `search` and `pointers` embed one query each
(`embed_query`); the worker sends one passage per tick, none within `worker::QUIET` (2 s) of the
last of them. One pipe, strict request and reply: a query waited for the passage in flight, then
its own pass; the 5 s `pipe::CALL_DEADLINE` counts from each call's send. A 16-token e5-small query
waited 409 ms (median) behind 512-token passages, 16 to 18 ms alone; ADR-0047 section 3b gives
`pointers` 150 ms.

**Design (approved by the owner).** Two threads in the helper over the one mapped `Encoder`
(`Sync`, API unchanged), a query lane and an indexing lane, each with its own `bert::Workspace`; a
forward pass stays single-threaded. The indexing thread runs at a lower priority, so on a busy or
single core the OS gives a query nearly the whole CPU and the passage resumes afterwards.

- **Protocol: lanes on the existing pipe** (a second pipe needs a third inherited descriptor, which
  `std::process::Command` cannot pass without `pre_exec` (`unsafe`) or clearing `FD_CLOEXEC` on one
  that every concurrent child, such as section 8's `verify`, would inherit). The ready line gains
  `"lanes": 2` (`pipe::LANES`; old daemons ignore it). With lanes every request has `"id": <u64>`;
  `"kind": "query"` runs on the query lane (the helper's main thread, which reads stdin), `"kind":
  "passage"` on the indexing lane (thread `garden-embed-index`). Each answer header repeats its
  `id`; each lane answers in order, the lanes' answers interleave, each written whole under one
  lock. A request without `id` is answered in place as before, so a lanes helper serves an old
  daemon (the native backend's pipe test sends that). The daemon uses lanes only with a helper
  announcing them, at most one request per lane at a time, a writer thread on the helper's stdin and
  a reader thread on its stdout handing each answer to the call of its `id`; any other helper (ONNX,
  which keeps `pipe::serve`, or an older binary) gets the single exchange. `native` and `fake`
  announce lanes; `onnx` does not.
- **Faults.** An answer for no call in flight or of another shape than its call, a closed or failed
  pipe, or a missed deadline ends the pipe: the call that met it kills and reaps the helper, every
  call in flight on either lane fails (`EmbedError::Run`), later calls fail as down; restart,
  backoff, `health` and section 8's states are unchanged (they act on the whole `Helper`). A
  refusal (`{"id", "error"}`) fails only its call and the pipe stays in step.
- **Deadlines.** The query lane keeps `pipe::CALL_DEADLINE` (5 s); the indexing lane gets
  `pipe::PASSAGE_DEADLINE` (300 s, as section 8's check), since at its lower priority a passage may
  wait for the CPU; a hung helper is still found within 5 s by the next query. Without lanes every
  call keeps 5 s.
- **Priority: the indexing thread raises its own nice value by 10** (`pipe::INDEX_NICE`, at most to
  19) via `rustix::process::getpriority_process` / `setpriority_process(None, ...)` (feature
  `process`; no privilege, no `unsafe`, `linux_raw` in the static musl build). On Linux
  `PRIO_PROCESS` with pid 0 is the calling thread's own value, so the query lane keeps the helper's
  (a test reads both from `/proc`); elsewhere it would be the process's, so nothing is done.
  `SCHED_IDLE` and `SCHED_BATCH` have no safe call in `rustix` 1.1 (no `sched_setscheduler`).
  Why 10, not 19: on one core a query gets 18.4 ms at 19 and 20.2 ms at 10 (35 ms at equal
  priority), but next to a busy nice-0 process on the same core a 512-token e5-small passage takes
  about 60 s at 19 (0.017 passages/s), 8.5 s at 10 (0.117/s) and 1.5 s at 0 (0.650/s); at 19 a
  512-token bge-m3 passage (7.5 s alone) would take about 7.5 min, miss `PASSAGE_DEADLINE` and be
  skipped after three falls. `SCHED_IDLE` starves the same way; `SCHED_BATCH` buys nothing.
- **Memory (section 6).** The indexing lane keeps its buffers up to `native::KEEP_BYTES` (16 MiB);
  the query lane releases them after a call that left them above `native::QUERY_KEEP_BYTES` (2
  MiB). Buffers grow linearly, 18.9 KB per token for e5-small and 50.2 KB for bge-m3 (fresh
  workspace after one input: 0.32 / 0.84 MB at 16 tokens, 1.22 / 3.25 MB at 64, 9.69 / 25.7 MB at
  512), so queries up to about 110 (e5-small) or 41 tokens (bge-m3) keep them; 16 MiB + 2 MiB plus
  the helper's own memory stays under the 20 MB idle row.
- **Idle and outputs.** Helper threads blocked in `read` and `recv`, the daemon's writer and reader
  in `recv` and `read`: no timer, no polling. The arithmetic is unchanged; vectors are the
  single-lane helper's bytes.

**Measured** (2026-11-26, pilot host: KVM, 3 vCPU Intel Xeon Skylake (IBRS), AVX2 and AVX-512
without VNNI, 7.8 GiB, kernel 6.8.0-149-generic; release builds as committed, static musl unless
named, gnu as control; "before" = section 8's branch rebased on E7k). A driver linking the daemon's
`pipe::Helper` streams 512-token synthetic passages and sends a query 100 to 500 ms after the
previous answer ("uniform phase": 100 to 900 ms e5-small, 100 to 7 700 ms bge-m3), without
`worker::QUIET`'s pause, so a row is the first query of a burst; helper pinned by `taskset`, driver
on the third vCPU. Quiet host before each run (0.12 to 0.43 vCPU); during a run 1.1 to 1.3 busy
vCPU, up to 1.6 with both lanes busy, steal ≤ 0.75 %. Query latency, median / p95 / max ms, one
helper core unless named:

| Query | before | after (nice +10) |
|---|---|---|
| e5-small, 16 tokens (`query: ` and specials included), 200 queries | 409 / 620 / 753 | 21.3 / 33.2 / 37.8 |
| same, uniform phase | 411 / 721 / 832 | 20.5 / 30.7 / 123 |
| same, 2 cores | 422 / 684 / 816 | 23.2 / 43.6 / 80.3 |
| same, 3 cores | 428 / 648 / 769 | 20.0 / 31.3 / 48.2 |
| same, gnu | 454 / 688 / 813 | 21.4 / 32.4 / 35.1 |
| e5-small, 512 tokens, 200 queries | 1 183 / 1 441 / 2 125 | 811 / 984 / 1 369 |
| same, 2 / 3 cores / gnu (before only) | 1 105 / 1 351 / 1 690; 1 124 / 1 478 / 1 909; 1 165 / 1 496 / 1 944 | |
| bge-m3, 13 tokens (16 with no prefix), 60 queries | 7 429 / 8 688 / 8 870 | 192 / 289 / 344 |
| same, uniform phase, 40 queries (after: taken under load, discarded) | 4 007 / 7 758 / 9 039 | |
| same, 3 cores (before only) | 7 094 / 8 429 / 8 883 | |
| bge-m3, 512 tokens, 12 queries | 13 868 / 15 877 / 15 877 | 7 836 / 9 373 / 9 373 |

- A query alone takes 16 to 18 ms (E7k): lanes cost about 3 ms on one core. With two or three
  cores the two passes slow each other (a passage 1.06 to 1.13 s instead of 0.73 s; shared caches
  and memory bandwidth [inferred]) and priority changes nothing.
- Rejected priorities (experiment build, `SCHED_*` set by `chrt` on the thread; e5-small 16-token
  median / p95 / max on one core): nice +19 18.4 / 30.0 / 111, starves passages (above); equal
  priority 35.1 / 51.2 / 62.3, twice the cost; nice +5 23.5 / 35.6 / 42.6; `SCHED_IDLE` 18.4 / 28.6
  / 35.2, starves like 19; `SCHED_BATCH` 34.9 / 55.6 / 61.9, no better than equal.
- A 512-token bge-m3 passage takes 7.2 to 7.7 s alone, a 512-token query 7.0 s, both over 5 s:
  before, the daemon killed the helper on every bge-m3 passage of about 350 tokens or more
  [inferred from about 14.6 ms per token]; with lanes a passage has 300 s; so long a query still
  misses 5 s (open question 18).

Indexing throughput, 512-token passages/s (e5-small 60 s per row, bge-m3 120 s, ±1 passage = ±7
%), 16 (13)-token queries at a fixed rate. On one core the loss is the queries' CPU (10 × 18 ms =
18 %; bge-m3 1 × 190 ms = 19 %), with a free core none. The nice +10 build's rows, taken under the
owner's load (2.9 to 3.0 busy vCPU), are not used.

| Row | before | after, nice +19 build |
|---|---|---|
| e5-small, 1 core, no queries | 1.283 | 1.367 |
| e5-small, 1 core, 1 query/s | 1.300 (+1 %) | 1.333 (−2 %) |
| e5-small, 1 core, 10 queries/s | 1.217 (−5 %; only 356 of 600 queries served, each waits for a passage) | 1.100 (−20 %; 600 served, 17.9 ms median) |
| e5-small, 3 cores, no queries | 1.367 | 1.350 |
| e5-small, 3 cores, 1 query/s | 1.317 (−4 %) | 1.383 (+2 %) |
| e5-small, 3 cores, 10 queries/s | 1.083 (−21 %) | 1.417 (+5 %) |
| bge-m3, 1 core, no queries | 0.133 | 0.142 |
| bge-m3, 1 core, 1 query/s | 0.125 (−6 %) | 0.108 (−24 %) |

Memory (`Private_Dirty`, KiB, sampled every 5 ms, under the owner's other load, which does not
change them):

| | e5-small | bge-m3 |
|---|---|---|
| after start | 184 | 260 |
| peak: three times a 512-token passage and a 512-token query at once | 19 340 (18.9 MiB) | 50 752 (49.6 MiB) |
| after them (the query lane's buffers released, the passages' kept or released) | 9 764 | 344 |
| then a 16-token query | 10 112 | 1 068 |
| most kept: a passage just under `KEEP_BYTES` (e5-small: 510 tokens; bge-m3: 330), then a query just under `QUERY_KEEP_BYTES` (110; 41 tokens) | 11 848 (11.6 MiB) | 18 720 (18.3 MiB = 19.2 MB) |
| idle after that, 600 s (e5-small) / 300 s (bge-m3) | 11 848, 0 context switches of either thread | 12 596, 0 context switches; the drop is pages swapped out under the owner's load (the host's swap was 2.7 GiB in use), not a release |
| before this section, same sequence: peak / most kept | 9 748 / 9 708 | 25 504 / 16 556 |

Bit identity (e5-small, 664 synthetic texts, sequential and both kinds at once, musl and gnu,
before and after): byte-identical to E7k's helper vectors (MD5 `a6fb130c…`); 1 500 rounds of a
random passage and query at once (offset up to 3 ms), twice: 6 000 vectors, 0 differ. Size: helper
static musl 836 344 → 918 376 B (+82 032), gnu 741 520 → 809 920 B (+68 400), budget 2 MiB; daemon
gnu 2 275 640 → 2 309 432 B (+33 792).

### 10. E12a — assurance (no human review before the release; evidence instead)

In [the assurance log](../encoder/assurance.md), with section 10.1 (F7: indexing under a steady
query load).

The rule of section 10.1, in force: with a helper that announces lanes (section 9) the worker holds
no passage and no reconciliation back for queries; keeping a query fast is the helper's job, through
the query lane and the indexing thread at nice +10. The worker thread raises its own nice value by
the same `pipe::INDEX_NICE`, and the supervisor starts every helper on a thread of its own at the
daemon's priority, since a child inherits the nice value of the thread that creates it: a restart
from the lowered worker would lower the query lane too. With a helper without lanes the quiet wait
(`worker::QUIET`) stays, capped at `worker::QUIET_CAP` (10 s). A stronger yield (nice 19 or
`SCHED_IDLE`) is refused, because it starves the passage next to other load. On one vCPU during a
long indexing the p95 of a short search is about 95 ms, above the 75 ms target; going under it is
open and the owner's choice.

## Consequences

- The garden's dense side is a static binary like every other daemon: the release ships the
  helper's static musl build with `native` and no glibc binary (ADR-0104).
- Model RAM drops to what is touched; idle models hold no anonymous memory.
- One crate carries the int8 kernels for every future encoder model and the speech port.
- `unsafe` in two modules: the kernels (fuzz tests, hardware runs) and the weight file's `mmap`.
- Each new kernel needs a rented host with its flag before it is enabled.

## Open questions

1. Resolved: the kernels live in `crates/infer`, module `kernels`; a speech port is a second model
   module there, not a second crate (ADR-0072).
2. Resolved: the converter reads `safetensors`; the engine is judged against PyTorch fp32 and our
   quantisation beats the ONNX int8 export in simulation (section 3).
3. ONNX Runtime as a fallback between E6 and E7: buildable and selectable since E6 (`--embedder
   auto` picks it for a directory with the ONNX file); for how long is E7's ADR.
4. i8mm on Apple: which generations expose `FEAT_I8MM` (ADR-0091 section 4's probe)? The owner's
   M3 Pro reports 1 (E11m); others are not checked; the kernel is deferred (section 5.4).
5. Resolved: the pooling kind (CLS or mean), not in `config.json`, is in the weight file's header,
   set at conversion (`--pooling`, since E3) and read by the helper (E6).
6. A retrieval question set about 10× the current one for E3's criterion (ADR-0091 card 5).
7. Resolved (owner's decision, 2026-11-25): the E3 bound for bge-m3 and other 24-layer models is
   min pooled cosine ≥ 0.997 on every text and median ≥ 0.998 against PyTorch fp32 (simulated B =
   32: min 0.99799, median 0.99872); e5-small keeps ≥ 0.999 on every text. `tests/golden_int8.rs`
   takes the bound by depth (24 layers or more: bge-m3's) and fails below it (commit 7d91010):
   bge-m3 min 0.998485, median 0.998836 on the 16 golden cases; e5-small min 0.999562, median
   0.999772. Block weight scales (about 19 MB) are not needed. **Real texts (E11m, 2026-11-26)**:
   on 6 671 (4 671 passages, 2 000 proxy queries) bge-m3's median is 0.998629 but 14 (0.2 %) are
   below 0.997, the lowest 0.995676; retrieval against fp32 is unchanged. **Proposal, not yet
   decided by the owner:** for real inputs p1 ≥ 0.997, median ≥ 0.998, minimum ≥ 0.995 (measured
   p1 0.997563, median 0.998556 on the passages; a margin of 0.0007 on one sample). The golden
   test's bound stays.
8. Where does the token frequency order live? E3's converter takes it as an input file
   (`vocab_size` little-endian `u32` ids, about 1 MB) and records its SHA-256 in the header. Open:
   the file in the repository, or the script and sample hashes in pasekahq/paseka-evals.
9. Resolved for e5-small (owner's decision, 2026-11-25): ≤ 130 MB in 10⁶ bytes with the tokenizer
   section (format 4: 127 294 800 bytes). **Open for bge-m3:** "≤ 580 MB" in an undecided unit
   (602 605 584 bytes = 602.6 MB = 574.7 MiB: over in 10⁶ bytes, under in MiB). Earlier e5-small
   files: 120 474 496 bytes before E2 (over "120 MB" by 0.47 MB), 127 294 672 with the tokenizer
   section (2.5 MiB piece bytes, 2 MiB `f64` scores, 1 MiB ids, 1 MiB offsets, 0.2 MiB character
   map; `ulei-infer/bert-int8/2`), 127 294 736 with the prefixes (E6, `/3`).
10. Resolved (owner's decision): the E6 pipeline is `whitespace-split` (B), the tokenization of the
    SentencePiece model the checkpoint was trained with; every quality measurement here used B. On
    the 664 synthetic texts B matches the SentencePiece library on 664, `collapse-spaces` (A,
    `tokenizer.json` and the ONNX helper) on 376 (288 texts ending in a newline get an extra `▁`);
    both match on 20 000 random Wikipedia texts; B differs on 5 of 283 844 (a near-tie, score gap
    6e-5) and on contrived texts (literal `<mask>`, Hangul jamo, stacked combining marks, U+0085),
    as A does. E6 changes the model id anyway (ADR-0047), so B costs no extra re-embedding; A stays
    as `--tokenizer-pipeline collapse-spaces` for comparison. A against B (e5-small int8, B = 32,
    `reports/e2-tokenizer-ab.md`): cosine min 0.9968, p5 0.9983, median 0.9994, no query differs;
    documents A with queries B against B with B: dR@3 -0.59 [-2.06, +0.88], dMRR -0.19 [-1.10,
    +0.76], 51 of 340 top-3 lists changed. How many stored texts end in whitespace is not measured.
11. Resolved (E6): section 2, "The input prefixes" (`ulei-infer/bert-int8/3`); the helper puts the
    prefix of the request's kind (ADR-0047 section 2) before the text and names no model.
12. Resolved (owner's decision, E6c): section 2, "The content digest", the identity at start (only
    preamble, length, header and tensor table checked; ready in 3 to 12 ms); a blob byte changed
    after conversion is found only by `verify` (open question 15).
13. For the owner (E6): C9 still requires `garden.embedder.ort_library`, which the engine ignores,
    and describes `model_dir` as the ONNX files: a C9 change at E7 or before.
14. Resolved (owner's decision, 2026-11-25): the helper's package `ulei-garden-embed` (open
    question 19) builds at opt-level 3 like `ulei-infer` (`Cargo.toml`, ADR-0001 section 8),
    `ulei-garden` at `"s"` (why: section 5.2). One session, pilot host, e5-small, the 116 E4
    inputs, one thread, median of 5 rounds after a warm-up, format-4 file, other load ≤ 0.10 vCPU,
    steal ≤ 0.17 %;
    the helper equals the probe (E6b: 11.89 s glibc, 12.49 s musl), vectors are E6b's:

| Build | `ulei-garden` at `"s"` | at 3 | / ONNX Runtime at 3 |
|---|---|---|---|
| helper, glibc | 18.22 s | 11.81 s | 2.22× |
| helper, static musl | 18.20 s | 12.69 s | 2.38× |
| ONNX Runtime 1.28.0 (Python, same ids) | 5.33 s | | 1 |

    Size: helper glibc 656 392 → 735 360 B, static musl 754 424 → 832 248 B, ONNX glibc 722 880 →
    803 256 B (budget 2 MiB, static and `ldd` checks pass); the daemon, then in the same package,
    glibc 2 013 368 → 2 325 304 B (+311 936). The static musl daemon does not link on the pilot
    host (bundled SQLite: `open64`, `__memcpy_chk` undefined); CI's budgets job measures it
    against the 2 621 440 B row.
15. Resolved (owner's decision, 2026-11-25): section 8 (the periodic `verify`, a corrupted verdict
    holding the dense side down and dropping the vectors since the last passed check, lexical-only
    start on a corrupted file; residual window at most one period).
16. Resolved (owner's approval, 2026-11-26): section 9.
17. Resolved (owner's decision, 2026-11-26): **NEON is the default kernel on `aarch64`**
    (`Kernel::best()`, from the commit that follows this record). Basis, an Apple M3 Pro (E11m):
    probe vectors of both models and the 664 text-in vectors byte-identical to Linux AVX2, golden
    worst cosines equal to the last digit, no mismatch in 4 000 000 block-sum cases over both NEON
    paths and 200 000 linear-layer cases, the suite green with NEON default; 2.2 to 3.2× faster
    than portable. **Accepted residual risk:** Linux `aarch64` and a CPU without `dotprod` not run
    natively (section 5.4). It satisfies section 5's "no hardware, no kernel" for the M3 Pro only.
18. For the owner (found at section 9): a call's deadline is 5 s (`pipe::CALL_DEADLINE`, ADR-0047
    section 2); a bge-m3 query of about 350 tokens or more misses it (512 tokens: 7.0 to 7.7 s), so
    the daemon kills the helper, answers lexical-only and restarts it. Options: a query deadline by
    model or input length, or a cut of the query. The ONNX backend (one lane) keeps 5 s.
19. Resolved (ADR-0104): `ulei-garden-embed` is the binary package `crates/garden-embed` (class
    `"bin"`) at opt-level 3; `ulei-garden` and its daemon build at `"s"` (section 6.1).

## Cards

1. E0: the golden dump script in pasekahq/paseka-evals (PyTorch fp32 + ONNX Runtime int8), e5-small
   and bge-m3, on a fixed ru/en set including long, mixed-script and empty inputs.
2. E1 + E2: `crates/infer` (feature `bert`): portable forward pass, tokenizer (module `text`, data
   in the weight file; done for e5-small at E2), both poolings; golden tests.
3. E3: the weight format with the frequency-ordered token table and its id → row map, `convert`
   with the recorded frequency sample, block-scale activation quantisation, the E3 acceptance on
   the ADR-0091 sets. The simulation scripts and raw results behind sections 2 and 3 are to be
   published in pasekahq/paseka-evals (not done yet).
4. E4: mmap and the buffer pool (the pool done at E6b); RSS (dirty / clean), idle, start-up.
5. E5a: AVX2 and NEON SDOT kernels from the reference engine, with the fuzz test (NEON run on an
   Apple M3 Pro at E11m).
6. E5c: AVX-512BW kernel, measured on the pilot host.
7. E5b: `lscpu` of the hourly hosts of the BitLaunch account (own KVM and resold providers) to find
   AVX-512 VNNI or AVX-VNNI, then the VNNI kernel with the signedness correction, verified there;
   run by the owner (paid). E10r's four rented machines have no VNNI: the kernel still waits.
8. E6: the static musl helper on the encoder, the CI job beside `garden-onnx` (replacing it at E7),
   the budget row. Done for e5-small, commit 417fe8c.
9. bge-m3 through E0 to E4.

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0090: The fuzz crate of the encoder engine and the garden's helper pipe

- `fuzz/` at the repository root is a package with its own `[workspace]` and its own `Cargo.lock`,
  updated by hand when the workspace's dependencies move. It is no member of the workspace, no
  module and no library; nothing links it, and `cargo xtask arch`, the module map, `cargo deny` and
  the MSRV check do not see it. Its dependencies are development tooling (`libfuzzer-sys` pinned,
  `libc` only to ignore SIGPIPE).
- Nightly Rust is used only by the fuzz, sanitizer and Miri jobs, pinned in `assurance.yml`; no
  required check uses it. A finding becomes a stable regression test in the crate concerned.

### From ADR-0091: Hardware profiles: four tiers, the profile manifest, the hardware probe, reference hosts and per-profile budgets

A proposal of four hardware profiles (`lite`, `standard`, `max`, `mac`) with a manifest, a probe
and budgets per profile, never accepted or built (an install has ADR-0114's `full` and `minimal`).
Kept from it:
- Section 9.2, why e5-small is the default embedder and bge-m3 the alternative (synthetic personal
  corpus, mixed languages, 10^3 records, hybrid search): recall@3 0.40 lexical only, 0.51 with
  e5-small, 0.50 with e5-base, 0.68 with bge-m3; across languages 0.25, 0.39, 0.38 and 0.60. Cost
  on 3 vCPU of Skylake with 2 threads: e5-small 118 MB on disk and about 2 hours for 10^5 records;
  bge-m3 570 MB and about 16 hours. e5-base buys nothing over e5-small.
- Section 9.1, not built: the garden's lexical stop list is Russian only, so an English query
  keeps "the", "a" and "of" as prefix terms matching much of the corpus. English stop words, with
  tokens under 4 letters taken whole, cut the p95 of English search at 10^5 records from 760 ms to
  54 ms with the same recall@3 (0.735 and 0.732); English Snowball stems on top gave 0.749 at 69
  ms. Dropping the Russian prefix term lost 4 to 5 points and stays refused.
- The speech-to-text measurements (section 9.3) and the plan of a command layer without a model
  (section 3.1) are in the last text only.
