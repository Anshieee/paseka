"""`python3 ci/matrix_if_lint.py WORKFLOW...` exits 1 with an error annotation per matrix job whose
job-level `if:` is anything but `!cancelled()` or `always()`, else 0; 2 on usage. Stdlib only, on
the block layout of the workflows here (jobs at two spaces, their keys at four).
"""

# GitHub evaluates a job's `if:` before it expands the matrix: a skipped matrix job posts one check
# under the bare job name and none of `<job> (<entry>)`, so such a job skips its steps instead.

from __future__ import annotations

import re
import sys
from pathlib import Path

ALLOWED = {"!cancelled()", "always()"}
JOB = re.compile(r"^  ([A-Za-z0-9_-]+):\s*(?:#.*)?$")
KEY = re.compile(r"^    ([A-Za-z0-9_-]+):\s*(.*)$")
MATRIX = re.compile(r"^      matrix:")


def condition(value: str) -> str:
    """An `if:` value without quotes, its `${{ }}` and whitespace."""
    value = value.strip()
    if len(value) >= 2 and value[0] == value[-1] and value[0] in "'\"":
        value = value[1:-1].strip()
    if value.startswith("${{") and value.endswith("}}"):
        value = value[3:-2]
    return "".join(value.split())


def jobs(text: str) -> list[tuple[str, int, list[str]]]:
    """Each job under the top-level `jobs:` with its 1-based line number and its body lines."""
    found: list[tuple[str, int, list[str]]] = []
    inside = False
    for number, line in enumerate(text.splitlines(), 1):
        if line and not line[0].isspace() and not line.startswith("#"):
            inside = line.rstrip() == "jobs:"
            continue
        if not inside:
            continue
        match = JOB.match(line)
        if match:
            found.append((match.group(1), number, []))
        elif found:
            found[-1][2].append(line)
    return found


def job_if(body: list[str]) -> str | None:
    """The job-level `if:` of a job's body lines, block scalars joined; None without one."""
    for index, line in enumerate(body):
        match = KEY.match(line)
        if match is None or match.group(1) != "if":
            continue
        value = match.group(2).split(" #", 1)[0].strip()
        if value[:1] in (">", "|"):
            parts = []
            for rest in body[index + 1:]:
                if rest.strip() and not rest.startswith("     "):
                    break
                parts.append(rest.strip())
            value = " ".join(parts)
        return value
    return None


def has_matrix(body: list[str]) -> bool:
    in_strategy = False
    for line in body:
        match = KEY.match(line)
        if match:
            in_strategy = match.group(1) == "strategy"
        elif in_strategy and MATRIX.match(line):
            return True
    return False


def findings(path: Path) -> list[str]:
    """Every matrix job of the workflow at ``path`` whose job-level `if:` can skip it."""
    found = []
    for name, number, body in jobs(path.read_text(encoding="utf-8")):
        if not has_matrix(body):
            continue
        value = job_if(body)
        if value is not None and condition(value) not in ALLOWED:
            found.append(f"{path}:{number}: matrix job `{name}` has `if: {value}`; a skipped "
                         "matrix posts no per-entry check: run it on `!cancelled()` and skip "
                         "its steps instead")
    return found


def main(argv: list[str]) -> int:
    if not argv:
        print("usage: matrix_if_lint.py WORKFLOW...", file=sys.stderr)
        return 2
    found = [finding for path in argv for finding in findings(Path(path))]
    for finding in found:
        print(f"::error title=matrix job if::{finding}")
    if found:
        return 1
    print("every matrix job runs on each run that is not cancelled")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
