"""Every binary the owner's release needs is released (issue #1016).

``python3 ci/release_bins.py`` reads every ``[[bin]]`` target of the workspace from ``cargo metadata
--no-deps`` (nothing is compiled) and fails, with one error annotation per binary, unless each is
in ``BINS`` of ``ci/release.sh``, is the connector binary ``paseka-connector-<name>`` of a name in its
``CONNECTORS``, or is in ``NOT_RELEASED`` below with the reason the owner never runs it. It also
fails on a name of those lists that no ``[[bin]]`` builds, and unless the binary lists of
``deploy/install.sh`` and ``ci/install_run.py`` (``BINS`` without the root helper ``paseka-priv``,
which the owner installs as root) and ``ci/release_assets_run.py`` hold the names of ``BINS``, so
a binary added to the release cannot be left out of the install, nor one left out of the release.
Exit 0 with one notice when all hold, 1 otherwise.
"""

from __future__ import annotations

import json
import re
import shlex
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# The [[bin]] targets the owner never runs, each with why.
NOT_RELEASED = {
    "paseka-plugin-fake": "the plugin host tests' scripted plugin program",
    "paseka-connector-mcp-synthetic": "the synthetic MCP server and CLI program the custom wrapper's tests wrap",
    "paseka-hive-mcp-fake-hive": "the fake hive CLI of paseka-hive-mcp's tests",
    "garden-eval": "the garden's retrieval eval of CI (ADR-0045 section 5)",
    "turn-tokens": "a developer's tool of the engine, behind feature turn-tokens",
    "paseka-intake": "the project's intake, its own artifact, never in the owner's release (ADR-0137)",
    "xtask": "the workspace's developer tasks",
}
# The root helper: released, but installed by the owner as root, so not in deploy/install.sh.
ROOT_ONLY = ("paseka-priv",)
# The lists of the binaries deploy/install.sh installs, which hold no ROOT_ONLY binary.
INSTALLED = ("deploy/install.sh", "ci/install_run.py")


def bash_array(text: str, name: str) -> list[str]:
    """The words of the bash array assignment ``NAME=(...)`` at the start of a line of ``text``."""
    found = re.search(rf"^{name}=\(([^)]*)\)", text, re.M)
    if not found:
        raise ValueError(f"no {name}=(...) assignment")
    return shlex.split(found.group(1), comments=True)


def install_bins(text: str) -> list[str]:
    """The binaries of deploy/install.sh: the words of its ``set -- paseka ...`` line and the
    lines it continues."""
    found = re.search(r"^set -- (paseka (?:[^\n]*\\\n)*[^\n]*)$", text, re.M)
    if not found:
        raise ValueError("no `set -- paseka ...` list")
    return found.group(1).replace("\\\n", " ").split()


def python_tuple(text: str, name: str) -> list[str]:
    """The strings of the tuple assignment ``NAME = (...)`` at the start of a line of ``text``."""
    found = re.search(rf"^{name} = \((.*?)\)\n", text, re.M | re.S)
    if not found:
        raise ValueError(f"no {name} = (...) assignment")
    return re.findall(r'"([^"]+)"', found.group(1))


def workspace_bins() -> list[str]:
    """Every [[bin]] target of the workspace's packages, by name."""
    meta = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
        cwd=ROOT, capture_output=True, text=True, check=True, timeout=300,
    )
    return sorted({target["name"] for package in json.loads(meta.stdout)["packages"]
                   for target in package["targets"] if "bin" in target["kind"]})


def check(built: list[str], bins: list[str], connectors: list[str],
          lists: dict[str, list[str]]) -> list[tuple[str, str]]:
    """The errors, (title, message) each, of the workspace's binaries ``built`` against the
    release's ``bins`` and ``connectors`` and the other binary lists ``lists`` by file."""
    errors = []
    connector_bins = [f"paseka-connector-{name}" for name in connectors]
    released = set(bins) | set(connector_bins)
    for name in built:
        if name not in released and name not in NOT_RELEASED:
            errors.append((f"unreleased {name}", (
                f"the [[bin]] {name} is neither in BINS nor a connector of CONNECTORS of ci/release.sh, "
                "nor in NOT_RELEASED of ci/release_bins.py; release it or list it there with why "
                "the owner never runs it")))
    for name in sorted(released | set(NOT_RELEASED)):
        if name not in built:
            errors.append((f"no [[bin]] {name}", (
                f"{name} is in ci/release.sh or NOT_RELEASED of ci/release_bins.py, but no "
                "[[bin]] of the workspace builds it")))
    for name in sorted(released & set(NOT_RELEASED)):
        errors.append((f"released {name}", f"{name} is released and in NOT_RELEASED"))
    for file, names in lists.items():
        want = [name for name in bins if file not in INSTALLED or name not in ROOT_ONLY]
        missing = [name for name in want if name not in names]
        extra = [name for name in names if name not in want]
        if missing or extra:
            errors.append((f"binaries of {file}", (
                f"{file} lists other binaries than BINS of ci/release.sh"
                f"{' without ' + ', '.join(ROOT_ONLY) if file in INSTALLED else ''}: "
                f"missing {', '.join(missing) or 'none'}, extra {', '.join(extra) or 'none'}")))
    return errors


def main() -> int:
    release = (ROOT / "ci/release.sh").read_text()
    bins, connectors = bash_array(release, "BINS"), bash_array(release, "CONNECTORS")
    lists = {
        "deploy/install.sh": install_bins((ROOT / "deploy/install.sh").read_text()),
        "ci/install_run.py": python_tuple((ROOT / "ci/install_run.py").read_text(), "BINS"),
        "ci/release_assets_run.py": python_tuple((ROOT / "ci/release_assets_run.py").read_text(), "BINARIES"),
    }
    built = workspace_bins()
    errors = check(built, bins, connectors, lists)
    for title, message in errors:
        print(f"::error title={title}::{message}")
    if errors:
        return 1
    print(f"::notice title=release binaries::{len(built)} [[bin]] targets: {len(bins)} in BINS, "
          f"{len(connectors)} connectors ({', '.join(connectors)}), {len(NOT_RELEASED)} not released; "
          f"deploy/install.sh, ci/install_run.py and ci/release_assets_run.py agree with BINS")
    return 0


if __name__ == "__main__":
    sys.exit(main())
