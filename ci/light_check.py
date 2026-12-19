"""Run the light local check: only steps that compile nothing, planned from the changed paths.

Stdlib only, Python 3.9+: ``python3 -m ci.light_check``. Always ``cargo fmt --all --check``, then
``cargo metadata --locked`` of each workspace whose lockfile changed, then ``shellcheck`` of
``ci/*.sh`` and ``deploy/*.sh`` (the CI "Shell scripts" step) when a shell script changed and
shellcheck is on PATH. It never builds, checks,
lints or tests: ``cargo xtask check``, clippy, nextest, doctests and deny run in CI.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
from pathlib import Path
from typing import NamedTuple

from ci.broad_check import _cargo

ROOT = Path(__file__).resolve().parent.parent
BASE_REF = "origin/main"
LOCK_MANIFESTS = {
    "Cargo.lock": "Cargo.toml",
    "fuzz/Cargo.lock": "fuzz/Cargo.toml",
    "fuzz/replay/Cargo.lock": "fuzz/replay/Cargo.toml",
}


class Step(NamedTuple):
    argv: list[str]
    quiet: bool = False


def shell_changed(changed: list[str]) -> bool:
    """True when a changed path is a top-level shell script of ci/ or deploy/ (CI's globs)."""
    for path in changed:
        parts = path.split("/")
        if len(parts) == 2 and parts[0] in ("ci", "deploy") and parts[1].endswith(".sh") \
                and len(parts[1]) > len(".sh"):
            return True
    return False


def plan(changed: list[str], cargo: str, shellcheck: str | None = None,
         shell_scripts: list[str] | tuple[str, ...] = ()) -> list[Step]:
    """Returns fmt, a stdout-discarding metadata step per changed lockfile, then shellcheck.

    The shellcheck step runs over every ``ci/*.sh`` and ``deploy/*.sh`` script, like CI, but
    only when one of them changed and shellcheck is available; otherwise it is not planned.
    """
    steps = [Step([cargo, "fmt", "--all", "--check"])]
    for lock, manifest in LOCK_MANIFESTS.items():
        if lock in changed:
            steps.append(Step([cargo, "metadata", "--locked", "--format-version", "1",
                               "--manifest-path", manifest], quiet=True))
    if shellcheck and shell_scripts and shell_changed(changed):
        steps.append(Step([shellcheck, *shell_scripts]))
    return steps


def _git(*args: str) -> str:
    done = subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True, check=False)
    if done.returncode != 0:
        raise SystemExit(f"light_check: git {' '.join(args)} failed: {done.stderr.strip()}")
    return done.stdout


def changed_paths() -> list[str]:
    """Paths changed since the merge base with ``origin/main``, plus untracked files."""
    found = subprocess.run(["git", "rev-parse", "--verify", "--quiet", BASE_REF + "^{commit}"],
                           cwd=ROOT, capture_output=True, check=False)
    if found.returncode != 0:
        raise SystemExit(f"light_check: no {BASE_REF} ref; run `git fetch origin main` first")
    base = _git("merge-base", "HEAD", BASE_REF).strip()
    diffed = _git("diff", "--name-only", "--no-renames", "-z", base)
    untracked = _git("ls-files", "--others", "--exclude-standard", "-z")
    return sorted({path for path in (diffed + untracked).split("\0") if path})


def main() -> int:
    cargo = _cargo()
    env = dict(os.environ)
    env["PATH"] = str(Path(cargo).parent) + os.pathsep + env.get("PATH", "")
    changed = changed_paths()
    shellcheck = shutil.which("shellcheck")
    if shell_changed(changed) and not shellcheck:
        print("light_check: skipped shellcheck (not on PATH)", file=sys.stderr, flush=True)
    shell_scripts = sorted(str(path.relative_to(ROOT))
                           for pattern in ("ci/*.sh", "deploy/*.sh") for path in ROOT.glob(pattern))
    for step in plan(changed, cargo, shellcheck, shell_scripts):
        shown = " ".join(step.argv[1:]) if step.argv[0] == cargo else \
            " ".join([Path(step.argv[0]).name, *step.argv[1:]])
        status = subprocess.run(step.argv, cwd=ROOT, env=env, check=False,
                                stdout=subprocess.DEVNULL if step.quiet else None).returncode
        if status != 0:
            print(f"light_check: FAILED ({status}) {shown}", file=sys.stderr, flush=True)
            return status
        print("light_check: ok " + shown, file=sys.stderr, flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
