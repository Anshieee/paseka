#!/usr/bin/env python3
"""paseka-canary: the nightly canary update of one paseka install (ADR-0153, amendment of 2026-12-08).

An install that runs the newest builds before anyone else, and undoes an update whose doctor is
red. Off unless ``canary.toml`` beside ``paseka.toml`` says ``enabled = true``; nothing here is
installed or enabled by ``deploy/bootstrap.sh``. The procedure is docs/runbooks/canary.md.

    paseka-canary [--config FILE] run [--mode nightly|candidate] [--dry-run]
    paseka-canary report
    paseka-canary install
    paseka-canary status

``run`` (timer ``paseka-canary.timer``, about 04:00): chooses tonight's release, and when it is
newer than the installed one takes a restic snapshot of the install (``paseka-backup.service``,
then the snapshot tagged ``canary`` and ``canary-<local time>``), updates with ``deploy/bootstrap.sh
--channel nightly --tag <release>`` and runs ``paseka doctor``. A green doctor keeps the update
and gives the older ``canary`` snapshots back to the retention. A failed update (also one stopped
after an hour) or a red doctor (also one that does not end) restores the snapshot as
docs/runbooks/backup-restore.md steps 4 to 7 do (stop the units, restore into a fresh directory,
move it into place keeping the replaced files, start the units), installs the previous release
again with ``--tag <previous>`` and runs the doctor again. Every run writes its report to
``<STATE_HOME>/paseka-canary/last.json``, outside the restored paths.
The release: on the days of ``candidate_days`` (Friday and Saturday by default, after the
Thursday cut) the newest open release candidate ``v0.M.P-rc.N``, else the newest release GitHub
lists that is no candidate (channel nightly's newest but for candidates). A release that is not newer than the installed one by semver is no update.
``report`` (timer ``paseka-canary-report.timer``, about 08:00): publishes the last run's report,
once, to the owner inbox as a ``task_result`` event signed with the inbox's ``producer.key``, so
the secretary tells the owner in the morning. A night without an update publishes nothing.
``install`` copies this script to ``~/.local/bin/paseka-canary`` and its units beside it into
``~/.config/systemd/user``; it enables nothing.
Exit 0 when the run did what its report says (also a restore after a red doctor); 1 when the
canary could not run or could not restore; 2 on a wrong command line.
"""

from __future__ import annotations

import argparse
import datetime
import hashlib
import hmac
import json
import os
import pwd
import re
import shutil
import socket
import subprocess
import sys
import time
import tomllib
import urllib.request
from pathlib import Path

# The account's home from the password database: a user manager may carry another HOME in its
# environment (one imported from the session that started it).
ACCOUNT = pwd.getpwuid(os.getuid()).pw_name
HOME = Path(pwd.getpwuid(os.getuid()).pw_dir)


def xdg(name: str, default: str) -> Path:
    """``$name`` when it lies in the account's home, else ``HOME/default``."""
    value = os.environ.get(name, "")
    if value.startswith(f"{HOME}/"):
        return Path(value)
    return HOME / default


CONFIG_HOME = xdg("XDG_CONFIG_HOME", ".config")
STATE_HOME = xdg("XDG_STATE_HOME", ".local/state")
CACHE_HOME = xdg("XDG_CACHE_HOME", ".cache")
PASEKA_CONF = CONFIG_HOME / "paseka"
CANARY_TOML = PASEKA_CONF / "canary.toml"
STATE = STATE_HOME / "paseka-canary"
BIN = HOME / ".local/bin"
RECORD = BIN / "paseka-install.record"
TAG_KEEP = "canary"
DAYS = ("mon", "tue", "wed", "thu", "fri", "sat", "sun")
UNITS = ("paseka-canary.service", "paseka-canary.timer", "paseka-canary-report.service",
         "paseka-canary-report.timer")

DEFAULTS = {
    "enabled": False,
    "repository": "",
    "bootstrap": "root",
    "bootstrap_url": "https://raw.githubusercontent.com/pasekahq/paseka/main/deploy/bootstrap.sh",
    "bootstrap_args": [],
    "github_api": "https://api.github.com",
    "github_repo": "pasekahq/paseka",
    "candidate_days": ["fri", "sat"],
    "doctor": [],
    "doctor_wait": 180,
}

# An install over this many seconds is stopped and counts as failed.
BOOTSTRAP_SECONDS = 3600

TAG = re.compile(r"^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z.-]+))?$")


class CanaryError(Exception):
    """A step that stops the run, one line."""


# How a step of a run fails: every one of them ends in a report, never in a traceback that leaves
# the install as it is.
FAILURES = (CanaryError, OSError, ValueError)


# ---------------------------------------------------------------------------------------------
# Versions


def parse(tag: str) -> tuple[tuple[int, int, int], str | None] | None:
    m = TAG.match(tag)
    if not m:
        return None
    return (int(m[1]), int(m[2]), int(m[3])), m[4]


def sort_key(tag: str) -> tuple:
    """Semver precedence of a tag ``vX.Y.Z[-PRE]``; a release after its pre-releases."""
    parsed = parse(tag)
    if parsed is None:
        raise CanaryError(f"{tag} is not a version tag")
    core, pre = parsed
    if pre is None:
        return (core, 1, ())
    return (core, 0, tuple((0, int(p), "") if p.isdigit() else (1, 0, p) for p in pre.split(".")))


def newer(a: str, b: str) -> bool:
    """Whether tag ``a`` is newer than tag ``b`` by semver."""
    return sort_key(a) > sort_key(b)


def installed_tag() -> str:
    """The tag of the installed build, from the identity line of the install record."""
    try:
        text = RECORD.read_text(encoding="utf-8")
    except OSError as e:
        raise CanaryError(f"{RECORD}: {e}") from e
    for line in text.splitlines():
        if line.startswith("identity "):
            identity = line.removeprefix("identity ").strip()
            tag = re.sub(r"-\d+-g[0-9a-f]+(-dirty)?$", "", identity)
            if parse(tag):
                return tag
            raise CanaryError(f"{RECORD} names the identity {identity}, of no release tag")
    raise CanaryError(f"{RECORD} has no identity line")


def choose(releases: list[str], mode: str) -> str | None:
    """Tonight's release from GitHub's listing, newest first: in mode ``candidate`` the newest
    open candidate (``-rc.N`` of a version without its release), in mode ``nightly`` the newest
    release GitHub lists that is no candidate (a nightly, a release, or an alpha of before the
    nightlies): a candidate made by a backport lacks the commits of main the nightlies have.
    None when there is none."""
    tags = [t for t in releases if parse(t)]
    if mode == "candidate":
        released = {parse(t)[0] for t in tags if parse(t)[1] is None}
        open_rcs = [t for t in tags if re.fullmatch(r"rc\.[1-9]\d*", parse(t)[1] or "")
                    and parse(t)[0] not in released]
        return max(open_rcs, key=sort_key) if open_rcs else None
    for t in tags:
        if not re.fullmatch(r"rc\.[1-9]\d*", parse(t)[1] or ""):
            return t
    return None


def mode_of(now: datetime.datetime, candidate_days: list[str]) -> str:
    return "candidate" if DAYS[now.weekday()] in candidate_days else "nightly"


# ---------------------------------------------------------------------------------------------
# Config


def load_config(path: Path = CANARY_TOML) -> dict:
    """``[canary]`` of ``canary.toml`` over the defaults; an absent file is a canary that is off."""
    config = dict(DEFAULTS)
    try:
        with path.open("rb") as f:
            table = tomllib.load(f).get("canary", {})
    except FileNotFoundError:
        return config
    except (OSError, tomllib.TOMLDecodeError) as e:
        raise CanaryError(f"{path}: {e}") from e
    if not isinstance(table, dict):
        raise CanaryError(f"{path}: [canary] is not a table")
    for key, value in table.items():
        if key not in DEFAULTS:
            raise CanaryError(f"{path}: unknown key canary.{key}")
        if type(value) is not type(DEFAULTS[key]):
            raise CanaryError(f"{path}: canary.{key} must be a {type(DEFAULTS[key]).__name__}")
        config[key] = value
    if config["bootstrap"] not in ("root", "account"):
        raise CanaryError(f"{path}: canary.bootstrap must be root or account")
    for day in config["candidate_days"]:
        if day not in DAYS:
            raise CanaryError(f"{path}: canary.candidate_days names {day!r}, not one of {', '.join(DAYS)}")
    if not all(isinstance(a, str) for a in config["bootstrap_args"] + config["doctor"]):
        raise CanaryError(f"{path}: canary.bootstrap_args and canary.doctor hold strings only")
    return config


def expand(value: str) -> Path:
    if value == "~" or value.startswith("~/"):
        return HOME / value[2:]
    return Path(value)


def backup_config() -> dict:
    """What the canary needs of ``backup.toml``: host, password file, spool, repositories (name to
    url) and the retention's ``keep_tags``, with paseka-backup's defaults."""
    path = PASEKA_CONF / "backup.toml"
    try:
        with path.open("rb") as f:
            doc = tomllib.load(f)
    except FileNotFoundError:
        doc = {}
    except (OSError, tomllib.TOMLDecodeError) as e:
        raise CanaryError(f"{path}: {e}") from e
    backup = doc.get("backup", {})
    data = HOME / ".local/share/paseka-backup"
    repos = {r.get("name", ""): r.get("url", "") for r in doc.get("repository", []) if isinstance(r, dict)}
    if not repos:
        repos = {"local": str(data / "repo")}
    return {
        "host": backup.get("host", "paseka"),
        "password_file": expand(backup.get("password_file", str(data / "password"))),
        "spool": expand(backup.get("spool", str(CACHE_HOME / "paseka-backup/spool"))),
        "repositories": repos,
        "keep_tags": doc.get("retention", {}).get("keep_tags", []),
    }


def paseka_toml() -> dict:
    path = PASEKA_CONF / "paseka.toml"
    try:
        with path.open("rb") as f:
            return tomllib.load(f)
    except (OSError, tomllib.TOMLDecodeError) as e:
        raise CanaryError(f"{path}: {e}") from e


# ---------------------------------------------------------------------------------------------
# Commands of the host


def log(text: str) -> None:
    print(text, flush=True)


def run(command: list[str], timeout: float, stdin: bytes | None = None,
        check: bool = False) -> subprocess.CompletedProcess[str]:
    try:
        done = subprocess.run(command, input=stdin, capture_output=True, timeout=timeout, check=False)
    except (OSError, subprocess.TimeoutExpired) as e:
        raise CanaryError(f"{' '.join(command[:3])}: {e}") from e
    result = subprocess.CompletedProcess(done.args, done.returncode,
                                         done.stdout.decode("utf-8", "replace"),
                                         done.stderr.decode("utf-8", "replace"))
    if check and result.returncode != 0:
        tail = (result.stderr.strip() or result.stdout.strip()).splitlines()[-1:] or [""]
        raise CanaryError(f"{' '.join(command[:3])}: exit {result.returncode}: {tail[0]}")
    return result


def systemctl(*args: str, timeout: float = 600, check: bool = True) -> subprocess.CompletedProcess[str]:
    return run(["systemctl", "--user", *args], timeout, check=check)


def restic(backup: dict, repository: str, *args: str, timeout: float = 1800) -> str:
    url = backup["repositories"][repository]
    if url.startswith("~/"):
        url = str(HOME / url[2:])
    done = run(["restic", "-r", url, "--password-file", str(backup["password_file"]),
                "--retry-lock", "5m", *args], timeout)
    if done.returncode != 0:
        tail = done.stderr.strip().splitlines()[-1:] or [""]
        raise CanaryError(f"restic {args[0]} of {repository}: exit {done.returncode}: {tail[0]}")
    return done.stdout


def github_releases(config: dict) -> list[str]:
    url = f"{config['github_api'].rstrip('/')}/repos/{config['github_repo']}/releases?per_page=30"
    request = urllib.request.Request(url, headers={"Accept": "application/vnd.github+json",
                                                   "User-Agent": "paseka-canary"})
    try:
        with urllib.request.urlopen(request, timeout=60) as answer:
            listed = json.load(answer)
    except (OSError, ValueError) as e:
        raise CanaryError(f"cannot list the releases at {url}: {e}") from e
    return [r["tag_name"] for r in listed if isinstance(r, dict) and isinstance(r.get("tag_name"), str)]


def fetch_bootstrap(config: dict) -> bytes:
    """The install script of ``bootstrap_url``, downloaded before anything changes: the update and
    the return to the previous release run the same bytes."""
    request = urllib.request.Request(config["bootstrap_url"], headers={"User-Agent": "paseka-canary"})
    try:
        with urllib.request.urlopen(request, timeout=60) as answer:
            return answer.read()
    except OSError as e:
        raise CanaryError(f"cannot download {config['bootstrap_url']}: {e}") from e


def bootstrap(config: dict, tag: str, script: bytes) -> subprocess.CompletedProcess[str]:
    """The install command of the README with ``--channel nightly --tag TAG``, ``script`` on its
    stdin, as root for this account or as the account itself; stopped after `BOOTSTRAP_SECONDS`."""
    args = ["--channel", "nightly", "--tag", tag, *config["bootstrap_args"]]
    # timeout(1) runs as the install's own user and ends its whole process group. A kill from here
    # would end sudo only, and root's install would go on under the restore.
    limited = ["timeout", "-k", "60", str(BOOTSTRAP_SECONDS), "sh", "-s", "--"]
    if config["bootstrap"] == "root":
        command = ["sudo", "-n", *limited, "--user", ACCOUNT, *args]
    else:
        command = [*limited, *args]
    log(f"$ {' '.join(command)} < {config['bootstrap_url']}")
    done = run(command, BOOTSTRAP_SECONDS + 180, stdin=script)
    for line in (done.stdout + done.stderr).splitlines()[-15:]:
        log(f"  {line}")
    return done


def exit_text(done: subprocess.CompletedProcess[str]) -> str:
    """How an install ended, for the report; 124 is timeout(1)'s."""
    over = f", stopped after {BOOTSTRAP_SECONDS} s" if done.returncode == 124 else ""
    return f"exit {done.returncode}{over}"


def doctor(config: dict) -> tuple[bool, list[str]]:
    """``paseka doctor`` (or ``canary.doctor``) until it passes or ``doctor_wait`` seconds pass:
    whether it passed, and its lines that are not ``ok``. One that does not end within 300 s is red."""
    command = config["doctor"] or [str(BIN / "paseka"), "doctor"]
    deadline = time.monotonic() + config["doctor_wait"]
    while True:
        try:
            done = run(command, 300)
        except CanaryError as e:
            passed, bad = False, [f"FAIL {e}"]
        else:
            passed = done.returncode == 0
            bad = [line for line in (done.stdout + done.stderr).splitlines() if line and not line.startswith("ok ")]
            if not passed and not bad:
                bad = [f"exit {done.returncode}"]
        if passed or time.monotonic() >= deadline:
            return passed, bad
        time.sleep(15)


# ---------------------------------------------------------------------------------------------
# Snapshot and restore (docs/runbooks/backup-restore.md)


def restic_time(text: str) -> float:
    """The POSIX time of restic's ``2026-12-09T04:01:02.123456789+02:00``."""
    m = re.fullmatch(r"(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)(?:\.(\d+))?(Z|[+-]\d\d:\d\d)", text)
    if not m:
        raise CanaryError(f"restic names the snapshot time {text!r}")
    zone = "+00:00" if m[3] == "Z" else m[3]
    return datetime.datetime.fromisoformat(f"{m[1]}{zone}").timestamp() + float(f"0.{m[2] or 0}")


def take_snapshot(backup: dict, repository: str, started: float, run_tag: str) -> dict:
    """A backup run now, its snapshot of ``repository`` tagged ``canary`` and ``RUN_TAG``
    (``canary-<local time>``): restic's listing of it (``id``, ``short_id``, ``time``,
    ``paths``). A change of tags gives a snapshot a new id, so it is listed again by its run tag."""
    log("snapshot: systemctl --user start paseka-backup.service")
    systemctl("start", "paseka-backup.service", timeout=7200, check=False)
    result = systemctl("show", "-p", "Result", "--value", "paseka-backup.service").stdout.strip()
    if result != "success":
        raise CanaryError(f"the backup run before the update ended with Result={result}; "
                          "journalctl --user -u paseka-backup -n 50 says why")
    listed = json.loads(restic(backup, repository, "snapshots", "--json", "--host", backup["host"],
                               "--tag", "nightly", "--latest", "1") or "[]")
    if not listed:
        raise CanaryError(f"{repository} has no snapshot of host {backup['host']} after the backup run")
    snap = max(listed, key=lambda s: s.get("time", ""))
    if restic_time(snap["time"]) < started - 60:
        raise CanaryError(f"the newest snapshot {snap['short_id']} of {repository} is from {snap['time']}, "
                          "before this run: the backup run made none")
    restic(backup, repository, "tag", "--add", f"{TAG_KEEP},{run_tag}", snap["id"])
    tagged = json.loads(restic(backup, repository, "snapshots", "--json", "--tag", run_tag) or "[]")
    if len(tagged) != 1:
        raise CanaryError(f"{len(tagged)} snapshots of {repository} carry the tag {run_tag} after tagging, not 1")
    log(f"snapshot: {tagged[0]['short_id']} of {repository} (was {snap['short_id']}), tagged {TAG_KEEP} "
        f"and {run_tag}")
    return tagged[0]


def release_older(backup: dict, repository: str, run_tag: str) -> None:
    """Gives every snapshot tagged ``canary`` but this run's back to the retention."""
    listed = json.loads(restic(backup, repository, "snapshots", "--json", "--tag", TAG_KEEP) or "[]")
    for snap in listed:
        if run_tag not in (snap.get("tags") or []):
            restic(backup, repository, "tag", "--remove", TAG_KEEP, snap["id"])
            log(f"snapshot {snap['short_id']}: tag {TAG_KEEP} removed")


def active_units() -> list[str]:
    """The account's active units of paseka and qb but the canary's own, timers first."""
    done = systemctl("list-units", "--state=active", "--plain", "--no-legend", "--type=service,timer",
                     "paseka-*", "qb-*")
    names = [line.split()[0] for line in done.stdout.splitlines() if line.strip()]
    names = [n for n in names if not n.startswith("paseka-canary") and not n.startswith("paseka-alert@")]
    return sorted(names, key=lambda n: (not n.endswith(".timer"), n))


def replaceable(path: Path) -> bool:
    """Whether this account may put another file or directory in the place of ``path``."""
    parent = path.parent
    while not parent.exists():
        parent = parent.parent
    return os.access(parent, os.W_OK | os.X_OK)


def restore(backup: dict, repository: str, snap: dict, units: list[str]) -> list[str]:
    """Steps 4 to 6 of docs/runbooks/backup-restore.md: the units stopped, the snapshot restored
    into a fresh directory, its paths moved into place, the replaced ones kept as
    ``<path>.before-restore-<stamp>``. A path this account may not replace (root's, which a
    manifest of ``backup.d`` can name) stays in the fresh directory. A move that fails undoes the
    ones before it. Returns what it did, one line each."""
    snapshot = snap["id"]
    done: list[str] = []
    if units:
        systemctl("stop", *units, timeout=900)
        done.append(f"stopped {len(units)} units")
    stamp = datetime.datetime.now(datetime.UTC).strftime("%Y%m%dT%H%M%SZ")
    target = HOME / f"paseka-canary-restore-{stamp}"
    restored = run([str(BIN / "paseka-backup"), "restore", repository, str(target), snapshot], 7200)
    for line in (restored.stdout + restored.stderr).splitlines()[-8:]:
        log(f"  {line}")
    if restored.returncode != 0:
        raise CanaryError(f"paseka-backup restore {repository} {snapshot}: exit {restored.returncode}")
    spool = str(backup["spool"])
    paths = [p for p in snap.get("paths", []) if not (p == spool or p.startswith(spool + "/"))]
    if not paths:
        raise CanaryError(f"snapshot {snapshot[:8]} names no path outside the spool; nothing was moved")
    for match in re.finditer(r"^(?:moved|rebuilt) \S+ -> (\S+): integrity_check ok$",
                             restored.stdout, re.MULTILINE):
        source = match[1].removeprefix(str(target))
        if not any(source == p or source.startswith(p + "/") for p in paths):
            paths.append(source)
    for p in paths:
        if not (target / p.lstrip("/")).exists() and not os.path.lexists(target / p.lstrip("/")):
            raise CanaryError(f"the restore of {snapshot} lacks {p}; nothing was moved")
    kept = [p for p in paths if not replaceable(Path(p))]
    paths = [p for p in paths if p not in kept]
    if not paths:
        raise CanaryError(f"this account may replace no path of snapshot {snapshot[:8]}; nothing was moved")
    moves: list[tuple[Path, Path]] = []

    def move(source: Path, to: Path) -> None:
        source.rename(to)
        moves.append((source, to))

    for p in paths:
        live = Path(p)
        try:
            for old in (p, f"{p}-wal", f"{p}-shm", f"{p}-journal"):
                if os.path.lexists(old):
                    move(Path(old), Path(f"{old}.before-restore-{stamp}"))
            live.parent.mkdir(parents=True, exist_ok=True)
            move(target / p.lstrip("/"), live)
        except OSError as e:
            for source, to in reversed(moves):
                to.rename(source)
            raise CanaryError(f"{p} could not be moved into place: {e}; the moves before it are undone") from e
    done.append(f"restored snapshot {snapshot[:8]} of {repository}: {len(paths)} paths moved into place, "
                f"the replaced ones kept as <path>.before-restore-{stamp}, the rest of the restore in {target}")
    if kept:
        done.append(f"left in {target}, not this account's to replace: {', '.join(kept)}")
    return done


def start_units(units: list[str]) -> None:
    services = [u for u in units if not u.endswith(".timer")]
    timers = [u for u in units if u.endswith(".timer")]
    for group in (services, timers):
        if group:
            systemctl("start", *group, timeout=900, check=False)


# ---------------------------------------------------------------------------------------------
# The run


def save(report: dict) -> None:
    STATE.mkdir(parents=True, exist_ok=True, mode=0o700)
    partial = STATE / "last.json.part"
    partial.write_text(json.dumps(report, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    partial.replace(STATE / "last.json")
    with (STATE / "history.log").open("a", encoding="utf-8") as f:
        f.write(f"{report['started']} {report['outcome']} {report['summary']}\n")


def command_run(config: dict, mode: str | None, dry_run: bool) -> int:
    if not config["enabled"]:
        log(f"the canary is off: no canary.enabled = true in {CANARY_TOML}")
        return 0
    started = time.time()
    now = datetime.datetime.now()
    mode = mode or mode_of(now, config["candidate_days"])
    report: dict = {"source": "canary", "host": socket.gethostname(), "started": now.isoformat(timespec="seconds"),
                    "mode": mode, "outcome": "failed", "previous": None, "release": None, "snapshot": None,
                    "doctor": [], "steps": [], "summary": "", "published": False}

    def finish(outcome: str, summary: str, code: int) -> int:
        report["outcome"], report["summary"] = outcome, summary
        report["finished"] = datetime.datetime.now().isoformat(timespec="seconds")
        log(f"canary: {outcome}: {summary}")
        if not dry_run:
            save(report)
        return code

    try:
        previous = installed_tag()
        report["previous"] = previous
        target = choose(github_releases(config), mode)
        if target is None:
            return finish("unchanged", f"runs {previous}; there is no {'open release candidate' if mode == 'candidate' else 'nightly'} to take", 0)
        if not newer(target, previous):
            return finish("unchanged", f"runs {previous}; the {mode} {target} is not newer", 0)
        report["release"] = target
        backup = backup_config()
        repository = config["repository"] or next(iter(backup["repositories"]))
        if repository not in backup["repositories"]:
            raise CanaryError(f"canary.repository {repository} is no repository of backup.toml")
        if TAG_KEEP not in backup["keep_tags"]:
            raise CanaryError(f"backup.toml's [retention] keep_tags lacks {TAG_KEEP!r}: the retention "
                              "could forget the canary's snapshot")
        if dry_run:
            return finish("dry-run", f"would update {previous} -> {target} after a snapshot of {repository}", 0)
        script = fetch_bootstrap(config)
        before = active_units()
        run_tag = f"{TAG_KEEP}-{now.strftime('%Y%m%dT%H%M%S')}"
        snap = take_snapshot(backup, repository, started, run_tag)
        snapshot = snap["id"]
        report["snapshot"] = snapshot
    except FAILURES as e:
        return finish("failed", f"no update: {e}", 1)

    try:
        updated = bootstrap(config, target, script)
        report["steps"].append(f"bootstrap --tag {target}: {exit_text(updated)}")
        why = "" if updated.returncode == 0 else "its install failed"
    except FAILURES as e:
        report["steps"].append(f"bootstrap --tag {target}: {e}")
        why = "its install failed"
    if not why:
        ok, report["doctor"] = doctor(config)
        if ok:
            try:
                release_older(backup, repository, run_tag)
            except FAILURES as e:
                report["steps"].append(f"the older canary snapshots keep their tag: {e}")
            return finish("updated", f"updated {previous} -> {target}; paseka doctor passed", 0)
        report["steps"].append(f"paseka doctor failed on {target}")
        why = "paseka doctor failed"
    # Red: the snapshot back, the previous release again. An install cut short may have left units
    # stopped, so those of before the update are started too.
    units = before
    try:
        active = active_units()
        units = before + [u for u in active if u not in before]
        report["steps"] += restore(backup, repository, snap, active)
        again = bootstrap(config, previous, script)
        report["steps"].append(f"bootstrap --tag {previous}: {exit_text(again)}")
        start_units(units)
        ok, lines = doctor(config)
        report["steps"].append(f"paseka doctor after the restore: {'ok' if ok else 'FAIL'}")
        report["doctor_after_restore"] = lines
    except FAILURES as e:
        report["steps"].append(f"the restore failed: {e}")
        # Whatever the restore left, the units run again rather than stay stopped.
        try:
            start_units(units)
        except FAILURES as again_e:
            report["steps"].append(f"the units could not be started again: {again_e}")
        return finish("restore-failed", f"{target} failed ({why}) and the restore of snapshot {snapshot[:8]} "
                      f"failed too ({e}); the install needs a hand", 1)
    if again.returncode != 0 or not ok:
        return finish("restore-failed", f"{target} failed ({why}); snapshot {snapshot[:8]} is restored but "
                      f"{previous} is not healthy again; the install needs a hand", 1)
    return finish("restored", f"{target} failed ({why}); restored snapshot {snapshot[:8]} and "
                  f"{previous}, whose doctor passes", 0)


# ---------------------------------------------------------------------------------------------
# The morning report


def sign(key: bytes, packet: dict) -> str:
    signed = {k: packet[k] for k in ("id", "kind", "payload", "source_ts", "trust", "version")}
    text = json.dumps(signed, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    return hmac.new(key, text.encode("utf-8"), hashlib.sha256).hexdigest()


def publish(inbox_root: Path, inbox_socket: Path, packet: dict) -> None:
    key_file = inbox_root / "producer.key"
    try:
        key = key_file.read_bytes()
    except OSError as e:
        raise CanaryError(f"{key_file}: {e}") from e
    if len(key) != 32:
        raise CanaryError(f"{key_file} holds {len(key)} bytes, not 32")
    packet = {**packet, "mac": ""}
    packet["mac"] = sign(key, packet)
    body = json.dumps({"packet": packet}, ensure_ascii=False).encode("utf-8")
    head = (f"POST /v1/publish HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n"
            f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n").encode()
    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.settimeout(10)
            s.connect(str(inbox_socket))
            s.sendall(head + body)
            answer = b""
            while chunk := s.recv(65536):
                answer += chunk
    except OSError as e:
        raise CanaryError(f"inbox {inbox_socket} unreachable: {e}") from e
    status = answer[9:12].decode("ascii", "replace")
    if not answer.startswith(b"HTTP/1.1 ") or status != "200":
        rest = answer.split(b"\r\n\r\n", 1)[-1][:200]
        raise CanaryError(f"inbox {inbox_socket} answered {status}: {rest!r}")


def report_text(report: dict) -> str:
    lines = [f"The canary update of {report['host']} on {report['started']} ({report['mode']}): "
             f"{report['outcome']}. {report['summary']}"]
    if report.get("snapshot"):
        lines.append(f"Snapshot: {report['snapshot'][:8]}.")
    bad = [line for line in report.get("doctor", []) if line.startswith("FAIL")]
    if bad and report["outcome"] != "updated":
        lines.append("Doctor: " + "; ".join(bad[:8]))
    if report["outcome"] in ("restored", "restore-failed", "failed"):
        lines.append("Steps: " + "; ".join(report.get("steps", [])[:12]))
    return "\n".join(lines)


def command_report() -> int:
    path = STATE / "last.json"
    try:
        report = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        log("no canary run to report")
        return 0
    except (OSError, ValueError) as e:
        log(f"paseka-canary: report: {path}: {e}")
        return 1
    if report.get("published"):
        log(f"the run of {report['started']} is reported already")
        return 0
    if report.get("outcome") in ("unchanged", "dry-run"):
        log(f"the run of {report['started']} changed nothing: no report")
        return 0
    try:
        inbox = paseka_toml().get("inbox", {})
        root, sock = inbox.get("root"), inbox.get("socket")
        if not isinstance(root, str) or not isinstance(sock, str):
            raise CanaryError("paseka.toml has no inbox.root and inbox.socket")
        stamp = re.sub(r"[^0-9]", "", report["started"])[:12]
        payload = {k: report.get(k) for k in ("source", "host", "mode", "outcome", "previous", "release",
                                               "summary")}
        payload["text"] = report_text(report)
        packet = {"version": 1, "kind": "task_result", "id": f"canary:{report['host'][:40]}:{stamp}",
                  "payload": json.dumps(payload, ensure_ascii=False, separators=(",", ":")),
                  "source_ts": float(int(time.time())), "trust": "untrusted-source-data"}
        packet["id"] = re.sub(r"[^a-zA-Z0-9:_-]", "-", packet["id"])[:96]
        publish(expand(root), expand(sock), packet)
    except CanaryError as e:
        log(f"paseka-canary: report: {e}")
        return 1
    report["published"] = True
    partial = STATE / "last.json.part"
    partial.write_text(json.dumps(report, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    partial.replace(path)
    log(f"published {packet['id']} to the owner inbox: {payload['text'].splitlines()[0]}")
    return 0


def command_install() -> int:
    here = Path(__file__).resolve().parent
    units = CONFIG_HOME / "systemd/user"
    BIN.mkdir(parents=True, exist_ok=True)
    units.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(Path(__file__).resolve(), BIN / "paseka-canary.part")
    os.chmod(BIN / "paseka-canary.part", 0o755)
    (BIN / "paseka-canary.part").replace(BIN / "paseka-canary")
    log(f"installed {BIN / 'paseka-canary'}")
    for name in UNITS:
        shutil.copyfile(here / name, units / name)
        os.chmod(units / name, 0o644)
        log(f"installed {units / name}")
    systemctl("daemon-reload", check=False)
    log("enabled nothing: write canary.toml, then systemctl --user enable --now paseka-canary.timer "
        "paseka-canary-report.timer (docs/runbooks/canary.md)")
    return 0


def command_status(config: dict) -> int:
    log(f"config {CANARY_TOML}: {'enabled' if config['enabled'] else 'off'}")
    path = STATE / "last.json"
    if path.exists():
        report = json.loads(path.read_text(encoding="utf-8"))
        log(f"last run {report['started']}: {report['outcome']}: {report['summary']}"
            f"{' (reported)' if report.get('published') else ''}")
    else:
        log("no run yet")
    return 0


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(prog="paseka-canary", description=__doc__.splitlines()[0])
    parser.add_argument("--config", type=Path, default=CANARY_TOML, help="canary.toml to read")
    sub = parser.add_subparsers(dest="command", required=True)
    one = sub.add_parser("run")
    one.add_argument("--mode", choices=("nightly", "candidate"))
    one.add_argument("--dry-run", action="store_true")
    sub.add_parser("report")
    sub.add_parser("install")
    sub.add_parser("status")
    args = parser.parse_args(argv)
    # What the canary runs (restic with its rclone config, paseka doctor, systemctl --user, the
    # install command) sees the account's own home, name and manager.
    # ~/.local/bin first, where paseka and an account's own restic or rclone live.
    runtime = f"/run/user/{os.getuid()}"
    for name, default in (("XDG_CONFIG_HOME", CONFIG_HOME), ("XDG_STATE_HOME", STATE_HOME),
                          ("XDG_CACHE_HOME", CACHE_HOME), ("XDG_DATA_HOME", xdg("XDG_DATA_HOME", ".local/share"))):
        os.environ[name] = str(default)
    os.environ.update({"HOME": str(HOME), "USER": ACCOUNT, "LOGNAME": ACCOUNT, "XDG_RUNTIME_DIR": runtime,
                       "DBUS_SESSION_BUS_ADDRESS": f"unix:path={runtime}/bus",
                       "PATH": f"{BIN}:{os.environ.get('PATH') or '/usr/local/bin:/usr/bin:/bin'}"})
    if args.command == "install":
        return command_install()
    if args.command == "report":
        return command_report()
    try:
        config = load_config(args.config)
    except CanaryError as e:
        log(f"paseka-canary: {e}")
        return 1
    if args.command == "status":
        return command_status(config)
    return command_run(config, args.mode, args.dry_run)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
