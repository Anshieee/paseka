"""The paseka-evals pins of a checkout agree with its workflows.

`python3 ci/paseka_evals_pin_check.py ROOT` exits 0 when `ci/paseka-evals.pin` is one 40-hex
commit SHA, `ci/paseka-evals-snapshots.pin` is one `<owner>/<repo> <tag> <sha256>` line and every
`uses: pasekahq/paseka-evals/...@<ref>` under `.github/workflows/` has the runner pin as its ref and
no one-word trailing comment (zizmor reads `# main` as the ref the SHA stands for, and the pin is an
untagged commit that lags the branch: ref-version-mismatch); else 1 with a GitHub error annotation per finding, 2 on usage. Stdlib only.
"""

from __future__ import annotations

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


def findings(root: Path) -> list[str]:
    """Every disagreement of the pins and the workflows under ``root``, empty when they agree."""
    found = []
    pins = {}
    for name, pattern, shape in ((RUNNER_PIN, SHA, "a 40-character commit SHA"),
                                 (SNAPSHOT_PIN, PIN_LINE, "`<owner>/<repo> <tag> <sha256>`")):
        try:
            pins[name] = one_line(root / name)
        except (OSError, UnicodeDecodeError, ValueError) as exc:
            found.append(f"{name}: {exc}")
            continue
        if pattern.fullmatch(pins[name]) is None:
            found.append(f"{name}: {pins[name]!r} is not {shape}")
            del pins[name]
    pin = pins.get(RUNNER_PIN)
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
    if len(argv) != 1:
        print("usage: paseka_evals_pin_check.py ROOT", file=sys.stderr)
        return 2
    found = findings(Path(argv[0]))
    for finding in found:
        annotate("error", "paseka-evals pin", f"{finding}; bump the pin and every call together")
    if found:
        return 1
    print(f"the paseka-evals calls are at {RUNNER_PIN} and both pins are well formed")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
