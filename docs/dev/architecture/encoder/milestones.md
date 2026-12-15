# Encoder engine: milestone log

Archived: a log of measurements of November and December 2026, not updated; what was decided from
it is in ADR-0087; sections 4.1 and 4.2 are still read for a switch of the model
(`docs/dev/runbooks/garden-service.md`).

The dated results of the milestones of ADR-0087 section 4, with its sections 4.1 and 4.2. Section numbers in the text are those of [ADR-0087](../adr/0087-encoder-engine.md).

- **E1 result (e5-small, 2026-11-24, pilot host).** All 16 golden cases pass. Worst layer max
  abs diff 8.5e-6 (512-token case, layer 9) against the 1e-4 bound; worst pooled cosine
  1 − 1.8e-13. Commit 7bf099b; crate renamed to `ulei-infer` in 9bf9385 with identical diffs.
- **E2 result, tokenizer (e5-small; bge-m3's tokenizer alone; 2026-11-25, pilot host).**
  Commit 74cffff.
  - Decisions (the architect's, followed): own implementation, no new dependency; the
    reference is the `tokenizers` library as `transformers` drives it for the checkpoint
    (`AutoTokenizer`, truncation 512), not the SentencePiece C++ library; the data lives in the
    weight file (section 2); a model-independent module `text` behind a feature, used by `bert`;
    truncation as the reference (first 510 pieces between `<s>` and `</s>`); the engine takes
    text already prefixed (`Encoder::embed_text`), the caller adds `query: ` / `passage: `.
  - Two reference pipelines exist for these checkpoints. `transformers` 5 builds its own for
    XLM-RoBERTa: the character map, then split at every whitespace character, `▁` before each
    word. `tokenizer.json` describes another, which the `tokenizers` library alone and the ONNX
    helper's tokenizer run: runs of spaces collapsed to one, `▁` before the text, so trailing or
    repeated whitespace becomes a `▁` piece. They differ on 1 of 16 golden texts, 288 of the
    664 synthetic texts (every passage ending in a newline), none of the 283 844 Wikipedia
    texts. The golden dumps, the simulation and the E3 baselines used the first; it also equals
    the SentencePiece library on the 664 synthetic texts. `text` implements both
    (`Pipeline::WhitespaceSplit`, the converter's default, and `Pipeline::CollapseSpaces`);
    the E6 helper's choice was open question 10 (resolved).
  - Ids against the reference, 0 mismatching texts in every set: 16 golden cases (1 772 ids), 664
    synthetic texts (45 113), 283 844 ru+en Wikipedia texts (the MIRACL paragraphs of the paging
    study with `passage: `, and their sentences with `query: `; 14 045 569 ids), 16 177
    adversarial texts (control and zero-width characters, bidi marks, every whitespace
    character, combining sequences, 3 000 non-NFKC characters, emoji sequences, scripts, U+FFFD,
    literal special tokens, words of up to 100 000 bytes, the empty string), 178 texts of 495 to
    525 ids around the truncation edge, 20 000 random strings. The same holds for
    `CollapseSpaces` against `tokenizer.json`, and for bge-m3's tokenizer (`<mask>` with
    `lstrip`) against its `AutoTokenizer`.
  - The ONNX helper's tokenizer equals `tokenizer.json`'s pipeline on the golden, synthetic,
    Wikipedia and edge sets; it differs on 42 adversarial texts (36 with literal special tokens,
    6 words over 1 024 bytes) and on the random strings with special tokens.
  - Text in, end to end: the tokenizer gives the dumped `input_ids` of all 16 golden cases, and
    `embed_text` is bit-identical to the forward pass on those ids (golden output unchanged, min
    pooled cosine 0.999562); the 116 probe vectors are byte-identical text in and ids in.
  - Cost (release build, one thread; other load on the host about 0.3 vCPU, steal under 1 %
    of one): median 114 µs per text and 4.4 µs per id on the 116 probe inputs, 39 ms for all
    of them against 11.7 s to embed them (0.34 %). Bound in 2.2 to 3.1 ms, first vector of an 8-token query 19 to 24 ms
    from spawn, as with ids in. After the 116 inputs: anonymous 3.4 MiB, clean pages of the file
    50.6 MiB (45.3 MiB ids in): the range search touches 5.5 of the section's 6.5 MiB.
  - `ulei-garden-embed` (release gnu, `onnx`) grows 35 912 B (658 400 → 694 312 B), the
    converter's part; the encode path adds 27 104 B to a forward-pass binary, the expected
    growth of the E6 helper.
  - The grapheme cluster rules (Unicode 17.0.0) are generated from `unicode-segmentation`'s
    tables; notices for it and for the ported `tokenizers` behaviour are in
    `THIRD_PARTY_NOTICES.md`.
  - Not done in E2: bge-m3 through E1 (no `safetensors` checkpoint, section 3); the prefix's
    place for E6 (open question 11).
- **E3 result (e5-small, 2026-11-24, pilot host), fidelity half.**
  - All 16 golden cases are ≥ 0.999. With B = 32: min 0.99958, the 512-token cases 0.99977 and
    0.99978. With B = 64: min 0.99939. The minimum is on the 4-token empty input both times.
  - The recall half of the E3 criterion: run at E2 on the Rust engine, text in (below).
  - The converter's int8 weights, token table and scales are bit-identical to the simulation's.
  - Rust and the simulation cannot be compared bit for bit end to end. A value within a few ulp
    of an int8 rounding boundary rounds the other way under any change of float order
    (LayerNorm, softmax, GELU), and the one-step change grows through the layers. The
    simulation against itself, with only its LayerNorm in f64, diverges as far: tensor max abs
    diff 0.12, pooled 1 − cos up to 1.6·10⁻⁴.
  - So the check is twofold. Each Linear is run on the simulation's own input: max abs diff
    ≤ 1e-5 · (1 + |y|), measured 4.8·10⁻⁷ at B = 64 and 7.1·10⁻⁷ at B = 32. Then the fp32
    bound applies end to end.
  - The e5-small weight file is 120 474 496 bytes (114.9 MiB) against "≤ 120 MB" in section 6
    (open question 9).
  - Commits 33066d9 (format, converter, int8 path) and 7bb1de3 (B = 32 default).
- **E3 result, recall half (e5-small, 2026-11-25, pilot host).** The 144 synthetic documents
  and 340 queries embedded by the Rust engine from text (`passage: ` / `query: `, the file's
  tokenizer, the current int8 path) against PyTorch fp32, the protocol of the E3 simulation
  (pool of 144 documents, 2 000 paired bootstrap resamples by question):

| | R@1 | R@3 | R@10 | MRR |
|---|---|---|---|---|
| PyTorch fp32 | 59.71 | 76.18 | 89.71 | 70.06 |
| Rust int8, text in | 59.12 | 76.18 | 90.00 | 69.69 |

  - ΔR@3 +0.00, 95 % interval [+0.00, +0.00]: no query's hit at 3 changed. ΔMRR −0.38
    [−0.88, 0.00]. 32 of 340 top-3 lists changed. The interval lies within ±2 points: the
    recall half holds. ONNX Runtime int8 on the same protocol: ΔR@3 −0.29 [−3.24, +2.65], so the
    engine is not below it by more than that interval.
  - Pooled cosine against fp32 on the 664 texts: min 0.999600, median 0.999779.
  - Not run: the pool with 10 000 filler records.
- **E4 result (e5-small, 2026-11-24, pilot host).** The weight file is mapped private and
  read-only; the tensors are slices into the mapping, checked once at open for range and
  alignment.
  - Output bit-identical to E3: the 116 pooled vectors (16 golden cases, 100 ru/en texts of 12
    to 189 tokens) are byte-identical, and the golden test output is unchanged (min pooled
    cosine 0.999576).
  - Memory after the 116 inputs (8 615 tokens), release build, glibc, one thread:

| | RSS | Anonymous | Clean, weight file | Peak anonymous while embedding |
|---|---|---|---|---|
| E4, mmap | 51.2 MiB | 3.5 MiB | 45.0 MiB | 7.8 MiB (512-token inputs) |
| E3, owned buffers | 121.9 MiB | 119.2 MiB | 0 | 124.0 MiB |
| ONNX Runtime helper (ADR-0091 section 9.2) | 295 MB | all | | |

  - Of the 45.0 MiB clean: all linear weights (20.25 MiB, every input needs them), the id →
    row map (1 MiB, touched once at bind by its range check) and 21.7 MiB of the token table,
    of which the rows read need 6.6 MiB (section 2, fault-around). The clean worst case on a
    large mixed corpus is the whole file, about 115 MiB [inferred, not measured]; it is
    reclaimable, not anonymous.
  - Start-up, warm page cache: the model is bound and able to take input after 2.3 to 3.9 ms
    (7.5 to 8.5 ms with the weight file evicted). The first vector of an 8-token query is out
    after 248 to 266 ms warm: the portable int8 forward pass at the size-first release profile.
    That number is re-measured after E5. The ready target of E4 is met.
  - The buffer pool of section 3 is not done at E4. Activations are allocated per operation; the
    anonymous peak above is their high-water mark plus glibc retention. (Done at E6b.)
  - Not measured at E4: the idle RSS after 10 minutes (section 6). It moves to E6, where idle is
    a real state of the helper process.
  - The release profile (`opt-level = "s"`) does not align loops. On the pilot host (Skylake,
    JCC erratum microcode) the portable forward pass ran 1.9× slower after an unrelated code
    change and returned to E3's speed at opt-level 3 or with LLVM's
    `-x86-branches-within-32B-boundaries`. Every speed record from E5 on names its build flags.
  - The `unsafe` of the mapping is the private module `weights::map` (section 5).
  - Commits 53e4f43 (mmap) and d9a023b (memory and start-up probe, an example of the crate).
- **E5 result (e5-small, 2026-11-25, pilot host, kernel 6.8.0-149), AVX2 half.**
  - Kernels: AVX2 (enabled, picked at run time) and NEON (compiled only). A kernel computes
    only the integer block sums; the fp32 combination is shared code, so every kernel's
    output is bit-identical to the portable one. AVX2 uses `VPMOVSXBW` + `VPMADDWD` on pairs of
    channels, one output channel per lane, no `VPMADDUBSW`.
  - Bit-equality: 1.33 million random block-sum cases and 200 000 random linear layers
    (widths and blocks not multiples of the vector, −128 and 127) equal portable bit for bit;
    the 116 pooled vectors of E4 are byte-identical under every kernel and both build
    profiles; the golden output is unchanged (min pooled cosine 0.999576).
  - Speed, one thread, 116 inputs (8 615 tokens), median of 5 rounds after a warm-up round,
    release gnu build with `ulei-infer` at opt-level 3 (section 5.2):

| Tokens (inputs) | portable | AVX2 | ONNX Runtime 1.28.0 int8 | AVX2 / ONNX Runtime |
|---|---|---|---|---|
| 4–16 (32) | 132.0 ms | 45.8 ms | 11.5 ms | 3.97 |
| 17–64 (33) | 175.7 ms | 56.0 ms | 13.4 ms | 4.18 |
| 65–192 (49) | 1 196 ms | 380 ms | 71.5 ms | 5.31 |
| 512 (2) | 5 449 ms | 2 083 ms | 413 ms | 5.04 |
| all 116, per round | 81.8 s | 27.0 s | 5.31 s | 5.09 |

  - At the size-first profile (`opt-level = "s"` everywhere) the AVX2 total is 59.7 s and
    portable 142.4 s.
  - **The provisional "≤ 1.5× ONNX Runtime" of section 6 is not met: 5.0 to 5.3× on
    passages.** Where the time goes (AVX2, all inputs): GELU 41 % (the exact `erf` in
    `f64`), int8 linear 37 %, attention 15 % (35 % at 512 tokens), quantisation 4 %.
    A cheaper GELU changes outputs and needs the golden bound re-run; it is proposed, not
    done. So are `VPMADDUBSW` under the [−127, 127] clamp the format guarantees (pair sums
    at most 32 258, no saturation), an AVX-512BW port, and the fused attention of 5.1.
  - Start-up, warm page cache: bound in 2.2 to 2.4 ms; the first vector of an 8-token query
    in 34 to 35 ms from spawn (E4: 248 to 266 ms); 149 to 170 ms with the weight file evicted.
  - Bit-identical changes beside the kernel: the shared Q/K/V input is quantised once, and
    activation quantisation and the attention products are the portable source compiled a
    second time with AVX2.
  - Not done: NEON on hardware (no aarch64 host; it stays disabled), AVX-512BW, VNNI.
  - The E5 acceptance holds for AVX2 on the pilot host's class; for NEON it waits for an
    aarch64 run. Commit add0af9.
- **E5 follow-up (e5-small, 2026-11-25, pilot host, kernel 6.8.0-149): three speed steps.**
  - `f32` GELU (section 3), commit 20e5f6c. It changes outputs. Golden cases against PyTorch
    fp32: min pooled cosine 0.999562 (was 0.999576, the 4-token empty input both times), all
    16 ≥ 0.999. On the 116 probe inputs: against the previous int8 vectors min 0.999929, median
    0.999968; against PyTorch fp32 min 0.999562, median 0.999781 (previous int8: 0.999576,
    0.999780).
  - `VPMADDUBSW` in the AVX2 kernel (section 5), commit fc34a28. Bit-identical.
  - Attention with the keys transposed per head (section 5.1), commit f53cf1f. Bit-identical.
  - Bit-equality after all three: 1.48 million random block-sum cases of the `VPMADDUBSW`
    kernel, 200 000 random linear layers, 20 000 random attention shapes and every `f32` bit
    pattern through the GELU equal portable; the 116 probe vectors of the last two steps are
    byte-identical to the first's, and the golden output is unchanged by them.
  - Speed, measured as for E5 (one thread, 116 inputs, median of 5 rounds after a warm-up
    round, release gnu build, `ulei-infer` at opt-level 3, no `-C` flags), all builds and ONNX
    Runtime 1.28.0 in one session, other load on the host about 0.1 vCPU:

| Tokens (inputs) | E5 | + `f32` GELU | + `VPMADDUBSW` | + attention | ONNX Runtime 1.28.0 | last / ONNX Runtime |
|---|---|---|---|---|---|---|
| 4–16 (32) | 43.9 ms | 22.1 ms | 21.5 ms | 21.0 ms | 9.8 ms | 2.14 |
| 17–64 (33) | 52.9 ms | 28.2 ms | 26.0 ms | 25.1 ms | 11.7 ms | 2.14 |
| 65–192 (49) | 361 ms | 199 ms | 188 ms | 178 ms | 63.6 ms | 2.80 |
| 512 (2) | 1 955 ms | 1 358 ms | 1 334 ms | 1 145 ms | 341 ms | 3.36 |
| all 116, per round | 25.6 s | 14.4 s | 14.1 s | 13.2 s | 4.64 s | 2.84 |

  - Where the time goes now (all inputs; timer build): int8 linear 61 %, attention 25 %
    (scores 11 %, softmax 9 %, weighted sum 5 %), activation quantisation 7 %, LayerNorm 2 %,
    GELU 2 %. At 512 tokens attention is half: scores 23 %, softmax 17 % (a `libm` `expf` per
    score), weighted sum 10 %.
  - **The provisional "≤ 1.5× ONNX Runtime" of section 6 is still not met: 2.8× in total,
    2.8 to 3.4× on passages** (was 5.1×). The column stays as it is; it is the owner's
    decision (section 6).
- **E5c (e5-small, 2026-11-25, pilot host): profile and own `exp`.** An instruction-level profile
  of the linear kernel, a bound on its per-block `f32` work, and an own `exp` in the int8 path's
  softmax (section 3), commit 983eeba. Golden min pooled cosine unchanged (0.999562). Results
  in section 5.3, beside the estimates they test.
- **E6 result (e5-small, 2026-11-25, pilot host, kernel 6.8.0-149).** Commit 417fe8c. Report
  `reports/e6-helper.md` in the experiment directory. **Every timing below was taken with
  another workload on the host (load average 1.9 to 2.6 on 3 vCPUs, steal under 0.3 %) and is
  to be re-measured.**
  - The helper `ulei-garden-embed` gains the backend `native` (cargo feature `native`): the
    int8 engine on the weight file `model.ulei-infer` in the model directory, one text at a time
    on the main thread, the pooling, tokenizer and prefixes from its header. The default
    `--embedder auto` picks the backend by the model file in the directory (both files:
    refused), so the daemon's command line, the pipe protocol and an ONNX deployment are
    unchanged; ADR-0047 section 1's `--embedder onnx|fake` (default `onnx`) is amended so. The
    ONNX backend stays buildable and selectable until E7 (open question 3).
  - Identity: both digests of the ready line are the weight file's SHA-256 (it holds the
    tokenizer), read from the descriptor the engine maps, so a file renamed into place takes
    effect at the next start; the new id makes the worker embed every fact again (ADR-0047
    section 2), verified by a test that moves a store from an ONNX-shaped helper to the engine.
  - Built with `native` alone the helper is a static musl binary (742 136 B; the ONNX gnu build
    704 024 B; budget 2 MiB). Nothing in it needs a C library or `dlopen`; the crate's bundled
    SQLite is compiled for the target (so the build needs `musl-tools`, as the daemon's does) but
    not linked into the helper. `ci/budgets.sh` checks its size and that it is static; the CI job
    `garden-encoder` converts a tiny checkpoint at run time and runs the musl daemon with it,
    beside `garden-onnx` while ONNX stays selectable.
  - Vectors: the helper's are the engine's text-in vectors bit for bit on the 664 synthetic
    texts (gnu and musl). Against the ONNX helper on e5-small (ONNX Runtime 1.28.0): cosine
    min 0.98968, median 0.99536, different quantisations and tokenizer pipelines (question 10).
    garden's own path (`garden-eval --embedder helper`, 144 documents, 340 queries, hybrid):
    recall@3 0.532 against 0.525, MRR 0.597 against 0.600.
  - Section 6 on the helper (116 E4 inputs, release, one thread; ONNX Runtime `--threads 1`):

| | native gnu | native musl | ONNX Runtime helper |
|---|---|---|---|
| anonymous (dirty) after the inputs | 3.3 MiB | 0.3 MiB | 225.3 MiB |
| clean pages of the weight file | 53.0 MiB | 51.3 MiB | 17.9 MiB |
| after 600 s idle | unchanged, 0 wake-ups | unchanged, 0 wake-ups | unchanged, 0 wake-ups |
| ready line after spawn | 791 ms | 779 ms | 1 513 ms |
| all 116 inputs, median of 5 rounds | 18.7 s (3.52×) | 23.6 s (4.44×) | 5.31 s |

  - Ready is red: the model is bound about 10 ms after spawn, then the SHA-256 of the 127 MB
    file takes about 0.75 s. Speed is red: the helper's code is a `ulei-garden` binary at
    `"s"` (section 5.2), and the musl build is 26 % slower than gnu on the same code
    (allocator, not profiled). A 512-token passage takes about 1.7 s, the most a query waits
    behind the worker (ADR-0047 section 2; its 5 s call deadline holds).
  - Not changed: C9 (`garden.embedder.ort_library` is still required and ignored by `native`;
    `model_dir`'s description names only the ONNX files).
- **E6b result (2026-11-25, pilot host, kernel 6.8.0-149): buffer pool, the musl gap, the helper's
  codegen.** Commits b029533 (pool), 4b198df (the helper keeps it), 0c8c4ad (quads). Report
  `reports/e6b-pool.md` and the re-measure before it, `reports/e6-remeasure.md`, in the experiment
  directory.
  - **Pool** (section 3): `Encoder::embed_with` / `embed_text_with` take a `bert::Workspace`;
    `embed`, `embed_text` and `forward` take a new one per call. The kernels gained `_into` forms
    that write into the caller's buffers, with their own buffers in a `kernels::Scratch`; their
    arithmetic is unchanged. Every value is written before it is read, so a reused workspace gives
    the bits of a new one (a unit test, and the fuzz tests now share one stale scratch across all
    cases and kernels). No `unsafe`; a buffer is zeroed only where it grows.
  - **Why it mattered: static musl.** The re-measure found each forward pass making about 5 800
    allocations, 49 of them of 128 KiB or more (1.7 GB per round of the 116 inputs). glibc reuses
    such blocks; musl maps and unmaps them every time (2.35 M minor faults against 57 k) and its
    `memcpy` / `memset` are `rep movsq` / `rep stosq`, slow to start. Together 94 % of the musl
    build's 33 % gap.
  - **What closed it.** The pool: allocator calls per forward pass 5 831 → 9 (none of the 9 in a
    layer, none of 128 KiB or more at steady state); minor faults per round 12 411 → 1 (glibc),
    586 436 → 2 (musl). Then counting `memcpy` calls showed 89.3 million per round, 4 bytes each:
    the AVX2 kernel packing each token row into quads, where the byte loop of a quad compiled to a
    `memcpy` call. A full quad is now one 4-byte load (commit 0c8c4ad): 4 176 calls per round. musl
    against glibc, bare engine: 1.33× → 1.05×; helper 1.30× → 0.99×.
  - Speed, e5-small, 116 inputs, one thread, median of 5 rounds after a warm-up, release profile
    as committed (`"s"`, `ulei-infer` at 3, fat LTO, one codegen unit, no `-C` flags; musl with the
    host `gcc` for C), quiet host (other load under 0.3 vCPU before every run, steal under 0.15 %),
    ONNX Runtime 1.28.0 in the same session:

| Build | E6 code (same day, quiet host) | E6b | E6b / ONNX Runtime |
|---|---|---|---|
| engine alone (`speed_probe`), glibc | 12.07 s | 11.89 s | 2.31 |
| engine alone, static musl | 16.06 s | 12.49 s | 2.43 |
| helper `ulei-garden-embed`, glibc | 17.76 s | 18.79 s | 3.65 |
| helper, static musl (the shipped build) | 23.10 s | 18.52 s | 3.60 |
| ONNX Runtime 1.28.0 (Python, same ids) | 5.09 s | 5.15 s | 1 |

  - The helper on glibc is 5 to 6 % slower than before (same session, rounds do not overlap); not
    isolated. The engine alone and the helper at opt-level 3 (below) do not show it.
  - **Helper against the engine alone: 1.6×, not closed by E6b.** A non-inlined entry point did not
    help (the helper calls only non-generic engine functions; `#[inline(never)]` on them changed
    nothing measurable); the same helper without fat LTO runs as fast as the probe. Cause [inferred]: under fat LTO, loop and SLP vectorisation run only
    in the link-time pipeline, at the opt-level of the binary's package, and rustc runs neither at
    `"s"`; `ulei-infer`'s opt-level 3 (section 5.2) keeps its scalar optimisation, but its
    auto-vectorised loops (activation quantisation, GELU, softmax, the score dot products, the `f32`
    combination of the block sums) are vectorised only in a binary of a package at 2 or 3. The
    hand-written AVX2 parts are not affected. Nothing in `ulei-infer`'s source changes that short of
    explicit SIMD in those loops. The option is open question 14 (resolved: the helper's package at 3, ADR-0104).
  - bge-m3, 76 inputs, engine alone, 3 rounds after a warm-up: glibc 91.7 s, static musl 84.7 s,
    ONNX Runtime 33.6 s in one session (2.73× / 2.52×). bge-m3 runs drift by ±5 % between runs here;
    interleaved with the E6 code, glibc is unchanged (E6 code 90.4 to 91.4 s, E6b 87.4 to 92.2 s) and
    static musl is now about 5 % faster than glibc (83.9 to 87.4 s; not explained). The 76 vectors
    are byte-identical to E4's.
  - **Memory against section 6** (`mem_probe`, anonymous = dirty): e5-small holds 9.2 MiB of
    buffers after its 512-token inputs: 10.4 MiB dirty while embedding (E6 code: peak 8.7 MiB),
    9.8 MiB in the idle helper after the 116 inputs (E6: 3.3 MiB) — under 60 and 20 MB. bge-m3 holds
    24.4 MiB after a 512-token input: 26.6 MiB while embedding (under 150 MB); the helper releases
    them after such a call (`embed::native::KEEP_BYTES`, 16 MiB), which leaves 1.0 (musl) to 4.6
    (glibc) MiB in the probe; the static musl helper on bge-m3 holds 9.3 MiB after the 116 inputs
    (the buffers of its shorter inputs). No timer.
  - Outputs: golden output unchanged (e5-small, bge-m3); the 116 probe vectors, the 664 helper
    vectors and the 76 bge-m3 vectors byte-identical; `fuzz_long` green.
  - Start-up unchanged (ready 0.70 to 0.77 s: the identity hash, open question 12, not touched).
  - bge-m3's weight file reconverted to format 3 (empty prefixes, CLS, B = 32, `whitespace-split`):
    602 605 584 bytes, SHA-256 `44bd8f56…6e5d26`; the 16 golden cosines are those of section 4.1
    (min 0.99848).
- **E6c result (2026-11-25, pilot host, kernel 6.8.0-149): the identity from the file's content
  digest (open question 12).** Commit 3f3df29. Report `reports/e6c-hash.md` in the experiment
  directory.
  - Format: section 2, "The content digest". The helper's start checks only what reads no blob:
    the preamble (magic, version, reserved field), the file's length against the recorded one,
    the header's JSON and the tensor table (offsets, alignment, bounds, nothing after the last
    tensor), and that a digest was sealed. A file that fails is refused as "model file
    corrupted: <path>: <reason>" (truncated, too long, malformed, never sealed), distinct from
    "format version N, expected 3: ...; convert the model again" for an older file. A changed
    byte inside a blob, or a changed `meta` string that still parses, is not seen at start.
  - Identity on the ready line: `model_sha256` and `tokenizer_sha256` are both the sealed content
    digest (the file holds the tokenizer), as both were the file's SHA-256 before, so the garden's
    identity logic and the pipe are unchanged. **The value changes once**: it is not the old file
    hash (other preamble, and the digest is over the canonical bytes), so the first start on a
    format-4 file gives a new model id and the worker embeds every fact again (ADR-0047 section 2),
    as at E6. Identities: e5-small `a06d503f…25d923`, bge-m3 `60691050…349270`.
  - `ulei-garden-embed verify FILE` runs the start's checks, hashes the whole file and compares:
    `OK FILE: content sha256 <hex>, <bytes> bytes, <format>` and exit 0 on a match; otherwise one
    stderr line and exit 1 ("model file corrupted: content SHA-256 is X, the preamble says Y", or
    both lengths for a truncated or longer file, or the format refusal), exit 2 on bad usage. The
    CI job `garden-encoder` runs it after `convert`. (Since section 8: exit 3 for a corrupted file,
    exit 1 for the format refusal and a file that cannot be read.)
  - Both real files reconverted to format 4 with the E6b commands (e5-small: mean, `query: ` /
    `passage: `, B = 32, `whitespace-split`; bge-m3: CLS, no prefixes, B = 32, `whitespace-split`).
    The data sections are byte-identical to the format-3 files' and the headers equal but for
    `meta.format`; the golden output on both is line for line that of E6b (e5-small worst 0.999562,
    bge-m3 worst 0.998485); the helper's 664 synthetic vectors are byte-identical to E6b's, gnu
    and musl. The format-3 files were deleted.
  - Start-up, release as committed, 9 starts (e5-small) and 5 (bge-m3) after one warm-up, median;
    quiet host (other load under 0.2 vCPU before every series, steal under 0.3 %). "Cold": the
    file's pages dropped from the guest's page cache with `posix_fadvise(DONTNEED)` before each
    start (no root needed; the hypervisor's own cache is out of reach, so cold here may be warmer
    than a real cold boot):

| Helper | e5-small before | e5-small after | bge-m3 before | bge-m3 after |
|---|---|---|---|---|
| gnu, warm: ready line | 837 ms | 3.3 ms | 3 500 ms | 3.5 ms |
| gnu, cold: ready line | 887 ms | 12.2 ms | 4 642 ms | 10.5 ms |
| static musl, warm | 694 ms | 3.3 ms | 3 674 ms | 4.4 ms |
| static musl, cold | 847 ms | 11.4 ms | 4 060 ms | 12.4 ms |
| first vector of an 8-token query, cold, gnu | 928 ms | 207 ms | 4 930 ms | 1 332 ms |
| weight file in the page cache after a cold start | all of it (121.4 / 574.7 MiB) | 1.6 MiB | all of it | 1.6 MiB |

  - "Ready after start ≤ 100 ms" (section 6) is met for both models, warm and cold. What is left
    of the 3 to 12 ms [inferred from the E4 probe's breakdown, not profiled here]: process start
    and `exec`, `mmap`, reading and parsing the JSON header (29 KiB for e5-small, 57 KiB for
    bge-m3) and binding the tensors and the tokenizer section's arrays; cold, the header's and
    the tokenizer arrays' first pages come from disk. The first vector then faults in the pages
    it touches.
  - `verify`, whole file, 3 runs: e5-small 0.70 to 0.87 s, bge-m3 3.3 to 4.6 s (warm and cold,
    gnu and musl; about 170 MB/s of SHA-256 on one vCPU, `sha2` without SHA extensions).
  - Helper binary: gnu 656 392 B (+6 408), static musl 754 424 B (+4 096), ONNX gnu 722 880 B;
    budget 2 MiB.
  - Garden side not changed here; what the change leaves open there is open question 15.
- **E7k result (2026-11-25, pilot host, kernel 6.8.0-149): several token rows per pass over
  the weights, and what the measurement found instead.** Commits 3faec51 (`op_probe`), b7b35aa
  (linear layer), 47557f6 (quantisation), 20ac72a (attention). Report `reports/e7k-multirow.md` in
  the experiment directory.
  - **The premise did not hold.** The AVX2 kernel already shared each load of a packed weight
    quad among four token rows and packed every tile once per call; the weights were never
    streamed once per row. The flat cost per token is the integer core running near its port
    limit. Measured with one process timing many plans in turn, under the host's quiet lock:
    2 to 8 rows per tile, 1 to 3 tiles of eight outputs per pass, chunks of 4 to 16 KiB of packed
    weights (cache blocking over the input) and a `VPMADDWD` variant on sign-extended `i16`
    pairs. Four or six rows with one tile were best for every shape and row count; chunking,
    wider tiles and the `i16` variant did not pay. The kernel keeps four rows per tile for every
    shape (`kernels::ROWS`).
  - **What changed.**
    - Linear layer: the block sums are no longer stored. After each block of 32 inputs the eight
      lanes of each row are converted, times the row's block scale, added to an `f32` register,
      and at the end times the weight scale plus the bias go straight into the output. This is
      `kernels::combine`'s order, one output per lane, no FMA.
    - Activation quantisation with AVX2 intrinsics: the same maximum, scale, IEEE division,
      round half away from zero, clamp and `NaN` handling, eight values at a time.
    - Attention: each head's keys in contiguous panels of eight keys (before: a 2 KiB stride
      at 512 tokens and a bounds check per vector load in the score loop), each panel serving
      four queries; each head's values copied contiguous, two queries per pass for both head
      widths.
    - Every result is bit-identical (below). NEON keeps `combine` and its per-row loop; it
      compiles for `aarch64` and has still never run on hardware.
  - Speed, e5-small, 116 inputs, one thread, median of 5 rounds after a warm-up (min to max in
    brackets), release as committed (`ulei-infer` and `ulei-garden` at 3, fat LTO, one codegen
    unit, no `-C` flags), one session with ONNX Runtime 1.28.0 at its end. Quiet host: other
    load at most 0.13 vCPU and steal at most 0.2 % during every run:

| Build | HEAD c57435b | E7k | HEAD / ORT | E7k / ORT |
|---|---|---|---|---|
| engine alone (`speed_probe`), glibc | 12.47 s (12.38–13.12) | 9.50 s (9.37–10.03) | 2.61 | 1.99 |
| engine alone, static musl | 11.06 s (10.94–11.18) | 8.54 s (8.39–9.66) | 2.32 | 1.79 |
| helper `ulei-garden-embed`, glibc | 11.90 s (11.60–12.48) | 9.71 s (9.31–10.93) | 2.49 | 2.04 |
| helper, static musl (the shipped build) | 12.01 s (11.74–12.49) | 9.25 s (8.79–9.59) | 2.52 | 1.94 |
| ONNX Runtime 1.28.0 (Python, same ids) | 4.77 s (4.63–4.90) | | 1 | |

  - By length, engine alone on glibc, sum over the bucket's inputs: 4–16 tokens (32 inputs)
    665 → 482 ms (ORT 306; 2.17 → 1.58×), 17–64 (33) 948 → 702 ms (419; 2.26 → 1.68×), 65–192 (49)
    8.72 → 6.85 s (3.33; 2.62 → 2.06×), 512 (2) 2.11 → 1.46 s (0.71; 2.97 → 2.06×).
  - Helper latency per request (median): a query of up to 16 tokens 19.5 → 16.1 ms (static musl;
    glibc 19.5 → 18.1 ms; ORT 9.9 ms), within the 150 ms query target before and after; a
    512-token input 1 040 → 730 ms (static musl; glibc 967 → 739 ms; ORT 354 ms).
  - bge-m3, 76 inputs, engine alone, HEAD and E7k interleaved in 5 passes, one round per process;
    ONNX Runtime 5 rounds after a warm-up in the same session: glibc 92.2 s (90.7–93.9) → 74.1 s
    (71.9–74.8), 2.87 → 2.31×; static musl 84.8 s (84.0–92.8) → 70.2 s (68.8–71.0), 2.64 →
    2.19×; ORT 32.1 s (31.2–34.4). By length (glibc): 4–16 tokens 2.42 → 2.15×, 17–64 2.59 →
    2.12×, 65–511 2.85 → 2.34×, 512 3.42 → 2.46×.
  - Where the time goes after the change (`op_probe`: one int8 layer of each model's shape on
    synthetic data, instrumented timers, median of 7 (e5-small) or 5 (bge-m3) runs, share of the
    layer):

| Shape, tokens | layer time, HEAD → E7k | linear | attention | quantisation | GELU | residual + LayerNorm |
|---|---|---|---|---|---|---|
| e5-small, 16 | 2.16 → 1.35 ms | 86 % | 2 % | 6 % | 3 % | 3 % |
| e5-small, 128 | 14.2 → 10.5 ms | 72 % | 15 % | 6 % | 3 % | 4 % |
| e5-small, 512 | 81.0 → 59.6 ms | 50 % | 40 % | 4 % | 2 % | 3 % |
| bge-m3, 16 | 9.6 → 9.3 ms | 93 % | 2 % | 2 % | 1 % | 2 % |
| bge-m3, 128 | 71.2 → 62.3 ms | 86 % | 8 % | 3 % | 2 % | 2 % |
| bge-m3, 512 | 386 → 290 ms | 72 % | 22 % | 2 % | 1 % | 2 % |

  - The linear layers run at 23 to 31·10⁹ multiply-adds per second (fewest at 16 tokens). By
    instruction count, the integer core (`VPSIGNB`, `VPMADDUBSW`, `VPMADDWD`, `VPADDD` per row,
    quad and eight outputs, three of them on the two vector multiply ports) allows about 20
    multiply-adds per cycle; the clock under this load is not known in the guest, so the kernel's
    efficiency is 60 to 80 % at 2.0 to 2.6 GHz [inferred].
  - Outputs: the 116 probe vectors (AVX2 glibc and static musl, portable glibc), the 664 helper
    vectors (glibc, static musl) and the 76 bge-m3 vectors (glibc, static musl) are
    byte-identical to a build of c57435b; the committed tree builds byte-identical binaries to
    the measured ones. `golden_int8` (e5-small worst 0.999562, bge-m3 worst 0.998485) and
    `golden` (e5-small fp32) give E6b's lines. `fuzz_long` green (1 256 s).
  - Memory (`mem_probe`, anonymous = dirty): the kernel's buffers grow by one head's values
    (64 KiB e5-small, 128 KiB bge-m3 at 512 tokens) and lose the four rows' block sums: e5-small
    10.4 → 10.5 MiB after the 116 inputs (glibc), bge-m3 26.6 → 26.7 MiB after its 76; section 6
    holds.
  - Against the ≤ 1.5× line: not reached. e5-small is at 1.8 to 2.0× (engine) and 1.9 to 2.0×
    (helper), bge-m3 at 2.2 to 2.3×. What the rest is made of: section 5.3, "E7k".
- **E10r result (2026-11-26, four machines rented by the hour, the pilot host for reference):
  the engine on other CPUs.** Binaries of commit 4286ee0 (E7k final, static musl), format-4 weight
  files, one thread, ONNX Runtime 1.28.0 and numpy 2.5.5 from pip (the pilot host's versions; the
  ONNX files downloaded on each machine and equal by SHA-256 to the pilot host's), Ubuntu 24.04,
  one run of 21 to 27 minutes per machine, every machine destroyed afterwards. Report
  `reports/e10r-bitlaunch.md` and raw summary `e10r/results/summary.txt` in the experiment
  directory. Nothing committed to the repository. Every number is **measured** unless marked
  [inferred]. Ratios compare within one machine and session only.
  - Machines (`lscpu`, `free`):

| | nibble-1024 | DigitalOcean c-2 | Vultr HF 1 vCPU | Linode g6-dedicated-2 | pilot host (E7k) |
|---|---|---|---|---|---|
| CPU | Intel Xeon Gold 6150 @ 2.70 GHz (Skylake-SP) | Intel Xeon Platinum 8168 @ 2.70 GHz (Skylake-SP) | "Intel Core Processor (Skylake, IBRS, no TSX)", model masked | AMD EPYC 7713 (Zen 3, Milan) | Intel Xeon (Skylake, IBRS) |
| vCPU | 1 | 2 (dedicated) | 1 | 2 (no SMT siblings) | 3 |
| avx2 / fma | yes / yes | yes / yes | yes / yes | yes / yes | yes / yes |
| avx512f / bw / vl | yes / yes / yes | yes / yes / yes | no / no / no | no | yes |
| avx512_vnni / avx_vnni | no / no | no / no | no / no | no / no | no |
| `sha_ni` | no | no | no | yes (also `vaes`) | no |
| RAM | 961 MiB, no swap | 3 915 MiB, no swap | 955 MiB, 3 GiB swap file (image default) | 3 915 MiB, 496 MiB swap partition | 7.8 GiB |
| virtualisation, kernel | KVM, 6.8.0-117 | KVM, 6.8.0-149 | KVM with Hyper-V enlightenments, 6.8.0-149 | KVM, 6.8.0-149 | KVM, 6.8.0-149 |
| steal during the series | ≤ 0.03 % | ≤ 0.07 % | ≤ 0.16 % | 0.00 % | ≤ 0.2 % |

  The EPYC's guest view: L1d 128 KiB, L2 1 MiB, L3 32 MiB per instance, 2.0 GHz nominal in
  `cpuinfo`. `sha_ni` is from the report's flag list; the summary's flag line lists only the
  flags the driver filters for. **No machine had VNNI, so no VNNI kernel could be tried**, and
  there is no AVX-512 kernel to measure on the two Skylake-SP parts that expose it (flags
  recorded only). The Vultr and Linode machines have AVX2 and no AVX-512.
  - **Bit identity across CPUs (7 of 7 comparisons per machine, on all four rented CPUs, against
    reference vectors made on the pilot host).** Every comparison is byte-identical (`cmp`):
    `speed_probe` AVX2 and portable on e5-small (116 inputs) against the reference vectors; the
    helper on the same 116 texts; the helper on the 664 synthetic texts; `speed_probe` AVX2 and
    portable on bge-m3 (76 inputs) and `mem_probe` on bge-m3 against the bge-m3 reference. That
    includes the CPU without AVX-512 and an AMD part. `ulei-garden-embed verify` gives the same
    content digests everywhere (e5-small `a06d5035…`, bge-m3 `60691050…`). The golden cosines
    follow from byte identity and were not re-run there (no cargo on the machines).
  - Speed, one thread, seconds per round (median). e5-small, 116 inputs: engine and helper one
    warm-up and three timed rounds, ONNX Runtime one warm-up pass and three rounds. bge-m3, 76
    inputs: the engine two rounds in one process after `drop_caches` (round 1 cold, round 2
    warm), portable and ONNX Runtime one timed round each (ONNX Runtime after a warm-up pass):

| | nibble-1024 | c-2 | Vultr HF | g6-dedicated-2 | pilot host, E7k session |
|---|---|---|---|---|---|
| e5 engine, AVX2 | 9.42 | 7.68 | 7.18 (rounds 6.19, 6.27, 7.37, 7.18) | 5.83 | 8.54 |
| e5 engine, portable | 75.66 | 66.15 | 60.02 | 59.86 | not timed |
| e5 helper (static musl) | 9.56 | 7.98 | 6.31 | 5.85 | 9.25 |
| e5 ONNX Runtime | 4.88 | 3.58 | 4.51 | 3.66 | 4.77 |
| e5 engine / ONNX Runtime | 1.93 | 2.15 | 1.59 (1.39 on its best rounds) | 1.59 | 1.79 |
| e5 helper / ONNX Runtime | 1.96 | 2.23 | 1.40 | 1.60 | 1.94 |
| bge-m3 engine, AVX2, round 1 (cold) / round 2 | 71.09 / 69.39 | 61.76 / 60.52 | 57.41 / 48.32 | 47.99 / 47.13 | 70.19 |
| bge-m3 engine, portable (1 round) | 701.3 | 609.8 | 570.3 | 547.0 | not timed |
| bge-m3 ONNX Runtime | OOM-killed | 24.86 | 30.66 (swapping) | 25.80 | 32.12 |
| bge-m3 engine (round 2) / ONNX Runtime | n/a | 2.43 | 1.58 | 1.83 | 2.19 |

  The pilot host's column is the E7k session of 2026-11-25, not re-run (the host was shared). By
  length, e5-small engine / ONNX Runtime (4–16, 17–64, 65–192, 512 tokens): nibble-1024 1.61 /
  1.68 / 1.97 / 1.98; c-2 1.86 / 1.93 / 2.16 / 2.33; Vultr HF 1.39 / 1.41 / 1.66 / 1.38;
  g6-dedicated-2 1.60 / 1.56 / 1.58 / 1.63; pilot host 1.58 / 1.68 / 2.06 / 2.06.
  - **The engine / ONNX Runtime ratio depends on the hardware**: 1.4 to 2.4× over these machines
    (e5-small engine 1.59 to 2.15, helper 1.40 to 2.23, bge-m3 1.58 to 2.43). On the EPYC it is
    flat over the input length (1.56 to 1.63); on the two Skylake-SP Xeons and the pilot host it
    grows with length (c-2 1.86 → 2.33). ONNX Runtime gains more than the engine from the
    dedicated Platinum 8168 (the ratio is highest there); the cause is not measured. The
    absolute engine time also varies 1.6× over the five CPUs (e5-small 5.83 to 9.42 s) for the
    same inputs: a ratio to ONNX Runtime moves with the hardware (section 5.3).
  - Vultr HF's engine rounds drift (6.2 → 7.4 s with 0 % steal; the helper's rounds, run after
    them, are steady at 6.3 s); the cause is not measured. The cold first bge-m3 round costs
    +1.7 s (nibble-1024), +1.2 s (c-2), +9.1 s (Vultr HF) and +0.9 s (EPYC) against the warm one
    (567 major faults on each: the about 340 MiB of the file that the 76 inputs touch).
  - **The portable kernel is 8 to 12× slower than AVX2** on one thread (e5-small 8.0 to 10.3×,
    bge-m3 10.0 to 11.8×, from the medians above; the report's note says 8 to 10× for e5-small
    and 9.9 to 12.6× for bge-m3, and the 12.6 does not come out of the table's numbers).
    **Limitation: a CPU without AVX2 runs the portable kernel and is impractical for indexing
    today** (the 116 e5-small inputs take 60 to 76 s here against 6 to 9 s; one bge-m3 round of
    76 inputs 9 to 12 minutes against about a minute). It is the bit-exact reference, not a
    fallback to ship for x86.
  - **bge-m3 on a 1 GB machine: the product claim.**

| | nibble-1024 (961 MiB, no swap) | Vultr HF (955 MiB, 3 GiB swap) | c-2 (3.9 GiB) | g6-dedicated-2 (3.9 GiB) |
|---|---|---|---|---|
| engine `speed_probe`, AVX2 | runs, both rounds, vectors identical | runs, identical | runs, identical | runs, identical |
| engine peak RSS / of it anonymous (dirty) | 354 MiB / 25.5 MiB | 354 / 25.5 MiB | 354 / 25.5 MiB | 354 / 25.5 MiB |
| `MemAvailable` minimum during the engine run | 665 MiB | 638 MiB | 3 534 MiB | not recorded in the report |
| `mem_probe`: dirty after 76 inputs / after release | 26 168 / 976 KiB (mapping 336 MiB clean) | 26 172 / 980 KiB | 26 172 / 980 KiB | 26 172 / 980 KiB |
| ONNX Runtime bge-m3 | **OOM-killed after 3 s**, in session creation (`anon-rss` 776 560 kB); global OOM, nothing else killed, the machine stayed usable | ran: peak anonymous 709 MiB and 23 MiB in swap, `MemAvailable` down to 25 MiB, 38 278 pages swapped out (about 150 MiB of other processes), 6 392 major faults, 30.66 s | ran: peak anonymous 729 MiB, maxrss 846 MiB | ran: peak anonymous 730 MiB, maxrss 847 MiB, no swap used |

  ONNX Runtime needs about 730 to 780 MiB of anonymous memory for bge-m3 (e5-small: maxrss 256 to
  257 MiB, anonymous 213 to 216 MiB). On the 1 GB machine without swap the engine runs bge-m3
  with 26 MiB of dirty memory and 665 MiB still available, and ONNX Runtime is killed before its
  first inference; with swap (the other 1 GB machine's image ships a swap file) ONNX Runtime
  completes by pushing about 150 MiB of everything else out and leaving 25 MiB available.
  **This is the measurement behind the claim that the engine fits where ONNX Runtime does not.**
  The e5-small helper holds 9.7 MiB dirty after the 116 texts, RSS about 56 MiB, on every
  machine. On the 1 GB machine without swap the page cache could not keep whole weight files
  beside the machine's other use: `verify` of the bge-m3 file re-read 268 MiB from disk on every
  warm run; inference itself needs only the touched pages (about 340 MiB for bge-m3), which
  stayed resident.
  - Start-up and `verify`, medians (e5-small 5 runs, bge-m3 3 runs; cold = `posix_fadvise(DONTNEED)`
    before each run, as at E6c; `verify` as CPU seconds, user + sys, because the sampler's 0.5 s
    poll quantised the wall time):

| | nibble-1024 | c-2 | Vultr HF | g6-dedicated-2 | pilot host (E6c) |
|---|---|---|---|---|---|
| e5 ready, warm / cold | 2.9 / 7.4 ms | 2.5 / 8.7 ms | 2.0 / 5.2 ms | 2.4 / 7.6 ms | 3.3 / 11–12 ms |
| e5 first vector (8 tokens), warm / cold | 28 / 115 ms | 25 / 161 ms | 20 / 83 ms | 25 / 136 ms | |
| bge-m3 ready, warm / cold | 4.5 / 7.8 ms | 3.6 / 10.7 ms | 2.6 / 6.7 ms | 3.7 / 8.3 ms | 3.5–4.4 / 10–12 ms |
| bge-m3 first vector, warm / cold | 230 / 710 ms | 178 / 1 044 ms | 140 / 651 ms | 175 / 816 ms | |
| `verify` e5-small, CPU s, warm / cold | 0.73 / 0.79 | 0.64 / 0.69 | 0.64 / 0.67 | 0.11 / 0.17 | |
| `verify` bge-m3, CPU s, warm / cold | 3.64 / 3.88 | 3.03 / 3.27 | 2.75 / 2.88 | 0.51 / 0.78 | |

  "Ready after start ≤ 100 ms" (section 6) holds on all four machines, warm and cold. Cold
  `verify` read the whole file on every machine. `verify` is about 6 times faster on the EPYC
  (0.11 s against 0.64 to 0.79 s for e5-small, 0.51 s against 2.75 to 3.88 s for bge-m3).
  [Inferred: the digest is SHA-256 and only the EPYC has the `sha_ni` flag; the three Intel
  machines have not. Not tested by a build without the instructions.]
  - Idle: the helper after the 664 synthetic texts (one round 47.7 s on nibble-1024, 39.2 s c-2,
    32.5 s Vultr HF, 29.4 s g6-dedicated-2), then 120 s: 0 voluntary and 0 involuntary context
    switches on every machine; dirty (`Private_Dirty`) 4.0 MiB before and after, RSS 66 to 69
    MiB; the query after the idle took 16 / 12 / 15 / 12 ms.
  - Not done: the helper's speed on bge-m3 and ONNX Runtime's idle behaviour; glibc builds
    (static musl only); `golden_int8` (the cosines follow from the byte identity); bge-m3
    portable and ONNX Runtime have one timed round each.
- **E11m result (2026-11-26, Apple M3 Pro, commit 4286ee0): the first NEON run on hardware and a
  check on real texts.** The owner asked that all of it be fixed here. Report
  `mac-2026-11-26/results.md` in the experiment directory; the local patch beside it,
  `neon-default-local.patch`, makes `Kernel::best()` return `Neon` on `aarch64` and was reverted
  after the run (it is not in the repository). A clean checkout, no patch needed to build or run
  `ulei-infer`; the kit's `SHA256SUMS` 651 of 651 OK. Every number is **measured** unless marked
  [inferred].
  - Hardware and conditions: Apple M3 Pro, 6 performance and 6 efficiency cores, 16 MiB L2 per
    performance cluster, 18 GiB; `FEAT_DotProd` 1, `FEAT_I8MM` 1, `FEAT_BF16` 1; macOS 27.2;
    rustc 1.100.0 (LLVM 23.1.5), host `aarch64-apple-darwin`; release profile (`ulei-infer` at
    opt-level 3, fat LTO, one codegen unit, native target, no `-C` flags; the long fuzz in the
    documented `CARGO_PROFILE_TEST_OPT_LEVEL=3` test profile); Python 3.12, torch 2.15.0,
    transformers 5.24.1 (the golden manifests' versions), numpy 2.5.5; on mains, Low Power Mode
    off. **The machine was not idle**: a work laptop with an endpoint-security process using 11
    to 92 % of one core during the runs, a browser and the window server; load average 2.8 to 4.9
    on 12 cores. During the first timing pass another job (a test suite) ran too; every timing was
    taken twice, with and without it, the passes agree within 1 to 4 %, the tables show the
    second.
  - **NEON is bit-identical on real hardware.**
    - Probe vectors, `neon` and `portable` against the Linux AVX2 reference (`cmp`): e5-small, 116
      inputs, 5 rounds, byte-identical in both and against each other; bge-m3, 76 inputs, 2
      rounds, the same; repeated in three (e5-small) and two (bge-m3) separate runs.
    - Text in (`Encoder::embed_text_with`, NEON) over the 664 synthetic texts equals the Linux
      static-musl helper's vectors byte for byte: tokenizer, prefixes and pooling agree across
      architectures.
    - Golden tests (`--release`, one test thread), both kernels bit-identical: e5-small worst
      pooled cosine 0.999562, median 0.999772; bge-m3 worst 0.998485, median 0.998836 (the
      numbers of sections 4 and 4.1 to the last digit; golden test time 15.0 s portable / 10.2 s
      NEON for e5-small, 172.5 s / 104.7 s for bge-m3).
    - Fuzz, NEON against portable: the default run (3 000 block-sum shapes over both NEON paths
      = 6 000 kernel cases, 1 000 linear layers, quantisation 2 000, attention 300, softmax 3 000,
      GELU and exp strided) equal; `fuzz_long` (406.5 s): **4 000 000 block-sum cases** (2 000 000
      shapes over both paths, SDOT and the widening path forced on a `dotprod` CPU) and
      **200 000 linear-layer cases** (full `f32` output, SDOT), no mismatch.
    - `cargo test -p ulei-infer --release`: 39 passed, 3 ignored. With the local patch and
      `--all-features`: 68 + 1 + 5 + 2 passed, 0 failed, five ignored (`fuzz_long`, run
      separately; the two long `ops` sweeps, which involve no kernel; the two tokenizer parity
      tests, whose reference cases are not in the kit).
  - **What NEON covers.** On `aarch64` NEON implements only the integer block sums of
    `linear_i8`. `attention`, `gelu`, `quantize_rows` and softmax have no NEON variant and run the
    portable code; their long fuzz cases (attention 20 000, quantisation 200 000, softmax 200 000,
    GELU and `exp` over every `f32`) passed but check the portable code against its reference
    loop only and say nothing about NEON. Attention is 46 % of a NEON layer at 512 tokens (17 %
    at 128). **`Kernel::available()` is true for `Neon` on every `aarch64`, but `Kernel::best()`
    returns AVX2 or portable and never selects NEON**: without the patch every test that names no
    kernel (encoder unit tests, the fp32 golden comparison) runs `portable` on the Mac.
  - Speed, one thread, seconds per round (sum of per-input milliseconds as `speed_probe` prints
    them), pass 2; PyTorch fp32 is `AutoModel`, eager, `torch.set_num_threads(1)`,
    `inference_mode`, batch 1, fed the probe's token ids, pooling as in the weight file,
    L2-normalised (process user time not above wall time, so one thread):

| | e5-small, 116 inputs | bge-m3, 76 inputs |
|---|---|---|
| engine NEON | 7.25 (5 rounds, 7.13–7.42) | 56.56 (2 rounds, 55.71–57.42) |
| engine portable | 19.55 (5 rounds, 19.29–20.02) | 168.09 (2 rounds, 168.06–168.11) |
| PyTorch fp32, 1 thread | 1.19 (5 rounds, 1.09–1.53) | 8.74 (2 rounds, 7.64–9.84) |
| pass 1 (with the other job): NEON / portable / PyTorch | 7.12 / 19.61 / 1.22 | 57.03 / 172.03 / 8.16 |

  The PyTorch vectors against the reference: e5-small min cosine 0.999563, bge-m3 0.998112 (the
  int8 against fp32 gap). Milliseconds per input by length (median over the inputs of each
  input's median over rounds; the probe has no inputs of 193 to 511 tokens; first input of round
  0, cold: e5-small 34 ms, bge-m3 404 ms):

| e5-small, tokens (inputs) | NEON | portable | PyTorch fp32 | portable / NEON | PyTorch / NEON |
|---|---|---|---|---|---|
| ≤ 16 (32) | 9.9 | 31.2 | 4.2 | 3.14 | 0.43 |
| 17–64 (33) | 12.7 | 40.3 | 4.4 | 3.17 | 0.35 |
| 65–192 (49) | 103.4 | 286.6 | 14.7 | 2.77 | 0.14 |
| 512 (2) | 616.9 | 1 353.4 | 61.6 | 2.19 | 0.10 |

| bge-m3, tokens (inputs) | NEON | portable | PyTorch fp32 | portable / NEON | PyTorch / NEON |
|---|---|---|---|---|---|
| ≤ 16 (27) | 102.0 | 303.6 | 53.1 | 2.98 | 0.52 |
| 17–64 (12) | 155.9 | 490.6 | 55.2 | 3.15 | 0.35 |
| 65–192 (35) | 1 173.4 | 3 581.0 | 137.6 | 3.05 | 0.12 |
| 512 (2) | 5 615.9 | 15 330.1 | 475.3 | 2.73 | 0.08 |

  - NEON is 2.2 to 3.2× faster than `portable` on this Mac; the gain shrinks with length because
    attention stays portable.
  - **Single-thread PyTorch fp32 is 2 to 12× faster than the int8 NEON engine on this Mac**
    (0.43 down to 0.08 of the engine's time per input). The cause is [inferred]: macOS PyTorch
    runs fp32 matrix products through Accelerate, which uses the AMX matrix unit; not verified.
    **ONNX Runtime was not timed on the Mac**, so no ratio to it exists for Apple Silicon.
  - Where the time goes (`op_probe 384 1536 12 16,64,128,512 15 KERNEL`, one e5-small-shaped
    layer, median of 15, milliseconds per layer; the last column is the total times 12 layers):

| tokens | kernel | 4 linear | attention | GELU | quantise ×4 | LN + residual | total | × 12 |
|---|---|---|---|---|---|---|---|---|
| 16 | NEON | 0.82 | 0.03 | 0.03 | 0.02 | 0.02 | 0.92 | 11 |
| 16 | portable | 2.77 | 0.03 | 0.03 | 0.02 | 0.02 | 2.87 | 34 |
| 64 | NEON | 3.34 | 0.38 | 0.12 | 0.06 | 0.09 | 3.99 | 48 |
| 64 | portable | 11.07 | 0.40 | 0.12 | 0.06 | 0.09 | 11.74 | 141 |
| 128 | NEON | 6.70 | 1.45 | 0.24 | 0.12 | 0.18 | 8.69 | 104 |
| 128 | portable | 21.80 | 1.41 | 0.23 | 0.12 | 0.17 | 23.74 | 285 |
| 512 | NEON | 26.34 | 24.59 | 0.94 | 0.48 | 0.72 | 53.08 | 637 |
| 512 | portable | 88.04 | 24.38 | 0.93 | 0.48 | 0.71 | 114.54 | 1 375 |

  The × 12 column matches `speed_probe` (128 tokens 104 against 103 ms, 512 tokens 637 against
  617 ms). NEON speeds up the linear layers 3.3 to 3.4×, to about 34·10⁹ multiply-adds per
  second at every length against about 10·10⁹ portable [inferred from the table]; that is
  roughly 13 % of one P-core's `SDOT` peak if it issues four 128-bit `SDOT` per cycle [inferred;
  the issue rate is an assumption].
  - Memory, peak RSS (`/usr/bin/time -l`): e5-small 51 478 528 bytes (49 MiB) for both kernels;
    bge-m3 356 712 448 (340 MiB) NEON and 353 796 096 (337 MiB) portable; the PyTorch probe, its
    Python runtime included, 510 394 368 (487 MiB) and 1 652 310 016 (1.54 GiB). RSS counts the
    touched mapped pages; most of each file (127 MB and 603 MB) is the token table, of which a
    probe touches few rows [inferred].
  - **Workspace on macOS** (`cargo check --workspace --all-targets --exclude xtask
    --keep-going`; not investigated further): `ulei-infer` (all features: builds and runs
    unchanged, no warnings), `ulei-contracts`, `ulei-hive`, `ulei-glue` and
    `ulei-connector-mcp-example` build. `ulei-core` fails through the `landlock` crate
    (`libc::prctl`, `PR_SET_NO_NEW_PRIVS`, `O_PATH`, `SYS_landlock_*`). The other failures are
    `rustix` items macOS lacks: `sockopt::socket_peercred` (`SO_PEERCRED`) in the garden's,
    memory's and engine's `serve`, in `runtime-adapters` and in `channels`' C6 client, and the
    socket flags `SocketFlags::CLOEXEC` and `NONBLOCK`, `SendFlags::NOSIGNAL` and
    `RecvFlags::CMSG_CLOEXEC` in the engine's gateway, `channels`, `runtime-adapters` and
    `connector-test`. `ulei-garden --features native`, the one user of `ulei-infer`, fails only on
    `socket_peercred`.
  - **Real texts (local, aggregates only).** The corpus is the owner's local notes and own typed
    messages; nothing else about it is recorded here. Paragraphs capped at 400 tokens (e5
    tokenizer; longer ones split at sentence ends, a few single sentences above the cap kept whole
    and truncated at 512 by both pipelines), lines under 40 characters dropped, exact duplicates
    removed: **4 671 passages**. Language by Cyrillic share of letters (ru ≥ 0.8, en ≤ 0.2,
    otherwise mixed): ru 1 960, mixed 2 168, en 540, other 3. Length: ≤ 64 tokens 1 754, 65–192
    1 500, 193–400 1 281, > 400 136; mean 153 tokens. Two proxy query sets of 1 000, random
    samples: "first" (the first sentence of a passage of at least two sentences; ru 441, mixed 524,
    en 35) and "mid" (a random inner sentence of a passage of at least three sentences; ru 300,
    mixed 597, en 103); the relevant document is the source passage, and the query text lies
    inside it. fp32 is PyTorch `AutoModel` with the HF tokenizer, pooling and prefixes as in the
    weight file's header; int8 is `Encoder::embed_text_with`, NEON, through a throwaway example
    that is not committed. Retrieval: each engine's queries against its own passages, cosine over
    all 4 671 passages; the 95 % interval is a paired bootstrap over queries (2 000 resamples)
    of the mean int8 − fp32. Harness check on synthetic data first: the harness's fp32 against the
    kit's PyTorch dumps, cosine 1.000000 on all 16 golden cases (e5-small max abs diff 2.2e-7,
    bge-m3 3.6e-7); the engine's text-in vectors on the golden texts min 0.999563 / median
    0.999772 (e5-small) and 0.998485 / 0.998836 (bge-m3); the 664 synthetic vectors
    byte-identical to the Linux ones.
  - **e5-small on real texts.** Pooled cosine int8 against fp32, same text:

| set | n | min | p1 | median |
|---|---|---|---|---|
| passages, all | 4 671 | 0.999632 | 0.999731 | 0.999814 |
| queries "first" | 1 000 | 0.999448 | 0.999701 | 0.999811 |
| queries "mid" | 1 000 | 0.999666 | 0.999732 | 0.999804 |

  Passages by language and by length have min 0.999632 to 0.999745 and median 0.999788 to
  0.999817. **0 of 6 671 texts are below 0.999**, e5-small's golden per-case bound (lowest
  0.999448). Retrieval, overall rows (1 000 queries over 4 671 passages):

| model, queries | metric | fp32 | int8 | int8 − fp32 | 95 % interval |
|---|---|---|---|---|---|
| e5-small, first | R@1 | 0.8310 | 0.8360 | +0.0050 | [+0.0010, +0.0100] |
| e5-small, first | R@3 | 0.9010 | 0.9010 | +0.0000 | [−0.0050, +0.0060] |
| e5-small, first | R@10 | 0.9380 | 0.9370 | −0.0010 | [−0.0050, +0.0020] |
| e5-small, first | MRR | 0.8710 | 0.8742 | +0.0032 | [+0.0009, +0.0057] |
| e5-small, mid | R@1 | 0.5920 | 0.6000 | +0.0080 | [+0.0010, +0.0150] |
| e5-small, mid | R@3 | 0.7250 | 0.7280 | +0.0030 | [+0.0000, +0.0070] |
| e5-small, mid | R@10 | 0.8030 | 0.7980 | −0.0050 | [−0.0120, +0.0010] |
| e5-small, mid | MRR | 0.6713 | 0.6759 | +0.0046 | [+0.0011, +0.0084] |
| bge-m3, first | R@1 | 0.9070 | 0.9070 | +0.0000 | [−0.0050, +0.0050] |
| bge-m3, first | R@3 | 0.9540 | 0.9530 | −0.0010 | [−0.0040, +0.0020] |
| bge-m3, first | R@10 | 0.9740 | 0.9750 | +0.0010 | [−0.0020, +0.0040] |
| bge-m3, first | MRR | 0.9327 | 0.9331 | +0.0004 | [−0.0023, +0.0032] |
| bge-m3, mid | R@1 | 0.5550 | 0.5540 | −0.0010 | [−0.0100, +0.0080] |
| bge-m3, mid | R@3 | 0.7170 | 0.7170 | +0.0000 | [−0.0050, +0.0050] |
| bge-m3, mid | R@10 | 0.8170 | 0.8200 | +0.0030 | [−0.0030, +0.0090] |
| bge-m3, mid | MRR | 0.6514 | 0.6507 | −0.0007 | [−0.0055, +0.0039] |

  - e5-small: top-10 overlap (mean Jaccard) 0.9193 for "first" (min 0.54) and 0.9151 for "mid"
    (min 0.54); top-1 differs on 1.30 % (13 of 1 000) and 2.90 % (29) of queries. Counted by
    argmax, one exact score tie being counted differently, the flips are 12 ("first": 5 involve
    the relevant passage, all 5 with int8 right) and 29 ("mid": 12 involve it, 10 with int8 right
    and 2 with fp32 right); the rest are swaps between two wrong passages. No recall loss at 95 %
    confidence overall: int8 is slightly ahead on R@1 (+0.5 and +0.8 points, the intervals exclude
    0) and on MRR; R@10's intervals contain 0.
  - **bge-m3 on real texts.** Pooled cosine int8 against fp32:

| set | n | min | p1 | median |
|---|---|---|---|---|
| passages, all | 4 671 | 0.995676 | 0.997563 | 0.998556 |
| queries "first" | 1 000 | 0.996460 | 0.998023 | 0.998755 |
| queries "mid" | 1 000 | 0.996859 | 0.997729 | 0.998789 |

  By language the passages' minima are 0.995676 (mixed), 0.995861 (en) and 0.996042 (ru); by
  length the lowest minimum is 0.995676 (193–400 tokens). **14 of the 6 671 texts are below 0.997,
  the golden test's bound (11 of 4 671 passages: ru 5, mixed 5, en 1; 3 of 2 000 queries);
  the lowest is 0.995676.** 282 passages are below 0.998. The median over all 6 671 texts is
  0.998629, above the median bound of 0.998. So on real input 0.2 % of the texts fall below the
  minimum bound while the median holds and the overall retrieval is unchanged; see open
  question 7. The bit-identical result does not depend on this: the same 14 texts score the same
  on AVX2. Retrieval: top-10 overlap 0.9093 ("first", min 0.67) and 0.8971 ("mid", min 0.54);
  top-1 differs on 1.20 % (12 of 1 000) and 5.80 % (58). Of the 58 "mid" flips 21 involve the
  relevant passage (10 int8 right, 11 fp32 right), and 17 are swaps between two passages with
  cosine at least 0.98 to each other (near-duplicates). The 17.48 % top-1 change on the English
  "mid" queries is 18 queries, only 2 of which involve the relevant passage; the swapped pairs
  have a median cosine of 0.997 to each other (near-identical short messages). For "first": 12
  flips, 6 involving the relevant passage (3 each way).
  - **Subgroups, and why not to read much into them.** The report gives each model, query set,
    language group (3) and length group (4) separately: about 200 comparisons in all (2 models
    × 2 query sets × 7 groups × 4 metrics), of which about 10 would exclude 0 at 95 % by chance
    alone, and no correction for multiple comparisons was applied. The ones that exclude 0 point
    both ways: against int8, e5-small ru "mid" R@10 −1.7 points and bge-m3 ru "mid" R@1 −1.3
    points and MRR −0.9 points; for int8, e5-small R@1 in the 193–400-token group (+1.5 points
    "first", +1.2 "mid") and bge-m3 en "mid" MRR (+1.3 points). No consistent sign that int8
    ranks worse than fp32 on these texts. **A thin effect on Russian "mid" queries for bge-m3 is
    the one item worth re-checking on a larger query set** (300 queries in the group, its R@1
    interval about 2.3 points wide).
  - Throughput on this corpus, wall time including model load, informational: 8 single-thread
    engine processes against PyTorch with 8 threads at batch 32; e5-small engine 108 s and
    PyTorch 61 s for the 4 671 passages, bge-m3 1 233 s and 501 s. The 8 processes spread over
    the 6 + 6 cores, so it is not a per-core comparison.
  - What E11m settles and what it does not. The "no hardware, no kernel" rule of section 5 is
    met for the Apple M3 Pro (bit-equality, golden and probe vectors). Still untested: Linux
    `aarch64` (Graviton, Ampere), an `aarch64` CPU without `dotprod` running natively (only the
    forced widening path ran here), `i8mm`. The M3 Pro reports `FEAT_I8MM` 1 (open question 4).
    The owner's decision on enabling NEON is open question 17 (resolved); the rest of the Apple
    work is deferred (section 5.4).
- **Owner's decisions and open items after E10r and E11m (2026-11-26).** Recorded where they
  belong: the platform statement in section 1 ("Target platforms"); the backlog "Apple Silicon,
  after the release" in section 5.4; the observation that a ratio to ONNX Runtime depends on the
  hardware in section 5.3 and in the notes of section 6; open question 17 (NEON the default on
  `aarch64`, resolved) and the updated open questions 4 and 7 (the bge-m3 bound for real inputs
  is a proposal the owner has not decided).

### 4.1 bge-m3 through E1 to E4 (2026-11-25, pilot host)

Measured on the pilot host (kernel 6.8.0-149) with another job on it (1 to 1.6 vCPU), on the code of the e5-small
results above. **No engine or converter change was needed**: `bert::Config` reads positions from 2
(`pad_token_id + 1`), eps 1e-5, 24 layers, 16 heads, FFN 4096 and one token type from `config.json`; the pooling
(CLS) comes from the dumps' manifest and the file header.

- **Checkpoint.** `pytorch_model.bin` (SHA-256 `b5e0ce34…6aad38`) was loaded with `weights_only=True` only and
  written as `model.safetensors` (SHA-256 `993b2248…e38e7e`); all 391 tensors are equal after the round trip.
- **E0.** Dumps of the 16 e5-small cases without prefixes, every layer of every case (178 MB).
- **E1.**
  - Pooled vectors: 1 − cos ≤ 1.6·10⁻¹² on all 16 cases.
  - Layers: 12 of 16 cases stay within 1e-4. The other 4 do not, from layer 11 on: worst 8.9·10⁻⁴ (512 tokens,
    layer 19).
  - The bound sits below PyTorch fp32's own error at this depth. On 6 cases against a float64 forward pass, PyTorch
    fp32 is off by up to 1.0·10⁻³ and the Rust path by up to 7.0·10⁻⁴, closer at every layer.
  - The error is flat at about 1e-5 through layer 9, then grows to 2·10⁻⁴ – 9·10⁻⁴; hidden states reach |x| = 30.
  - The bound for 24 layers (a float64 reference, or 1e-3) is the owner's call. The test is unchanged and fails on
    those 4 cases.
- **E3.**
  - Token order: e5-small and bge-m3 map all 250 002 pieces to the same ids. The order built the same way from
    bge-m3's tokenizer is the e5 order's first 250 002 entries (the e5 table has 35 more, unseen rows).
  - Weight file (B = 32): 602 605 520 bytes (574.7 MiB) against "≤ 580 MB", over in 10⁶ bytes and under in MiB
    (open question 9).
    - 32 MiB of it are the 8 194 fp32 position rows, of which 514 are reachable at 512 tokens. Writing only those
      would give 571.0·10⁶ bytes [inferred]; not done.
    - Conversion 25 s, peak RSS 2.7 GiB.
  - CLS cosine of the Rust int8 path (AVX2) against PyTorch fp32:

| Set | Min | Median | Below 0.999 | Below 0.998 |
|---|---|---|---|---|
| 16 golden cases | 0.99848 | 0.99884 | 10 | 0 |
| the simulation's 72 texts | 0.99783 | 0.99874 | 45 | 1 |
| same 72, simulation B = 32 | 0.99799 | 0.99872 | 47 | 2 |
| — of them 12 of 512 tokens (Rust) | 0.99783 | 0.99812 | 12 | 1 |
| 664 synthetic texts, no prefixes (Rust) | 0.99808 | 0.99894 | 361 | 0 |

  - Per text, Rust and the simulation's B = 32 differ by at most ±1.5·10⁻⁴: within the simulation's ±3·10⁻⁴
    jitter of section 3.
  - The proposal of open question 7 (min ≥ 0.997, median ≥ 0.998) holds on every set; 0.999 on every text does
    not. The owner took the proposal (open question 7, resolved).
  - Block weight scales would add about 0.0008 at the minimum, if the simulation carries over [inferred]. They are
    needed only for a bound above about 0.998; not built.
  - The AVX2 and portable kernels give bit-identical vectors.
  - The per-linear check against the simulation was not run (no bge-m3 dumps of it).
  - Retrieval (144 documents, 340 queries, the protocol of the e5-small recall half): fp32 R@3 92.06, MRR 85.64.
    Rust int8: ΔR@3 +0.29 [+0.00, +0.88], ΔMRR +0.12 [−0.40, +0.66].
- **E2 on the file.** The file's tokenizer gives bge-m3's `AutoTokenizer` ids on the 16 golden cases and the 664
  synthetic texts, with and without e5 prefixes (0 mismatching texts). Text in gives vectors byte-identical to
  ids in (76 inputs).
- **E4.** Release build, `ulei-infer` at opt-level 3, text in:

| After | RSS | Anonymous | Clean, weight file | Peak anonymous while embedding |
|---|---|---|---|---|
| 1 input | 298.8 MiB | 1.4 MiB | 294.8 MiB | 1.4 MiB |
| 16 golden cases | 330.3 MiB | 5.0 MiB | 322.7 MiB | 21.3 MiB (512-token inputs) |
| + 60 texts (5 914 tokens) | 345.7 MiB | 7.2 MiB | 335.9 MiB | 7.2 MiB |
| ONNX Runtime helper (ADR-0091 section 9.2) | 891 MB | all | | |

  - Against section 6: dirty memory meets "≤ 150 MB".
  - Clean memory, 335.9 MiB = 352.2·10⁶ bytes against "≤ 350 MB": under in MiB, over in 10⁶ bytes (open question
    9). The linear weights alone are 288 MiB of it, needed by every input. The whole file, 575 MiB, is the clean
    worst case [inferred].
  - Start-up with a warm page cache: bound in 4.7 to 8.0 ms, which meets "≤ 100 ms". The first vector of an
    8-token query is out 180 to 201 ms after spawn. With the file evicted: bound in 12 to 17 ms, first vector
    1.4 s. The ONNX Runtime helper takes 25.3 s to load.
- **Speed, under load, informational.** One thread, one pass over 16 golden cases and 60 texts:

| Tokens | Rust | ONNX Runtime 1.28.0 | Ratio |
|---|---|---|---|
| 4–16 | 191 ms | 94 ms | 2.0 |
| 512 | 9.4 s | 3.7 s | 2.6 |
| in total | 88.5 s | 36.4 s | 2.4 |

  - The two runs were not under the same load, so the ratios are rough.
  - Where the time goes: int8 linear 80 % (92 % up to 64 tokens), attention 13 % (31 % at 512 tokens),
    activation quantisation 4 %.
  - The time per token is 14 to 19 ms at every length. One layer's int8 weights (12 MiB) exceed a vCPU's 4 MiB of
    L2, so they are streamed once per token row [inferred].
  - That makes several rows per pass (section 5.3 (b)) the first kernel lever for bge-m3. Not done here.

### 4.2 bge-m3 against e5-small on the garden (2026-12-02, measurement only)

Neither the engine nor the helper changed: the release helper converts and serves bge-m3 as it does e5-small.
`ci/encoder_model.py weights bge OUT HELPER PYTHON` builds the weight file for a host (runbook garden-service step
5.1.1). The live garden was not switched. Measured on an hourly 4 vCPU Xeon Gold 6150 (2.7 GHz, 7.9 GiB) rented
for the run and destroyed after it. The data was a read-only copy of the pilot host's garden: 22 136 facts,
22 131 passages, 21 680 of them current. The gold set had 56 garden questions. Release build of a6b955a; one
process at a time unless stated.

- **Calibration.** The live garden on the pilot host answers the 56 gold searches at p50 190 / p95 295 ms. The
  rented host answers them at 150 / 192 ms with the same e5-small file. The pilot host is about 1.3× (p50) to
  1.5× (p95) slower. Helper-only timings taken on the pilot host inside a cgroup capped at 0.5 CPU (nice 19) are
  upper bounds; they are marked "capped".
- **bge-m3's file** came out at content digest `6362c964…` instead of the pinned `60691050…`. The safetensors step
  (torch 2.15.0+cpu, safetensors 0.8.0) wrote `bf065381…` instead of `993b2248…` (section 4.1). The tensors are the
  same; the identity differs.

| | e5-small | bge-m3 |
|---|---|---|
| Weight file | 127 294 800 B (121.4 MiB) | 602 605 584 B (574.7 MiB) |
| Dimension; vector bytes per fact | 384; 1 536 | 1 024; 4 096 |
| Helper RSS after the queries (anonymous) | 55 MB (1.4 MB) | 356 MB (4.7 MB) |
| Daemon anonymous RSS with the resident matrix | 75 MB | 182 MB |
| Query, 31 characters avg, helper only, avg / p95 | 15.8 / 20.3 ms | 144.9 / 190.7 ms |
| Query, 594 characters avg, helper only, avg / p95 | 176.7 / 204.7 ms | 1 946 / 2 189 ms |
| Same, pilot host, capped: short; long | 38 / 82 ms; 405 / 508 ms | 341 / 461 ms; 4 425 / 5 696 ms |
| `search`, short; long, avg / p95 | 150 / 187 ms; 635 / 771 ms | 324 / 386 ms; 2 362 / 2 670 ms |
| `pointers`, short; long, avg / p95 | 41 / 63 ms; 521 / 635 ms | 207 / 268 ms; 2 236 / 2 524 ms |
| Indexing, one process, per 1 000 passages | 42.8 s | 471.8 s |
| Dense only: R@3 / MRR@3 / R@10 | 0.357 / 0.253 / 0.607 | 0.393 / 0.268 / 0.643 |
| Hybrid `search` (k 3): R@3 / MRR | 0.607 / 0.461 | 0.607 / 0.473 |

- **Quality.** On this gold set bge-m3 adds 2 dense-only hits of 56 and none in the hybrid result. On the same
  56 questions the live hybrid gives the same 0.607 / 0.461 as the copy.
- **Speed and the turn's budget.** bge-m3 is about 9× e5-small on a short query and 11× on a long one or on a
  passage. A long query takes 2 s on the rented host and 4.4 to 8.6 s capped on the pilot host, near the query
  lane's `CALL_DEADLINE` of 5 s (section 9). It does not fit `garden.pointers_deadline_ms` (500 ms) for owner
  messages. Re-embedding the copy would take about 2.9 h of one core on the rented host and 3.8 to 4.4 h on the
  pilot host. e5-small takes about 16 min.
- **Long queries, the lexical side.** In the same runs, a lexical-only `search` of a 600-character message took
  345 ms avg on the rented host, more than e5-small's embedding of it (177 ms). For e5-small, the lexical side is
  most of a long query's time.
- **Cosine thresholds.** Neither model separates relevant from irrelevant facts by an absolute cosine. A relevant
  fact is the dense top 1 for 10 of the 56 questions with either model. e5-small's scores sit in 0.72 to 0.92:
  - the best relevant fact per question has p05 0.816 and p50 0.851;
  - the best irrelevant fact has p05 0.841 and p50 0.871;
  - top 1 of questions the garden cannot answer has p05 0.830 and p50 0.854.
  - A cut at 0.80 keeps 98 % of the questions' relevant facts but leaves a median of 2 200 irrelevant facts above
    it. A cut at 0.85 loses 45 % of them and still leaves 15.

  bge-m3 spreads the scores lower and wider:
  - the best relevant fact has p05 0.471, p50 0.587 and max 0.768;
  - the best irrelevant fact has p50 0.631.
  - A cut at 0.80 drops every relevant fact. 0.45 keeps 96 % of them and leaves a median of 628 irrelevant facts
    above it.

  A relative cut (keep what is within δ of top 1) does no better: e5-small needs δ 0.08 and bge-m3 more than 0.08
  to keep every relevant fact. The hybrid's RRF and the pointer gate rank instead; a threshold could only be a
  model-specific noise floor (e5-small about 0.80, bge-m3 about 0.45), not a relevance test.
- **Query shaping for long messages** (embed a selection of the message, keep the full message on the lexical
  side). Every gold question was padded with everyday chat before and after it to about 600 characters. Variants:
  punctuated (P), and the same text with the punctuation stripped (U). The dense side got one of:
  - the full message;
  - its head cut to 64 tokens;
  - IDF selection, sentences: the best sentence by the sum of its terms' IDF in the garden's own FTS5 vocabulary,
    plus the second best when the union fits 64 tokens. A sentence over 20 words, or a text without punctuation,
    falls back to windows of 14 words with stride 7;
  - IDF selection over windows only;
  - the bare gold question (oracle: the bound of any selection).

  Hybrid `search` on the rented host, R@3 / MRR, `search` avg in ms:

| Dense side | e5-small P | e5-small U | bge-m3 P | bge-m3 U |
|---|---|---|---|---|
| none (lexical only) | 0.071 / 0.042, 348 | 0.071 / 0.042, 344 | 0.071 / 0.042, 351 | 0.071 / 0.042, 337 |
| full message | 0.071 / 0.051, 601 | 0.054 / 0.033, 522 | 0.214 / 0.131, 2 419 | 0.179 / 0.104, 2 121 |
| head, 64 tokens | 0.054 / 0.033, 426 | 0.071 / 0.027, 432 | 0.036 / 0.012, 1 131 | 0.036 / 0.015, 1 107 |
| IDF, sentences | 0.036 / 0.015, 395 | 0.054 / 0.024, 431 | 0.036 / 0.012, 800 | 0.196 / 0.110, 829 |
| IDF, windows | 0.107 / 0.057, 421 | 0.054 / 0.024, 423 | 0.143 / 0.077, 910 | 0.196 / 0.110, 836 |
| oracle: the bare question | 0.393 / 0.271, 377 | 0.393 / 0.271, 379 | 0.464 / 0.312, 612 | 0.464 / 0.312, 612 |
| (the bare question on both sides) | 0.607 / 0.461 | | 0.607 / 0.473 | |

  - Padding alone takes the hybrid from 0.607 to 0.07 with e5-small and to 0.21 with bge-m3.
  - Summed IDF picks the filler. In this garden the question's words are common ("address" is in 485 of 44 743
    rows), and a chat sentence with one rare everyday word outscores a short question. The selection kept 14 % of
    the question's terms (P, sentences) and 33 % (windows). Windows beat sentences because a short question
    sentence cannot win a sum against a longer one.
  - On unpunctuated text the sentence splitter falls back to windows on every message (U sentences = U windows).
  - The oracle shows the bound: a selection that found the question would recover 0.39 (e5-small) or 0.46
    (bge-m3). The rest of the loss is the lexical side's, run on the full message.
  - The selection costs 0.7 to 0.8 ms per message (Python).
  - Embedding at most 64 tokens takes e5-small 84 to 180 ms avg capped on the pilot host. Even so, the hybrid
    `search` of a shaped long message, about 400 ms on the rented host, nears 500 ms on the pilot host. The
    lexical side over the full message takes about 345 ms of it.
