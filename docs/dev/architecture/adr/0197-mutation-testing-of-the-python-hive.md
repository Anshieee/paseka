# ADR-0197: Mutation testing of the Python hive with mutmut, weekly on `main`

Status: accepted
Date: 2026-12-23
Affects: hive-py, xtask, .github/workflows/hive-mutants.yml, dep:py:mutmut, dep:py:click,
  dep:py:coverage, dep:py:libcst, dep:py:linkify-it-py, dep:py:markdown-it-py,
  dep:py:mdit-py-plugins, dep:py:mdurl, dep:py:platformdirs, dep:py:pyyaml, dep:py:rich,
  dep:py:setproctitle, dep:py:textual, dep:py:typing-extensions
Amends: ADR-0068 (section 3.5, the licenses of the test lock), ADR-0153 (amendment of 2026-12-08, heavy checks)

## Context

The suite `hive-py/tests` says that the hive works, not which of its lines a wrong change could
pass through unnoticed. The Rust crates have that answer from cargo-mutants in `assurance.yml`;
cargo-mutants does not read Python.

## Decision

1. **The tool.** `mutmut` 3.10.0 and the packages it requires on CPython 3.12 enter
   `hive-py/requirements-test.lock`, beside the `pytest` packages it shares:

   | Package | Version | License | Required by |
   |---|---|---|---|
   | `mutmut` | 3.10.0 | BSD-3-Clause | |
   | `click` | 8.5.1 | BSD-3-Clause | `mutmut` |
   | `coverage` | 7.18.0 | Apache-2.0 | `mutmut` |
   | `libcst` | 1.10.0 | MIT AND PSF-2.0 AND Apache-2.0 | `mutmut` |
   | `setproctitle` | 1.3.8 | BSD-3-Clause | `mutmut` |
   | `textual` | 8.2.8 | MIT | `mutmut` |
   | `pyyaml` | 6.0.5 | MIT | `libcst` |
   | `markdown-it-py` | 4.4.0 | MIT | `textual`, `rich` |
   | `mdit-py-plugins` | 0.8.0 | MIT | `textual` |
   | `platformdirs` | 4.16.0 | MIT | `textual` |
   | `rich` | 15.0.0 | MIT | `textual` |
   | `typing-extensions` | 4.16.0 | PSF-2.0 | `textual` |
   | `linkify-it-py` | 2.2.3 | MIT | `markdown-it-py` |
   | `mdurl` | 0.1.2 | MIT | `markdown-it-py` |

   The standard library has `ast` but nothing that makes the mutants, finds the tests that reach
   each, runs them in parallel under a time limit and keeps the results.
2. **PSF-2.0 in the test lock.** A pin of `hive-py/requirements-test.lock` may carry the license id
   `PSF-2.0` beside those `deny.toml` allows. The test lock is installed only to run tests and never
   reaches an owner's host; the license is permissive, and the repository already carries its text
   in `THIRD_PARTY_NOTICES.md`. The runtime lock and the Rust crates keep the list of `deny.toml`.
   `cargo xtask arch` enforces both (`TEST_LICENSES` in `xtask/src/pytree.rs`).
3. **The run.** Workflow `hive-mutants.yml` mutates every module of `hive-py/hive/` weekly on
   `main`, the named modules or functions on demand, and one small module on a pull request that
   changes the workflow, its scripts or the test lock; that pull request first runs the unmutated
   suite of the copied tree to its end. It is not a required check. `ci/hive_mutants.py` cuts the functions into
   shards, each a job, and turns mutmut's results into the files of cargo-mutants, which
   `ci/mutants_summary.py` merges into one summary. No mutant is reported without its file and line.
4. **What fails it.** A missed mutant does not. A shard whose unmutated suite fails, or that tests no
   mutant, does, and so does a gap in the summary, a shard without results, which the summary names.
   Under a mutant a failed test runs again in the same process, and only a second failure catches the
   mutant, while one that does not repeat stops nothing and is counted in the summary by its test.
5. **What counts as missed.** A mutant that the tests ran and did not catch, and one that no test
   covers; the summary marks the second kind. mutmut sees only the calls made in the test process, so
   a function that the tests reach only in a child process counts as not covered.
6. **Weekly, and not in Assurance.** ADR-0153 keeps the heavy checks off the schedule of `main`. This
   run is the one exception: it tests a Python suite, needs no build and takes at most 3 of the
   account's runners. It has a workflow of its own because `release.yml` refuses a release when a job
   of `assurance.yml` other than `bge` failed or was skipped, and a job that runs only weekly is
   skipped on a release's pull request.
7. **Equivalent mutants.** `hive-py/mutants-equivalent.toml` lists the missed mutants that change no
   observable behaviour, each with its reason, in the format of the crates' lists (header of
   `ci/mutants_summary.py`). An entry names its mutant by function, change and source code, not by
   line or by mutmut's number, and the name of a change too long to show carries a digest of all of
   it, so an entry explains that mutant only. The summary shows the unexplained mutants, the
   explained ones with their reasons and the stale entries apart. `ci.yml` checks on every pull
   request that each list, the crates' too, can be read and names code that is once in its file.

## Consequences

- The job `hive-py` installs the 14 packages too, since it installs the whole test lock.
- mutmut runs with the isolation `forkserver`. Its default waits for any child process and stops on
  one that a test of the hive left behind.
- A new version of mutmut may change its result files, which `ci/hive_mutants.py` reads; the pull
  request that changes the pin runs the workflow on one module.
