"""`python3 ci/matrix_if_lint.py WORKFLOW...` exits 1 with an error annotation per matrix job whose
job-level `if:` is anything but `!cancelled()` or `always()`, and per job whose layout it cannot
parse, else 0; 2 on usage. Stdlib only: it reads the block layout at any consistent indentation
and a flow-style `strategy:`, so neither passes unchecked.
"""

# GitHub evaluates a job's `if:` before it expands the matrix: a skipped matrix job posts one check
# under the bare job name and none of `<job> (<entry>)`, so such a job skips its steps instead.

from __future__ import annotations

import re
import sys
from pathlib import Path

ALLOWED = {"!cancelled()", "always()"}
KEY = re.compile(r"^( *)(['\"]?)([A-Za-z0-9_-]+)\2\s*:\s*(.*)$")
FLOW_MATRIX = re.compile(r"(?<![A-Za-z0-9_-])['\"]?matrix['\"]?\s*:")
ANCHOR = re.compile(r"^&[A-Za-z0-9_-]+\s*(.*)$")


def condition(value: str) -> str:
    """An `if:` value without quotes, its `${{ }}` and whitespace."""
    value = value.strip()
    if len(value) >= 2 and value[0] == value[-1] and value[0] in "'\"":
        value = value[1:-1].strip()
    if value.startswith("${{") and value.endswith("}}"):
        value = value[3:-2]
    return "".join(value.split())


def inline_value(value: str) -> str:
    """A mapping value on its key's line, without a comment or a lone anchor; '' for a block."""
    value = value.strip()
    if value.startswith("#"):
        return ""
    anchor = ANCHOR.match(value)
    if anchor:
        value = anchor.group(1).strip()
    return "" if value.startswith("#") else value


def jobs(text: str) -> list[tuple[str, int, list[str], str | None]]:
    """Each job under the top-level `jobs:` with its 1-based line number, its body lines and, when
    its layout cannot be parsed, why. Jobs sit at the indentation of the first of them, whatever
    that is, so a consistently reindented workflow is read rather than passed over."""
    found: list[tuple[str, int, list[str], str | None]] = []
    inside = False
    job_indent: int | None = None
    for number, line in enumerate(text.splitlines(), 1):
        if not line.strip() or line.lstrip().startswith("#"):
            if inside and found:
                found[-1][2].append(line)
            continue
        match = KEY.match(line)
        if match and not match.group(1):
            inside = match.group(3) == "jobs"
            job_indent = None
            if inside and inline_value(match.group(4)):
                flow = re.search(r"[{,]\s*['\"]?([A-Za-z0-9_-]+)['\"]?\s*:", match.group(4))
                found.append((flow.group(1) if flow else "jobs", number, [],
                              "`jobs:` is written inline"))
                inside = False
            continue
        if not inside:
            continue
        if match:
            if job_indent is None:
                job_indent = len(match.group(1))
            if len(match.group(1)) == job_indent:
                problem = "it is written inline" if inline_value(match.group(4)) else None
                found.append((match.group(3), number, [], problem))
                continue
        if found:
            found[-1][2].append(line)
    return found


def key_indent(body: list[str]) -> int | None:
    """The indentation of a job's own keys: that of the first key in its body."""
    for line in body:
        match = KEY.match(line)
        if match:
            return len(match.group(1))
    return None


def job_if(body: list[str], indent: int) -> str | None:
    """The job-level `if:` of a job's body lines, block scalars joined; None without one."""
    for index, line in enumerate(body):
        match = KEY.match(line)
        if match is None or len(match.group(1)) != indent or match.group(3) != "if":
            continue
        value = match.group(4).split(" #", 1)[0].strip()
        if value[:1] in (">", "|"):
            parts = []
            for rest in body[index + 1:]:
                if rest.strip() and len(rest) - len(rest.lstrip(" ")) <= indent:
                    break
                parts.append(rest.strip())
            value = " ".join(parts)
        return value
    return None


def has_matrix(body: list[str], indent: int) -> bool | None:
    """Whether a job expands a matrix, block or flow style; None when its `strategy:` is neither,
    as with an alias, so a matrix could hide in it unchecked."""
    in_strategy = False
    for index, line in enumerate(body):
        match = KEY.match(line)
        if match is None:
            continue
        if len(match.group(1)) == indent:
            in_strategy = match.group(3) == "strategy"
            if not in_strategy:
                continue
            value = inline_value(match.group(4))
            if not value:
                continue
            if not value.startswith("{"):
                return None
            flow, depth = value, value.count("{") - value.count("}")
            for rest in body[index + 1:]:
                if depth <= 0:
                    break
                flow += " " + rest.strip()
                depth += rest.count("{") - rest.count("}")
            if FLOW_MATRIX.search(flow):
                return True
            in_strategy = False
        elif in_strategy and len(match.group(1)) > indent and match.group(3) == "matrix":
            return True
    return False


def findings(path: Path) -> list[str]:
    """Every matrix job of the workflow at ``path`` whose job-level `if:` can skip it, and every
    job whose layout cannot be parsed well enough to tell."""
    found = []
    for name, number, body, problem in jobs(path.read_text(encoding="utf-8")):
        if problem is None:
            indent = key_indent(body)
            if indent is None:
                continue
            matrix = has_matrix(body, indent)
            if matrix is None:
                problem = "its `strategy:` is neither a block nor a flow mapping"
            elif matrix:
                value = job_if(body, indent)
                if value is not None and condition(value) not in ALLOWED:
                    found.append(f"{path}:{number}: matrix job `{name}` has `if: {value}`; a "
                                 "skipped matrix posts no per-entry check: run it on "
                                 "`!cancelled()` and skip its steps instead")
                continue
            else:
                continue
        found.append(f"{path}:{number}: cannot check job `{name}`: {problem}; write it as a "
                     "block mapping so a matrix `if:` cannot skip it unchecked")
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
