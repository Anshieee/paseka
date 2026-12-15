# Encoder engine: where the remaining speed is

Archived: a log of measurements of November and December 2026, not updated; nothing here is
planned; ADR-0087 section 5 holds the design.

ADR-0087 section 5.3. Section numbers in the text are those of [ADR-0087](../adr/0087-encoder-engine.md).

### 5.3 Where the remaining speed is

**Estimates of the architect (2026-11-25), not measurements.** Starting point: the E5 follow-up
of section 4, e5-small at 2.84× ONNX Runtime on the pilot host, one thread; int8 linear 61 %,
attention 25 % (scores 11 %, softmax 9 %, weighted sum 5 %), activation quantisation 7 %.

- **Linear layers (61 %).**
  - (a) The cost of the activation block scales. B = 32 is exactly one AVX2 register, so every
    32 bytes the kernel converts the integer block sum to `f32`, multiplies it by the block's
    scale and adds it (section 3). This overhead may be comparable to the integer multiply
    itself. ONNX Runtime has one scale per tensor and does no such work. Ways out: B = 64 halves
    it (bge-m3 min pooled cosine 0.99799 → 0.99707, section 3); or reduce a row's blocks to a
    common scale with integer multipliers and convert to `f32` once per row (changes outputs and
    needs a new simulation).
  - (b) Several token rows per pass over the weights: moderate for e5-small (an FFN matrix,
    590 KB, fits L2), necessary for bge-m3 (4 MB does not).
  - (c) AVX-512BW: expected 1.3 to 1.5× on the linear layers on this Skylake.
  - (d) VNNI / SDOT: three instructions become one. A matter of hardware, not code.
- **Attention (25 %, half the time at 512 tokens).**
  - A vectorised `exp` in softmax: 9 % is spent in `libm` `expf`; it also removes the
    dependence of the vectors on the C library.
  - Scores Q·Kᵀ in `f32` (11 %): the rule "portable and AVX2 bit-identical" forbids FMA. A
    possible relaxation is bit-equality for the integer part only and a tolerance for the
    floats. That is a decision of method, to be taken only after the gain is measured.
- **Wall time, not the ratio to ONNX Runtime:** threads for batch indexing (section 5,
  "Threads"); grouping texts by length.
- **Order.** Profile first. If the `f32` combination of the blocks is a third or more of the
  linear time, the scale scheme is revisited first; otherwise AVX-512BW and several rows per
  pass.
- **Expectation:** about 1.8 to 2× ONNX Runtime on this host after the `exp`, AVX-512BW and the
  block work; 1.5× without VNNI is not expected.
- **Decision:** e5-small is not pushed further now beyond the profile and the `exp`. The kernel
  layout is revisited at bge-m3, whose matrices do not fit the cache.

**Measured afterwards (2026-11-25, pilot host, kernel 6.8.0-149), kept apart from the estimates
above.**

- **Profile.** `perf` sampling on `cpu-clock` at 4 kHz (the KVM guest has no hardware PMU, so no
  `cycles`), a build with line tables of the same code, samples attributed by source line. Share
  of all samples on the 116 probe inputs (two 512-token inputs in brackets):

| Part | Share |
|---|---|
| int8 linear | 58 % (35 %) |
| — integer multiply-accumulate (`VPABSB`, `VPSIGNB`, `VPMADDUBSW`, `VPMADDWD`, `VPADDD`, loads) | 32 % (21 %) |
| — per block: `i32` sums stored, converted to `f32`, scaled, added | 10 % (7 %) |
| — per block loop, weight tile packing, driver | 12 % (5 %) |
| — per row: weight scale, bias, call | 4 % (3 %) |
| attention: scores / softmax (`libm` `expf` 5.5 %, the rest 3.3 %) / weighted sum | 9 / 9 / 5 % (23 / 17 / 10 %) |
| activation quantisation | 7.5 % (4.6 %) |
| `libc` memset and memmove (zeroing new buffers) | 4 % (3 %) |
| LayerNorm, GELU | 2 %, 2 % |

- **Bound on the per-block `f32` work.** A build that keeps one integer sum per row and output and
  combines once per row (wrong outputs, timing only, not committed) runs the 116 inputs in
  11.12 s instead of 13.44 s: **at most 30 % of the linear time** (36 % at 512 tokens; the
  sampling alone gives 18 %). Below a third overall, so by the order rule above **AVX-512BW and
  several rows per pass come first**. At 512 tokens alone the bound is just over a third; left
  to the architect.
- **The `exp`: done** (section 3, "Softmax of the int8 path"). Softmax 8.7 % → 4.9 % of the time
  (16.9 % → 7.8 % at 512 tokens), no `libm` call left in the int8 path. Golden min pooled cosine
  0.999562, unchanged. Speed in one session, three alternating passes per build against ONNX
  Runtime 1.28.0, release build as committed:

| Tokens (inputs) | before | own `exp` | ONNX Runtime 1.28.0 | before / ORT | own `exp` / ORT |
|---|---|---|---|---|---|
| 4–16 (32) | 19.8 ms | 21.1 ms | 11.7 ms | 1.69 | 1.80 |
| 17–64 (33) | 24.0 ms | 25.6 ms | 13.6 ms | 1.77 | 1.89 |
| 65–192 (49) | 173 ms | 176 ms | 69.7 ms | 2.48 | 2.52 |
| 512 (2) | 1 114 ms | 1 061 ms | 408 ms | 2.73 | 2.60 |
| all 116, per round | 12.70 s | 12.75 s | 5.30 s | 2.40 | 2.41 |

  - In total the change is lost in the noise, −5 % at 512 tokens, +6 % on short inputs.
  - With LLVM's `-x86-branches-within-32B-boundaries` on both builds (the JCC-erratum diagnostic of
    section 4, not a proposal) the same change is −7 % in total, −15 % at 512 tokens and −2 to
    −4 % on short inputs. The short-input loss above is code placement [inferred].
  - This session's ORT ratio for the build before the change is 2.40, against 2.84 in the E5
    follow-up's session: ORT measured 5.30 s against 4.64 s then, the engine 12.7 s against 13.2 s.
    Ratios compare within one session only.
- **glibc and musl.** The probe built for `x86_64-unknown-linux-musl` writes the 116 vectors
  byte-identical to the glibc build, before and after the change. After it, the int8 path calls
  no `libm` function: `sqrt` in LayerNorm and L2 normalisation is the exact instruction. `exp` and
  `expf` are left only on the fp32 reference path.
- **musl speed (E6b, section 4).** The static musl build ran 33 % slower than glibc on the same code:
  large buffers mapped and unmapped per operation, and 89 million 4-byte `memcpy` calls per round
  from the kernel's quad packing, both slow in musl. The buffer pool and a fixed-size quad load
  bring it to 1.05× glibc (engine alone) and 0.99× (helper).
- Not measured: AVX-512BW, several rows per pass, the scale scheme, threads.

**E7k (2026-11-25): several rows per pass, measured** (section 4, E7k result).

- (b) is done and was not what bounded the speed: the kernel already read each packed weight
  tile once per four rows, and more rows, wider tiles or cache blocking over the input changed
  little (best 0.79 to 0.95 of the old kernel per layer shape). The gain came from combining the
  block sums in registers instead of storing them (the 10 % "per block" and 4 % "per row" of the
  profile above), from quantising with intrinsics and from the attention layout. In total
  e5-small 2.61 → 1.99× ONNX Runtime (engine, glibc; static musl helper 2.52 → 1.94×), bge-m3
  2.87 → 2.31×, outputs unchanged.
- Remaining, measured (`op_probe`, share of a layer after E7k): linear 86 % (16 tokens) to 50 %
  (512 tokens) for e5-small, 93 to 72 % for bge-m3; attention 2 % to 40 % (e5-small), 2 to 22 %
  (bge-m3); quantisation 2 to 6 %; GELU, residuals and LayerNorm 3 to 7 % together.
- What could still close the gap to 1.5× [inferred, not measured]:
  - (c) AVX-512BW: the same core at twice the width. ADR estimate 1.3 to 1.5× on the linear
    layers; an earlier 512-bit draft ran slower, and 512-bit code lowers this CPU's clock. With
    the linear share above, 1.5× on e5-small needs about 1.5× on the linear layers.
  - (d) VNNI or SDOT on hosts that have them: one instruction instead of four per quad.
  - Attention at 512 tokens: the scores and weighted sums run at 8 multiply-adds per cycle at
    most without fused multiply-add, which the rule "portable and AVX2 bit-identical" forbids; a
    relaxed rule would roughly double them. Softmax is a third (e5-small) to a sixth (bge-m3) of
    attention at 512 tokens (an unlocked, rough measurement); an explicit vector form of the same
    formula is open.
  - Short inputs: the linear layers run at 23·10⁹ multiply-adds per second at 16 tokens against
    31·10⁹ at 512; the packing of every weight tile per call and the weights' stream from memory
    are the likely rest. Packed weights in the file would remove the packing (a format change).
- What cannot be closed under the current rules on this host [inferred]: ONNX Runtime's AVX2
  int8 core multiplies unsigned activations by signed weights in three instructions and accepts
  `VPMADDUBSW`'s saturation; the exact signed path here needs the fourth (`VPSIGNB`), about a
  third more work per multiply-add, plus the per-block `f32` combination of the B = 32 scheme
  (at most 30 % of the linear time while the sums were stored, E5 follow-up; now in
  registers). On AVX2 without VNNI, 1.5× for e5-small needs every other lever above.

**Parked (owner's decision, 2026-11-26).** Work towards the "≤ 1.5× ONNX Runtime" line of
section 6 is deferred: the number stays in the table unchanged, and the line is revisited later,
possibly replaced by a constant. Until then the ideas below are a backlog, not a plan; none is
started without its own measurement first. Ordered by expected gain for the cost and by how few
rules each touches. "Measured" names the measurement a figure comes from; "inferred" is
arithmetic on measured shares, not observed.

| # | Idea | Expected gain | Cost | Rule it touches |
|---|---|---|---|---|
| 1 | Explicit vector form of the softmax in attention (the same `exp_f32` formula, the same order of the eight running sums) | Softmax is about a third of e5-small's attention at 512 tokens, about 12 % of a layer (measured, rough and unlocked, E7k); a vector form at 2 to 4× gives 6 to 9 % at 512 tokens, nothing below 64 tokens (inferred) | Small: one kernel and its fuzz test against `ops::softmax_f32` | None: the same operations in the same order, so bit-identical |
| 2 | AVX-512BW kernel: the AVX2 core at twice the width | 1.3 to 1.5× on the linear layers (the ADR's estimate, inferred), which are 50 to 93 % of a layer (measured, E7k); a 512-bit draft of an earlier AVX2 design ran slower than that design (measured, E5), and 512-bit code lowers this CPU's clock | Moderate: a kernel and its fuzz test; testable on the pilot host | None (a bit-equal kernel); "measure before enabling" (section 5) |
| 3 | Parallel indexing over several cores: several passages at once, each on its own thread with its own `bert::Workspace` over the one mapped `Encoder`; the forward pass stays single-threaded | Indexing wall time divided by up to the number of cores granted; a passage's own latency unchanged (inferred; a second thread over the same `Encoder` is the first step, open question 16) | Moderate: the helper's indexing side takes several passages at once, the worker sends several | Section 6 dirty memory: one workspace per thread (9.2 MiB e5-small, 24.4 MiB bge-m3 at 512 tokens, measured E6b); section 5 "Threads" (written as GEMM rows split across threads) and the thread grant of the profile |
| 4 | Weights stored pre-packed in the file (the kernel's tile layout), for short inputs | At 16 tokens the linear layers run at 23·10⁹ multiply-adds per second against 31·10⁹ at 512 (measured, E7k): at most about 25 % of the linear time, about 20 % of a 16-token query, if the packing is all of the difference (inferred; the packing and the weights' stream from memory were not separated) | Large: a new weight format version, the converter, a layout per instruction set (or one file per layout), every model converted again | Section 2 (the format); the content digest changes, so every stored vector is embedded again although the numbers stay the same |
| 5 | VNNI (`VPDPBUSD`) and SDOT hosts | One instruction instead of four per quad in the integer core (inferred: the core runs at 60 to 80 % of its port bound, E7k); the largest single gain where the flag exists | A kernel each (SDOT is written, never run) and a host with the flag (card 7, the owner's M3 Pro) | "No hardware, no kernel" (section 5) |
| 6 | Fused multiply-add in attention (scores and weighted sums) | About 2× on the scores and weighted sums (inferred: at most 8 multiply-adds per cycle without FMA), about two thirds of attention at 512 tokens: about 13 % of an e5-small layer at 512 tokens, nothing for short inputs (inferred) | Small in code | A decision of method: breaks "portable and AVX2 bit-identical" (the vectors would differ by host); needs a tolerance rule instead of byte equality |
| 7 | Ranges constrained so that `VPMADDUBSW` cannot saturate (for example weights in [−63, 63] times unsigned activations, with a column-sum correction as for VNNI), so the extra instruction for exactness (`VPSIGNB`) goes | Up to a quarter of the integer core's instructions, roughly 10 to 15 % of the linear time (inferred) | Moderate: converter, kernels, a new simulation and the golden runs | Section 2 (weights in [−127, 127]) and the AVX2 exactness rule of section 5; outputs change, so a new model id. **The accuracy cost is unknown**: no simulation of 7-bit weights has been run |
| 8 | Activation block B = 64 (or one integer common scale per row, section 5.3 (a)) | Halves the per-block `f32` combination, now about 3 instructions per 32 integer ones, in registers: a few per cent of the linear time (inferred) | Small: B is a header field, only a reconversion | Accuracy: bge-m3 min pooled cosine 0.99799 → 0.99707 in simulation (measured, section 3), just above its 0.997 bound; outputs and the model id change |

- **A ratio to ONNX Runtime is hardware-dependent (E10r, 2026-11-26).** On four rented CPUs
  and the pilot host the e5-small engine / ONNX Runtime ratio ran from 1.59 to 2.15 and the
  bge-m3 one from 1.58 to 2.43 (section 4, E10r); on the AMD EPYC it did not grow with the input
  length, on the Intel Xeons it did. The same engine meets or misses a "× ONNX Runtime" line
  depending on the machine, so when the parked line is revisited an absolute budget (seconds for
  a fixed input set on a named reference host) is the better-posed form. The number 1.5× in
  section 6 is not changed.
- Not on the list: grouping texts by length (the helper embeds one text per call, nothing is
  padded) and the activation quantisation (2 to 6 % of a layer after E7k, measured).
