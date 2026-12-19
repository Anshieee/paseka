"""A finding of the `fuzz` job of the `assurance` workflow becomes a GitHub issue (ADR-0087 E12a).

``python3 ci/fuzz_finding.py collect TARGET ARTIFACTS TMIN_DIR`` copies what ``cargo fuzz tmin``
wrote (``TMIN_DIR/minimized-from-<hash>``, under the fuzz directory, not under the uploaded
``ARTIFACTS``) next to the finding it minimised, so the artifact ``fuzz-findings-<target>`` holds it.

``python3 ci/fuzz_finding.py report TARGET ARTIFACTS LOG`` opens one issue per finding in
``ARTIFACTS`` (libFuzzer's ``crash-*``, ``timeout-*``, ``oom-*``, ``leak-*``, ``slow-unit-*``): the
target, the kind, the panic or sanitizer report cut from LOG (the output of ``cargo fuzz run``), the
minimised input in base64 when it is at most 4 KiB, links to the run and to the artifact, the command
that replays it and the rule of fuzz/Cargo.toml that a finding becomes a ``#[test]`` in its crate.
An open issue with the label ``fuzz`` and the same target and SHA-256 of the input gets a comment
instead of a new issue. The links come from ``RUN_URL`` and ``ARTIFACT_URL``, the repository from
``GITHUB_REPOSITORY``; ``gh`` uses ``GH_TOKEN``. A failed job without any finding (a build error)
opens nothing.
"""

from __future__ import annotations

import base64
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

KINDS = {"crash": "crash", "timeout": "timeout", "oom": "oom", "leak": "leak", "slow-unit": "slow unit"}
MAX_INLINE = 4096
MAX_STACK_LINES = 160
LABELS = {
    "bug": ("d73a4a", "Something isn't working"),
    "area/ci": ("f9d0c4", "CI pipeline, speed and checks"),
    "fuzz": ("5319e7", "A finding of the fuzz job of the Assurance workflow"),
}
ANSI = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
START = re.compile(r"panicked at|==\d+==\s*ERROR|ERROR: libFuzzer|ERROR: AddressSanitizer|"
                   r"ERROR: LeakSanitizer|ALARM: working on the last Unit|out-of-memory \(")
END = re.compile(r"^SUMMARY: ")
# A frame of the sanitizer's own stack without a symbolizer: an address in the binary, no function.
RAW_FRAME = re.compile(r"^\s*#\d+ 0x[0-9a-f]+\s+\([^)]*\+0x[0-9a-f]+\)")


@dataclass
class Finding:
    kind: str        # crash, timeout, oom, leak, slow unit
    original: Path   # the file libFuzzer wrote
    input: Path      # the minimised input when tmin made one, else the original

    @property
    def data(self) -> bytes:
        return self.input.read_bytes()

    @property
    def sha256(self) -> str:
        return hashlib.sha256(self.data).hexdigest()


def kind_of(name: str) -> str | None:
    for prefix, kind in KINDS.items():
        if name.startswith(prefix + "-"):
            return kind
    return None


def findings(artifacts: Path) -> list[Finding]:
    """Every libFuzzer artifact in ARTIFACTS, with its minimised input when there is one."""
    out = []
    for f in sorted(artifacts.iterdir()) if artifacts.is_dir() else []:
        kind = kind_of(f.name)
        if kind is None or not f.is_file() or f.name.endswith(".log"):
            continue
        digest = f.name.rsplit("-", 1)[-1]
        minimised = artifacts / f"minimized-from-{digest}"
        out.append(Finding(kind, f, minimised if minimised.is_file() else f))
    return out


def collect(artifacts: Path, tmin_dir: Path) -> list[Path]:
    """Copy tmin's outputs into ARTIFACTS; the newest one per original wins."""
    copied = []
    if not tmin_dir.is_dir():
        return copied
    for f in sorted(tmin_dir.glob("minimized-from-*"), key=lambda p: p.stat().st_mtime):
        dest = artifacts / f.name
        shutil.copyfile(f, dest)
        copied.append(dest)
    return copied


def stack(log: str) -> str:
    """The panic or sanitizer report of a `cargo fuzz run` log, from its first line to SUMMARY."""
    lines = [ANSI.sub("", l).rstrip() for l in log.splitlines()]
    start = next((i for i, l in enumerate(lines) if START.search(l)), None)
    if start is None:
        return "\n".join(lines[-60:])
    end = next((i for i in range(start, len(lines)) if END.search(lines[i])), None)
    cut = lines[start:end + 1] if end is not None else lines[start:start + MAX_STACK_LINES]
    folded: list[str] = []
    raw = 0
    for l in cut + [""]:
        if RAW_FRAME.search(l):
            raw += 1
            continue
        if raw:
            folded.append(f"    ({raw} frames without symbols, see the run's log)")
            raw = 0
        folded.append(l)
    cut = folded[:-1]
    if len(cut) > MAX_STACK_LINES:
        half = MAX_STACK_LINES // 2
        cut = cut[:half] + [f"... {len(cut) - MAX_STACK_LINES} lines cut, see the run's log ..."] + cut[-half:]
    return "\n".join(cut)


def marker(target: str, sha: str) -> str:
    return f"<!-- fuzz-finding target={target} sha256={sha} -->"


def title(target: str, f: Finding) -> str:
    return f"fuzz: {f.kind} in {target} ({f.sha256[:12]})"


def body(target: str, f: Finding, report: str, run_url: str, artifact_url: str) -> str:
    data = f.data
    name = f.input.name
    minimised = "minimised by `cargo fuzz tmin`" if f.input != f.original else (
        "not minimised (`cargo fuzz tmin` could not reduce it)")
    artifact = f"[`fuzz-findings-{target}`]({artifact_url})" if artifact_url else (
        f"`fuzz-findings-{target}` of the run")
    if len(data) <= MAX_INLINE:
        b64 = base64.b64encode(data).decode()
        wrapped = "\n".join(b64[i:i + 76] for i in range(0, len(b64), 76)) or "(empty input)"
        inline = (f"Input ({len(data)} bytes, {minimised}), base64:\n\n```\n{wrapped}\n```\n\n"
                  f"```sh\nbase64 -d > {name} <<'EOF'\n{wrapped}\nEOF\n```")
    else:
        inline = (f"Input: {len(data)} bytes ({minimised}), more than {MAX_INLINE} to inline; "
                  f"it is `{name}` in the artifact {artifact}.")
    return f"""{marker(target, f.sha256)}
The fuzz job of the Assurance workflow found a **{f.kind}** in the target **`{target}`**.

| | |
|---|---|
| Target | `{target}` |
| Kind | {f.kind} |
| Input | `{name}`, {len(data)} bytes, SHA-256 `{f.sha256}` |
| Run | {run_url} |
| Artifact | {artifact} (kept 90 days; also holds `{f.original.name}`, the input as found, and the tmin log) |

### Panic or sanitizer report

~~~~
{report}
~~~~

### Input

{inline}

### Reproduce

From the repository root, on the nightly toolchain of `assurance.yml` (`NIGHTLY`), with the input saved as `{name}`:

```sh
cd fuzz
cargo fuzz run -O --debug-assertions {target} ../{name}
```

The tokenizer and pipe targets also read `PASEKA_FUZZ_TOKENIZER_FILE` and `PASEKA_FUZZ_REPLAY_HELPER`, as the job's step `Fuzz {target}` sets them (`fuzz/make_seeds.py`, `fuzz/replay`).

### To do

As `fuzz/Cargo.toml` says, a finding becomes a stable regression test in the crate it concerns: a plain `#[test]` over this minimised input, failing before the fix. Close this issue with the pull request that adds the test and the fix.

A later run that finds the same input (same target, same SHA-256) comments here instead of opening a new issue.
"""


def gh(*args: str, input: str | None = None) -> str:
    return subprocess.run(["gh", *args], check=True, text=True, capture_output=True, input=input).stdout


def existing(repo: str, target: str, sha: str) -> int | None:
    raw = gh("issue", "list", "--repo", repo, "--state", "open", "--label", "fuzz", "--limit", "500",
             "--json", "number,body")
    want = marker(target, sha)
    for issue in json.loads(raw):
        if want in (issue.get("body") or ""):
            return issue["number"]
    return None


def ensure_labels(repo: str) -> None:
    have = {l["name"] for l in json.loads(gh("label", "list", "--repo", repo, "--limit", "500", "--json", "name"))}
    for name, (color, desc) in LABELS.items():
        if name not in have:
            gh("label", "create", name, "--repo", repo, "--color", color, "--description", desc)


def report(target: str, artifacts: Path, log: Path) -> int:
    found = findings(artifacts)
    if not found:
        print(f"::notice::fuzz {target}: the job failed without a finding in {artifacts}; no issue")
        return 0
    repo = os.environ["GITHUB_REPOSITORY"]
    run_url = os.environ.get("RUN_URL", "")
    artifact_url = os.environ.get("ARTIFACT_URL", "")
    text = log.read_text(encoding="utf-8", errors="replace") if log.is_file() else ""
    trace = stack(text) or "(no log of cargo fuzz run)"
    ensure_labels(repo)
    for f in found:
        number = existing(repo, target, f.sha256)
        if number is not None:
            gh("issue", "comment", str(number), "--repo", repo, "--body-file", "-",
               input=f"The same {f.kind} (target `{target}`, input SHA-256 `{f.sha256}`) again in {run_url}"
                     + (f", artifact [`fuzz-findings-{target}`]({artifact_url})." if artifact_url else "."))
            print(f"::warning::fuzz {target}: {f.kind}, already open as #{number}; commented")
            continue
        url = gh("issue", "create", "--repo", repo, "--title", title(target, f), "--body-file", "-",
                 "--label", ",".join(LABELS), input=body(target, f, trace, run_url, artifact_url)).strip()
        print(f"::error::fuzz {target}: {f.kind}, opened {url}")
    return 0


def main(argv: list[str]) -> int:
    if len(argv) == 4 and argv[0] == "collect":
        for p in collect(Path(argv[2]), Path(argv[3])):
            print(f"minimised input: {p}")
        return 0
    if len(argv) == 4 and argv[0] == "report":
        return report(argv[1], Path(argv[2]), Path(argv[3]))
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
