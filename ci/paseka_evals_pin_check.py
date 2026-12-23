"""The paseka-evals pins of a checkout agree with its workflows.

`python3 ci/paseka_evals_pin_check.py ROOT` exits 0 when `ci/paseka-evals.pin` is one 40-hex
commit SHA, `ci/paseka-evals-snapshots.pin` is one `<owner>/<repo> <tag> <sha256>` line and every
`uses: pasekahq/paseka-evals/...@<ref>` under `.github/workflows/` has the runner pin as its ref and
no one-word trailing comment (zizmor reads `# main` as the ref the SHA stands for, and the pin is an
untagged commit that lags the branch: ref-version-mismatch); else 1 with a GitHub error annotation per finding, 2 on usage.
`python3 ci/paseka_evals_pin_check.py --snapshot-line ROOT` checks only the snapshot pin and, when
it is well formed, prints its line and writes `line=<line>` to `GITHUB_OUTPUT` (the snapshot jobs
of `ci.yml` and `assurance.yml`); this file is the one owner of the line's shape. Stdlib only.
"""

from __future__ import annotations

import os
import re
import sys
from pathlib import Path

from annotations import annotate

RUNNER_PIN = "ci/paseka-evals.pin"
SNAPSHOT_PIN = "ci/paseka-evals-snapshots.pin"
SHA = re.compile(r"[0-9a-f]{40}")
PIN_LINE = re.compile(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+ [A-Za-z0-9_.-]+ [0-9a-f]{64}")
# GitHub resolves owner and repository names without regard to case.
USES = re.compile(
    r"""^\s*(?:-\s+)?uses:\s*["']?(pasekahq/paseka-evals/[^@\s"']*)@([^\s"'#]*)""",
    re.IGNORECASE,
)
# zizmor's version comment: `#`, then one word to the end of the line.
REF_COMMENT = re.compile(r"""\s#\s*(\S+)\s*$""")


def one_line(path: Path) -> str:
    """The file's only line; an error when it has none or more than one."""
    lines = path.read_text(encoding="utf-8").splitlines()
    if len(lines) != 1:
        raise ValueError(f"{len(lines)} lines, not one")
    return lines[0]


def snapshot_line(root: Path) -> tuple[str | None, list[str]]:
    """The snapshot pin's line and no finding, or None and why it is not a well-formed line."""
    try:
        line = one_line(root / SNAPSHOT_PIN)
    except (OSError, UnicodeDecodeError, ValueError) as exc:
        return None, [f"{SNAPSHOT_PIN}: {exc}"]
    if PIN_LINE.fullmatch(line) is None:
        return None, [f"{SNAPSHOT_PIN}: {line!r} is not `<owner>/<repo> <tag> <sha256>`"]
    return line, []


def findings(root: Path) -> list[str]:
    """Every disagreement of the pins and the workflows under ``root``, empty when they agree."""
    found = []
    pin = None
    try:
        pin = one_line(root / RUNNER_PIN)
    except (OSError, UnicodeDecodeError, ValueError) as exc:
        found.append(f"{RUNNER_PIN}: {exc}")
    else:
        if SHA.fullmatch(pin) is None:
            found.append(f"{RUNNER_PIN}: {pin!r} is not a 40-character commit SHA")
            pin = None
    found += snapshot_line(root)[1]
    if pin is None:
        return found
    workflows = root / ".github" / "workflows"
    for path in sorted([*workflows.glob("*.yml"), *workflows.glob("*.yaml")]):
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            match = USES.match(line)
            if not match:
                continue
            where = path.relative_to(root).as_posix()
            if match.group(2) != pin:
                found.append(f"{where}:{number}: {match.group(1)}@{match.group(2)} "
                             f"is not at {RUNNER_PIN} ({pin})")
            comment = REF_COMMENT.search(line[match.end():])
            if comment:
                found.append(f"{where}:{number}: the comment `# {comment.group(1)}` names a ref the "
                             f"{RUNNER_PIN} commit is not; write `# pinned by {RUNNER_PIN}`")
    return found


def main(argv: list[str]) -> int:
    snapshot = argv[:1] == ["--snapshot-line"]
    if len(argv) != 1 + snapshot or argv[-1].startswith("-"):
        print("usage: paseka_evals_pin_check.py [--snapshot-line] ROOT", file=sys.stderr)
        return 2
    if snapshot:
        line, found = snapshot_line(Path(argv[1]))
        for finding in found:
            annotate("error", "evals-snapshot", finding)
        if line is None:
            return 1
        print(line)
        if os.environ.get("GITHUB_OUTPUT"):
            with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as f:
                f.write(f"line={line}\n")
        return 0
    found = findings(Path(argv[0]))
    for finding in found:
        annotate("error", "paseka-evals pin", f"{finding}; bump the pin and every call together")
    if found:
        return 1
    print(f"the paseka-evals calls are at {RUNNER_PIN} and both pins are well formed")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
