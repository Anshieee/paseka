# ADR-0087: Encoder engine for embedders: one parameterised BERT / XLM-R encoder in Rust, int8 weights by mmap, SIMD kernels per instruction set, in place of the ONNX Runtime helper

Status: accepted
Date: 2026-11-24
Affects: crates/garden, crates/infer, dep:serde_json, dep:ulei-infer, dep:rustix, contract:C7, contract:C9
Amended by: ADR-0096 (section 8: a failed content check puts the facts whose hints came from the
dropped vectors back in the queue and undoes no decision), ADR-0178 (section 6.1: the daemon's size
limit is 2,883,584 B).
Takes over: ADR-0090, ADR-0091 (the last section).
Not built: step E7, the removal of ONNX Runtime; `garden.embedder.ort_library` is still required by
the config though the released helper does not read it (open question 13).
Amends: ADR-0047 section 2 (section 8 below: a corrupted weight file starts the daemon lexical-only; C9 0.11.0. Section 9: the helper's query and indexing lanes on its pipe).
Amended by: ADR-0104 (section 6.1 and open question 19: the helper is built in its own package `ulei-garden-embed` at opt-level 3 and released as the static musl `native` build; `ulei-garden` is held to ADR-0001's 2.5 MiB row).

## Context

- **The helper today.** The garden's dense side runs in the helper `ulei-garden-embed` (ADR-0047
  section 1, A3). It is a dynamic glibc binary that `dlopen`s ONNX Runtime, the one exception to
  the static musl rule of ADR-0001 section 8. Cost:
  - 25.3 s for a fresh process to load and warm bge-m3;
  - on the pilot host's class (ADR-0091 section 9.2), bge-m3 int8 peaks at 891 MB RSS and
    e5-small int8 at 295 MB. Both are anonymous memory, held while the process lives.
- **What the measurements decided.** ADR-0091 section 9.2 chose the models: e5-small for
  `standard` by default, bge-m3 for `max`, `mac` and `standard` on request. Section 9.4 states
  what a dedicated engine buys:
  - RAM: clean, evictable, shared weight pages; the 250k-row token table mostly never paged in.
    That holds only for template text. Measured 2026-11-24 on the pilot host: 15.9 MB of ru+en
    Wikipedia text (MIRACL) touches 41 549 ids and, in checkpoint row order, pages in 69.9 of
    91.6 MiB of the e5-small table (76 %) and 115 of 244 MiB at bge-m3's row size. Section 2
    reorders the rows; ADR-0091 section 9.4 carries the same claim and is corrected there by a
    follow-up;
  - start-up: a mapping instead of a load;
  - deployment: a static binary.
  It does not buy indexing speed: ONNX Runtime's kernels are at least as fast as a hand-written
  engine.
- **The reference method.** A pure-Go GigaAM CTC engine (gitlab.com/asvedr/earworm, ROADMAP M0
  to M8) went naive → verified → fast:
  - golden tests against the PyTorch and ONNX reference, layer by layer;
  - int8 per-channel weights in an mmap'd own format;
  - one int8 GEMM kernel per instruction set (NEON SDOT, AVX2), dispatched at run time;
  - a fuzz test proving each kernel bit-equal to the portable one.
  Its result: a 3.4 MB binary, 256 MB peak RSS of which 22 MB dirty, WER equal to the
  original. On the pilot host (Skylake, AVX2 path) it runs at RTF 0.86 on one
  thread with the same WER (7.86 %), against 0.34 on Apple M3 Pro (SDOT path).
- **One architecture family.** The three measured embedders are one family: BERT / XLM-RoBERTa
  encoders with one 250 002-token SentencePiece Unigram vocabulary. The garden already
  tokenises it in Rust (`embed/tokenizer.rs`, golden-tested): the pipeline the checkpoint's
  `tokenizer.json` describes (precompiled character map through `spm_precompiled`, runs of
  spaces collapsed, Metaspace, own Viterbi), its input cut to a byte prefix and long words to
  1024-byte windows, literal special tokens not split out; the ONNX helper feeds it raw text, no
  prefixes (bge-m3). It is not the pipeline the golden dumps used (E2 result, section 4).

| Model | Layers × width, heads | FFN | LayerNorm eps | Positions | Pooling | Input prefixes | int8 ONNX file |
|---|---|---|---|---|---|---|---|
| multilingual-e5-small | 12 × 384, 12 | 1536 | 1e-12 | from 0, 512 (BERT) | mean over mask | `query: ` / `passage: ` | 118 MB |
| multilingual-e5-base | 12 × 768, 12 | 3072 | 1e-5 | from 2, 514 | mean over mask | as e5-small | 279 MB |
| bge-m3 | 24 × 1024, 16 | 4096 | 1e-5 | from 2, 8194 (used to 512) | CLS | none | 570 MB |

The per-model values are read from each checkpoint's `config.json` at conversion and verified
against the golden dumps. The table is what the conversion is expected to find.

## Decision

### 1. One engine, models as configuration

- A new library crate `crates/infer` (`ulei-infer`) is the one library of the inference stack:
  the lower layers written once per CPU architecture, the models on top as feature-gated
  modules. Library to library dependencies stay forbidden (ADR-0072), so all of it is this crate:
  - `kernels`: the matrix kernels and their run-time dispatch (section 5), the only kernel code;
  - `weights`: the tensor container and the weight format (section 2);
  - `ops`: model-agnostic fp32 operations (LayerNorm, softmax, GELU, L2 normalisation);
  - `text` (cargo feature `text`, enabled by `bert`; from E2): text to token ids, model
    independent: the SentencePiece Unigram tokenizer of the XLM-RoBERTa family, an own
    implementation that reproduces the reference's ids (E2 result, section 4), its data read in
    place from the model's weight file (section 2). It replaces
    `crates/garden/src/embed/tokenizer.rs` at E6; that file and `spm_precompiled` stay for the
    ONNX helper until E7;
  - `bert` (cargo feature `bert`): this decision's encoder: embeddings, self-attention, FFN with
    GELU, post-LayerNorm, pooling (CLS or masked mean), and text in through `text`.
- A new model is a new feature-gated module on the same layers; a new kernel goes into
  `kernels` only. The speech port (ADR-0091 open question 3) becomes a second model module
  (`conformer`) and adds its module crate to `users` by its own ADR.
- Its crate class is the library class of ADR-0072: no workspace dependency, linked only by the
  modules in its `users` (today `ulei-garden`).
- A model is a config (the columns above) plus a weight file. No model-specific code paths
  beyond the config.
- Inference only, at most 512 tokens per input as today (ADR-0047).
- **Target platforms (owner's statement, 2026-11-26).** Linux on x86_64 is the platform of the
  measurements and the release. macOS on Apple Silicon is a target platform as well, as a small
  always-on server box (Mac mini or Studio class), not a laptop, but not first priority: the
  work for it is **deferred until after the release** (section 5.4). Linux on `aarch64` is not
  verified. A CPU without AVX2 (x86_64) or without the `aarch64` kernel runs the portable
  kernel, 8 to 12× slower (E10r, section 4): a limitation, not a supported way to index.
- Cross-encoder rerankers of the same family (XLM-R) are a later use of the same engine, not
  part of this decision.

### 2. Weight format and conversion

- One file per model: a header (config, tensor table, SHA-256 of the source checkpoint) and
  64-byte aligned blobs, opened by `mmap` read-only.
- Linear weights (Q, K, V, O, FFN in and out) are int8 with a per-output-channel fp32 scale.
- The token embedding table is int8 with a per-row scale. It is read row by row, so only the
  pages holding rows of seen tokens are faulted in by the reads themselves. The process holds
  more: on a read fault of a file mapping Linux also maps the already cached pages of the
  surrounding 64 KiB (`fault_around_bytes`), and readahead has cached them. Measured at E4
  (section 4): after 116 inputs the rows read need 6.6 MiB of pages, 21.7 MiB of the table
  are resident. `MADV_RANDOM` does not change it (kernel 6.8), and the knob is host-wide and
  root-only. These pages are clean and reclaimable. The table below counts 4 KiB pages.
- The table's rows are stored in descending token frequency, with an id → row map in the file
  (250 037 × 4 bytes, about 1 MB). The per-row scale sits with its row, or in an array in the
  same order, so the scales are not a second scattered read. The frequency list comes from a
  fixed public ru+en text sample recorded with the converter, so the output stays
  deterministic. Measured 2026-11-24 on the pilot host, on the held-out half of the Wikipedia
  sample above with the order taken from a separate MIRACL sample:

| Row size | Checkpoint order | Frequency order | Floor (seen rows packed) |
|---|---|---|---|
| 384 bytes (e5-small) | 66.6 MiB | 32.7 MiB | 13.5 MiB |
| 1024 bytes (bge-m3) | 105.5 MiB | 56.4 MiB | 35.9 MiB |

  The pages that serve 99 % of token occurrences shrink from 46.2 to 13.0 MiB (384 bytes) and
  from 74.1 to 32.1 MiB (1024 bytes). e5-small and bge-m3 have the same vocabulary (all 250 002
  pieces map to the same ids), so one frequency list serves both.
- LayerNorm parameters, biases and position embeddings are fp32.
- **The tokenizer section (from E2).** The converter also reads the checkpoint's
  `tokenizer.json` and writes, so that one file and one SHA-256 identify model and tokenizer:
  - `tokenizer.charsmap.trie` (`u32`, the precompiled character map's darts-clone double array
    as the model ships it) and `tokenizer.charsmap.strings` (`u8`, its NUL-ended strings);
  - `tokenizer.pieces.bytes` (`u8`), `.offsets` (`u32`, n + 1), `.ids` (`u32`) and `.scores`
    (`f64`; 65 856 of the scores are not `f32` values): the 250 002 pieces sorted by their bytes,
    searched in place by narrowing a range byte by byte;
  - `meta.tokenizer`: format, pipeline (section 4, E2), vocabulary size, `unk` / `<s>` /
    `</s>` ids, the lowest score's bits, the truncation length (512) and the added tokens.
  Nothing is built at load: binding reads the header and checks the arrays' lengths and end
  offsets; every index read later is checked, so a corrupt section is an error, never a panic.
  The SHA-256 of `tokenizer.json` goes into `meta.source`. The section adds 6 820 176 bytes
  (e5-small file: 127 294 672 bytes). It needs two new element types, `u8` and `f64`: the file
  format is version 2 and the BERT format `ulei-infer/bert-int8/2`; a file of version 1 is
  refused with "convert the model again".
- **The input prefixes (from E6, open question 11).** `meta.prefixes` holds the model's
  `{"query": ..., "passage": ...}`, written by the converter from `--query-prefix` and
  `--passage-prefix` (both required, empty for a model without prefixes; e5: `query: ` /
  `passage: `), so the helper names no model and the file's SHA-256 covers them. The BERT format
  is `ulei-infer/bert-int8/3`; `/1` and `/2` files are refused with "convert the model again",
  a file of another model family with its own reason. The e5-small file is 127 294 736 bytes.
- **The content digest (from E6c, open question 12).** The preamble grows from 24 to 64 bytes
  (weight file version 3, BERT format `ulei-infer/bert-int8/4`): after the JSON header's length
  come the file's total length (`u64`) and a 32-byte content digest. The digest is the SHA-256
  of the whole file, every byte from 0 to its length, with the digest's own 32 bytes read as
  zeros. It therefore covers every byte that changes the output: the preamble (magic, version,
  both lengths), the header (`meta` with config, pooling, prefixes, block size and the
  tokenizer's object; the tensor table), the padding and every blob, the tokenizer section
  included. The converter writes the file with the digest's bytes zero, hashes the bytes as it
  writes them, puts the digest in and renames the file into place; `ulei-infer` has no SHA-256
  of its own (it offers `file::canonical`, the bytes to hash, and `file::seal`), the hash is the
  garden's existing `sha2`. Versions 1 and 2 (BERT formats `/1` to `/3`) are refused with
  "convert the model again". The 64-byte alignment of the header's end and of every blob is
  unchanged. e5-small: 127 294 800 bytes; bge-m3: 602 605 584 bytes (the longer preamble fell
  into the header's padding).
- Every int8 value the converter writes (linear weights, token table) is in [−127, 127]: the
  symmetric quantisation clamps there (`kernels::quantize`; tested on the converter's output).
  No kernel relies on it for the weights: the AVX2 kernel of section 5 is exact for any weight
  byte, −128 included, and the token table is not a matrix operand. A weight file from another
  writer that holds −128 is therefore memory-safe and gives the same numbers; nothing scans
  the mapped file at load (that would page in all of it).
- The converter is a subcommand of the helper (`ulei-garden-embed convert`). It reads the
  model's original `safetensors` checkpoint and quantises in Rust; no Python enters the
  repository's runtime or build. The output is deterministic, so its content digest is the model
  identity of ADR-0047 section 2 (from E6c; before, the SHA-256 of the whole file, hashed at
  every start). `ulei-garden-embed verify FILE` hashes the file again against the digest.

### 3. Activations

- Activations are quantised to int8 for each Linear layer with one scale per token row and per
  block of B input channels. The GEMM is integer inside a block (int32 accumulation); the
  block sums are scaled by their block's activation scale and combined in fp32, then scaled by
  the weight's output-channel scale. B = 32 bytes is one AVX2 register or two NEON registers
  (half an AVX-512 register; ggml's Q8_0 uses the same block), so the kernel loop of section 5
  works block by block. The cost is one fp32 multiply-add per row, block and output: K / 32 =
  12 per output (48 for FFN out) on e5-small, 32 (128) on bge-m3, instead of 1.
- **B = 32 for both models**, one kernel. B is a field of the weight file's header, written by
  the converter (default 32), not a compile-time constant. Simulated 2026-11-24 on the pilot
  host (addendum to the E3 simulation report), min pooled cosine against PyTorch fp32:

| Model, texts | B = 64 | B = 32 | B = 16 |
|---|---|---|---|
| e5-small, 664 texts up to 203 tokens | 0.99950 | 0.99960 | not run |
| e5-small, 144 texts of exactly 256 / 384 / 512 tokens | 0.99968 | 0.99973 | not run |
| bge-m3, 72 texts (60 up to 203 tokens, 12 of 512) | 0.99707 | 0.99799 | 0.99838 |

  B = 64 would do for e5-small; on bge-m3 B = 32 gains 0.0009 at the worst text, and B = 16
  only 0.0004 more. Long inputs are not the hard case for e5-small (mean pooling averages the
  error over the tokens); its worst texts are short queries.
- Why blocks. One scale per row, as first written here, does not reach the 0.999 bound of
  section 4. Simulated 2026-11-24 on the pilot host with exact integer arithmetic, e5-small, 664
  ru/en texts, pooled cosine against PyTorch fp32:

| Scheme | Min | Median | Texts below 0.999 |
|---|---|---|---|
| int8 weights only (per output channel) | 0.99978 | 0.99987 | 0 |
| int8 token table only (per row) | 0.99999 | 1.00000 | 0 |
| weights + table + activations, one scale per row | 0.99830 | 0.99904 | 301 of 664 |
| as above, scale per row and per 64-channel block | 0.99950 | 0.99970 | 0 |
| as above, scale per row and per 32-channel block | 0.99960 | 0.99978 | 0 |
| published ONNX int8 export on ONNX Runtime, for comparison | 0.99128 | 0.99600 | 664 of 664 |

  The error comes from activation quantisation. The Linear inputs have fixed outlier channels
  (the LayerNorm outputs: channel 146 in layers 1 to 4, channel 15 in layers 5 to 10, the row
  maximum in 20 to 89 % of rows; the GELU outputs feeding FFN out reach max/rms 11 to 17). A
  per-row scale spends its range on them; a block isolates them.
- Measured and rejected (same set, min pooled cosine): clipping activations at the 99.9th
  percentile 0.932 (the clipped channels carry the signal; never clip); one scale per weight
  matrix 0.979; one activation scale per sequence 0.972. No single layer needs fp32: keeping
  layer 0 or layer 11 in fp32 moves the min by at most 0.0003; the error accumulates over all
  layers.
- **bge-m3 (same addendum, 72 texts, CLS pooling).** The worst texts are the 512-token
  inputs: CLS pooling reads one token and does not average the error away.
  - The per-row activation scheme is unusable on bge-m3: min 0.976, no better than the
    published ONNX int8 export on ONNX Runtime (0.975). Block scales are mandatory.
  - With B = 32: min 0.99799, median 0.99872.
  - No tested int8 scheme reaches 0.999 on every text. On bge-m3, int8 weights alone (per
    output channel) already reach only min 0.99865.
  - The best tested scheme adds weight scales per output channel and per block of 32 input
    channels: min 0.99880, median 0.99933, with 11 of the 72 texts (9 of the 12 long ones)
    still below 0.999. It costs about 19 MB of scales as fp16 (38 MB as fp32).
  - The simulation's per-text values carry about ±3·10⁻⁴ of jitter from accumulation order
    alone, so a Rust kernel lands within that band, not on the simulated values.
  - The bge-m3 checkpoint is published as `pytorch_model.bin` only (no `model.safetensors`).
  - The acceptance bound for bge-m3 is open question 7 (resolved: min ≥ 0.997, median ≥ 0.998).
- Attention scores, softmax, LayerNorm and GELU run in fp32. They get SIMD only where the
  profile shows them, as in the reference (its profile: GEMM 87 %).
- **GELU of the int8 path** (from E5) is one fixed `f32` formula, `ops::gelu_f32`, in place of
  the exact `erf` in `f64` (41 % of the int8 forward pass at E5). With `z = x · (1/√2)` (the
  `f32` constant), `a = |z|`, every operation an `f32` multiply, add, divide or compare,
  rounded in the order written, no fused multiply-add and no library call:
  - `a < 2`: `(0.5 x) · (1 + z P₁(z²) / Q₁(z²))`, a rational approximation of `erf z`
    (P₁, Q₁ of degree 3 in `z²`);
  - `2 ≤ a < 4`: `c = P₂(a − 2) / Q₂(a − 2)` approximates `erfc a` (degree 4 each), `h =
    (0.5 x) · c`; the result is `x − h` for `x > 0`, `h` otherwise;
  - `a ≥ 4`: `x` for `x > 0`, `0 · x` otherwise.
  The coefficients are the `f32` constants in `ops` (fitted 2026-11-25 by a weighted Lawson
  iteration on the absolute GELU error). Largest absolute difference from the exact GELU over
  every finite `f32` input: 6.1·10⁻⁷ (at x = 2.77; an ignored test sweeps all of them).
  Because it is plain `f32` arithmetic, the portable and AVX2 builds give the same bits (fuzz
  test over every `f32` bit pattern); NEON compiles the same source. The fp32 reference path
  (E1) keeps the exact GELU: it is the checking tool. The Python simulation of section 3 still
  uses the exact GELU; the int8 engine now differs from it by this formula too.
- **Softmax of the int8 path** (from E5c) uses its own `exp`, `ops::exp_f32`, in place of the C
  library's `expf`, under the same rules as the GELU: `f32` multiply, add, compare and bit moves in
  the order written, no fused multiply-add, no library call. With `c = x` clamped to
  `[−87.5, 88.375]`:
  - `k` is the nearest integer to `c · log₂e` (adding and subtracting `1.5 · 2²³`);
  - `r = (c − k · ln2_hi) − k · ln2_lo`, `ln2_hi` with 15 significant bits;
  - `p = (r² · P(r) + r) + 1`, `P` of degree 5 (the Cephes `expf` coefficients rounded to `f32`);
  - the result is `p · 2^k`, `2^k` built from its exponent bits.
  Below −87.5 it gives 0, above 88.375 `+∞`, `NaN` stays `NaN`. Largest relative error over every
  `f32` in `[−87.33, 0]` (all softmax sees): 8.1·10⁻⁸ (an ignored test sweeps them). The softmax
  around it (`ops::softmax_f32`) takes the row maximum over eight running maxima and sums in the
  order of the dot product (eight running sums), so the AVX2 build of the same source gives the
  same bits (fuzz test over every `f32` bit pattern and random rows). The fp32 reference path keeps
  `expf`. Measured in section 5.3.
- Activation buffers come from a per-process pool reused across layers and batches, as the
  reference Demucs port does (gitlab.com/asvedr/gemucs, `internal/kernels/pool.go`). **Done at
  E6b** (section 4): `bert::Workspace` with the kernels' `kernels::Scratch`, kept by the caller;
  each buffer grows to the longest input and is never shrunk (`Workspace::release` frees it), so no
  layer allocates at steady state. The helper keeps one for its life and releases it after a call
  that left it above 16 MiB (the idle row of section 6). Since section 9 it keeps two, one per lane:
  the passages' up to 16 MiB, the queries' up to 2 MiB.

### 4. Milestones and acceptance, in order; none starts before the previous one is green

| Step | Content | Accepted when |
|---|---|---|
| E0 Reference | Golden dumps from the reference (PyTorch fp32 and ONNX Runtime int8) on a fixed ru/en text set: token ids, embedding output, every layer's output, pooled vector. Generated outside the repository (pasekahq/paseka-evals); the repository holds their SHA-256 and a skip when absent. PyTorch fp32 is the reference of every accuracy check; the ONNX Runtime run is only the baseline the engine must not be worse than | the dump script is reproducible; the SHA-256 of the dumps and of the checkpoint are recorded in the repository (still to do) |
| E1 Naive fp32 | Portable Rust forward pass, fp32 weights | every layer max abs diff ≤ 1e-4 against PyTorch fp32; pooled cosine ≥ 0.99999. Done for e5-small (below) |
| E2 Configs | e5 mean pooling and prefixes, bge CLS; tokenizer in the crate (module `text`, data in the weight file) | e5-small and bge-m3 both pass E1; token ids equal to the reference's on every text checked |
| E3 int8 | Format of section 2, activation quantisation of section 3 | e5-small: pooled cosine against PyTorch fp32 ≥ 0.999 on every text of the fixed set, including 512-token inputs (bge-m3 and other 24-layer models: min ≥ 0.997 and median ≥ 0.998, open question 7); on the ADR-0091 section 9.2 sets, the paired-bootstrap 95 % interval of the recall@3 difference against fp32 lies within ±2 points, and the engine is not below the ONNX Runtime int8 run by more than that interval |
| E4 Memory and start | mmap, buffer pool | dirty RSS and clean RSS measured per model (targets in section 6); ready within 100 ms of start with a warm page cache. "Ready" means the model is bound and able to take input; the time to the first vector is recorded beside it, set by the kernels (E5) and the input length |
| E5 Kernels | Section 5 | each kernel passes the bit-equality fuzz test on real hardware with its flag; speed recorded per host class |
| E6 Helper swap | `ulei-garden-embed` built on the encoder as a static musl binary; same pipe protocol and model identity | the helper's budget row (section 6) holds in CI; `garden-onnx` replaced by an encoder job |
| E7 Removal | `ort` and `spm_precompiled` dropped | its own ADR, after E6 has run on the reference hosts of ADR-0091 section 5 |

e5-small goes through E0 to E6 first, being the smallest and quickest to verify. bge-m3 then
repeats E0 to E4 on the same code.

The dated result of each milestone, with sections 4.1 (bge-m3 through E1 to E4) and 4.2
(bge-m3 against e5-small on the garden), is in [the milestone log](../encoder/milestones.md).

- **Why PyTorch fp32, not ONNX Runtime, is the reference.** The published int8 export on ONNX
  Runtime 1.32.0 gives pooled cosine against fp32 of min 0.9913 / median 0.9960 on 664 texts,
  and the same range up to 512 tokens (min 0.9927). Two ONNX Runtime versions (1.28.0 and
  1.32.0, pip wheels) disagree with each other down to cosine 0.9967 on the same model and token
  ids. An ONNX Runtime vector is neither exact nor reproducible across versions, so no criterion
  is stated against it.
- **Why not ±0.5 points of recall.** On the 170-question synthetic set one independent
  question is 0.59 points, and the paired 95 % intervals are 1 to 6 points wide (1 to 3 for the
  simulated int8 schemes, about 6 for ONNX Runtime int8). A ±0.5 claim needs about 10× the
  questions (open question 6).

### 5. Kernels per instruction set

The int8 GEMM (activations int8 × weights int8 → int32) is the hot spot. One portable
implementation and one kernel per instruction set. The best available kernel is picked once at
start by run-time feature detection. The binaries keep the baseline ISA (ADR-0091 section 2).

| Kernel | Instruction | CPUs | Status | Order |
|---|---|---|---|---|
| portable | plain Rust | all | E1 | reference for every fuzz test |
| AVX2 | `VPABSB` + `VPSIGNB` + `VPMADDUBSW`, then `VPMADDWD` by ones (from the E5 follow-up; `VPMOVSXBW` + `VPMADDWD` before) | x86_64 of the last decade, the x86 baseline | E5: enabled; fuzz-tested and measured on the pilot host (section 4) | 1: done |
| NEON SDOT | `SDOT` | Apple M1+, Neoverse N1 (Ampere), Graviton 2+ | E5: written (`SDOT`, and an exact widening path without `dotprod`), compiled for aarch64; E11m: run on the owner's Apple M3 Pro, bit-identical (section 4); **the default on `aarch64`** by the owner's decision of 2026-11-26 (open question 17), from the commit that follows this record | 1: done on the M3 Pro; Linux `aarch64` and a CPU without `dotprod` not run natively |
| AVX-512 VNNI / AVX-VNNI | `VPDPBUSD` (512 or 256 bit) | Cascade Lake, Ice Lake and later Xeons; AMD Zen 4+; Intel Alder Lake+ (AVX-VNNI) | new | 3: the largest gain over AVX2 on a large share of VPS hosts, built once a host we can rent by the hour shows the flag (card 7; E10r: none of the four rented machines nor the pilot host has it) |
| AVX-512BW without VNNI | `VPMADDWD` on 512-bit registers | Skylake-SP (the pilot host's class) | not built at E5: a 512-bit variant of a first AVX2 draft ran slower than that draft on the pilot host; the current design not yet ported | 2: testable on the pilot host; measure before enabling |
| arm64 i8mm | `SMMLA` | Graviton 3+, Neoverse V1/N2; Apple per generation, to verify | new | 4, or 2 if the owner's M3 Pro reports `hw.optional.arm.FEAT_I8MM = 1` (it does, E11m; work deferred, section 5.4) |

Rules:
- **Bit-equal.** Every kernel computes the same int32 sums as the portable one. A fuzz test over
  random shapes, including tails (k not a multiple of the vector width) and extreme values,
  proves it. The reference ran 7.4 million cases. The test runs in CI under emulation where
  possible, and on real hardware with the flag before the kernel is enabled.
- **`VPMADDUBSW`'s operand signedness (AVX2).** It multiplies unsigned by signed bytes and
  adds neighbouring pairs into `i16` with saturation. The weights' magnitudes (`VPABSB`, so
  −128 becomes an exact unsigned 128) are the unsigned operand; the activations, given the
  weights' signs (`VPSIGNB`), the signed one. That is exact when the activations are in
  [−127, 127] (their negation cannot wrap), which run-time quantisation guarantees; each
  product is then at most 128 · 127 = 16 256, a pair sum at most 32 512 < 32 767, so nothing
  saturates. Each `i16` result goes straight to `i32` (`VPMADDWD` by ones); no two are added
  in `i16`. The kernel checks per call that no activation is −128 (one pass over the
  activation bytes) and that the block size is a multiple of 4; anything else runs the
  portable kernel. The fuzz tests put every pair of extremes (±127, −128, 0) in every byte
  position of every lane.
- **VNNI's operand signedness.** `VPDPBUSD` multiplies unsigned by signed bytes; both operands
  here are signed. The kernel adds 128 to the activations (making them unsigned) and subtracts
  128 × (column sum of the weights), precomputed per output channel at load. The fuzz test
  covers the −128 edge.
- **Testable first.** Kernels are built in the order the hardware at hand can verify them: the
  pilot host (Intel Skylake: AVX2, AVX-512F/BW, no VNNI), the owner's Apple M3 Pro, then hosts
  rented by the hour (the BitLaunch account already used for the codegen stand: its hosts' CPU
  models are recorded first, card 7). A kernel whose flag no reachable host has waits.
- **No hardware, no kernel.** A kernel is enabled only after a run on a host with its flag:
  VNNI cannot be checked on the pilot host. Such runs are on rented hosts and the owner's (paid,
  ADR-0091 section 5).
- **Threads.** A query runs on one thread. Batch indexing splits GEMM rows across the threads
  the profile grants.
- **Shared with speech.** The kernels are not encoder-specific. A Rust port of the speech engine
  (ADR-0091 open question 3) reuses them: they live in `crates/infer`, module `kernels`, and the
  speech model is a second model module of the same crate (open question 1, resolved).

`unsafe` is denied workspace-wide (AGENTS.md). Kernels need intrinsics or inline assembly, and
the read-only `mmap` of the weight file (section 2) needs `unsafe`; without it the
weights would be heap copies and the memory win of section 6 is lost. So the crate lifts the
denial for two modules only: `kernels`, under the fuzz rule above, and the private module
`weights::map`. That module holds the `mmap` and `munmap` of the weight file, an anonymous
read-only mapping for files that are not on disk, the in-place view of the mapped bytes as
`f32`, `u32` and `i8`, and the `Send` / `Sync` of the mapping; it exposes only safe functions.
Each module lifts the denial by one `#[allow(unsafe_code)]` on its `mod` line, and every
`unsafe` block carries a `// SAFETY:` comment. Nothing else. This lifting is part of this
decision.

### 5.1 Fused attention, later

Attention scores (Q·Kᵀ, fp32) are the second hot spot once GEMM is fast; in the reference they
were 5 % of the profile. They get an int8 or fp32 SIMD kernel only if E5's profile shows them
above 15 %.

Done in the E5 follow-up, once the `f32` GELU had made attention 26 % of the time (52 % at
512 tokens): `kernels::attention` takes the whole multi-head attention of a sequence. The
portable version is the per-query loop (scores, softmax, weighted sum) and the reference. The
AVX2 version transposes each head's keys once, so one register holds one channel of eight
keys and one pass gives eight scores, each with the eight running sums and final sum of the
portable dot product in the same order; the weighted sums of two queries (head width 32) or
one (width 64) stay in registers over all values. Same operations in the same order, so
bit-identical (fuzz test, and the 116 probe vectors byte for byte). Measured: −6 % in total,
−14 % at 512 tokens; the weighted sum got 45 % faster, the scores 8 %, softmax not at all (a
`libm` `expf` per score). Faster scores or softmax need a different order of operations or an
own `exp`, so they change outputs. The own `exp` was done at E5c (section 3; measured in
section 5.3); the scores are not.

### 5.2 Build profile of `ulei-infer`: opt-level 3

The workspace's release profile is size-first (`opt-level = "s"`, ADR-0001 section 8). The
crate `ulei-infer` is built at opt-level 3 instead (`[profile.release.package.ulei-infer]` in
the workspace `Cargo.toml`, repeating `strip = true` as the `ulei-engine` override does). Only
this library's code is affected; the binaries that link it keep `"s"` for their own code.

Measured 2026-11-25 on the pilot host (kernel 6.8.0-149, rustc 1.100.0, target
`x86_64-unknown-linux-gnu`, fat LTO, one codegen unit, AVX2 kernel, one thread), the 16
golden inputs, median of 3 rounds after a warm-up round, total per round:

| Binary that runs the forward pass | `"s"` everywhere | `ulei-infer` at 3 | whole package at 3 |
|---|---|---|---|
| a `ulei-garden` example (the helper's situation under fat LTO) | 15.07 s | 9.92 s (1.52× faster) | 9.37 s (`ulei-garden` at 3) |
| a `ulei-infer` example (the probe) | 15.09 s | 6.27 s (2.41× faster) | same |

- Under fat LTO the linking package's opt-level still governs the final optimisation, so the
  gain in a garden binary (1.5×) is below the gain in the library's own example (2.4×).
  Setting all of `ulei-garden` to 3 gains only 6 % more and would also grow the daemon.
- Size, release gnu build with `--features onnx`: `ulei-garden-embed` 620 200 → 658 400 B
  (+38 200 B, budget 2 MiB); the daemon `ulei-garden` 2 023 096 B, unchanged. The helper
  holds only the converter of this crate today; the forward-pass binary above grows by
  37 440 B (417 928 → 455 368 B), the expected order of the E6 helper's growth.
- Outputs are bit-identical under both profiles (same 116 pooled vectors as E4).
- The rest of the speed is not the profile: E5 in section 4.
- **E6b: why the garden binary gains less [inferred, measured around it].** Under fat LTO the
  vectorisers run only at link time, at the opt-level of the binary's package (above); a binary of
  `ulei-garden` at `"s"` runs the engine's auto-vectorised loops as scalar code. The helper is 1.6×
  the probe on the same engine; without fat LTO, or with `ulei-garden` at 3, it equals the probe.
  The per-package exception is open question 14 (owner's decision, 2026-11-25), applied to the
  helper's own package `ulei-garden-embed` (ADR-0104): the helper equals the probe.

### 5.3 Where the remaining speed is

In [the performance notes](../encoder/perf.md).

### 5.4 Apple Silicon, after the release

Owner's statement of 2026-11-26 (section 1, "Target platforms"): macOS on Apple Silicon is a
target as a small always-on server box, not first priority; the work below is **deferred until
after the release** and is a backlog, not a plan. Known for each item from E11m (section 4):

- **NEON as the default kernel is not in this backlog: it is decided and done before the
  release** (open question 17): `Kernel::best()` selects it on `aarch64` when available, from the
  commit that follows this record. What stays here is its untested hardware: Linux `aarch64`
  (Graviton, Ampere) and an `aarch64` CPU without `dotprod` running natively (only the forced
  widening path ran on the M3 Pro); both would be run with `kernels::fuzz`, `fuzz_long` and the
  golden test.
- **A NEON attention** under the "same operations in the same order" rule of section 5.1.
  Attention is portable on `aarch64` and is 46 % of a NEON layer at 512 tokens (17 % at 128), so
  it would help long inputs most; the NEON gain over portable falls from 3.2× to 2.2× with length.
- **Higher NEON linear throughput.** About 34·10⁹ multiply-adds per second, flat over length,
  roughly 13 % of a P-core's `SDOT` peak [inferred]. Ways: more token rows per weight load, as
  in E7k on AVX2; `i8mm` (`SMMLA`, the M3 Pro reports `FEAT_I8MM` 1). Bit-equality is safe
  because the block sums are exact integers.
- **Against Accelerate / AMX-backed fp32, and whether the engine should use Accelerate on
  macOS.** Single-thread PyTorch fp32 is 2 to 12× faster than the int8 NEON engine on the M3 Pro
  (cause [inferred]: Accelerate, AMX). The comparison that matters for a target is int8 NEON
  against a CPU runtime without AMX, or against the engine calling Accelerate; the engine's
  bit-equality rule would not hold across such a path.
- **ONNX Runtime on the Mac** was not timed; the ratio of section 6 has no Apple value.
- **Building the workspace on macOS.** Only `ulei-infer`, `ulei-contracts`, `ulei-hive`,
  `ulei-glue` and `ulei-connector-mcp-example` build. The rest fails on Linux-only APIs:
  `SO_PEERCRED` (`socket_peercred`), `landlock`, socket flags (section 4, E11m).
  `ulei-garden --features native` fails only on `socket_peercred`.
- **Idle and energy behaviour on macOS** is not measured (E11m ran on a busy work laptop).

### 6. Budgets (targets; replaced by E4 to E6 measurements before acceptance)

| Model | Weight file | Dirty RSS while embedding | Clean RSS while embedding | RSS idle after 10 min (no pressure) | Ready after start | Passage embed time vs ONNX Runtime on the same host |
|---|---|---|---|---|---|---|
| e5-small | ≤ 130 MB (owner's decision, open question 9; E6c: 127.29·10⁶ bytes with the tokenizer section) | ≤ 60 MB (E6: 3.3 MiB; E6b: 10.4 MiB, the buffers kept; E7k: 10.5 MiB; section 9, a 512-token passage and a 512-token query at once: 18.9 MiB) | ≤ 100 MB (E6: 53.0 MiB) | clean pages may stay; dirty ≤ 20 MB (E6: 3.3 MiB, 0 wake-ups in 600 s; E6b: 9.8 MiB; section 9, both lanes' buffers at their most kept: 11.6 MiB, 0 wake-ups in 600 s) | ≤ 100 ms (E6: bound in about 10 ms, ready line after 0.78 s, the identity hash; E6c: ready line 3.3 ms warm, 11 to 12 ms cold, section 4) | ≤ 1.5× (provisional, owner's decision; measured 2.84× after the E5 follow-up, section 4; 2.41× after E5c in a later session, section 5.3; 3.52× in the helper at E6, under load; E6b, quiet host: 2.31× the engine alone, 3.60× the static musl helper, section 4; `ulei-garden` at opt-level 3, open question 14: helper 2.22× glibc, 2.38× static musl; E7k, one session: engine 1.99× glibc, 1.79× static musl, helper 2.04× / 1.94×) |
| bge-m3 | ≤ 580 MB | ≤ 150 MB (E6b: 26.6 MiB; E7k: 26.7 MiB; section 9, two 512-token inputs at once: 49.6 MiB) | ≤ 350 MB | as above (E6b: the 24.4 MiB of buffers released after a long input; section 9, both lanes' buffers at their most kept: 18.3 MiB = 19.2 MB) | ≤ 100 ms (before E6c: 3.5 to 4.6 s, the identity hash; E6c: 3.5 to 4.4 ms warm, 10 to 12 ms cold) | ≤ 1.5× (E6b: 2.5 to 2.8×, engine alone; E7k: 2.31× glibc, 2.19× static musl) |

The speed row bounds the regression: the engine is not chosen for speed (ADR-0091 section 9.4),
but indexing time is a profile cost.

- "Ready after start" is the time from process start until the model is bound and able to take
  input, with a warm page cache. The time to the first vector is recorded beside it (E4: 2.3 to
  3.9 ms ready, about 250 ms to the first vector of an 8-token query before E5).
- The clean-RSS targets assume the frequency-ordered token table of section 2. Resident table
  pages are larger than the rows read by the kernel's 64 KiB fault-around (section 2); the
  clean figure is measured, not derived from the rows.
- "RSS idle after 10 min" is measured on the E6 helper, not at E4.
- Every speed figure names its build: profile, opt-level, target and any `-C` flags.
- The weight file column is in 10⁶ bytes. e5-small's row is ≤ 130 MB with the tokenizer
  section in the file (owner's decision, open question 9; the format-4 file is 127 294 800
  bytes = 127.3 MB). bge-m3's row is unchanged and its unit and size are still open (open
  question 9).
- The "≤ 1.5× ONNX Runtime" speed column is provisional: the reference Go engine ran 2.5×
  slower on this host's AVX2 path (RTF 0.86) than on the Apple SDOT path (RTF 0.34). E5
  measured e5-small at 5.1× ONNX Runtime on the pilot host, the E5 follow-up 2.84× (section
  4). Owner's decision (2026-11-25): the column stays "≤ 1.5×" for now and is revisited after
  the multi-row linear kernel (section 5.3 (b)) and a further speed iteration, when it may be
  replaced by a constant; the number is not changed.
  Owner's decision (2026-11-26): work towards the line is parked after E7k; the number stays
  unchanged and the line is revisited later, possibly replaced by a constant. The ideas for
  further speed are the backlog at the end of section 5.3. E10r adds that the ratio itself
  depends on the hardware (1.4 to 2.4× over five CPUs, end of section 5.3), an argument for an
  absolute budget when the line is revisited.

### 6.1 The daemon's static size limit

The static musl `ulei-garden` daemon is held to its row in `ci/budgets.sh`
(`ULEI_GARDEN_MAX_BINARY_BYTES`): ADR-0001's 2,621,440 B until ADR-0178 raised it to 2,883,584 B.
The helper builds at opt-level 3 in its own package `ulei-garden-embed` (open question 19,
ADR-0104), so the package `ulei-garden` and its daemon build at the release profile's `"s"`; the 3
MiB exception the daemon had while it shared the helper's package at opt-level 3 is withdrawn.

### 7. Not decided here

- Removing ONNX Runtime from the build (E7, its own ADR).
- The speech-to-text port (ADR-0091 open question 3).
- Rerankers on the same engine.
- Inputs longer than 512 tokens.

### 8. The garden and a corrupted weight file (open question 15; amends ADR-0047 section 2, C9 0.11.0)

Since E6c the helper's start reads only the preamble, the length and the header of the weight
file, so a changed blob byte is seen only by hashing the whole file (`ulei-garden-embed verify`).

- **Who hashes: the helper, as a child of the daemon.** With the `native` backend (the model
  directory holds `model.ulei-infer`) the daemon's worker runs `<garden.embedder.helper> verify
  <model_dir>/model.ulei-infer` (`embed::check`), with a deadline of 300 s after which the child
  is killed. The daemon links no weight-format code and adds no buffer of its own: its dirty
  memory and binary size do not depend on the file (measured below). The child reads with
  `pread` into a small buffer, so the file enters the page cache as clean, evictable pages and
  not the daemon's or the child's dirty memory. The ONNX backend has no check (its start hashes
  its files).
- **How "corrupted" is told apart: exit codes and a refusal class, never message text.** `verify`
  exits 0 with `OK FILE: content sha256 <hex>, ...`, 3 for a corrupted file (digest or length
  mismatch, malformed preamble, header or tensor table, never sealed), 1 for an older format
  ("convert the model again") or an unreadable file, 2 for bad usage. A helper that refuses its
  start on a corrupted file writes `{"error": <reason>, "class": "corrupted"}` and exits 3; the
  daemon reads it as `StartError::Corrupt`.
- **When.** At the worker's first tick after the start (after the ready line and the bind, so
  start-up is unchanged), then every `garden.schedule.verify_interval` seconds (C9 0.11.0,
  default 86 400), and at once when a restart of the helper is refused as corrupted. After a
  check that does not pass (corrupted, unusable, or no result) the next one comes 1 minute later,
  doubling up to 1 hour, never past the interval (review E13r, finding 3). The check is
  one more deadline of the worker's sleep (ADR-0047 section 6): no timer, no polling, no wake-up
  beyond its own run. It runs on the worker thread, so no passage is in flight while a verdict is
  applied; queries keep using the helper meanwhile.
- **Schema (ADR-0044, migration 16).** `fact_vectors.computed_at` (INTEGER NOT NULL DEFAULT 0;
  the vectors stored before the migration are 0, "before any check", trusted; a copy of a
  version keeps its vector's time) and the one-row table `model_checks` (start and digest of the
  last passed check; start and reason of a failed one since).
- **States** (in the supervisor, `embed::supervisor`; the last verdict persisted in
  `model_checks`):

| State | Entered by | Helper | `health` | `search`, `pointers` | Background embedding |
|---|---|---|---|---|---|
| ok | a passed check (the store records its start and digest) | ready, restarted after a fall with the backoff of ADR-0047 | `dense: ready` | hybrid | runs |
| corrupted | a corrupted verdict; a restart refused as corrupted (then checked at once); at start, a refusal as corrupted or a failed check on record | stopped, never restarted (`Due::Off`) | `dense: down`, `dense_error` "model file corrupted: FILE: ..." | lexical, `lexical_only: true` | paused |
| recovering | a passed check while corrupted | restarted at once, first pause again | `down` until the ready line, then `ready` | lexical, then hybrid | the facts whose vectors were dropped |

  On the corrupted verdict the store records the failure and deletes the vectors computed at or
  after the start of the last passed check (all models; every vector with a time when no check
  ever passed) in one unit of work; their facts are without a vector again. The rest of the index
  stays. Two stderr lines: `garden: embedder: down: <reason>` and the count dropped.
- **Decisions made from the dropped vectors (review E13r, finding 2).** Replaced by ADR-0096
  section 6: the facts whose dense hints were computed since the last passed check go back to
  `waiting`, and judged facts stay judged, because the judge read texts. The rule it replaced: the
  same unit of work
  undoes the reconciliation of new facts (`Edge::reconcile_similar`) those vectors fed, so the
  owner keeps no item the broken model made and a contradiction it missed is weighed again:
  - an open `contradiction` item that reconciliation wrote (it names the reconciled fact in
    `edge_proposal.fact_id`; a contradiction the edge finds when it decides a candidate does
    not) at or after the start of the last passed check, whose fact or rival loses its vector, is
    withdrawn: status `withdrawn`, out of the digest, and `resolve` answers it `not_open`. An item
    the owner already settled stays settled; one from before that start stays open;
  - the facts of the withdrawn items, and every current fact that loses its vector and that the
    edge queued for reconciliation when it accepted it (an `accepted` proposal row without a
    reason, no attribute, not secret), wait in `reconcile_queue` again. A withdrawn item's fact
    keeps the item's candidate; any other gets a candidate made from the fact (its text, entity
    id, source, times, lifetime type, confidence, domain, privacy), because the queue drops a
    candidate once its fact is reconciled. After recovery the worker re-embeds them and then
    reconciles them as new facts.
  - Not covered without a schema change: a fact reconciled in the window from its own, kept
    vector against a rival whose vector is dropped, when that weighing wrote no item (a missed
    contradiction) and the rival is not itself a queued fact. The store does not record when a
    fact was reconciled, so such a fact cannot be told from one reconciled before the window.
    Covering it needs the time of each reconciliation, for example a column
    `reconcile_queue.done_at` with the row kept instead of deleted (the queue then reads only
    rows without it), so that a failed check re-queues every fact with `done_at` at or after the
    start of the last passed check. Conversely, a fact reconciled under an earlier model whose
    vector of the current model was computed in the window is reconciled once more, which can
    repeat an item still open from that earlier reconciliation.
- **Recovery and the identity path.** A passed check while corrupted ends the hold. Same digest:
  the same model id, the kept vectors stay and only the dropped facts are embedded again. Another
  digest (the operator put another model there): the restarted helper names another model id
  and the existing path of ADR-0047 section 6 (`drop_other_vectors`) re-embeds every fact. A
  passed check whose digest differs from the ready helper's identity (a file renamed over the one
  the helper maps) restarts the helper on the new file, so the same path applies at once instead
  of at the next fall or start.
- **Start (amends ADR-0047 section 2 and the C9 description of `garden.embedder.enabled`).**
  With the `native` backend the daemon starts lexical-only, `dense: down` with the reason and one
  stderr line `garden: embedder: starting lexical-only, dense down until the model file verifies
  again: <reason>`, when the helper refuses with the class `corrupted`, or when `model_checks`
  records a failure and no passed check since (the helper that started is stopped before the
  bind). The worker's check at its first tick then looks for recovery. Every other refusal stops
  the start as before: a missing weight file, an older format, a bad config, any ONNX backend
  failure, and a `corrupted` refusal without the engine's file in the model directory (no check
  could end it).
- **Residual window: at most one period.** Facts embedded between a corruption on disk and the
  check that finds it get vectors from the broken model (up to `verify_interval`, 24 h by
  default); that check drops them and they are embedded again after recovery. Vectors stored
  before the migration count as checked, and a vector computed in the same second as a passed
  check's start is dropped with the later ones (conservative). A daemon restart runs the check
  again at once, so a restart does not extend the window. A check without a result is retried
  within minutes (finding 3), so it does not double the window either.
- **Measured** (pilot host, kernel 6.8.0-149, 3 vCPU Skylake, 7.9 GiB; release gnu builds at
  `opt-level` 3; another agent's embedding job used about one vCPU throughout, load average 2.0
  to 3.3, steal 0 to 1 %; the weight files' page-cache state was not controlled):

| | e5-small (127.3 MB) | bge-m3 (602.6 MB) |
|---|---|---|
| ready line after start | 19 ms | 19 ms |
| check wall time (child spawn to exit, sampled every 5 ms) | 0.90 s | 4.08 s (one run) |
| daemon dirty memory before → during the check | 828 → 912 KiB | 764 → 912 KiB |
| `verify` child: dirty peak / RSS | 1.5 MiB / 4.1 MiB | 1.8 MiB / 4.3 MiB |
| idle after the check, 300 s: context switches of the daemon / the helper | 0 / 0 | not run |

  Daemon binary (gnu, same target directory, before c57435b → after): 2 325 304 → 2 275 640 B
  (−49 664 B, text −49.7 KB; the shrink was not analysed, likely LTO inlining); helper 735 360 →
  735 728 B. The static musl daemon does not link on the pilot host; CI's budgets job measures it.

### 9. A query lane in the helper (open question 16; amends ADR-0047 section 2)

**Before (facts, garden at section 8).**

- The daemon serves C7 connections one at a time on its main thread (`serve::Server::run`); the
  worker is the one other thread (ADR-0047 section 6). Both use one `embed::pipe::Helper`
  through the supervisor, whose slot lock is held only to hand out the helper's `Arc`.
- `search` and `pointers` embed one query each (`embed_query`, one text). The worker sends one
  passage per tick, one text per call, and none within `worker::QUIET` (2 s) of the last `search`
  or `pointers`, so a burst of queries does not alternate with passages.
- `Helper` held one pipe: a `Mutex` around the channel pair to one thread that owned the
  helper's stdin and stdout. A call took that pair out of the mutex for its whole exchange (the
  lock itself is not held while the call waits); a query counted itself as waiting, and a
  passage did not take the pipe while any query waited (a condition variable). The helper read
  one line, embedded it on its one thread and answered: strict request and reply.
- So a query waited for at most one passage in flight (the remainder of it, up to the whole
  passage) and then for its own forward pass, never for a second passage; a second query could
  not be waiting at the same time, since the request path is one thread. The 5 s deadline
  (`pipe::CALL_DEADLINE`) counted from the send of each call, not from the wait for the pipe.
- Measured below: a 16-token e5-small query waited 409 ms (median) behind a stream of 512-token
  passages, against 16 to 18 ms alone; ADR-0047 section 3b gives `pointers` 150 ms.

**Design (approved by the owner; details here).** Two threads in the one helper process over
the one mapped `Encoder` (`Sync`; the engine's API is unchanged): a query lane and an indexing
lane, each with its own `bert::Workspace`. The engine stays single-threaded per forward pass.
The operating system does the preemption: the indexing thread runs at a lower priority, so on a
single core (or with the other cores busy) a query gets nearly the whole CPU and the passage
resumes afterwards.

- **Protocol: lanes on the existing pipe, chosen over a second channel.** A second pipe needs a
  third inherited descriptor, which `std::process::Command` cannot pass without `pre_exec`
  (`unsafe`) or clearing `FD_CLOEXEC` on a descriptor that every concurrently spawned child (the
  `verify` check of section 8) would then inherit too. On the one pipe:
  - The ready line gains `"lanes": 2` (`pipe::LANES`). Old daemons ignore the key.
  - With lanes, the daemon puts `"id": <u64>` into every request; `"kind": "query"` runs on the
    query lane (the helper's main thread, which also reads stdin), `"kind": "passage"` on the
    indexing lane (a thread of its own, `garden-embed-index`). Every answer header repeats its
    request's `id`; each lane answers its requests in order, the two lanes' answers interleave,
    each written whole under one lock.
  - A request without an `id` is answered in place as before, so a lanes helper still serves an
    old daemon (the pipe test of the native backend sends exactly that).
  - The daemon uses lanes only with a helper that announces them, and then sends at most one
    request per lane at a time; a writer thread owns the helper's stdin and a reader thread its
    stdout and hands each answer to the call whose `id` it carries. With any other helper (the
    ONNX backend, which keeps `pipe::serve` unchanged, or an older helper binary) the daemon keeps
    the single exchange above.
  - `native` and `fake` announce lanes; `onnx` does not (its embedder is not shared across
    threads and was not restructured).
- **Faults.** An answer for no call in flight, an answer of another shape than its call, a closed
  or failed pipe, or a missed deadline ends the pipe: the call that met it kills and reaps the
  helper, every call in flight on either lane fails (`EmbedError::Run`), and every later call
  fails as down; the supervisor's restart, backoff, `health` and the corrupted-file states of
  section 8 are unchanged (they act on the `Helper` as a whole). A refusal (`{"id", "error"}`)
  fails only its own call and the pipe stays in step.
- **Deadlines.** The query lane keeps `pipe::CALL_DEADLINE` (5 s). The indexing lane gets
  `pipe::PASSAGE_DEADLINE` (300 s, as the check of section 8): at its lower priority a passage
  may wait for the CPU while other work runs, and a hung helper is still found within 5 s by the
  next query. Without lanes every call keeps 5 s.
- **Priority: the indexing thread raises its own nice value by 10** (`pipe::INDEX_NICE`, at most
  to 19), with `rustix::process::getpriority_process` / `setpriority_process(None, ...)`: safe
  API of a dependency the crate already has (feature `process`), no privilege (raising one's own
  nice value is always allowed), no `unsafe`, the `linux_raw` backend in the static musl build
  too. On Linux the nice value of `PRIO_PROCESS` with pid 0 is the calling thread's own, so the
  query lane keeps the helper's (a test reads both threads' values from `/proc`). Elsewhere it
  would be the whole process's, so nothing is done there. `SCHED_IDLE` and `SCHED_BATCH` have no
  safe call in `rustix` 1.1 (no `sched_setscheduler`); they were measured by setting them from
  outside with `chrt` on the thread. Why 10 and not 19 (measured below): on one core a query
  gets 18.4 ms at 19 and 20.2 ms at 10 (35 ms at equal priority), but next to one busy process at
  nice 0 on the same core a 512-token e5-small passage takes about 60 s at 19 (0.017 passages/s)
  against 8.5 s at 10 (0.117/s) and 1.5 s at 0: at 19 a 512-token bge-m3 passage (7.5 s alone)
  would take about 7.5 min and miss `PASSAGE_DEADLINE`, be counted as failed and after three
  falls skipped. `SCHED_IDLE` starves the same way; `SCHED_BATCH` buys nothing for queries.
- **Memory (section 6).** Two workspaces over the one mapping: the indexing lane keeps its
  buffers up to `native::KEEP_BYTES` (16 MiB) as before; the query lane releases its buffers
  after a call that left them above `native::QUERY_KEEP_BYTES` (2 MiB). The buffers grow
  linearly, 18.9 KB per token for e5-small and 50.2 KB for bge-m3 (a fresh workspace after one
  input: 0.32 MB / 0.84 MB at 16 tokens, 1.22 / 3.25 MB at 64, 9.69 / 25.7 MB at 512), so every
  query up to about 110 tokens (e5-small) or 41 tokens (bge-m3) keeps them and a longer one
  allocates them again and gives them back; 16 MiB + 2 MiB plus the helper's own memory stays
  under the 20 MB idle row in the worst kept state, measured below.
- **Idle.** Two threads blocked in `read` and `recv` (the helper), a writer and a reader thread
  blocked in `recv` and `read` (the daemon): no timer, no polling.
- **Outputs.** The engine and its arithmetic are unchanged; the vectors are the bytes of the
  single-lane helper (below).

**Measured** (2026-11-26, pilot host: KVM, 3 vCPU Intel Xeon Skylake (IBRS), AVX2 and AVX-512
without VNNI, 7.8 GiB, kernel 6.8.0-149-generic). Helper builds: release as committed (fat LTO,
`ulei-garden` and `ulei-infer` at opt-level 3, no `-C` flags), static musl (the shipped build)
and gnu as control; "before" is the branch of section 8 rebased on E7k (the same engine), "after"
this section. Driver: an uncommitted example linking the daemon's own `pipe::Helper` (so the old
helper gets the daemon's single exchange with a waiting query first, the new one its lanes),
pinned to the third vCPU when the helper is pinned to one or two; the helper pinned with
`taskset`. A continuous stream of 512-token synthetic passages runs on the indexing side; a query
goes out 100 to 500 ms after the previous answer ("uniform phase": 100 to 900 ms for e5-small,
100 to 7 700 ms for bge-m3, longer than a passage). The driver does not pause passages after a
query as the worker does (`worker::QUIET`): in the daemon a query within 2 s of the previous one
meets no passage at all, so the rows are the wait of the first query of a burst. Quiet host
before every run (other load 0.12 to 0.43 vCPU over 10 s); during a run 1.1 to 1.3 busy vCPU
(our process and the rest), up to 1.6 when the two lanes compute at once, steal ≤ 0.75 %. The
"nice +19", "equal", `SCHED_IDLE` and `SCHED_BATCH` rows are an experiment build of the same code
whose increment came from the environment, `SCHED_*` set with `chrt` on the thread.

e5-small, 16-token query (`query: ` and specials included), 200 queries per row, ms:

| Helper cores | before: median / p95 / max | after (nice +10): median / p95 / max | nice +19 | equal priority |
|---|---|---|---|---|
| 1 | 409 / 620 / 753 | 21.3 / 33.2 / 37.8 | 18.4 / 30.0 / 111 | 35.1 / 51.2 / 62.3 |
| 1, uniform phase | 411 / 721 / 832 | 20.5 / 30.7 / 123 | | |
| 2 | 422 / 684 / 816 | 23.2 / 43.6 / 80.3 | 19.7 / 35.4 / 78.9 | 20.8 / 33.3 / 43.3 |
| 3 | 428 / 648 / 769 | 20.0 / 31.3 / 48.2 | 19.4 / 30.1 / 75.2 | 20.0 / 32.1 / 46.8 |
| 1, gnu | 454 / 688 / 813 | 21.4 / 32.4 / 35.1 | 20.4 / 31.1 / 35.6 | |

- One core, other priorities (16-token query, experiment build): nice +5 23.5 / 35.6 / 42.6;
  `SCHED_IDLE` 18.4 / 28.6 / 35.2; `SCHED_BATCH` 34.9 / 55.6 / 61.9 (no better than equal).
- A query alone takes 16 to 18 ms (E7k): with lanes a query on one core costs about 3 ms more
  than alone, at equal priority twice as much.

e5-small, 512-token query (200 queries per row; 100 for the priority variants), ms:

| Helper cores | before | after (nice +10) | nice +19 | equal priority |
|---|---|---|---|---|
| 1 | 1 183 / 1 441 / 2 125 | 811 / 984 / 1 369 | 734 / 838 / 1 255 | 1 152 / 1 470 / 1 754 |
| 2 | 1 105 / 1 351 / 1 690 | | 730 / 877 / 1 128 | 733 / 892 / 1 317 |
| 3 | 1 124 / 1 478 / 1 909 | | 800 / 1 003 / 1 219 | 745 / 900 / 1 196 |
| 1, gnu | 1 165 / 1 496 / 1 944 | | 789 / 908 / 1 039 | |

- One core, `SCHED_IDLE`: 724 / 836 / 1 019. With two or three cores the two forward passes run
  side by side and slow each other (a passage 1.06 to 1.13 s instead of 0.73 s, shared caches
  and memory bandwidth [inferred]); the priority then changes nothing.

bge-m3 (one core unless named; 16-token query = 13 tokens, bge-m3 has no prefix), ms:

| Row | before | after (nice +10) | nice +19 | equal priority |
|---|---|---|---|---|
| 13-token query, 60 queries | 7 429 / 8 688 / 8 870 | 192 / 289 / 344 | 189 / 227 / 294 | 381 / 471 / 530 |
| same, uniform phase, 40 queries | 4 007 / 7 758 / 9 039 | (taken under load, discarded) | | |
| same, 3 cores | 7 094 / 8 429 / 8 883 | | 196 / 260 / 274 | |
| 512-token query, 12 queries | 13 868 / 15 877 / 15 877 | 7 836 / 9 373 / 9 373 | 7 030 / 8 043 / 8 043 | |

- A 512-token bge-m3 passage takes 7.2 to 7.7 s alone on this host, a 512-token query 7.0 s:
  both above `CALL_DEADLINE` (5 s). Before this section the daemon therefore killed the helper on
  every bge-m3 passage of about 350 tokens or more [inferred from about 14.6 ms per token]; with lanes
  a passage has 300 s. A bge-m3 query that long still misses 5 s (open question 18).

Indexing throughput (512-token passages per second; e5-small 60 s per row, bge-m3 120 s, so a
bge-m3 row is ±1 passage = ±7 %), queries of 16 (13) tokens at a fixed rate:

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

- On one core the loss is the CPU the queries take (10 × 18 ms = 18 % of the core; bge-m3
  1 × 190 ms = 19 %); with a free core it is none. The same rows of the final build (nice +10)
  were taken under the owner's load (2.9 to 3.0 busy vCPU) and are not used.
- Next to a busy process at nice 0 on the same core (e5-small, 60 s, quiet otherwise): nice +19
  0.017 passages/s, +10 0.117/s, equal 0.650/s.

Memory (static musl helper, `Private_Dirty` = anonymous, KiB; sampled every 5 ms; taken while
the owner's other load ran, which does not change these figures):

| | e5-small | bge-m3 |
|---|---|---|
| after start | 184 | 260 |
| peak: three times a 512-token passage and a 512-token query at once | 19 340 (18.9 MiB) | 50 752 (49.6 MiB) |
| after them (the query lane's buffers released, the passages' kept or released) | 9 764 | 344 |
| then a 16-token query | 10 112 | 1 068 |
| most kept: a passage just under `KEEP_BYTES` (e5-small: 510 tokens; bge-m3: 330), then a query just under `QUERY_KEEP_BYTES` (110; 41 tokens) | 11 848 (11.6 MiB) | 18 720 (18.3 MiB = 19.2 MB) |
| idle after that, 600 s (e5-small) / 300 s (bge-m3) | 11 848, 0 context switches of either thread | 12 596, 0 context switches; the drop is pages swapped out under the owner's load (the host's swap was 2.7 GiB in use), not a release |
| before this section, same sequence: peak / most kept | 9 748 / 9 708 | 25 504 / 16 556 |

Bit identity and stress (e5-small, the 664 synthetic texts, each sent as its own kind):
- sequential and with both kinds at once (a thread per lane), static musl and gnu, before and
  after: all byte-identical to E7k's helper vectors (MD5 `a6fb130c…`);
- stress: 1 500 rounds of a random passage and a random query at once with a random offset of up
  to 3 ms, twice (musl, gnu), every vector compared with the sequential one: 6 000 vectors, 0
  differ.

Size (release, same target directory): helper static musl 836 344 → 918 376 B (+82 032), gnu
741 520 → 809 920 B (+68 400), budget 2 MiB; daemon gnu 2 275 640 → 2 309 432 B (+33 792). The
static musl daemon does not link on the pilot host; CI's budgets job measures it.

### 10. E12a — assurance (no human review before the release; evidence instead)

In [the assurance log](../encoder/assurance.md), with section 10.1 (F7: indexing under a
steady query load).

The rule of section 10.1, in force: with a helper that announces lanes (section 9) the worker holds
no passage and no reconciliation back for queries; keeping a query fast is the helper's job, through
the query lane and the indexing thread at nice +10. The worker thread raises its own nice value by
the same `pipe::INDEX_NICE`, and the supervisor starts every helper on a thread of its own at the
daemon's priority, since a child inherits the nice value of the thread that creates it: a restart
from the lowered worker would lower the query lane too. With a helper without lanes the quiet wait
(`worker::QUIET`) stays, capped at `worker::QUIET_CAP` (10 s). A stronger yield (nice 19 or
`SCHED_IDLE`) is refused, because it starves the passage next to other load. On one vCPU during a
long indexing the p95 of a short search is about 95 ms, above the 75 ms target; going under it is open and the
owner's choice.

## Consequences

- The garden's dense side is a static binary like every other daemon: the release ships the
  helper's static musl build with `native` and no glibc binary (ADR-0104).
- Model RAM drops to what is touched, and idle models stop holding anonymous memory.
- One crate carries the int8 kernels for every future encoder model and for the speech port.
- The repository gains `unsafe` in two modules: the kernels, guarded by fuzz tests and hardware
  runs, and the weight file's `mmap`.
- Each new kernel needs a rented host with its flag before it is enabled.

## Open questions

1. Resolved: the kernels live in the same crate, `crates/infer`, module `kernels`; a speech port
   is a second model module there, not a second crate (library to library dependencies stay
   forbidden, ADR-0072).
2. Resolved: the converter reads the `safetensors` checkpoint. The engine is judged against
   PyTorch fp32, and our quantisation already beats the ONNX int8 export's accuracy in
   simulation (section 3).
3. Does the ONNX Runtime path stay as a fallback feature between E6 and E7, and for how long?
   E6: it stays buildable and selectable (`--embedder auto` picks it for a directory with the
   ONNX file); how long is E7's ADR.
4. i8mm on Apple: which generations expose `FEAT_I8MM` (ADR-0091 section 4's probe answers it per
   machine)? Answered for one: the owner's M3 Pro reports `FEAT_I8MM` 1 (E11m); the other
   generations are not checked, and an `i8mm` kernel is in the deferred backlog (section 5.4).
5. Resolved: the pooling kind (CLS or mean), not in `config.json`, lives in the weight file's
   header, set at conversion (`--pooling`, since E3); the helper reads it from there (E6).
6. A larger question set for the retrieval criterion of E3 (about 10× the current one), as part
   of ADR-0091 card 5.
7. Resolved (owner's decision, 2026-11-25): the E3 bound against PyTorch fp32 for bge-m3 and
   other 24-layer models is min pooled cosine ≥ 0.997 on every text and median ≥ 0.998 (the
   simulation's proposal; B = 32 measured min 0.99799, median 0.99872; the Rust engine 0.998485 on
   the 16 golden cases); e5-small keeps ≥ 0.999 on every text. `tests/golden_int8.rs` takes the
   bound by the model's depth (24 layers or more: the bge-m3 bound) and fails below it (commit
   7d91010): bge-m3 passes with min 0.998485, median 0.998836; e5-small with min 0.999562,
   median 0.999772. Block
   weight scales (about 19 MB) are not needed.
   **Real texts (E11m, 2026-11-26): the bound is met in the median and missed by 0.2 % of the
   texts.** On 6 671 real texts (4 671 passages and 2 000 proxy queries, section 4) bge-m3's
   median pooled cosine is 0.998629, above 0.998, but 14 texts (0.2 %) are below 0.997, the
   lowest 0.995676, and retrieval against fp32 is unchanged. **Proposal, not yet decided by the
   owner:** state the bound for real inputs as 1st percentile ≥ 0.997, median ≥ 0.998 and minimum
   ≥ 0.995 (measured on the passages: p1 0.997563, median 0.998556 on the passages alone and
   0.998629 on all 6 671 texts, minimum 0.995676, a margin of 0.0007 on one sample). The golden
   test's bound stays as it is (every case ≥ 0.997, median ≥ 0.998).
8. Where does the token frequency order live? E3's converter takes it as an input file
   (`vocab_size` little-endian `u32` ids, about 1 MB) and records only its SHA-256 in the
   header. Section 2 asks for the sample to be "recorded with the converter". Open: the order
   file in the repository, or the script and the sample's hashes in pasekahq/paseka-evals
   with the file fetched at conversion.
9. Resolved for e5-small (owner's decision, 2026-11-25): the weight file row is ≤ 130 MB in 10⁶
   bytes, the tokenizer section included (the format-4 file is 127 294 800 bytes = 127.3 MB).
   **Open for bge-m3:** no limit decided; its row stays "≤ 580 MB" in an undecided unit (the file is
   602 605 584 bytes = 602.6 MB = 574.7 MiB: over in 10⁶ bytes, under in MiB). History: the e5-small
   file was 120 474 496 bytes before E2 (over "120 MB" in 10⁶ bytes by 0.47 MB), 127 294 672 with
   the tokenizer section (2.5 MiB piece bytes, 2 MiB `f64` scores, 1 MiB ids, 1 MiB offsets,
   0.2 MiB character map), 127 294 736 with the prefixes (E6).
10. Resolved (owner's decision): the engine's pipeline for E6 is `whitespace-split` (B).
    - It is the tokenization of the original SentencePiece model the checkpoint was trained with:
      on the 664 synthetic texts B gives the same pieces as the SentencePiece library on 664,
      `collapse-spaces` (A, what `tokenizer.json` and today's ONNX helper do) on 376 (the 288
      texts ending in a newline get an extra `▁` under A); on a random 20 000 of the Wikipedia
      texts both give the same pieces on all 20 000. B is not identical to SentencePiece on every
      text: on 5 of the 283 844 Wikipedia texts a near-tie between two segmentations (score gap
      6e-5) goes the other way inside a long text, and on contrived texts (literal `<mask>`,
      Hangul jamo, stacked combining marks, U+0085) it differs; A differs there too.
    - All quality measurements of this ADR (golden dumps, simulation, E3 baselines, E2 retrieval)
      were taken with B.
    - E6 changes the model id, so every stored vector is embedded again (ADR-0047) and the choice
      costs no extra re-embedding. A stays in the converter (`--tokenizer-pipeline
      collapse-spaces`) only to compare with the old helper.
    - Measured on the synthetic set, e5-small int8 B = 32, A against B (`reports/e2-tokenizer-ab.md`
      in the experiment directory): 288 texts differ, all passages ending in a newline, cosine
      A to B min 0.9968, p5 0.9983, median 0.9994; no query differs. Documents A with queries B
      (an old index queried by the new pipeline), against B with B: dR@3 -0.59 [-2.06, +0.88],
      dMRR -0.19 [-1.10, +0.76], 51 of 340 top-3 lists changed; A with A gives the same numbers.
      How many stored texts end in whitespace is not measured.
11. Resolved (E6): the e5 prefixes live in the weight file's header (`meta.prefixes`, format
    `ulei-infer/bert-int8/3`), written by the converter (`--query-prefix`, `--passage-prefix`,
    both required, empty for a model without them), as the pooling is; the helper puts the
    prefix of the request's kind (ADR-0047 section 2) before the text, names no model, and the
    file's SHA-256 covers them.
12. Resolved (owner's decision, E6c): the converter seals a content digest into the weight file
    (section 2, "The content digest"; format `ulei-infer/bert-int8/4`) and the helper takes it as
    the model's identity at start, checking only the preamble, the file's length, the header and
    the tensor table; `ulei-garden-embed verify` hashes the whole file. Ready after start is now
    3 to 12 ms for e5-small and bge-m3 (section 4, E6c). The identity changes once against the
    old file hash. A blob byte that changes on disk after conversion is no longer detected at
    start, only by `verify`; the garden side of that is open question 15.
13. For the owner (E6): C9 still requires `garden.embedder.ort_library`, which the engine
    ignores, and describes `model_dir` as the ONNX files: a C9 change at E7 or before.
14. Resolved (owner's decision, 2026-11-25): the helper's package is built at opt-level 3 in
    the release profile, as `ulei-infer` is (`Cargo.toml`, ADR-0001 section 8); it is the package
    `ulei-garden-embed` (open question 19, ADR-0104), and `ulei-garden` builds at `"s"`.
    The helper was 1.6× the engine alone because fat LTO vectorises the engine's loops only at the
    binary's package's opt-level (sections 4 and 5.2). Measured in one session on the pilot host
    (e5-small, the 116 E4 inputs, one thread, median of 5 rounds after a warm-up, format-4 file;
    quiet host: other load at most 0.10 vCPU before every run, steal at most 0.17 %):

| Build | `ulei-garden` at `"s"` | at 3 | / ONNX Runtime at 3 |
|---|---|---|---|
| helper, glibc | 18.22 s | 11.81 s | 2.22× |
| helper, static musl | 18.20 s | 12.69 s | 2.38× |
| ONNX Runtime 1.28.0 (Python, same ids) | 5.33 s | | 1 |

    - The helper now runs as fast as the engine's own probe (E6b: 11.89 s glibc, 12.49 s musl).
    - Vectors unchanged: the 664 synthetic texts give E6b's bytes, glibc and musl.
    - Size: helper glibc 656 392 → 735 360 B, static musl 754 424 → 832 248 B, ONNX glibc 722 880 →
      803 256 B (budget 2 MiB, static and `ldd` checks pass); the daemon `ulei-garden` shares the
      package: glibc 2 013 368 → 2 325 304 B (+311 936). The static musl daemon does not link on the
      pilot host (no musl C toolchain for the bundled SQLite: `open64`, `__memcpy_chk` undefined),
      so its size against the 2 621 440 B row is first measured by CI's budgets job. The other
      options of E6b (a helper-only profile, explicit SIMD) were not taken.
15. Resolved (owner's decision, 2026-11-25): section 8. The worker checks the weight file with
    `ulei-garden-embed verify` at start and every `garden.schedule.verify_interval` (24 h); a
    corrupted verdict holds the dense side down (lexical-only, no restarts, embedding paused) and
    drops only the vectors computed since the last passed check (new `fact_vectors.computed_at`);
    a passed check brings it back; a corrupted file at start starts the daemon lexical-only
    instead of refusing (amends ADR-0047 section 2). Residual window: at most one period.
16. Resolved (owner's approval of the design, 2026-11-26): section 9. The helper answers on two
    lanes, a query lane and an indexing lane, two threads over the one mapped encoder with a
    workspace each; the indexing thread raises its own nice value by 10. A 16-token e5-small query
    behind a stream of 512-token passages on one core: 409 ms → 21 ms (median), bge-m3 7.4 s →
    0.19 s; vectors unchanged; idle dirty memory within section 6.
17. Resolved (owner's decision, 2026-11-26): **NEON is the default kernel on `aarch64`**:
    `Kernel::best()` selects it when it is available, from the commit that follows this record
    (the ADR is text only; the code change is that commit). Basis: bit-identity on real hardware,
    an Apple M3 Pro (E11m, section 4): the probe vectors of both models and the 664 text-in
    vectors byte-identical to the Linux AVX2 ones, the golden worst cosines equal to the last
    digit, no mismatch in 4 000 000 block-sum cases over both NEON paths and 200 000 linear-layer
    cases, the whole suite green with NEON as the default; it is 2.2 to 3.2× faster than
    portable. **Accepted residual risk:** Linux `aarch64` (Graviton, Ampere) and an `aarch64`
    CPU without `dotprod` have not been run natively (the widening path was only forced on a
    `dotprod` CPU). Those runs, a NEON attention and a faster NEON linear kernel are in section
    5.4. The decision satisfies "no hardware, no kernel" of section 5 for the Apple M3 Pro only.
18. For the owner (found at section 9): a call's deadline in the daemon is 5 s
    (`pipe::CALL_DEADLINE`, ADR-0047 section 2), but on the pilot host a bge-m3 input of 512
    tokens takes 7.0 to 7.7 s. Since section 9 a passage on the indexing lane has 300 s; a bge-m3
    query of about 350 tokens or more still misses 5 s, so the daemon kills the helper, answers
    lexical-only and restarts it. Options: a query deadline by model (or by the input's length),
    or a cut of the query to fewer tokens. The ONNX backend (one lane) keeps 5 s for every call.

19. Resolved (ADR-0104): `ulei-garden-embed` is the binary package `crates/garden-embed`
    (class `"bin"`), built at opt-level 3; the package `ulei-garden` and its daemon build at the
    release profile's `"s"` and are held to ADR-0001's 2.5 MiB row (section 6.1). The release
    ships the helper's static musl build with `native`.

## Cards

1. E0: the golden dump script in pasekahq/paseka-evals (PyTorch fp32 + ONNX Runtime int8) for
   e5-small and bge-m3, on a fixed ru/en text set including long, mixed-script and empty inputs.
2. E1 + E2: `crates/infer` (feature `bert`) with the portable forward pass, the tokenizer
   (module `text`, data in the weight file; done for e5-small at E2), both poolings; golden
   tests.
3. E3: the weight format with the frequency-ordered token table and its id → row map,
   `ulei-garden-embed convert` with the recorded frequency sample, block-scale activation
   quantisation (section 3); the E3 acceptance of section 4 on the ADR-0091 sets. The
   simulation scripts and raw results behind sections 2 and 3 are to be published in
   pasekahq/paseka-evals (not done yet).
4. E4: mmap and the buffer pool; RSS (dirty / clean), idle and start-up measured. (The pool
   was done at E6b.)
5. E5a: AVX2 and NEON SDOT kernels ported from the reference engine, with the fuzz test. NEON ran on
   an Apple M3 Pro at E11m (section 4).
6. E5c: AVX-512BW kernel, built right after E5a and measured on the pilot host.
7. E5b: record `lscpu` of the hourly hosts reachable through the BitLaunch account (own KVM and
   resold providers) to find one with AVX-512 VNNI or AVX-VNNI; then the VNNI kernel with the
   signedness correction, verified on that host. Run by the owner (paid). E10r recorded four rented machines (section 4): none has VNNI, so the
   kernel is still waiting for a host.
8. E6: the helper on the encoder, static musl; the CI job beside `garden-onnx` (replacing it at
   E7); the budget row. Done for e5-small (section 4), commit 417fe8c.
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

A proposal of four hardware profiles (`lite`, `standard`, `max`, `mac`) with a manifest, a hardware
probe and budgets per profile. It was never accepted or built: an install has the profiles `full`
and `minimal` of ADR-0114. Kept from it:
- Section 9.2, why e5-small is the default embedder and bge-m3 the alternative (synthetic personal
  corpus, mixed languages, 10^3 records, hybrid search): recall@3 0.40 lexical only, 0.51 with
  e5-small, 0.50 with e5-base, 0.68 with bge-m3. Across languages it is 0.25, 0.39, 0.38 and 0.60.
- The cost, on 3 vCPU of Skylake with 2 threads: e5-small 118 MB on disk and about 2 hours for 10^5
  records; bge-m3 570 MB and about 16 hours. e5-base buys nothing over e5-small.
- Section 9.1, not built: the stop list of the garden's lexical query is Russian only, so an
  English query keeps "the", "a" and "of" as prefix terms that match much of the corpus. English
  stop words, with tokens under 4 letters taken whole, cut the p95 of English search at 10^5
  records from 760 ms to 54 ms with the same recall@3 (0.735 and 0.732); English Snowball stems on
  top gave 0.749 at 69 ms. Dropping the Russian prefix term lost 4 to 5 points and stays refused.
- The speech-to-text measurements (section 9.3) and the plan of a command layer without a model
  (section 3.1) are in the last text only.
