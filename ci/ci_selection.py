"""Path selection of the CI workflow: docs-only runs and the snapshot evals.

A pull request whose old and new paths are all documentation runs only the fast jobs; anything
else runs in full: a push, a manual run, an empty diff, an unknown or unsafe path, an unparsable
diff or a git error. The snapshot evals run when a pull request or a push touches the garden,
the memory or a paseka-evals pin outside the docs allowlist, and on any doubt as above, so a
docs-only pull request never runs them. Stdlib only. Writes
`docs_only=true|false` and `evals=true|false` to `GITHUB_OUTPUT`, the plan as JSON to the path
given as the only argument and a summary to `GITHUB_STEP_SUMMARY`.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys

# The allowlist. Not documentation, so a full run: `contracts/**` (its `.md` too, the
# `contracts` job reads them), `crates/**/tests/**` (fixtures such as render goldens),
# `docs/*.toml`, `ci/**`, `.github/**` and every other path.
DOCS = re.compile(
    r"(?:docs|deploy)/(?:[^/]+/)*[^/]+\.md|[^/]+\.md|crates/[^/]+/(?:AGENTS|README)\.md|LICENSE"
)
EVALS = re.compile(r"crates/(?:garden|memory)/.+|ci/paseka-evals(?:-snapshots)?\.pin")
DIFFED = ("pull_request", "push")


class SelectionError(ValueError):
    pass


def git(*args: str, cwd: str | None = None) -> bytes:
    try:
        return subprocess.run(["git", *args], cwd=cwd, capture_output=True, check=True).stdout
    except (OSError, subprocess.CalledProcessError) as exc:
        raise SelectionError(f"git {args[0]} failed") from exc


def changed_paths(data: bytes) -> list[tuple[str, tuple[str, ...]]]:
    """Parse `git diff --name-status -z -M`, keeping both paths of a rename or copy."""
    parts = data.split(b"\0")
    if parts.pop() != b"":
        raise SelectionError("unterminated diff")
    changes = []
    while parts:
        status = parts.pop(0).decode("ascii", "replace")
        if not re.fullmatch(r"[AMD]|[RC][0-9]+", status):
            raise SelectionError(f"unsupported diff status {status!r}")
        count = 2 if status[0] in "RC" else 1
        if len(parts) < count:
            raise SelectionError("incomplete diff")
        try:
            paths = tuple(parts.pop(0).decode("utf-8") for _ in range(count))
        except UnicodeDecodeError as exc:
            raise SelectionError("undecodable diff path") from exc
        if any(not p or p.startswith("/") or ".." in p.split("/") for p in paths):
            raise SelectionError("unsafe diff path")
        changes.append((status, paths))
    return changes


def documentation(path: str) -> bool:
    return DOCS.fullmatch(path) is not None


def evals_path(path: str) -> bool:
    return EVALS.fullmatch(path) is not None and not documentation(path)


def select(event: str, base_sha: str, run_git=git) -> dict:
    """The plan: `docs_only` true only for a pull request whose every path is documentation;
    `evals` false only for a pull request or push whose diff has paths and none of the evals."""
    plan = {"event": event, "base_sha": base_sha, "docs_only": False, "evals": True, "paths": []}
    if event not in DIFFED:
        plan["reason"] = f"event {event or 'unknown'} runs in full"
        return plan
    try:
        if not re.fullmatch(r"[0-9a-f]{40,64}", base_sha):
            raise SelectionError("no exact base SHA")
        changes = changed_paths(
            run_git("diff", "--name-status", "-z", "-M", f"{base_sha}...HEAD", "--")
        )
    except SelectionError as exc:
        plan["reason"] = f"full run: {exc}"
        return plan
    paths = sorted({p for _, items in changes for p in items})
    plan["paths"] = paths
    plan["evals"] = not paths or any(evals_path(p) for p in paths)
    if event != "pull_request":
        plan["reason"] = f"event {event} runs in full"
    elif not paths:
        plan["reason"] = "empty diff runs in full"
    elif not all(documentation(p) for p in paths):
        plan["reason"] = "a path outside the docs allowlist"
    else:
        plan["docs_only"] = True
        plan["reason"] = "all old and new paths are documentation"
    return plan


def summary(plan: dict) -> str:
    mode = "docs-only: heavy jobs skipped" if plan["docs_only"] else "full"
    evals = ("run" if plan["evals"] else
             "skipped: no path of the garden, the memory or an evals pin outside the docs allowlist")
    lines = ["## CI selection", "", f"- Mode: {mode}", f"- Reason: {plan['reason']}",
             f"- Snapshot evals: {evals}"]
    lines += [
        f"- `{p}`{'' if documentation(p) else ' (not documentation)'}"
        f"{' (snapshot evals)' if evals_path(p) else ''}"
        for p in plan["paths"][:200]
    ]
    return "\n".join(lines) + "\n"


def main(argv: list[str]) -> int:
    try:
        plan = select(os.environ.get("GITHUB_EVENT_NAME", ""), os.environ.get("BASE_SHA", ""))
    except Exception as exc:  # any surprise is a full run, never a skipped check
        plan = {"docs_only": False, "evals": True, "paths": [],
                "reason": f"full run: selector error {exc}"}
    value = "true" if plan["docs_only"] else "false"
    evals = "true" if plan["evals"] else "false"
    print(f"docs_only={value} evals={evals}: {plan['reason']}")
    if len(argv) > 1:
        with open(argv[1], "w", encoding="utf-8") as f:
            json.dump(plan, f, indent=2)
    for name, text in (("GITHUB_OUTPUT", f"docs_only={value}\nevals={evals}\n"),
                       ("GITHUB_STEP_SUMMARY", summary(plan))):
        if os.environ.get(name):
            with open(os.environ[name], "a", encoding="utf-8") as f:
                f.write(text)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
