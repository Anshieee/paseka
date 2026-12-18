"""The version numbers of the release cycle (ADR-0153, amendments of 2026-12-08).

Reads the repository's tag names (``git tag -l 'v*'``), or branch names for ``branch``, one per
line on stdin, and prints one answer on stdout:

- ``nightly --date YYYYMMDD``: the tag of tonight's nightly of ``main``,
  ``v0.M.P-nightly.YYYYMMDD``, where ``0.M.P`` is the release the nightly leads to (``upcoming``).
- ``cut [--minor]``: the Thursday cut, as ``key=value`` lines for ``$GITHUB_OUTPUT``: ``version``
  (``0.M.P``), ``branch`` (``release/0.M``) and ``base``, the tag a new branch starts at.
- ``candidate --branch release/0.M``: the next release candidate tag of that branch,
  ``v0.M.P-rc.N``.
- ``branch``: the current release branch, the ``release/0.M`` of the highest ``M``.
- ``recent-cut``: reads the JSON list of ``gh pr list --json url,title,headRefName`` of the pull
  requests into a release branch instead, and prints the url of the first that is a cut, or
  nothing. A cut is a pull request titled ``release: cut 0.M.P`` whose head is ``cut/0.M.P`` (the
  branch ``cut.yml`` makes) or ``main`` (the cuts before it); a backport whose title only contains
  the words, such as ``backport: ci(release): cut ...``, is none (issue #999: GitHub's search
  drops the punctuation of a quoted phrase, so it matched those).
- ``ref-failure --repo O/R --failed token|git/tags|git/refs --ref REF --sha SHA [--error TEXT]``:
  reads nothing; prints the ``::error`` line of a release ref the workflow could not create and
  the exact ``gh api`` commands that create it by hand.

The rules, which the ADR states in words:

- A *release* is a plain tag ``v0.M.P``. A *candidate* is ``v0.M.P-rc.N``; it is *open* while no
  release ``v0.M.P`` exists. Every other tag with a ``-`` (``-alpha.N``, ``-nightly.D``) is a build
  of ``main``.
- The *upcoming* release, the one ``main`` leads to, is the patch after the highest version that is
  released or has a candidate. With neither (before the first Thursday cut) it is the highest core
  version ``0.M.P`` of any tag, the version the alphas and nightlies already lead to. So a nightly
  sorts by semver after the current release and its candidates and before the release it leads to,
  and every next nightly after the one before.
- The cut takes the open candidate's version when there is one (a hotfix candidate made by a
  backport earlier in the week), else the upcoming release, else, with ``--minor``, ``0.(M+1).0``.
  Its branch is ``release/0.M`` of that version; a branch that does not exist yet starts at the
  newest release tag, or at the newest tag while there is no release.
- A branch's candidate: the open candidate version of its minor, else the patch after its newest
  release, else ``0.M.0``; ``N`` is one more than the highest of that version.

Exit 1 with one line on stderr when there is no answer (no tag at all, a malformed argument).
"""

from __future__ import annotations

import argparse
import json
import re
import sys

TAG = re.compile(r"^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z.-]+))?$")
RC = re.compile(r"^rc\.([1-9]\d*)$")
BRANCH = re.compile(r"^release/(0|[1-9]\d*)\.(0|[1-9]\d*)$")
CUT_TITLE = re.compile(r"^release: cut ((?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*))$")
DATE = re.compile(r"^\d{8}$")
REPO = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$")
SHA = re.compile(r"^[0-9a-f]{40}$")
FAILED = ("token", "git/tags", "git/refs")

Core = tuple[int, int, int]


class CycleError(Exception):
    pass


def parse(tag: str) -> tuple[Core, str | None] | None:
    """``(core, pre-release)`` of a tag ``vX.Y.Z[-PRE]``, or None for any other name."""
    m = TAG.match(tag.strip())
    if not m:
        return None
    return (int(m[1]), int(m[2]), int(m[3])), m[4]


def _pre_key(pre: str) -> tuple:
    # Semver 11.4: numeric identifiers sort numerically and before alphanumeric ones.
    return tuple((0, int(p), "") if p.isdigit() else (1, 0, p) for p in pre.split("."))


def sort_key(tag: str) -> tuple:
    """The semver order of a tag: a release after each of its pre-releases."""
    parsed = parse(tag)
    if parsed is None:
        raise CycleError(f"not a version tag: {tag}")
    core, pre = parsed
    return (core, 1, ()) if pre is None else (core, 0, _pre_key(pre))


def _tags(names: list[str]) -> list[tuple[Core, str | None]]:
    return [p for p in (parse(n) for n in names) if p is not None]


def releases(names: list[str]) -> set[Core]:
    return {core for core, pre in _tags(names) if pre is None}


def candidates(names: list[str]) -> dict[Core, int]:
    """The highest ``N`` of each version's ``-rc.N``."""
    found: dict[Core, int] = {}
    for core, pre in _tags(names):
        m = RC.match(pre or "")
        if m:
            found[core] = max(found.get(core, 0), int(m[1]))
    return found


def open_candidates(names: list[str]) -> list[Core]:
    done = releases(names)
    return sorted(core for core in candidates(names) if core not in done)


def upcoming(names: list[str]) -> Core:
    """The release ``main`` leads to."""
    cut = releases(names) | set(candidates(names))
    if cut:
        major, minor, patch = max(cut)
        return (major, minor, patch + 1)
    cores = [core for core, _ in _tags(names)]
    if not cores:
        raise CycleError("no version tag v<major>.<minor>.<patch>[-<pre>] in the input")
    return max(cores)


def text(core: Core) -> str:
    return ".".join(map(str, core))


def nightly(names: list[str], date: str) -> str:
    if not DATE.match(date):
        raise CycleError(f"--date must be YYYYMMDD, not {date}")
    return f"v{text(upcoming(names))}-nightly.{date}"


def cut(names: list[str], minor: bool) -> dict[str, str]:
    pending = open_candidates(names)
    if pending:
        version = pending[-1]
        if minor and version[2] != 0:
            raise CycleError(
                f"the candidate v{text(version)} is open: release it (or let a later patch "
                "candidate replace it) before cutting a new minor"
            )
    else:
        version = upcoming(names)
        if minor and version[2] != 0:
            version = (version[0], version[1] + 1, 0)
    plain = sorted(releases(names))
    if plain:
        base = f"v{text(plain[-1])}"
    else:
        base = max((n.strip() for n in names if parse(n)), key=sort_key)
    return {
        "version": text(version),
        "branch": f"release/{version[0]}.{version[1]}",
        "base": base,
    }


def candidate(names: list[str], branch: str) -> str:
    m = BRANCH.match(branch)
    if not m:
        raise CycleError(f"not a release branch release/<major>.<minor>: {branch}")
    major, minor = int(m[1]), int(m[2])
    pending = [c for c in open_candidates(names) if c[:2] == (major, minor)]
    if pending:
        version = pending[-1]
    else:
        patches = [c[2] for c in releases(names) if c[:2] == (major, minor)]
        version = (major, minor, max(patches) + 1) if patches else (major, minor, 0)
    return f"v{text(version)}-rc.{candidates(names).get(version, 0) + 1}"


def branch(names: list[str]) -> str:
    found = []
    for n in names:
        m = BRANCH.match(n.strip().removeprefix("refs/heads/"))
        if m:
            found.append((int(m[1]), int(m[2])))
    if not found:
        raise CycleError("no release branch release/<major>.<minor> in the input")
    major, minor = max(found)
    return f"release/{major}.{minor}"


def recent_cut(pulls: list[dict]) -> str:
    """The url of the first cut among ``pulls`` (``gh pr list --json url,title,headRefName``).

    An empty string when none of them is a cut.
    """
    for pull in pulls:
        if not isinstance(pull, dict):
            raise CycleError("not a pull request object in the input")
        title = pull.get("title")
        found = CUT_TITLE.match(title) if isinstance(title, str) else None
        if found and pull.get("headRefName") in (f"cut/{found.group(1)}", "main"):
            return str(pull.get("url", ""))
    return ""


def ref_failure(repo: str, failed: str, ref: str, sha: str, error: str = "") -> list[str]:
    """The ``::error`` line naming the failed call, ref and sha, then the commands to run by hand.

    ``sha`` is the commit, except after a failed ``git/refs`` of a tag: the tag object made before.
    """
    if not REPO.match(repo):
        raise CycleError(f"not a repository owner/name: {repo}")
    if failed not in FAILED:
        raise CycleError(f"--failed must be one of {', '.join(FAILED)}, not {failed}")
    if not SHA.match(sha):
        raise CycleError(f"not a 40-digit hex sha: {sha}")
    name = ref.removeprefix("refs/tags/")
    is_tag = name != ref and parse(name) is not None
    is_branch = ref.startswith("refs/heads/") and BRANCH.match(ref.removeprefix("refs/heads/"))
    if not (is_tag or is_branch):
        raise CycleError(f"not a release ref refs/heads/release/0.M or refs/tags/v*: {ref}")
    if failed == "git/tags" and not is_tag:
        raise CycleError(f"a branch has no tag object: {ref}")
    if failed == "token":
        what = f"no paseka-bot token to create {ref} at {sha}"
    elif failed == "git/tags":
        what = f"POST repos/{repo}/git/tags of {ref} at commit {sha} failed"
    else:
        what = f"POST repos/{repo}/git/refs of {ref} at {sha} failed"
    answer = " ".join(error.split())
    if answer:
        what += f": {answer}"
    why = (
        "Creating a release ref needs the paseka-bot App's installation with Contents RW and "
        "Workflows RW."
    )
    create = f"gh api repos/{repo}/git/refs -f ref={ref}"
    if is_tag and failed != "git/refs":
        commands = [
            f"object=$(gh api repos/{repo}/git/tags -f tag={name} -f message={name} "
            f"-f object={sha} -f type=commit --jq .sha)",
            f'{create} -f sha="$object"',
        ]
    else:
        commands = [f"{create} -f sha={sha}"]
    return [
        f"::error title=release ref {failed}::" + f"{what}. {why}".replace("%", "%25"),
        "Create it by hand with a token that may write contents and workflows (a maintainer's gh):",
        *commands,
        "Its push starts release.yml."
        if is_tag
        else "Then run cut.yml again: it opens the pull request.",
    ]


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(prog="release_cycle.py")
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("nightly").add_argument("--date", required=True)
    sub.add_parser("cut").add_argument("--minor", action="store_true")
    sub.add_parser("candidate").add_argument("--branch", required=True)
    sub.add_parser("branch")
    sub.add_parser("recent-cut")
    failure = sub.add_parser("ref-failure")
    failure.add_argument("--repo", required=True)
    failure.add_argument("--failed", required=True)
    failure.add_argument("--ref", required=True)
    failure.add_argument("--sha", required=True)
    failure.add_argument("--error", default="")
    args = parser.parse_args(argv)
    try:
        if args.command == "ref-failure":
            lines = ref_failure(args.repo, args.failed, args.ref, args.sha, args.error)
            print("\n".join(lines))
            return 0
        if args.command == "recent-cut":
            try:
                pulls = json.load(sys.stdin)
            except json.JSONDecodeError as e:
                raise CycleError(f"the input is no JSON list of pull requests: {e}") from None
            if not isinstance(pulls, list):
                raise CycleError("the input is no JSON list of pull requests")
            print(recent_cut(pulls))
            return 0
        names = [line.strip() for line in sys.stdin if line.strip()]
        if args.command == "nightly":
            print(nightly(names, args.date))
        elif args.command == "cut":
            for key, value in cut(names, args.minor).items():
                print(f"{key}={value}")
        elif args.command == "candidate":
            print(candidate(names, args.branch))
        else:
            print(branch(names))
    except CycleError as e:
        print(f"release_cycle.py: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
