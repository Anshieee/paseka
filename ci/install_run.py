"""Test of ``deploy/install.sh`` on a release directory and fake homes (ADR-0042 section 10,
ADR-0056 section 6, ADR-0103) and of its ``--system`` mode in scratch roots (ADR-0111).

``python3 ci/install_run.py RELEASE_DIR WORKDIR`` runs the install script on RELEASE_DIR (the
files and SHA256SUMS of ``ci/release.sh``) with HOME under WORKDIR and a ``systemctl`` and
``sudo`` on PATH that record any call. It checks that every binary, the backup ``paseka-backup``
among them, the connector runner's grant holder ``paseka-connectors-https`` and the custom connector
wrapper ``paseka-connector-custom`` too, and every unit land in place with their modes and bytes, the
first-party connectors gmail and calendar in ``~/.local/share/paseka/connectors`` (manifest 0644, binary
0755), which the installed ``paseka-connectors list`` lists from there, and no test connector, no
``paseka-priv`` (the owner's root step) or other file is written but the install record, which holds the release's identity, the install time and every
binary's sha256, and the install manifest; that ``XDG_CONFIG_HOME`` moves the units, that a second run rewrites nothing,
and that a corrupted binary is refused before any copy. A first run, without a record or a
binary, says so in one line, and one without a record over a binary says in one line that it
cannot name replaced binaries; with a record, ``--verify`` (writing nothing) and the install
name exactly a binary overwritten by other bytes before any copy, the install writes a new
record, and a failed install leaves the record as it was; binaries of the release's bytes under an
older release's record get a new record with no binary copied, and a second run changes nothing.
The class slices carry their CPUWeight and CPUQuota, and the IOPS caps of a synthetic ``[host.io]`` of ``paseka.toml`` (none without it, which the output says), and a malformed
``[host.io]`` is refused before any copy; ``hive.slice`` carries its CPUWeight, and an
installed slice with a key the new one lacks is named in one line before it is replaced, a second
run naming none; with ``--connector test --dir DIR``, that exactly the test connector's files land in
``DIR/test`` with their modes, a second run rewrites nothing, a corrupted connector file is
refused by both forms before any copy, and an unknown name is refused. ``--verify`` accepts the
release, naming every binary, and refuses it, writing nothing, with any one of those binaries
removed from its files or from SHA256SUMS: the check ``ci/release.sh`` runs on its output.
Every install prints one ``info:`` line, the only line on the IOPS caps, the io controller and
the engine's sandbox. The engine's user unit gets no drop-in by default and the output says it runs without a sandbox;
``--sandbox`` adds only its ``05-sandbox.conf``, and a later run without it names and keeps 05 and
``10-deny-secrets.conf``; ``--sandbox`` with ``--verify`` or ``--connector`` is a usage error
(ADR-0117). Neither engine unit sets an option that stops ``sudo`` (``NoNewPrivileges``, one that
implies it, a capability set), nor the user unit one that makes a user namespace; both 05 drop-ins
set ``NoNewPrivileges=yes``, the system one an empty ``CapabilityBoundingSet=``, and
``systemd-analyze security --offline`` marks ``NoNewPrivileges`` off for each unit alone and on with
its 05, the user unit with 05 within the exposure threshold of job ``systemd-units``.
``--system`` for the running account with ``--root`` puts by default only the engine's system unit,
without ``NoNewPrivileges`` (ADR-0117), and its gateway proxy's units filled into the scratch root,
skipping every drop-in with one line naming ``--sandbox``; with ``--sandbox`` and synthetic
parameters it adds the drop-ins 05, 10, 20 and 30 filled and not 40, skips a drop-in whose
parameters are not given with one line naming it, adds 40 only with ``--owner-full-access``, leaves
a foreign file of the drop-in directory as it was, replaces and names a changed shipped file, says
that a second run changes nothing and changes nothing, names a mode-only drift as a change, names
and keeps an installed drop-in whose parameters were removed, and a run without ``--sandbox`` names the
sandbox's drop-ins it keeps; it refuses an unknown key, a relative path and a run without root or
``--root`` with one line before writing, and ``--params`` or ``--owner-full-access`` without
``--sandbox`` with its usage.
The hive (ADR-0158): every install puts the release's ``hive-py/`` files, but its wheels, into
``~/.local/share/paseka/hive/releases/<identity>/`` with their modes, a venv there that imports the
pinned wheel, ``current`` pointing at it and ``~/.local/bin/paseka-hive`` linked to
``current/bin/paseka-hive``, whose ``--version`` names the identity. With a ``hive.toml`` the install
migrates its store before any binary; an upgrade to a second release points ``current`` at it and
``previous`` at the first, a third removes the first, and the first installed again (a reinstall)
points ``current`` back at it, keeps the store and removes the release neither link names; a
``hive.toml`` the new release refuses fails the install with one ``hive`` line, its release neither
current nor any binary written; a ``python3`` older than 3.12 skips the hive with one line and the
rest installs.
The install manifest (ADR-0042 section 12): every install writes
``~/.local/share/paseka/install.manifest``, which lists exactly the binaries, plugin files, units
and class slices it put in place, each with its sha256, by path. Over a release derived through
symlinks that drops a plugin file and a file the owner edited and renames activity's migration
0008, the install removes the dropped file and the old migration with one ``removed`` line each,
keeps the edited file with one line and the owner's files beside them, and the release's
``paseka-plugin-activity`` migrates a new store on the package to 8; a rerun changes nothing. An
install that fails at its units removes nothing and leaves the manifest; one that fails in its
removal leaves the manifest, and the next run removes the rest and the plugin directories left
empty. An install of v0.1.0-alpha.9's shape (the tag's plugin files and units, no manifest) removes
only the files of ``deploy/install-alpha9.manifest`` that still have its bytes and that the release
drops, keeping an edited one and the owner's; that list holds the binaries, units and plugin files
of the tag, the last two with the tag's bytes. A unit the script no longer installs stays, named,
while a link enables it, and goes with the run after the link is gone. A connector the next release
drops goes with its directory, named, and the runner then lists only the one left (issue #1016).
Each check's result is one GitHub annotation; any failed check makes the exit status 1.
"""

from __future__ import annotations

import hashlib
import json
import os
import pwd
import re
import shutil
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path
from typing import Callable

from annotations import annotate

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "deploy/install.sh"
UNIT_DIR = ROOT / "deploy/systemd"
BINS = (
    "paseka", "paseka-inbox", "paseka-engine", "paseka-aims", "paseka-web", "paseka-tg", "paseka-connectors",
    "paseka-connectors-https", "paseka-connector-custom", "paseka-memory",
    "paseka-hive-mcp", "paseka-backup", "paseka-feedback", "paseka-feedback-upload", "paseka-garden", "paseka-garden-embed",
    "paseka-plugins", "paseka-plugin-nutrition", "paseka-plugin-finances", "paseka-plugin-activity", "paseka-plugin-garmin", "paseka-api",
)
UNITS = (
    "paseka-engine.service", "paseka-inbox.service", "paseka-tg.service", "paseka-plugins.service",
    "paseka-connectors.service",
    "paseka-memory.service", "paseka-hive-mcp.service", "paseka-garden.service", "paseka-night.service",
    "paseka-night.timer", "paseka-uncertain.service", "paseka-uncertain.timer", "paseka-hive-watchdog.service",
    "paseka-hive-watchdog.timer", "paseka-backup.service", "paseka-backup.timer",
    "paseka-backup-replicate.service", "paseka-backup-replica-watch.service",
    "paseka-backup-replica-watch.timer", "paseka-backup-replica-check.service",
    "paseka-backup-replica-check.timer", "paseka-alert@.service",
    "paseka-api.service",
    "paseka-hive.service", "paseka-hive-steward.service", "paseka-hive-steward.timer", "paseka-hive-rotation.service",
    "paseka-hive-rotation.timer", "paseka.slice", "hive.slice",
)
TIMERS = ("paseka-uncertain.timer", "paseka-hive-watchdog.timer", "paseka-backup.timer")
HIVE_WEIGHT = "30"
# The class slices install.sh appends caps to (ADR-0103): CPUWeight as shipped, CPUQuota percent per
# CPU, and the read and write IOPS caps of HOST_IO.
SLICES = {
    "hive-heads.slice": {"CPUWeight": "50", "cpu": 50, "io": ("99", "40")},
    "hive-urgent.slice": {"CPUWeight": "1000", "cpu": 0, "io": ("45", "20")},
    "background.slice": {"CPUWeight": "1", "cpu": 25, "io": ("75", "40")},
}
# The line install.sh prints naming the keys a slice it replaces drops.
DROPS = " drops from "
DEVICE = "/dev/vdz"
HOST_IO = f'[host.io]\ndevice = "{DEVICE}"  # synthetic\nread_iops = 300\nwrite_iops = 200\n'
NO_HOST_IO = "no [host.io] in"
RECORD = "paseka-install.record"
NO_RECORD = "binaries replaced outside install.sh cannot be named"
FIRST = "first install into "
# The one line on the IOPS caps, the io controller and the engine's sandbox, and its phrases,
# which no other line holds.
INFO = "info: "
INFO_PHRASES = (NO_HOST_IO, "io controller", "the engine's user unit ")
OUTSIDE = "binaries replaced outside install.sh since it installed "
CONNECTOR = "test"
CONNECTOR_FILES = {"connector.json": 0o644, "paseka-connector-test": 0o755}
# The first-party connectors every install puts into connectors.dir's default of bootstrap's
# paseka.toml (issue #1016); the test connector only goes with --connector.
FIRST_PARTY = ("gmail", "calendar")
CONNECTORS_DIR = ".local/share/paseka/connectors"
TIMEOUT = 60.0
SYSTEM_DIR = ROOT / "deploy/systemd/system"
SYSTEM_UNITS = ("paseka-engine.service", "paseka-qb-proxy.socket", "paseka-qb-proxy.service",
                "paseka-system-alert@.service")
DROPIN_DIR = "etc/systemd/system/paseka-engine.service.d"
DROPINS = ("05-sandbox.conf", "10-host.conf", "20-home-allowlist.conf", "30-secretary-health.conf")
FULL_ACCESS = "40-owner-full-access.conf"
PARAMS = {
    "PASEKA_HOST_DENY": "-/srv/synthetic/token /srv/synthetic/keys",
    "PASEKA_SECRETARY_CHECKOUT": "/srv/synthetic/agent",
    "PASEKA_SECRETARY_BRAIN": "/srv/synthetic/brain",
    "PASEKA_HEALTH_LOG": "/srv/synthetic/health-log",
    "PASEKA_HEALTH_DATA": "/srv/synthetic/health",
}
FOREIGN = {"50-local.conf": "[Service]\nEnvironment=SYNTHETIC=1\n", "20-home-allowlist.conf.bak": "x\n"}
# The engine's sandbox drop-ins of the user unit (ADR-0117).
USER_DROPINS = UNIT_DIR / "paseka-engine.service.d"
SANDBOX = "05-sandbox.conf"
DENY_LIST = "10-deny-secrets.conf"
# The options that stop sudo in a unit run without CAP_SYS_ADMIN, as a user unit or a system unit
# with User= is (systemd.exec(5)): NoNewPrivileges itself, the options that imply it, and a
# capability bounding set.
NO_SUDO = (
    "NoNewPrivileges", "SystemCallFilter", "SystemCallArchitectures", "SystemCallLog",
    "RestrictAddressFamilies", "RestrictNamespaces", "RestrictFileSystems", "RestrictRealtime",
    "RestrictSUIDSGID", "LockPersonality", "MemoryDenyWriteExecute", "PrivateDevices",
    "ProtectKernelTunables", "ProtectKernelModules", "ProtectKernelLogs", "ProtectClock",
    "ProtectHostname", "DynamicUser", "CapabilityBoundingSet", "AmbientCapabilities",
)
# The options for which a user manager puts a user unit into a user namespace (PrivateUsers),
# where no set-uid program gains root.
USER_NAMESPACE = (
    "PrivateUsers", "ProtectSystem", "ProtectHome", "ReadWritePaths", "ReadOnlyPaths",
    "InaccessiblePaths", "ExecPaths", "NoExecPaths", "PrivateTmp", "TemporaryFileSystem",
    "BindPaths", "BindReadOnlyPaths", "ProtectControlGroups", "ProtectProc", "ProcSubset",
    "PrivateNetwork", "PrivateIPC", "PrivateMounts", "MountAPIVFS",
)
# Tenths: the threshold of the engine's user unit with its sandbox in job systemd-units.
EXPOSURE = 58
# The hive of the release (ADR-0158), under the default XDG_DATA_HOME, and its command's link.
HIVE = ".local/share/paseka/hive"
HIVE_LINK = ".local/bin/paseka-hive"
# The install manifest and the plugin packages under the default XDG_DATA_HOME, and the list of
# the files v0.1.0-alpha.9 installed beside the script (ADR-0042 section 12).
MANIFEST = ".local/share/paseka/install.manifest"
PLUGINS = ".local/share/paseka/plugins"
BASELINE = ROOT / "deploy/install-alpha9.manifest"
ALPHA9 = "v0.1.0-alpha.9"
# A migration of a plugin renamed between two releases: the plugin host takes them by number.
MIGRATION = "plugins/activity/schema/0008-weight-layer.sql"
RENAMED = "plugins/activity/schema/0008-weight-in-the-layer.sql"
MIGRATE = {"type": "request", "id": "install-run", "op": "migrate",
           "context": {"day": "2026-01-14", "now": 1768440600, "tz": "Etc/UTC", "utc_offset": 0,
                       "day_start": "02:00", "lang": "en"},
           "settings": {}, "face": "host", "may_call": False}


class Failure(Exception):
    pass


def snapshot(home: Path) -> dict[str, tuple[str, int, int, int]]:
    """Every file under ``home`` by relative path: its SHA-256 (a symbolic link: its target), mode,
    inode and mtime."""
    found = {}
    for path in sorted(home.rglob("*")):
        st = path.lstat()
        if path.is_symlink():
            digest = f"-> {os.readlink(path)}"
        elif path.is_dir():
            continue
        else:
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
        mode = st.st_mode & 0o7777
        found[str(path.relative_to(home))] = (digest, mode, st.st_ino, st.st_mtime_ns)
    return found


def fake_tools(work: Path) -> tuple[Path, Path]:
    """A directory with a ``systemctl`` and a ``sudo`` that log their arguments and fail."""
    bindir = work / "fake-bin"
    bindir.mkdir()
    calls = work / "calls"
    for name in ("systemctl", "sudo"):
        tool = bindir / name
        tool.write_text(f'#!/bin/sh\necho "{name} $*" >> "{calls}"\nexit 1\n')
        tool.chmod(0o755)
    return bindir, calls


class Installer:
    def __init__(self, work: Path) -> None:
        self.bindir, self.calls = fake_tools(work)

    def run(
        self, release: Path, home: Path, config: Path | None = None, args: tuple[str, ...] = (),
        script: Path = SCRIPT,
    ) -> subprocess.CompletedProcess:
        return self.invoke([*args, str(release)], home, config, script)

    def system(self, home: Path, args: tuple[str, ...]) -> subprocess.CompletedProcess:
        """``--system`` for the running account with ``args``."""
        return self.invoke(["--system", account()["PASEKA_USER"], *args], home)

    def invoke(
        self, args: list[str], home: Path, config: Path | None = None, script: Path = SCRIPT
    ) -> subprocess.CompletedProcess:
        env = {k: v for k, v in os.environ.items()
               if k not in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "HIVE_CONFIG", "HIVE_DB")}
        env["HOME"] = str(home)
        env["PATH"] = f"{self.bindir}{os.pathsep}{env.get('PATH', '')}"
        if config is not None:
            env["XDG_CONFIG_HOME"] = str(config)
        done = subprocess.run(
            ["sh", str(script), *args], env=env, capture_output=True, text=True,
            timeout=TIMEOUT, check=False,
        )
        print(f"$ HOME={home} sh {script} {' '.join(args)}: exit {done.returncode}")
        print(done.stdout + done.stderr, flush=True)
        if self.calls.exists():
            raise Failure(f"the script called {self.calls.read_text().strip()!r}")
        return done


def account() -> dict[str, str]:
    """The placeholders ``--system`` fills from the running account's passwd entry."""
    entry = pwd.getpwuid(os.getuid())
    return {"PASEKA_USER": entry.pw_name, "PASEKA_UID": str(entry.pw_uid), "PASEKA_HOME": entry.pw_dir}


def params_file(path: Path, keys: tuple[str, ...]) -> Path:
    path.write_text("# synthetic\n" + "".join(f"{k}={PARAMS[k]}\n" for k in keys),
                    encoding="utf-8")
    return path


def filled(template: Path, keys: tuple[str, ...]) -> bytes:
    """``template`` with the account's placeholders and the PARAMS of ``keys`` filled."""
    text = template.read_text(encoding="utf-8")
    for key, value in {**account(), **{k: PARAMS[k] for k in keys}}.items():
        text = text.replace(f"<{key}>", value)
    if "<PASEKA_" in text:
        raise Failure(f"{template} keeps a placeholder with {keys}")
    return text.encode()


def expect_system(
    root: Path, done: subprocess.CompletedProcess, dropins: tuple[str, ...], keys: tuple[str, ...],
    foreign: tuple[str, ...] = (),
) -> str:
    """Exit 0 and under ``root`` exactly the filled system units, the filled ``dropins`` with mode
    0644 and the ``foreign`` files of the drop-in directory; returns the drop-ins as measured."""
    if done.returncode != 0:
        raise Failure(f"exit {done.returncode}: {done.stderr.strip()}")
    want = {root / "etc/systemd/system" / unit: filled(SYSTEM_DIR / unit, keys)
            for unit in SYSTEM_UNITS}
    for name in dropins:
        want[root / DROPIN_DIR / name] = filled(SYSTEM_DIR / "paseka-engine.service.d" / name, keys)
    written = {p for p in root.rglob("*") if not p.is_dir()}
    extra = written - set(want) - {root / DROPIN_DIR / name for name in foreign}
    missing = set(want) - written
    if extra or missing:
        raise Failure(f"wrote {sorted(map(str, extra))}, did not write {sorted(map(str, missing))}")
    for path, data in want.items():
        if path.is_symlink() or path.read_bytes() != data:
            raise Failure(f"{path} is not its template filled for the account and {keys}")
        if path.stat().st_mode & 0o7777 != 0o644:
            raise Failure(f"{path} has mode {path.stat().st_mode & 0o7777:o}, not 644")
    return f"{', '.join(SYSTEM_UNITS)} and the drop-ins {', '.join(dropins) or 'none'} filled, 0644"


def service_keys(path: Path) -> dict[str, str]:
    """The keys of the ``[Service]`` section of the unit or drop-in ``path``, each with its last
    value."""
    keys, section = {}, ""
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line.startswith("["):
            section = line
        elif section == "[Service]" and "=" in line and not line.startswith(("#", ";")):
            key, value = line.split("=", 1)
            keys[key.strip()] = value.strip()
    return keys


def security(unit: Path, dropins: tuple[Path, ...], work: Path) -> tuple[str, int]:
    """``systemd-analyze security --offline=yes`` of ``unit`` with ``dropins`` beside it, copied
    under a name no unit path of the host holds: the mark of its NoNewPrivileges line and the
    exposure in tenths."""
    name = "paseka-sandbox-check.service"
    shutil.rmtree(work, ignore_errors=True)
    (work / f"{name}.d").mkdir(parents=True)
    shutil.copyfile(unit, work / name)
    for dropin in dropins:
        shutil.copyfile(dropin, work / f"{name}.d" / dropin.name)
    done = subprocess.run(["systemd-analyze", "security", "--offline=yes", "--no-pager",
                           str(work / name)], capture_output=True, text=True, timeout=TIMEOUT,
                          check=False)
    out = done.stdout + done.stderr
    marks = [line.split()[0] for line in out.splitlines() if "NoNewPrivileges=" in line]
    level = [line for line in out.splitlines() if "Overall exposure level" in line]
    if len(marks) != 1 or len(level) != 1:
        raise Failure(f"systemd-analyze security of {unit} with {[d.name for d in dropins]}: "
                      f"exit {done.returncode}: {out[-600:]!r}")
    measured = level[0].split(":", 1)[1].split()[0]
    return marks[0], int(measured.replace(".", ""))


def skipped(done: subprocess.CompletedProcess, name: str, *named: str) -> str:
    """The one output line that skips the drop-in ``name``, naming each of ``named``."""
    lines = [line for line in done.stdout.splitlines() if line.startswith(f"skipped {name}")]
    if len(lines) != 1 or not all(word in lines[0] for word in named):
        raise Failure(f"not one line skipping {name} naming {named}: {lines}")
    return lines[0]


def cpus() -> int:
    return int(subprocess.run(["nproc"], capture_output=True, text=True, check=True).stdout)


def slice_caps(path: Path) -> dict[str, str]:
    """The keys of the ``[Slice]`` section of the installed slice ``path``."""
    keys, section = {}, ""
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith("["):
            section = line
        elif section == "[Slice]" and "=" in line:
            key, value = line.split("=", 1)
            if key in keys:
                raise Failure(f"{path} sets {key} twice")
            keys[key] = value
    return keys


def expect_slices(units: Path, host_io: bool) -> str:
    """Each class slice in ``units`` is its shipped file followed by its caps: CPUWeight,
    CPUQuota and, with ``host_io``, the IOPS caps on DEVICE; returns them as measured."""
    found = []
    for name, want in SLICES.items():
        caps = {"CPUWeight": want["CPUWeight"]}
        if want["cpu"]:
            caps["CPUQuota"] = f"{cpus() * want['cpu']}%"
        if host_io:
            caps["IOReadIOPSMax"] = f"{DEVICE} {want['io'][0]}"
            caps["IOWriteIOPSMax"] = f"{DEVICE} {want['io'][1]}"
        path = units / name
        if not path.read_bytes().startswith((UNIT_DIR / name).read_bytes()):
            raise Failure(f"{path} does not start with the shipped {name}")
        got = slice_caps(path)
        if got != caps:
            raise Failure(f"{path} has [Slice] {got}, not {caps}")
        if any(key.startswith("IOWeight") for key in got):
            raise Failure(f"{path} sets IOWeight")
        found.append(f"{name} " + " ".join(f"{k}={v}" for k, v in got.items()))
    return "; ".join(found)


def expect_info(done: subprocess.CompletedProcess) -> str:
    """The one ``info:`` line of an install, the only line holding one of ``INFO_PHRASES``."""
    lines = done.stdout.splitlines()
    info = [line for line in lines if line.startswith(INFO)]
    stray = [line for line in lines
             if not line.startswith(INFO) and any(phrase in line for phrase in INFO_PHRASES)]
    if len(info) != 1 or stray:
        raise Failure(f"want one line starting {INFO!r} and no other naming {INFO_PHRASES}, got "
                      f"{info} and {stray}")
    return info[0]


def expect_io_controller(done: subprocess.CompletedProcess) -> str:
    """The output names a missing io controller of the user manager, or that it cannot tell."""
    uid = os.getuid()
    path = Path(f"/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/cgroup.controllers")
    try:
        delegated = "io" in path.read_text(encoding="ascii").split()
    except OSError:
        want = f"cannot read {path}"
    else:
        want = "" if delegated else "the user manager has no io controller"
    if want and want not in done.stdout:
        raise Failure(f"the output does not say {want!r}")
    return want or "the user manager has the io controller"


def identity(release: Path) -> str:
    """The identity the release's ``paseka-engine --version`` names."""
    out = subprocess.run([str(release / "paseka-engine"), "--version"], capture_output=True,
                         text=True, timeout=TIMEOUT, check=True).stdout.strip()
    name, _, found = out.partition(" ")
    if name != "paseka-engine" or not found:
        raise Failure(f"paseka-engine --version answers {out!r}")
    return found


def expect_record(release: Path, home: Path, since: datetime) -> str:
    """The install record in ``home/.local/bin`` names the release's identity, a UTC install time
    from ``since`` on and the release sha256 of every binary; returns its identity and time."""
    path = home / ".local/bin" / RECORD
    lines = path.read_text(encoding="utf-8").splitlines()
    want_head = f"identity {identity(release)}"
    if len(lines) != 2 + len(BINS) or lines[0] != want_head:
        raise Failure(f"{path} holds {lines!r}, not {want_head!r}, the time and {len(BINS)} sums")
    key, _, stamp = lines[1].partition(" ")
    try:
        at = datetime.strptime(stamp, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
    except ValueError as e:
        raise Failure(f"{path} has {lines[1]!r}: {e}") from e
    if key != "installed" or not since.replace(microsecond=0) <= at <= datetime.now(timezone.utc):
        raise Failure(f"{path} has {lines[1]!r}, not an install time since {since:%H:%M:%S}")
    sums = [f"sha256 {hashlib.sha256((release / bin).read_bytes()).hexdigest()} {bin}"
            for bin in BINS]
    if lines[2:] != sums:
        raise Failure(f"{path} lists {lines[2:]!r}, not the release's sums {sums!r}")
    return f"{lines[0]}, {lines[1]} and the sha256 of the {len(BINS)} binaries"


def listing(done: subprocess.CompletedProcess) -> tuple[int, list[str]]:
    """The index of the heading of replaced binaries in the output and the lines under it."""
    lines = done.stdout.splitlines()
    heads = [i for i, line in enumerate(lines) if line.startswith(OUTSIDE)]
    if len(heads) != 1:
        raise Failure(f"not one heading {OUTSIDE!r}: {done.stdout!r}")
    under = []
    for line in lines[heads[0] + 1:]:
        if not line.startswith("  "):
            break
        under.append(line)
    return heads[0], under


def expect_installed(
    release: Path, home: Path, units: Path, done: subprocess.CompletedProcess,
    config: Path | None = None, owner: dict[Path, bytes] | None = None,
) -> str:
    """Exit 0, the binaries in ``home/.local/bin``, the units and class slices in ``units``, the
    manifest listing them and the plugin files, the ``owner`` files with their bytes and, when
    given, the ``config`` file left as it was, nothing else; returns the slices' caps."""
    if done.returncode != 0:
        raise Failure(f"exit {done.returncode}: {done.stderr.strip()}")
    want = {path: (data, path.stat().st_mode & 0o7777) for path, data in (owner or {}).items()}
    want[home / MANIFEST] = (expect_manifest(release, home, units), 0o644)
    for bin in BINS:
        want[home / ".local/bin" / bin] = ((release / bin).read_bytes(), 0o755)
    for unit in UNITS:
        want[units / unit] = ((UNIT_DIR / unit).read_bytes(), 0o644)
    for name in SLICES:
        want[units / name] = ((units / name).read_bytes(), 0o644)
    record = home / ".local/bin" / RECORD
    if record.exists():
        want[record] = (record.read_bytes(), record.stat().st_mode & 0o7777)
    # The plugin packages of the release, copied into plugins.dir's default (ADR-0129), and its
    # connectors but test into connectors.dir's default of bootstrap's paseka.toml (issue #1016).
    for line in (release / "SHA256SUMS").read_text(encoding="utf-8").splitlines():
        name = line.split(maxsplit=1)[-1].lstrip("*")
        if name.startswith("plugins/"):
            target = home / ".local/share/paseka" / name
            want[target] = ((release / name).read_bytes(), 0o644)
        elif first_party(name):
            target = home / ".local/share/paseka" / name
            mode = 0o644 if name.endswith("/connector.json") else 0o755
            want[target] = ((release / name).read_bytes(), mode)
    # The hive's files but its wheels (ADR-0158); its venv and links are checked by expect_hive.
    hive = home / HIVE / "releases" / hive_identity(release)
    for name, data in hive_files(release).items():
        want[hive / name] = (data, 0o755 if name.startswith("bin/") else 0o644)
    roots = {home, units}
    if config is not None:
        want[config] = (config.read_bytes(), config.stat().st_mode & 0o7777)
        roots.add(config.parent)
    written = {p for root in roots if root.exists() for p in root.rglob("*")
               if not p.is_dir() and hive / "venv" not in p.parents and p != home / HIVE_LINK
               and "__pycache__" not in p.parts}
    if written != set(want):
        raise Failure(f"wrote {sorted(map(str, written ^ set(want)))} beyond the expected files")
    for path, (data, mode) in want.items():
        if path.is_symlink() or path.read_bytes() != data:
            raise Failure(f"{path} differs from its source")
        if path.stat().st_mode & 0o7777 != mode:
            raise Failure(f"{path} has mode {path.stat().st_mode & 0o7777:o}, not {mode:o}")
    host_io = config is not None and "[host.io]" in config.read_text(encoding="utf-8")
    expect_info(done)
    if (NO_HOST_IO in done.stdout) == host_io:
        raise Failure(f"the output {'names' if host_io else 'does not name'} {NO_HOST_IO!r}")
    caps = expect_slices(units, host_io)
    hive = slice_caps(units / "hive.slice")
    if hive != {"CPUWeight": HIVE_WEIGHT}:
        raise Failure(f"{units / 'hive.slice'} has [Slice] {hive}, not CPUWeight={HIVE_WEIGHT}")
    for command in ("systemctl --user daemon-reload", "systemctl --user enable --now",
                    "paseka-priv is not installed here"):
        if command not in done.stdout:
            raise Failure(f"the output does not print {command!r}")
    enables = [line.split() for line in done.stdout.splitlines()
               if line.strip().startswith("systemctl --user enable --now")]
    for timer in TIMERS:
        if not any(timer in words for words in enables):
            raise Failure(f"no printed enable line names {timer}")
    return (f"{caps}; hive.slice CPUWeight={HIVE_WEIGHT}; {expect_io_controller(done)}; "
            f"{expect_hive(release, home)}")


def first_party(name: str) -> bool:
    """Whether the release file ``name`` is a file of a connector every install puts in place."""
    return name.startswith("connectors/") and not name.startswith(f"connectors/{CONNECTOR}/")


def connectors_listed(home: Path, work: Path, names: tuple[str, ...] = FIRST_PARTY) -> list[str]:
    """The names the installed ``paseka-connectors list`` lists, exiting 0, on a config that
    enables ``names`` in the installed connectors directory."""
    config = work / "connectors-list.toml"
    config.write_text(f'[connectors]\ndir = "{home / CONNECTORS_DIR}"\n'
                      f'enabled = "{", ".join(names)}"\n', encoding="utf-8")
    done = subprocess.run([str(home / ".local/bin/paseka-connectors"), "list", "--config", str(config)],
                          capture_output=True, text=True, check=False, timeout=TIMEOUT)
    if done.returncode != 0 or done.stderr.strip():
        raise Failure(f"paseka-connectors list exits {done.returncode}: {done.stderr.strip()}")
    return [line.split()[0] for line in done.stdout.splitlines() if line.strip()]


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def released(release: Path) -> dict[str, str]:
    """The files of ``release``'s SHA256SUMS with their sums."""
    found = {}
    for line in (release / "SHA256SUMS").read_text(encoding="utf-8").splitlines():
        digest, name = line.split(maxsplit=1)
        found[name.lstrip("*")] = digest
    return found


def manifest_entries(release: Path, units: Path, unit_names: tuple[str, ...] = UNITS) -> dict[str, str]:
    """The paths the manifest lists after an install of ``release`` with the sums of their files:
    the binaries and plugin files with their SHA256SUMS sums, the units ``unit_names`` and the
    class slices in ``units`` with the sums of the installed files."""
    found = {}
    for name, digest in released(release).items():
        if name in BINS:
            found[f"bin/{name}"] = digest
        elif name.startswith("plugins/") or first_party(name):
            found[name] = digest
    for unit in (*unit_names, *SLICES):
        found[f"units/{unit}"] = sha256(units / unit)
    return found


def manifest_of(home: Path) -> dict[str, str]:
    """The manifest in ``home`` by path, after its one comment line."""
    lines = (home / MANIFEST).read_text(encoding="utf-8").splitlines()
    if not lines or not lines[0].startswith("# "):
        raise Failure(f"{home / MANIFEST} does not start with its comment line: {lines[:1]}")
    found = {}
    for line in lines[1:]:
        digest, sep, name = line.partition("  ")
        if not sep or len(digest) != 64 or name in found:
            raise Failure(f"{home / MANIFEST} has the line {line!r}")
        found[name] = digest
    if list(found) != sorted(found):
        raise Failure(f"{home / MANIFEST} is not ordered by path")
    return found


def expect_manifest(
    release: Path, home: Path, units: Path, unit_names: tuple[str, ...] = UNITS,
    more: dict[str, str] | None = None,
) -> bytes:
    """The manifest in ``home`` lists exactly ``manifest_entries`` and ``more``; returns its
    bytes."""
    want = {**manifest_entries(release, units, unit_names), **(more or {})}
    got = manifest_of(home)
    if got != want:
        diff = sorted(k for k in got.keys() | want.keys() if got.get(k) != want.get(k))
        raise Failure(f"{home / MANIFEST} differs from the files put in place at {diff[:8]}")
    return (home / MANIFEST).read_bytes()


def derived(
    release: Path, tree: Path, drop: tuple[str, ...] = (), rename: dict[str, str] | None = None
) -> Path:
    """At ``tree``, ``release`` through symlinks without the files of ``drop`` or under a
    directory of it, each file of ``rename`` under its new name, and SHA256SUMS to match."""
    rename = rename or {}
    lines = []
    for name, digest in released(release).items():
        if any(name == gone or name.startswith(f"{gone}/") for gone in drop):
            continue
        new = rename.get(name, name)
        target = tree / new
        target.parent.mkdir(parents=True, exist_ok=True)
        target.symlink_to((release / name).resolve())
        lines.append(f"{digest}  {new}")
    (tree / "SHA256SUMS").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return tree


def migrated(release: Path, home: Path, store: Path) -> str:
    """The C12 ``migrate`` of the release's ``paseka-plugin-activity`` on the installed activity
    package and the new store ``store``, which must reach the package's last migration number."""
    package = home / PLUGINS / "activity"
    numbers = [int(p.name[:4]) for p in (package / "schema").glob("*.sql")]
    store.mkdir(parents=True)
    request = {**MIGRATE, "package": str(package), "store": str(store)}
    done = subprocess.run([str(release / "paseka-plugin-activity")], input=json.dumps(request) + "\n",
                          capture_output=True, text=True, timeout=TIMEOUT, check=False)
    lines = done.stdout.splitlines()
    try:
        response = json.loads(lines[-1]) if lines else {}
    except ValueError:
        response = {}
    if done.returncode != 0 or not response.get("ok") or \
            response.get("result", {}).get("to") != max(numbers, default=-1):
        raise Failure(f"the migrate of {package}: exit {done.returncode}, {done.stdout.strip()!r} "
                      f"{done.stderr.strip()!r}, the package numbers {sorted(numbers)}")
    return f"the migrate of {package.name} from 0 to {response['result']['to']}"


def removed(done: subprocess.CompletedProcess) -> list[str]:
    """The paths of the output's ``removed`` lines."""
    return sorted(line.removeprefix("removed ") for line in done.stdout.splitlines()
                  if line.startswith("removed "))


def at_tag(path: str) -> bytes:
    """The bytes of ``path`` at the tag ALPHA9."""
    return subprocess.run(["git", "-C", str(ROOT), "show", f"{ALPHA9}:{path}"], capture_output=True,
                          timeout=TIMEOUT, check=True).stdout


def baseline() -> dict[str, str]:
    """The paths of install-alpha9.manifest with their sums."""
    found = {}
    for line in BASELINE.read_text(encoding="utf-8").splitlines():
        if line and not line.startswith("#"):
            digest, _, name = line.partition("  ")
            found[name] = digest
    return found


def hive_identity(release: Path) -> str:
    return (release / "hive-py/VERSION").read_text(encoding="utf-8").strip()


def hive_files(release: Path) -> dict[str, bytes]:
    """The release's hive files but its wheels, by path under its release directory, with their
    bytes."""
    found = {}
    for line in (release / "SHA256SUMS").read_text(encoding="utf-8").splitlines():
        name = line.split(maxsplit=1)[-1].lstrip("*")
        if name.startswith("hive-py/") and not name.startswith("hive-py/wheels/"):
            found[name.removeprefix("hive-py/")] = (release / name).read_bytes()
    return found


def expect_hive(release: Path, home: Path, identity: str | None = None) -> str:
    """``current`` at the release ``identity`` (default: ``release``'s), ``paseka-hive`` linked to it
    answering ``--version`` with it, and its venv importing the pinned wheels; returns them."""
    identity = identity or hive_identity(release)
    root = home / HIVE
    current = os.readlink(root / "current") if (root / "current").is_symlink() else None
    if current != f"releases/{identity}":
        raise Failure(f"{root / 'current'} points at {current}, not releases/{identity}")
    link = home / HIVE_LINK
    if not link.is_symlink() or os.readlink(link) != str(root / "current/bin/paseka-hive"):
        raise Failure(f"{link} is no link to {root / 'current/bin/paseka-hive'}")
    said = subprocess.run([str(link), "--version"], capture_output=True, text=True, timeout=TIMEOUT,
                          check=False)
    if said.returncode != 0 or said.stdout != f"paseka-hive {identity}\n":
        raise Failure(f"paseka-hive --version: exit {said.returncode}, {said.stdout!r} {said.stderr!r}")
    venv = root / "releases" / identity / "venv"
    marker = (venv / ".paseka-hive").read_text(encoding="utf-8")
    wheels = [line.split()[-1] for line in marker.splitlines() if line.startswith("sha256 ")]
    modules = [wheel.split("-")[0] for wheel in wheels]
    imported = subprocess.run([str(venv / "bin/python"), "-I", "-c", f"import {', '.join(modules)}"],
                              capture_output=True, text=True, timeout=TIMEOUT, check=False)
    if not modules or imported.returncode != 0:
        raise Failure(f"the venv {venv} does not import {modules}: {imported.stderr.strip()}")
    return (f"the hive {identity}: {len(hive_files(release))} files, current, {link} answering "
            f"{said.stdout.strip()!r}, its venv importing {', '.join(modules)}")


def hive_config(release: Path, path: Path) -> Path:
    """A synthetic hive config at ``path`` from the release's example: delivery ``paseka`` with a
    producer key, the release's texts and its store under ``path``'s directory."""
    base = path.parent
    key = base / "producer.key"
    key.write_bytes(bytes(32))
    key.chmod(0o600)
    text = ((release / "hive-py/config.example.toml").read_text(encoding="utf-8")
            .replace('delivery = "drop"', 'delivery = "paseka"')
            .replace('"/srv/hive/keys/hive-producer.key"', f'"{key}"')
            .replace('"texts/', f'"{release / "hive-py/texts"}/')
            .replace("/srv/hive/data", str(base / "data")))
    path.write_text(text, encoding="utf-8")
    return path


def hive_release(release: Path, tree: Path, identity: str) -> Path:
    """At ``tree``, ``release`` through symlinks with ``hive-py/VERSION`` holding ``identity``."""
    for path in release.rglob("*"):
        if path.is_dir() or path.name == "SHA256SUMS" or path.relative_to(release) == Path("hive-py/VERSION"):
            continue
        target = tree / path.relative_to(release)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.symlink_to(path)
    version = f"{identity}\n".encode()
    (tree / "hive-py/VERSION").write_bytes(version)
    digest = hashlib.sha256(version).hexdigest()
    sums = [f"{digest}  hive-py/VERSION" if line.endswith("  hive-py/VERSION") else line
            for line in (release / "SHA256SUMS").read_text(encoding="utf-8").splitlines()]
    (tree / "SHA256SUMS").write_text("\n".join(sums) + "\n", encoding="utf-8")
    return tree


def expect_connector(
    release: Path, home: Path, target: Path, done: subprocess.CompletedProcess
) -> str:
    """Exit 0, exactly the test connector's release files in ``target`` with their modes, nothing
    in ``home``, and next steps naming the ``paseka.toml`` keys; returns the files as measured."""
    if done.returncode != 0:
        raise Failure(f"exit {done.returncode}: {done.stderr.strip()}")
    left = sorted(str(p.relative_to(home)) for p in home.rglob("*"))
    if left:
        raise Failure(f"wrote {left} under HOME")
    names = sorted(p.name for p in target.iterdir())
    if names != sorted(CONNECTOR_FILES):
        raise Failure(f"{target} holds {names}, not {sorted(CONNECTOR_FILES)}")
    found = []
    for name, mode in CONNECTOR_FILES.items():
        path = target / name
        if path.is_symlink() or path.read_bytes() != (
            release / "connectors" / CONNECTOR / name
        ).read_bytes():
            raise Failure(f"{path} differs from the release file")
        if path.stat().st_mode & 0o7777 != mode:
            raise Failure(f"{path} has mode {path.stat().st_mode & 0o7777:o}, not {mode:o}")
        found.append(f"{name} {mode:04o} {path.stat().st_size} bytes")
    for key in (f'dir = "{target.parent.resolve()}"', "enabled", "[memory] socket"):
        if key not in done.stdout:
            raise Failure(f"the next steps do not name {key!r}")
    return ", ".join(found)


def unchanged(root: Path, again: Callable[[], subprocess.CompletedProcess]) -> str:
    """Runs ``again`` and fails unless it exits 0 and every file under ``root`` keeps its bytes,
    mode, inode and mtime."""
    before = snapshot(root)
    done = again()
    if done.returncode != 0:
        raise Failure(f"exit {done.returncode}: {done.stderr.strip()}")
    after = snapshot(root)
    if after != before:
        keys = before.keys() | after.keys()
        changed = sorted(k for k in keys if before.get(k) != after.get(k))
        raise Failure(f"the second run changed {changed}")
    return (f"the second run exits 0 and leaves all {len(after)} files with the same bytes, "
            "mode, inode and mtime")


def refused(
    done: subprocess.CompletedProcess, step: str, named: str, home: Path, target: Path | None = None
) -> str:
    """Exit 1 with one stderr line of ``step`` naming ``named``, nothing under ``home`` and no
    ``target``."""
    lines = done.stderr.strip().splitlines()
    one = len(lines) == 1 and lines[0].startswith(f"install.sh: {step}: ")
    if done.returncode != 1 or not one or named not in lines[0]:
        raise Failure(
            f"exit {done.returncode}, stderr is not one {step} line naming {named}: "
            f"{done.stderr!r}"
        )
    left = sorted(str(p.relative_to(home)) for p in home.rglob("*"))
    if target is not None and target.exists():
        left.append(str(target))
    if left:
        raise Failure(f"wrote {left} before refusing")
    return lines[0]


def path_without(directory: Path, names: tuple[str, ...], search: str) -> Path:
    """``directory`` made with links to the first command of each name on the PATH ``search`` but
    ``names``, a PATH that lacks them."""
    directory.mkdir()
    for entry_dir in search.split(os.pathsep):
        if not os.path.isdir(entry_dir):
            continue
        for entry in os.scandir(entry_dir):
            link = directory / entry.name
            if entry.name not in names and not link.exists() and not link.is_symlink():
                link.symlink_to(entry.path)
    return directory


def corrupted(release: Path, bad: Path, file: str) -> None:
    """A copy of ``release`` at ``bad`` with the last byte of ``file`` flipped."""
    shutil.copytree(release, bad)
    target = bad / file
    data = bytearray(target.read_bytes())
    data[-1] ^= 0xFF
    target.write_bytes(bytes(data))


def without(release: Path, tree: Path, file: str, listed: bool) -> None:
    """At ``tree``, ``release`` through symlinks without ``file``, which SHA256SUMS still lists
    when ``listed``."""
    tree.mkdir()
    for entry in release.iterdir():
        if entry.name not in ("SHA256SUMS", file):
            (tree / entry.name).symlink_to(entry.resolve())
    lines = (release / "SHA256SUMS").read_text(encoding="utf-8").splitlines(keepends=True)
    naming = [line for line in lines if line.split(maxsplit=1)[1].strip() == file]
    if len(naming) != 1:
        raise Failure(f"SHA256SUMS of {release} lists {file} {len(naming)} times, not once")
    kept = lines if listed else [line for line in lines if line not in naming]
    (tree / "SHA256SUMS").write_text("".join(kept), encoding="utf-8")


def check(title: str, body: Callable[[], str]) -> bool:
    try:
        message = body()
    except (Failure, OSError, subprocess.SubprocessError) as e:
        annotate("error", title, str(e))
        return False
    annotate("notice", title, message)
    return True


def run(release: Path, work: Path) -> bool:
    work.mkdir(parents=True, exist_ok=True)
    installer = Installer(work)
    home = work / "home"
    home.mkdir()
    connector_home = work / "home-connector"
    connector_home.mkdir()
    connectors = work / "connectors"
    connector_args = ("--connector", CONNECTOR, "--dir", str(connectors))

    def install() -> str:
        since = datetime.now(timezone.utc)
        done = installer.run(release, home)
        caps = expect_installed(release, home, home / ".config/systemd/user", done)
        record = expect_record(release, home, since)
        said = [line for line in done.stdout.splitlines() if line.startswith(FIRST)]
        if said != [f"{FIRST}{home / '.local/bin'}"] or NO_RECORD in done.stdout or \
                OUTSIDE in done.stdout:
            raise Failure(f"a first install says {said}, not only one line {FIRST!r}, or names "
                          f"replaced binaries: {done.stdout[-1500:]}")
        listed = connectors_listed(home, work)
        if listed != list(FIRST_PARTY):
            raise Failure(f"paseka-connectors list lists {listed}, not {FIRST_PARTY}")
        return (f"{len(BINS)} binaries ({', '.join(BINS)}) with "
                f"mode 0755 and the record {RECORD} in ~/.local/bin, the "
                f"{len(UNITS)} units ({', '.join(UNITS)}) unchanged and the {len(SLICES)} class "
                f"slices with mode 0644 in ~/.config/systemd/user, the connectors {listed} in "
                f"~/{CONNECTORS_DIR}, which the installed paseka-connectors list lists, no test "
                "connector, not the root "
                f"helper paseka-priv and no other file; without paseka.toml, no IOPS caps: {caps}; "
                f"the record holds {record}; a first install: {said[0]!r}, {expect_info(done)!r}")

    def no_record() -> str:
        """Without a record over a binary already there, the install and --verify each say once
        that they cannot name replaced binaries, and neither calls it a first install."""
        other = work / "home-no-record"
        (other / ".local/bin").mkdir(parents=True)
        (other / ".local/bin" / BINS[0]).write_bytes(b"synthetic binary of no record\n")
        lines = []
        for args in (("--verify",), ()):
            done = installer.run(release, other, args=args)
            said = [line for line in done.stdout.splitlines() if NO_RECORD in line]
            if done.returncode != 0 or len(said) != 1 or FIRST in done.stdout:
                raise Failure(f"{' '.join(args) or 'the install'}: exit {done.returncode}, want one "
                              f"line saying {NO_RECORD!r} and none {FIRST!r}: {done.stdout[-1500:]}")
            lines.append(said[0])
        return f"a binary without a record: --verify and the install each say {lines[0]!r}"

    outside_home = work / "home-outside"
    outside_home.mkdir()
    hand = outside_home / ".local/bin" / BINS[4]

    def outside_verify() -> str:
        done = installer.run(release, outside_home)
        if done.returncode != 0:
            raise Failure(f"exit {done.returncode}: {done.stderr.strip()}")
        hand.write_bytes(b"synthetic hand-built binary\n")
        short = hashlib.sha256(hand.read_bytes()).hexdigest()[:12]
        before = snapshot(outside_home)
        done = installer.run(release, outside_home, args=("--verify",))
        if done.returncode != 0:
            raise Failure(f"exit {done.returncode}: {done.stderr.strip()}")
        _, under = listing(done)
        if under != [f"  {BINS[4]} {short}"]:
            raise Failure(f"--verify lists {under!r}, not only {BINS[4]} {short}")
        if snapshot(outside_home) != before:
            raise Failure("--verify changed a file under HOME")
        return f"{BINS[4]} overwritten by other bytes: --verify lists {under!r} and writes nothing"

    def outside_install() -> str:
        record = outside_home / ".local/bin" / RECORD
        old = record.stat().st_ino
        since = datetime.now(timezone.utc)
        done = installer.run(release, outside_home)
        expect_installed(release, outside_home, outside_home / ".config/systemd/user", done)
        head, under = listing(done)
        short = hashlib.sha256(b"synthetic hand-built binary\n").hexdigest()[:12]
        if under != [f"  {BINS[4]} {short}"]:
            raise Failure(f"the install lists {under!r}, not only {BINS[4]} {short}")
        lines = done.stdout.splitlines()
        copies = [i for i, line in enumerate(lines) if line.startswith(("installed ", "replaced "))]
        if not copies or copies[0] <= head + len(under):
            raise Failure(f"the listing does not precede the first copy: {done.stdout!r}")
        if f"replaced {hand}" not in lines:
            raise Failure(f"the output does not name {hand} as replaced")
        found = expect_record(release, outside_home, since)
        if record.stat().st_ino == old:
            raise Failure(f"{record} was not written anew")
        return (f"the listing {lines[head]!r} {under!r} precedes the first copy line "
                f"{lines[copies[0]]!r}; {BINS[4]} is replaced and the new record holds {found}")

    def record_by_hand() -> str:
        """Binaries that already have the release's bytes, copied by hand under an older
        release's record: the install copies none, writes the record anew with the release's
        identity and sums, and a second run changes nothing."""
        other = work / "home-record-by-hand"
        other.mkdir()
        done = installer.run(release, other)
        if done.returncode != 0:
            raise Failure(f"the first install: exit {done.returncode}: {done.stderr.strip()}")
        record = other / ".local/bin" / RECORD
        older = ["identity 0.0.1-older", "installed 2026-01-01T00:00:00Z"] + [
            f"sha256 {hashlib.sha256(f'older {bin}'.encode()).hexdigest()} {bin}" for bin in BINS]
        record.write_text("\n".join(older) + "\n", encoding="utf-8")
        since = datetime.now(timezone.utc)
        done = installer.run(release, other)
        if done.returncode != 0:
            raise Failure(f"over the older record: exit {done.returncode}: {done.stderr.strip()}")
        bins = {f"{verb} {other / '.local/bin' / bin}" for verb in ("installed", "replaced")
                for bin in BINS}
        copied = [line for line in done.stdout.splitlines() if line in bins]
        if copied:
            raise Failure(f"binaries of the release's bytes were copied again: {copied}")
        found = expect_record(release, other, since)
        result = unchanged(other, lambda: installer.run(release, other))
        return f"no binary copied, the older record written anew: {found}; then {result}"

    def outside_failed() -> str:
        record = outside_home / ".local/bin" / RECORD
        kept = record.read_bytes(), record.stat().st_ino
        hand.write_bytes(b"synthetic hand-built binary\n")
        last = outside_home / ".local/bin" / BINS[-1]
        last.unlink()
        last.mkdir()
        done = installer.run(release, outside_home)
        lines = done.stderr.strip().splitlines()
        one = len(lines) == 1 and lines[0].startswith("install.sh: binaries: ")
        if done.returncode != 1 or not one:
            raise Failure(f"exit {done.returncode}, not one binaries line: {done.stderr!r}")
        if (record.read_bytes(), record.stat().st_ino) != kept:
            raise Failure(f"the failed install changed {record}")
        return f"exit 1 with {lines[0]!r}; {RECORD} keeps its bytes and inode"

    def hive() -> str:
        other = work / "home-hive"
        other.mkdir()
        done = installer.run(release, other)
        first = expect_installed(release, other, other / ".config/systemd/user", done)
        (other / ".config/paseka").mkdir(parents=True, exist_ok=True)
        config = hive_config(release, other / ".config/paseka/hive.toml")
        db = other / ".config/paseka/data/hive.db"
        ident = hive_identity(release)
        steps = []

        def upgrade(identity: str) -> subprocess.CompletedProcess:
            tree = hive_release(release, work / f"release-{identity}", identity)
            done = installer.run(tree, other)
            if done.returncode != 0:
                raise Failure(f"exit {done.returncode} installing {identity}: {done.stderr.strip()}")
            migrated = [line for line in done.stdout.splitlines() if line.startswith(f"migrated {db}: ")]
            first_bin = [i for i, line in enumerate(done.stdout.splitlines()) if "/.local/bin/paseka" in line
                         and line.startswith(("installed ", "replaced ", "unchanged "))]
            line = done.stdout.splitlines().index(migrated[0]) if len(migrated) == 1 else -1
            if line < 0 or (first_bin and first_bin[0] < line):
                raise Failure(f"installing {identity}: not one migrate line before the binaries: {done.stdout!r}")
            expect_hive(tree, other, identity)
            return done

        done = installer.run(release, other)
        if done.returncode != 0 or f"migrated {db}: the store has the schema of this release" not in done.stdout:
            raise Failure(f"with {config}: exit {done.returncode}, no migrate line: {done.stdout!r} {done.stderr!r}")
        if not db.is_file():
            raise Failure(f"the migrate made no store {db}")
        steps.append(f"with hive.toml the store {db.name} migrated")
        upgrade(f"{ident}.next")
        root = other / HIVE
        if os.readlink(root / "previous") != f"releases/{ident}":
            raise Failure(f"after the upgrade previous points at {os.readlink(root / 'previous')}")
        steps.append(f"an upgrade to {ident}.next with previous {ident}")
        done = upgrade(f"{ident}.third")
        if f"removed the hive release {root / 'releases' / ident}, neither current nor previous" not in done.stdout:
            raise Failure(f"a third release did not remove {ident}: {done.stdout!r}")
        steps.append(f"a third release removing {ident}")
        done = installer.run(release, other)
        if done.returncode != 0:
            raise Failure(f"the reinstall of {ident}: exit {done.returncode}: {done.stderr.strip()}")
        expect_hive(release, other)
        kept = sorted(p.name for p in (root / "releases").iterdir())
        if kept != sorted([ident, f"{ident}.third"]) or os.readlink(root / "previous") != f"releases/{ident}.third":
            raise Failure(f"after the reinstall the releases are {kept}, previous {os.readlink(root / 'previous')}")
        if not db.is_file():
            raise Failure(f"the reinstall lost {db}")
        steps.append(f"a reinstall of {ident} keeping the store, releases {kept}")
        # A release neither link names stays while a live process runs from it (04.12.2026: the
        # dispatcher of a removed release failed every tick until it was restarted).
        busy = root / "releases" / f"{ident}.third"
        holder = subprocess.Popen(["sh", "-c", "sleep 600", str(busy / "venv/bin/python")])
        try:
            done = upgrade(f"{ident}.fourth")
            if f"kept the hive release {busy}, neither current nor previous: process {holder.pid}" \
                    not in done.stdout or not busy.is_dir():
                raise Failure(f"a release in use by {holder.pid} was not kept: {done.stdout!r}")
        finally:
            holder.kill()
            holder.wait()
        done = upgrade(f"{ident}.fifth")
        if f"removed the hive release {busy}, neither current nor previous" not in done.stdout:
            raise Failure(f"a release no longer in use was not removed: {done.stdout!r}")
        steps.append("a release a live process runs from kept, removed once it ended")
        done = installer.run(release, other)
        if done.returncode != 0:
            raise Failure(f"back to {ident}: exit {done.returncode}: {done.stderr.strip()}")
        expect_hive(release, other)
        record = (other / ".local/bin" / RECORD).read_bytes()
        config.write_text(config.read_text(encoding="utf-8").replace("owner_tz = ", "unknown_owner_tz = ", 1),
                          encoding="utf-8")
        tree = hive_release(release, work / "release-refused", f"{ident}.refused")
        done = installer.run(tree, other)
        lines = done.stderr.strip().splitlines()
        if done.returncode != 1 or len(lines) != 1 or not lines[0].startswith("install.sh: hive: "):
            raise Failure(f"a refused hive.toml: exit {done.returncode}, {done.stderr!r}")
        expect_hive(release, other)
        if (other / ".local/bin" / RECORD).read_bytes() != record:
            raise Failure("the refused install changed the install record")
        steps.append(f"a refused hive.toml: exit 1, {lines[0][:90]!r}..., current and the binaries kept")
        return f"{first.split('; ')[-1]}; " + "; ".join(steps)

    def hive_old_python() -> str:
        other = work / "home-hive-old-python"
        other.mkdir()
        fake = work / "python-3.11"
        fake.mkdir()
        (fake / "python3").write_text("#!/bin/sh\necho 3.11.9\nexit 1\n", encoding="utf-8")
        (fake / "python3").chmod(0o755)
        env_path = os.environ.get("PATH", "")
        os.environ["PATH"] = f"{fake}{os.pathsep}{env_path}"
        try:
            done = installer.run(release, other)
        finally:
            os.environ["PATH"] = env_path
        if done.returncode != 0:
            raise Failure(f"exit {done.returncode}: {done.stderr.strip()}")
        said = [line for line in done.stdout.splitlines() if line.startswith("skipped the hive ")]
        if len(said) != 1 or "python3 is 3.11.9" not in said[0]:
            raise Failure(f"not one line skipping the hive for python3 3.11.9: {done.stdout!r}")
        if (other / HIVE).exists() or (other / HIVE_LINK).exists():
            raise Failure("the skipped hive left files")
        if not (other / ".local/bin/paseka-engine").is_file():
            raise Failure("the binaries were not installed beside the skipped hive")
        return f"{said[0]!r}, no hive file, the binaries installed"

    stale_home = work / "home-stale"
    stale_home.mkdir()
    stale_units = stale_home / ".config/systemd/user"
    stale_plugins = stale_home / PLUGINS
    sample = "plugins/nutrition/evals/capture"
    # The owner's files in the directories install.sh writes, which no install touches.
    stale_owner = {
        stale_plugins / "nutrition/owner.md": b"synthetic owner note\n",
        stale_plugins / "activity/schema/owner.sql.bak": b"-- synthetic owner copy\n",
        stale_home / ".local/bin/owner-tool": b"#!/bin/sh\n# synthetic owner tool\n",
        stale_units / "owner.service": b"[Service]\nExecStart=/bin/true\n",
    }
    # A file of the package the owner edited, which the next release drops too.
    stale_edited = stale_plugins / "activity/README.md"
    stale_next = derived(release, work / "release-next",
                         drop=(f"{sample}/capture.json", "plugins/activity/README.md"),
                         rename={MIGRATION: RENAMED})

    def stale() -> str:
        """A file the next release no longer ships is removed, an owner file beside it kept, and a
        renamed migration leaves the plugin only the new one (ADR-0042 section 12)."""
        done = installer.run(release, stale_home)
        expect_installed(release, stale_home, stale_units, done)
        stale_owner[stale_edited] = stale_edited.read_bytes() + b"\nA synthetic note of the owner.\n"
        for path, data in stale_owner.items():
            path.write_bytes(data)
        done = installer.run(stale_next, stale_home)
        want = sorted(str(stale_home / ".local/share/paseka" / name)
                      for name in (f"{sample}/capture.json", MIGRATION))
        kept = f"kept {stale_edited}: the release no longer ships it, but its bytes changed since " \
               "this script installed it"
        if done.returncode != 0 or removed(done) != want or done.stdout.splitlines().count(kept) != 1:
            raise Failure(f"exit {done.returncode}, removed {removed(done)}, not {want}, or not one "
                          f"line {kept!r}: {done.stdout[-1500:]} {done.stderr.strip()}")
        expect_installed(stale_next, stale_home, stale_units, done, owner=stale_owner)
        schema = sorted(p.name for p in (stale_plugins / "activity/schema").glob("0008-*"))
        if schema != [RENAMED.rsplit("/", 1)[1]]:
            raise Failure(f"the activity package holds the migrations 0008 {schema}")
        migrate = migrated(stale_next, stale_home, work / "store-stale")
        again = unchanged(stale_home, lambda: installer.run(stale_next, stale_home))
        return (f"removed {', '.join(Path(p).name for p in want)}, each named once; {kept!r}; "
                f"{len(stale_owner) - 1} owner files beside them kept; the manifest lists the new "
                f"release's files; 0008 only as {RENAMED.rsplit('/', 1)[1]}, and {migrate}; {again}")

    def connector_dropped() -> str:
        """A connector the next release drops goes with its directory, each path named once, and
        the runner lists the one left (issue #1016)."""
        other = work / "home-connector-dropped"
        other.mkdir()
        units = other / ".config/systemd/user"
        done = installer.run(release, other)
        expect_installed(release, other, units, done)
        gone = f"connectors/{FIRST_PARTY[-1]}"
        nxt = derived(release, work / "release-without-connector", drop=(gone,))
        done = installer.run(nxt, other)
        share = other / ".local/share/paseka"
        want = sorted([*(str(share / name) for name in released(release) if name.startswith(f"{gone}/")),
                       str(share / gone)])
        if done.returncode != 0 or removed(done) != want:
            raise Failure(f"exit {done.returncode}, removed {removed(done)}, not {want}: "
                          f"{done.stdout[-1500:]} {done.stderr.strip()}")
        expect_installed(nxt, other, units, done)
        listed = connectors_listed(other, work, FIRST_PARTY[:-1])
        if listed != list(FIRST_PARTY[:-1]):
            raise Failure(f"paseka-connectors list lists {listed} after {gone} was dropped")
        return f"removed {len(want)} paths of {gone}, each named once; the runner lists {listed}"

    def stale_interrupted() -> str:
        """An install that fails before its removal deletes nothing and leaves the manifest; one
        that fails in its removal leaves the manifest too, and the next run removes the rest."""
        third = derived(stale_next, work / "release-third", drop=(f"{sample}/scenario.toml", "plugins/garmin"))
        manifest = stale_home / MANIFEST
        kept = manifest.read_bytes(), manifest.stat().st_ino
        dropped = [stale_home / ".local/share/paseka" / name for name in released(stale_next)
                   if name not in released(third)]
        blocked = stale_units / "paseka-api.service"
        blocked.unlink()
        blocked.mkdir()
        done = installer.run(third, stale_home)
        lines = done.stderr.strip().splitlines()
        if done.returncode != 1 or len(lines) != 1 or not lines[0].startswith("install.sh: units: "):
            raise Failure(f"exit {done.returncode}, not one units line: {done.stderr!r}")
        gone = [str(p) for p in dropped if not p.is_file()]
        if gone or removed(done) or (manifest.read_bytes(), manifest.stat().st_ino) != kept:
            raise Failure(f"the failed install removed {gone or removed(done)} or changed {manifest}")
        failed = lines[0]
        blocked.rmdir()
        schema = stale_plugins / "garmin/schema"
        schema.chmod(0o555)
        try:
            done = installer.run(third, stale_home)
        finally:
            schema.chmod(0o755)
        lines = done.stderr.strip().splitlines()
        if done.returncode != 1 or len(lines) != 1 or not lines[0].startswith("install.sh: remove: cannot remove "):
            raise Failure(f"exit {done.returncode}, not one remove line: {done.stderr!r}")
        if (manifest.read_bytes(), manifest.stat().st_ino) != kept:
            raise Failure(f"the install that failed in its removal changed {manifest}")
        first = removed(done)
        done = installer.run(third, stale_home)
        expect_installed(third, stale_home, stale_units, done, owner=stale_owner)
        left = [str(p) for p in (*dropped, stale_plugins / "garmin", stale_plugins / "nutrition/evals/capture")
                if p.exists()]
        if left:
            raise Failure(f"after the next run {left} remain")
        return (f"a units failure: {failed!r}, the {len(dropped)} dropped files and the manifest kept; "
                f"a removal failure: exit 1, the manifest kept after {len(first)} removals; the next "
                f"run removes {len(removed(done))} more paths, {stale_plugins / 'garmin'} among them")

    def stale_alpha9() -> str:
        """An install of v0.1.0-alpha.9's shape, without a manifest: only the files of
        install-alpha9.manifest that still have its bytes go once the release drops them."""
        other = work / "home-alpha9"
        other.mkdir()
        units = other / ".config/systemd/user"
        done = installer.run(release, other)
        expect_installed(release, other, units, done)
        (other / MANIFEST).unlink()
        share = other / ".local/share/paseka"
        listed = baseline()
        for name in listed:
            if name.startswith("plugins/"):
                (share / name).parent.mkdir(parents=True, exist_ok=True)
                (share / name).write_bytes(at_tag(name))
            elif name.startswith("units/"):
                (units / name.removeprefix("units/")).write_bytes(at_tag(f"deploy/systemd/{name[6:]}"))
        edited = share / "plugins/garmin/views/settings.json"
        owner = {share / "plugins/garmin/owner.md": b"synthetic owner note\n",
                 edited: edited.read_bytes() + b"\n"}
        for path, data in owner.items():
            path.write_bytes(data)
        # A file of the release that install-alpha9.manifest does not list is no file of alpha.9's.
        owner.update({share / name: (share / name).read_bytes() for name in released(release)
                      if name.startswith("plugins/garmin/") and name not in listed})
        nxt = derived(release, work / "release-after-alpha9", drop=("plugins/garmin",),
                      rename={MIGRATION: RENAMED})
        done = installer.run(nxt, other)
        files = sorted(str(share / name) for name in listed
                       if name.startswith("plugins/") and name not in released(nxt)
                       and share / name != edited)
        got = [p for p in removed(done) if p in files]
        dirs = [p for p in removed(done) if p not in files]
        if done.returncode != 0 or got != files:
            raise Failure(f"exit {done.returncode}, removed {removed(done)}, want the files {files}: "
                          f"{done.stdout[-1500:]} {done.stderr.strip()}")
        garmin = share / "plugins/garmin"
        shipped = released(nxt)

        def emptied(path: Path) -> bool:
            """Whether ``path`` is a directory under ``share`` the release ships no file under."""
            rel = path.relative_to(share).as_posix() if path.is_relative_to(share) else None
            return rel is not None and not any(name.startswith(f"{rel}/") for name in shipped)

        if str(garmin / "schema") not in dirs or any(Path(p).exists() or not emptied(Path(p)) for p in dirs):
            raise Failure(f"the removed directories {dirs} are not the emptied ones the release no longer ships")
        expect_installed(nxt, other, units, done, owner=owner)
        migrate = migrated(nxt, other, work / "store-alpha9")
        return (f"no manifest: the {len(files)} files of install-alpha9.manifest with its bytes "
                f"that the release drops removed, and the {len(dirs)} directories they leave empty; "
                f"the owner's note and an edited file of the list kept; the manifest written; {migrate}")

    def alpha9_list() -> str:
        """install-alpha9.manifest lists what v0.1.0-alpha.9's install.sh put in place, with the
        bytes of the tag: its binaries, its plugin files and its units."""
        listed = baseline()
        script = at_tag("deploy/install.sh").decode()
        bins = re.search(r"^set -- (paseka .*?)\nunits=", script, re.S | re.M)
        units = re.search(r'^units="(.*?)"', script, re.S | re.M)
        if not bins or not units:
            raise Failure(f"no binary or unit list in deploy/install.sh at {ALPHA9}")
        tree = subprocess.run(["git", "-C", str(ROOT), "ls-tree", "-r", "--name-only", ALPHA9, "--", "plugins"],
                              capture_output=True, text=True, timeout=TIMEOUT, check=True).stdout.split()
        want = {f"bin/{b}" for b in bins.group(1).replace("\\\n", " ").split()}
        want |= {f"units/{u}" for u in units.group(1).split()} | set(tree)
        if set(listed) != want:
            raise Failure(f"install-alpha9.manifest lists {sorted(set(listed) ^ want)[:8]} beside or "
                          f"instead of the files of {ALPHA9}")
        for name, digest in listed.items():
            if name.startswith("bin/"):
                continue
            path = name if name.startswith("plugins/") else f"deploy/systemd/{name[6:]}"
            if hashlib.sha256(at_tag(path)).hexdigest() != digest:
                raise Failure(f"install-alpha9.manifest: {name} is not {path} at {ALPHA9}")
        return (f"{len(listed)} files: the binaries, {len(units.group(1).split())} units and "
                f"{len(tree)} plugin files of {ALPHA9}, the units and plugin files with the tag's sha256")

    def stale_unit() -> str:
        """A unit the release no longer ships stays while a link enables it, named with the
        command that disables it, and goes with the next run once it is disabled."""
        other = work / "home-stale-unit"
        other.mkdir()
        units = other / ".config/systemd/user"
        done = installer.run(release, other)
        expect_installed(release, other, units, done)
        gone = "paseka-api.service"
        deploy = work / "deploy-without-api"
        shutil.copytree(ROOT / "deploy/systemd", deploy / "systemd")
        shutil.copyfile(BASELINE, deploy / BASELINE.name)
        text = SCRIPT.read_text(encoding="utf-8")
        script = deploy / "install.sh"
        script.write_text(text.replace(f" {gone} paseka-hive.service ", " paseka-hive.service ", 1),
                          encoding="utf-8")
        if script.read_text(encoding="utf-8") == text:
            raise Failure(f"{gone} is not in the unit list of {SCRIPT} as expected")
        rest = tuple(u for u in UNITS if u != gone)
        link = units / "default.target.wants" / gone
        link.parent.mkdir()
        link.symlink_to(f"../{gone}")
        done = installer.run(release, other, script=script)
        said = f"kept {units / gone}: the release no longer ships it, but {link} enables it; " \
               f"once systemctl --user disable --now {gone} has run, the next install removes it"
        if done.returncode != 0 or said not in done.stdout.splitlines() or removed(done) or \
                not (units / gone).is_file():
            raise Failure(f"exit {done.returncode}, no line {said!r} or a removal: {done.stdout[-1500:]}")
        expect_manifest(release, other, units, rest, {f"units/{gone}": sha256(units / gone)})
        link.unlink()
        done = installer.run(release, other, script=script)
        if done.returncode != 0 or removed(done) != [str(units / gone)] or (units / gone).exists():
            raise Failure(f"exit {done.returncode}, removed {removed(done)}: {done.stdout[-1500:]}")
        expect_manifest(release, other, units, rest)
        return (f"{gone} dropped from the units while enabled: {said!r}, kept in the manifest; "
                "once its link is gone the next run removes it")

    def host_io() -> str:
        other = work / "home-host-io"
        config = other / ".config/paseka/paseka.toml"
        config.parent.mkdir(parents=True)
        config.write_text(HOST_IO, encoding="utf-8")
        done = installer.run(release, other)
        caps = expect_installed(release, other, other / ".config/systemd/user", done, config)
        again = unchanged(other, lambda: installer.run(release, other))
        return f"with the synthetic {HOST_IO.splitlines()[1]!r}: {caps}; {again}"

    def host_io_malformed() -> str:
        fresh = work / "home-host-io-bad"
        fresh.mkdir()
        config = work / "xdg-host-io-bad"
        (config / "paseka").mkdir(parents=True)
        (config / "paseka/paseka.toml").write_text(HOST_IO.replace("= 300", '= "300"'), encoding="utf-8")
        line = refused(installer.run(release, fresh, config), "host.io", "read_iops", fresh)
        if (config / "systemd").exists():
            raise Failure(f"wrote {config / 'systemd'} before refusing")
        return f"exit 1 with {line!r}, nothing written"

    def slice_dropped() -> str:
        other = work / "home-dropped"
        other.mkdir()
        units = other / ".config/systemd/user"
        done = installer.run(release, other)
        expect_installed(release, other, units, done)
        if DROPS in done.stdout:
            raise Failure(f"the first install names dropped keys: {done.stdout!r}")
        target = units / "hive-heads.slice"
        target.write_text(target.read_text(encoding="utf-8") + "MemoryHigh=2560M\n",
                          encoding="utf-8")
        done = installer.run(release, other)
        expect_installed(release, other, units, done)
        lines = done.stdout.splitlines()
        named = [i for i, line in enumerate(lines) if DROPS in line]
        want = f"the new hive-heads.slice drops from {target}: MemoryHigh=2560M; "
        if len(named) != 1 or not lines[named[0]].startswith(want):
            raise Failure(f"not one line starting {want!r}: {done.stdout!r}")
        copy = f"replaced {target}"
        if copy not in lines or lines.index(copy) < named[0]:
            raise Failure(f"{copy!r} does not follow the line naming MemoryHigh: {done.stdout!r}")
        said = []

        def again() -> subprocess.CompletedProcess:
            done = installer.run(release, other)
            said.append(done.stdout)
            return done

        result = unchanged(other, again)
        if DROPS in said[0]:
            raise Failure(f"the second run names dropped keys: {said[0]!r}")
        return (f"no such line on the first install; with MemoryHigh=2560M added to "
                f"hive-heads.slice: {lines[named[0]]!r} before {copy!r}; then {result} "
                "and names no key")

    def config_home() -> str:
        other = work / "home-xdg"
        other.mkdir()
        config = work / "xdg"
        done = installer.run(release, other, config)
        expect_installed(release, other, config / "systemd/user", done)
        return "with XDG_CONFIG_HOME set, the units land in $XDG_CONFIG_HOME/systemd/user"

    def again() -> str:
        return unchanged(home, lambda: installer.run(release, home))

    def corrupt() -> str:
        bad = work / "corrupt"
        corrupted(release, bad, BINS[-1])
        fresh = work / "home-corrupt"
        fresh.mkdir()
        line = refused(installer.run(bad, fresh), "verify", BINS[-1], fresh)
        return f"exit 1 with {line!r}, nothing written"

    def connector() -> str:
        done = installer.run(release, connector_home, args=connector_args)
        found = expect_connector(release, connector_home, connectors / CONNECTOR, done)
        return (f"--connector {CONNECTOR} --dir DIR puts exactly {found} into DIR/{CONNECTOR} "
                "with the release bytes, nothing under HOME; the next steps name "
                "connectors.dir, connectors.enabled and memory.socket")

    def connector_again() -> str:
        return unchanged(
            connectors, lambda: installer.run(release, connector_home, args=connector_args)
        )

    def connector_corrupt() -> str:
        bad = work / "corrupt-connector"
        file = f"connectors/{CONNECTOR}/paseka-connector-test"
        corrupted(release, bad, file)
        fresh = work / "home-corrupt-connector"
        fresh.mkdir()
        target = work / "connectors-corrupt"
        args = ("--connector", CONNECTOR, "--dir", str(target))
        line = refused(installer.run(bad, fresh, args=args), "verify", file, fresh, target)
        core = refused(installer.run(bad, fresh), "verify", file, fresh)
        return (f"--connector: exit 1 with {line!r}; without it: exit 1 with {core!r}; "
                "nothing written")

    def verify_set() -> str:
        fresh = work / "home-verify"
        fresh.mkdir()
        done = installer.run(release, fresh, args=("--verify",))
        want = f"the {len(BINS)} binaries this script installs: {' '.join(BINS)}"
        if done.returncode != 0 or want not in done.stdout:
            raise Failure(f"exit {done.returncode}, the output does not name {want!r}: "
                          f"{(done.stdout + done.stderr).strip()!r}")
        left = sorted(str(p.relative_to(fresh)) for p in fresh.rglob("*"))
        if left:
            raise Failure(f"--verify wrote {left}")
        for bin in BINS:
            for listed in (True, False):
                tree = work / f"verify-{'missing' if listed else 'unlisted'}-{bin}"
                without(release, tree, bin, listed)
                line = refused(installer.run(tree, fresh, args=("--verify",)), "verify", bin, fresh)
                exact = (f"install.sh: verify: {bin} is missing in {tree}" if listed
                         else f"install.sh: verify: SHA256SUMS does not list {bin}")
                if line != exact:
                    raise Failure(f"with {bin} {'missing' if listed else 'unlisted'}: {line!r}, "
                                  f"not {exact!r}")
        return (f"the release: exit 0 naming {want}; each of them missing while SHA256SUMS lists it, "
                "or missing from SHA256SUMS too: exit 1 with one verify line naming it, nothing "
                "written")

    def unknown() -> str:
        fresh = work / "home-nosuch"
        fresh.mkdir()
        target = work / "connectors-nosuch"
        args = ("--connector", "nosuch", "--dir", str(target))
        done = installer.run(release, fresh, args=args)
        line = refused(done, "connector", "nosuch", fresh, target)
        return f"exit 1 with {line!r}, nothing written"

    sandbox_home = work / "home-sandbox"
    sandbox_home.mkdir()

    def user_sandbox() -> str:
        units = sandbox_home / ".config/systemd/user"
        dropdir = units / "paseka-engine.service.d"
        done = installer.run(release, sandbox_home)
        expect_installed(release, sandbox_home, units, done)
        if "runs without a sandbox" not in done.stdout:
            raise Failure("the output does not say that the engine runs without a sandbox")
        before = snapshot(sandbox_home)
        done = installer.run(release, sandbox_home, args=("--sandbox",))
        dropin = dropdir / SANDBOX
        if done.returncode != 0 or f"installed {dropin}" not in done.stdout:
            raise Failure(f"--sandbox: exit {done.returncode}, no line installing {dropin}")
        if dropin.read_bytes() != (USER_DROPINS / SANDBOX).read_bytes() or \
                dropin.stat().st_mode & 0o7777 != 0o644:
            raise Failure(f"{dropin} is not the shipped {SANDBOX} with mode 0644")
        after = snapshot(sandbox_home)
        diff = sorted(k for k in before.keys() | after.keys() if before.get(k) != after.get(k))
        if diff != [str(dropin.relative_to(sandbox_home))]:
            raise Failure(f"--sandbox changed {diff}, not only {dropin}")
        shutil.copyfile(USER_DROPINS / DENY_LIST, dropdir / DENY_LIST)
        before = snapshot(sandbox_home)
        done = installer.run(release, sandbox_home)
        named = [name for name in (SANDBOX, DENY_LIST)
                 if f"kept {dropdir / name}: " not in done.stdout]
        if done.returncode != 0 or named or snapshot(sandbox_home) != before:
            raise Failure(f"a run without --sandbox does not name and keep {named}")
        if "runs without a sandbox" in done.stdout:
            raise Failure("a run keeping the sandbox's drop-ins says the engine runs without one")
        usage = []
        for args in (("--sandbox", "--verify"), ("--sandbox", *connector_args)):
            done = installer.run(release, sandbox_home, args=args)
            if done.returncode != 2 or "usage:" not in done.stderr or snapshot(sandbox_home) != before:
                raise Failure(f"{' '.join(args[:2])}: exit {done.returncode} {done.stderr.strip()!r}")
            usage.append(" ".join(args[:2]))
        return (f"without --sandbox no drop-in and the output says so; --sandbox adds only {dropin} "
                f"(0644, the shipped bytes); a run without it names and keeps {SANDBOX} and "
                f"{DENY_LIST}; {', '.join(usage)} refused with the usage")

    sys_home = work / "home-system"
    sys_home.mkdir()
    full = work / "root-full"
    full_args = ("--sandbox", "--params", str(params_file(work / "params-all", tuple(PARAMS))),
                 "--root", str(full), "--owner-full-access")

    def system_plain() -> str:
        root = work / "root-plain"
        done = installer.system(sys_home, ("--root", str(root)))
        found = expect_system(root, done, (), ())
        for name in (*DROPINS, FULL_ACCESS):
            skipped(done, name, "--sandbox")
        if (root / DROPIN_DIR).exists():
            raise Failure(f"wrote the drop-in directory {root / DROPIN_DIR} without --sandbox")
        unit = (root / "etc/systemd/system/paseka-engine.service").read_text(encoding="utf-8")
        tight = [line for line in unit.splitlines()
                 if line.startswith(("NoNewPrivileges=", "CapabilityBoundingSet=",
                                     "RestrictSUIDSGID=", "SystemCallFilter="))]
        if tight:
            raise Failure(f"the engine's unit without --sandbox keeps {tight}")
        return (f"without --sandbox: {found}, no NoNewPrivileges, CapabilityBoundingSet, "
                "RestrictSUIDSGID or SystemCallFilter; every drop-in skipped naming --sandbox")

    def system_default() -> str:
        root = work / "root-default"
        args = ("--sandbox", "--params", str(params_file(work / "params-default", tuple(PARAMS))),
                "--root", str(root))
        done = installer.system(sys_home, args)
        found = expect_system(root, done, DROPINS, tuple(PARAMS))
        line = skipped(done, FULL_ACCESS, "--owner-full-access")
        if "skipped" in done.stdout.replace(line, ""):
            raise Failure("a drop-in other than 40 is skipped with every parameter given")
        sandbox = (root / DROPIN_DIR / DROPINS[0]).read_text(encoding="utf-8")
        if "NoNewPrivileges=yes" not in sandbox.splitlines():
            raise Failure(f"{DROPINS[0]} lacks NoNewPrivileges=yes")
        return f"with --sandbox and every parameter: {found}; {line!r}"

    def engine_units() -> str:
        """The engine's units without the sandbox allow sudo; their 05 drop-ins bring it back."""
        system = work / "root-plain/etc/systemd/system/paseka-engine.service"
        sandboxed = work / "root-default" / DROPIN_DIR / DROPINS[0]
        user = UNIT_DIR / "paseka-engine.service"
        found = []
        for unit, forbidden in ((user, NO_SUDO + USER_NAMESPACE), (system, NO_SUDO)):
            keys = sorted(set(service_keys(unit)) & set(forbidden))
            if keys:
                raise Failure(f"{unit} sets {keys}, which stop sudo from its tools (ADR-0117)")
        user_05 = service_keys(USER_DROPINS / SANDBOX)
        system_05 = service_keys(sandboxed)
        if user_05.get("NoNewPrivileges") != "yes" or system_05.get("NoNewPrivileges") != "yes" \
                or system_05.get("CapabilityBoundingSet") != "":
            raise Failure(f"a {SANDBOX} lacks NoNewPrivileges=yes or the system one an empty "
                          "CapabilityBoundingSet=")
        checks = work / "security"
        for label, unit, dropins, mark in (
            ("user unit", user, (), "✗"),
            ("user unit with 05", user, (USER_DROPINS / SANDBOX,), "✓"),
            ("system unit", system, (), "✗"),
            ("system unit with 05", system, (sandboxed,), "✓"),
        ):
            got, exposure = security(unit, dropins, checks)
            if got != mark:
                raise Failure(f"{label}: NoNewPrivileges marked {got}, not {mark}")
            if label == "user unit with 05" and exposure > EXPOSURE:
                raise Failure(f"{label}: exposure {exposure / 10} above {EXPOSURE / 10}")
            found.append(f"{label} NoNewPrivileges {got} exposure {exposure / 10}")
        return ("the user unit sets none of the options that stop sudo or make a user namespace, "
                "the system unit none of those that stop sudo; both 05 drop-ins set "
                "NoNewPrivileges=yes, the system one CapabilityBoundingSet= empty; "
                + "; ".join(found))

    def system_skips() -> str:
        partial = work / "root-partial"
        args = ("--sandbox", "--params",
                str(params_file(work / "params-deny", ("PASEKA_HOST_DENY",))), "--root", str(partial))
        done = installer.system(sys_home, args)
        found = expect_system(partial, done, DROPINS[:3], ("PASEKA_HOST_DENY",))
        line = skipped(done, DROPINS[3], *list(PARAMS)[1:])
        bare = work / "root-bare"
        done = installer.system(sys_home, ("--sandbox", "--root", str(bare)))
        alone = expect_system(bare, done, (DROPINS[0], DROPINS[2]), ())
        host = skipped(done, DROPINS[1], "PASEKA_HOST_DENY")
        skipped(done, DROPINS[3], *list(PARAMS)[1:])
        return (f"only PASEKA_HOST_DENY: {found}, {line!r}; no --params: {alone}, {host!r} and "
                f"the line skipping {DROPINS[3]}")

    def system_full() -> str:
        dropdir = full / DROPIN_DIR
        dropdir.mkdir(parents=True)
        for name, text in FOREIGN.items():
            (dropdir / name).write_text(text, encoding="utf-8")
        before = snapshot(dropdir)
        done = installer.system(sys_home, full_args)
        found = expect_system(full, done, (*DROPINS, FULL_ACCESS), tuple(PARAMS), tuple(FOREIGN))
        after = snapshot(dropdir)
        kept = {name: after.get(name) for name in FOREIGN}
        if kept != {name: before[name] for name in FOREIGN}:
            raise Failure(f"the foreign files changed: {before} -> {after}")
        return (f"with --owner-full-access: {found}; the foreign {', '.join(FOREIGN)} keep their "
                "bytes, inode and mtime")

    def system_again() -> str:
        said = []

        def again() -> subprocess.CompletedProcess:
            done = installer.system(sys_home, full_args)
            said.append(done.stdout)
            return done

        result = unchanged(full, again)
        if "nothing changed in" not in said[0]:
            raise Failure("the second run does not say that nothing changed")
        without = installer.system(sys_home, full_args[:-1])
        if without.returncode != 0 or f"kept {full / DROPIN_DIR / FULL_ACCESS}" not in without.stdout:
            raise Failure(f"a run without --owner-full-access does not keep {FULL_ACCESS}")
        before = snapshot(full / DROPIN_DIR)
        plain = installer.system(sys_home, ("--root", str(full)))
        named = [name for name in (*DROPINS, FULL_ACCESS)
                 if f"kept {full / DROPIN_DIR / name}: " not in plain.stdout]
        if plain.returncode != 0 or named or snapshot(full / DROPIN_DIR) != before:
            raise Failure(f"a run without --sandbox does not name and keep {named}")
        return (f"{result}, and says nothing changed; without --owner-full-access 40 is kept; "
                "without --sandbox every drop-in of the sandbox is named and kept")

    def system_replaced() -> str:
        target = full / DROPIN_DIR / DROPINS[2]
        target.write_bytes(target.read_bytes() + b"# a local edit\n")
        before = snapshot(full)
        done = installer.system(sys_home, full_args)
        expect_system(full, done, (*DROPINS, FULL_ACCESS), tuple(PARAMS), tuple(FOREIGN))
        if f"replaced {target}" not in done.stdout:
            raise Failure(f"the output does not name {target} as replaced")
        after = snapshot(full)
        changed = sorted(k for k in before.keys() | after.keys() if before.get(k) != after.get(k))
        if changed != [str(target.relative_to(full))]:
            raise Failure(f"the run changed {changed}, not only {target}")
        return f"a changed {DROPINS[2]} is replaced by its filled template and named; nothing else"

    def system_drift() -> str:
        unit = full / "etc/systemd/system" / SYSTEM_UNITS[0]
        unit.chmod(0o600)
        done = installer.system(sys_home, full_args)
        expect_system(full, done, (*DROPINS, FULL_ACCESS), tuple(PARAMS), tuple(FOREIGN))
        if f"mode 0644 set on {unit}" not in done.stdout or "nothing changed in" in done.stdout:
            raise Failure(f"a mode-only drift of {unit} is not named as a change")
        health = full / DROPIN_DIR / DROPINS[3]
        before = snapshot(full)
        args = ("--sandbox", "--params",
                str(params_file(work / "params-deny-only", ("PASEKA_HOST_DENY",))), "--root", str(full))
        done = installer.system(sys_home, args)
        lines = [line for line in done.stdout.splitlines() if DROPINS[3] in line]
        if done.returncode != 0 or snapshot(full) != before or len(lines) != 1 \
                or not lines[0].startswith(f"kept {health}: no "):
            raise Failure(f"{health} with its keys removed from the parameters is not named "
                          f"kept and left in place: {lines}")
        return (f"a mode-only drift of {SYSTEM_UNITS[0]} is set and named, not 'nothing changed'; "
                f"{DROPINS[3]} with its keys removed is kept and named: {lines[0]!r}")

    def system_refused() -> str:
        if os.getuid() == 0:
            raise Failure("runs as root, where a run without --root writes /etc")
        found = []
        bad = {"unknown": "PASEKA_NO_SUCH=/srv/synthetic\n",
               "relative": "PASEKA_HEALTH_LOG=srv/synthetic\n"}
        for case, text in bad.items():
            root = work / f"root-{case}"
            root.mkdir()
            (work / f"params-{case}").write_text(text, encoding="utf-8")
            done = installer.system(sys_home, ("--sandbox", "--params",
                                               str(work / f"params-{case}"), "--root", str(root)))
            word = text.split("=")[0]
            found.append(refused(done, "params", word, root))
        done = installer.system(sys_home, ())
        found.append(refused(done, "system", "root", sys_home))
        lines = [f"exit 1 with {line!r}" for line in found]
        for args in (("--params", str(work / "params-all")), ("--owner-full-access",)):
            root = work / "root-nosandbox"
            done = installer.system(sys_home, (*args, "--root", str(root)))
            if done.returncode != 2 or "usage:" not in done.stderr or root.exists():
                raise Failure(f"{args[0]} without --sandbox: exit {done.returncode} "
                              f"{done.stderr.strip()!r}, {root} exists: {root.exists()}")
            lines.append(f"{args[0]} without --sandbox exit 2 with the usage")
        return "; ".join(lines) + ", nothing written"

    results = [
        check("install", install),
        check("install without a record over a binary", no_record),
        check("install class slices from [host.io]", host_io),
        check("install malformed [host.io]", host_io_malformed),
        check("install names the keys a replaced slice drops", slice_dropped),
        check("install XDG_CONFIG_HOME", config_home),
        check("install idempotent", again),
        check("install the hive: migrate, upgrade, reinstall, refusal", hive),
        check("install the hive skipped without python3 3.12", hive_old_python),
        check("install removes a file the next release drops, keeps the owner's", stale),
        check("install interrupted removes nothing, the next run finishes", stale_interrupted),
        check("install removes a connector the next release drops", connector_dropped),
        check("install-alpha9.manifest lists the files of v0.1.0-alpha.9", alpha9_list),
        check("install over v0.1.0-alpha.9 without a manifest", stale_alpha9),
        check("install keeps a dropped unit while it is enabled", stale_unit),
        check("install --verify names a binary replaced outside the installer", outside_verify),
        check("install names a binary replaced outside it before any copy", outside_install),
        check("install failed leaves the previous record", outside_failed),
        check("install rewrites an older record over the release's binaries", record_by_hand),
        check("install corrupted binary", corrupt),
        check("install connector", connector),
        check("install connector idempotent", connector_again),
        check("install corrupted connector file", connector_corrupt),
        check("install unknown connector", unknown),
        check("install --verify, the installer's binaries in the release", verify_set),
        check("install --sandbox, the engine's user unit", user_sandbox),
        check("install --system without the sandbox", system_plain),
        check("install --system --sandbox default drop-ins", system_default),
        check("install the engine's units: sudo by default, the sandbox from 05", engine_units),
        check("install --system skips a drop-in without its parameters", system_skips),
        check("install --system --owner-full-access beside foreign drop-ins", system_full),
        check("install --system idempotent", system_again),
        check("install --system replaces a changed drop-in", system_replaced),
        check("install --system names a mode drift and a kept drop-in without its keys", system_drift),
        check("install --system refusals", system_refused),
    ]
    return all(results)


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("usage: install_run.py RELEASE_DIR WORKDIR", file=sys.stderr)
        return 2
    return 0 if run(Path(argv[0]), Path(argv[1])) else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
