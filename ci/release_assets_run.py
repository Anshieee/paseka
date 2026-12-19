"""Test of ``ci/release_assets.sh`` on synthetic releases: the assets it writes, unpacked, and its
refusals, each one error annotation naming the step with no assets left (ADR-0112 section 5).
``python3 ci/release_assets_run.py WORKDIR``; exit 1 on a failed check."""

from __future__ import annotations

import hashlib
import io
import subprocess
import sys
import tarfile
from pathlib import Path

from annotations import Notices
from inbox_load import Failure

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "ci/release_assets.sh"
ARCHIVE = "paseka-x86_64-unknown-linux-musl.tar.gz"
SUM = f"{ARCHIVE}.sha256"
TIMEOUT = 60.0
BINARIES = ("paseka", "paseka-inbox", "paseka-engine", "paseka-aims", "paseka-web", "paseka-tg", "paseka-connectors",
            "paseka-connectors-https", "paseka-connector-custom",
            "paseka-memory", "paseka-hive-mcp", "paseka-priv", "paseka-backup", "paseka-feedback", "paseka-feedback-upload", "paseka-garden",
            "paseka-garden-embed", "paseka-plugins", "paseka-plugin-nutrition", "paseka-plugin-finances", "paseka-plugin-activity", "paseka-plugin-garmin",
            "paseka-api")
CONNECTOR = ("connectors/test/paseka-connector-test", "connectors/test/connector.json")
# The hive files deploy/install.sh --verify requires (ADR-0158); VERSION holds a build identity.
HIVE = ("hive-py/VERSION", "hive-py/bin/paseka-hive", "hive-py/scripts/hive.py", "hive-py/requirements.lock")
FOLD = "release assets"


def make_release(path: Path, skip: str = "") -> dict[str, tuple[bytes, int]]:
    """A release directory of synthetic files with SHA256SUMS; its files by relative path."""
    files: dict[str, tuple[bytes, int]] = {}
    for name in (*BINARIES, *CONNECTOR, *HIVE):
        if name == skip:
            continue
        mode = 0o644 if name.endswith((".json", ".py", ".lock", "VERSION")) else 0o755
        data = b"v0.0.0-synthetic-0-g0000000\n" if name == "hive-py/VERSION" else f"synthetic {name}\n".encode()
        files[name] = (data, mode)
    for name, (data, mode) in files.items():
        target = path / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)
        target.chmod(mode)
    sums = "".join(f"{hashlib.sha256(data).hexdigest()}  {name}\n"
                   for name, (data, _) in files.items())
    (path / "SHA256SUMS").write_text(sums)
    files["SHA256SUMS"] = (sums.encode(), (path / "SHA256SUMS").stat().st_mode & 0o7777)
    return files


def run(release: Path, assets: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(["bash", str(SCRIPT), str(release), str(assets)], cwd=ROOT,
                          capture_output=True, text=True, timeout=TIMEOUT, check=False)


def errors(done: subprocess.CompletedProcess[str]) -> list[str]:
    return [line for line in done.stdout.splitlines() if line.startswith("::error")]


def unpacked(archive: bytes) -> dict[str, tuple[bytes, int, int]]:
    """The regular files of the archive: bytes, mode and owner uid by path."""
    found = {}
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
        for member in tar.getmembers():
            if not member.isfile():
                raise Failure(f"the archive holds {member.name}, which is not a regular file")
            extracted = tar.extractfile(member)
            if extracted is None:
                raise Failure(f"cannot read {member.name} from the archive")
            found[member.name] = (extracted.read(), member.mode, member.uid)
    return found


def accepted(work: Path) -> str:
    release = work / "release"
    files = make_release(release)
    assets = work / "assets"
    done = run(release, assets)
    if done.returncode != 0 or errors(done):
        raise Failure(f"exit {done.returncode}, stdout {done.stdout!r}, stderr {done.stderr!r}")
    names = sorted(p.name for p in assets.iterdir())
    if names != sorted([ARCHIVE, SUM]):
        raise Failure(f"the assets are {names}, not {ARCHIVE} and {SUM}")
    archive = (assets / ARCHIVE).read_bytes()
    want_line = f"{hashlib.sha256(archive).hexdigest()}  {ARCHIVE}\n"
    if (assets / SUM).read_text() != want_line:
        raise Failure(f"{SUM} reads {(assets / SUM).read_text()!r}, not {want_line!r}")
    found = unpacked(archive)
    want = {name: (data, mode, 0) for name, (data, mode) in files.items()}
    if found != want:
        modes = {name: oct(mode) for name, (_, mode, _) in found.items()}
        raise Failure(f"the archive holds {modes}, not the files of {sorted(want)}")
    notice = "::notice title=release assets::"
    if not any(line.startswith(notice) for line in done.stdout.splitlines()):
        raise Failure(f"no notice in {done.stdout!r}")
    again = work / "assets-again"
    second = run(release, again)
    if second.returncode != 0 or (again / ARCHIVE).read_bytes() != archive:
        raise Failure(f"a second run: exit {second.returncode}, not the same archive")
    return (f"{ARCHIVE} with SHA256SUMS and its {len(files) - 1} files, bytes, modes and owner 0, "
            f"and {SUM}; a second run the same bytes")


def refused(label: str, step: str, release: Path, assets: Path) -> str:
    done = run(release, assets)
    lines = errors(done)
    prefix = f"::error title=release assets::release assets: {step}: "
    if done.returncode != 1 or len(lines) != 1 or not lines[0].startswith(prefix):
        raise Failure(f"{label}: exit {done.returncode}, errors {lines}, not one {step} error")
    return f"{label}: exit 1 with {lines[0][len('::error title=release assets::'):]!r}"


def refusals(work: Path) -> str:
    results = []

    changed = work / "changed"
    make_release(changed)
    (changed / "paseka-engine").write_bytes(b"other bytes\n")
    results.append(refused("a file other than SHA256SUMS", "SHA256SUMS", changed,
                           work / "assets-changed"))

    missing = work / "missing"
    make_release(missing, skip="paseka-garden")
    results.append(refused("no paseka-garden", "verify", missing, work / "assets-missing"))

    malformed = work / "malformed"
    make_release(malformed)
    with (malformed / "SHA256SUMS").open("a") as sums:
        sums.write("not a sum line\n")
    results.append(refused("a malformed SHA256SUMS", "archive", malformed,
                           work / "assets-malformed"))

    for name in ("assets-changed", "assets-missing", "assets-malformed"):
        if (work / name).exists():
            raise Failure(f"{name} is left after a refusal")

    existing = work / "existing"
    make_release(existing)
    taken = work / "assets-taken"
    taken.mkdir()
    (taken / "kept").write_text("kept\n")
    results.append(refused("an existing assets directory", "assets", existing, taken))
    if sorted(p.name for p in taken.iterdir()) != ["kept"]:
        raise Failure("the existing assets directory changed")
    return "; ".join(results) + "; no assets left, an existing directory unchanged"


def main(argv: list[str]) -> int:
    if len(argv) != 1:
        print("usage: release_assets_run.py WORKDIR", file=sys.stderr)
        return 2
    work = Path(argv[0])
    work.mkdir(parents=True, exist_ok=True)
    notices = Notices()
    results = [
        notices.check(FOLD, "assets", lambda: accepted(work / "accepted")),
        notices.check(FOLD, "refused", lambda: refusals(work / "refused")),
    ]
    notices.write()
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
