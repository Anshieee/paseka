"""Test of ``deploy/rollback.sh`` on fake homes (docs/dev/runbooks/mvp-pilot-cutover.md, part 3).

``python3 ci/rollback_run.py WORKDIR`` runs the rollback script with HOME under WORKDIR, a
synthetic ``paseka.toml`` and inbox root, and a ``systemctl`` on PATH that records its calls. It
checks the calls in order, the config change, that nothing is deleted, that a second run changes
nothing, that ``paseka-hive-mcp.service`` and ``paseka-uncertain.timer`` are each stopped and
disabled with the three other units when installed and skipped with a note when their LoadState is
``not-found``, that a run with an expected file or unit missing, or an empty LoadState, is refused
before any change, and that a failed step is one stderr line naming it. Each check's result is
one GitHub annotation; any failed check makes the exit status 1.
"""

from __future__ import annotations

import hashlib
import os
import subprocess
import sys
from pathlib import Path
from typing import Callable

from annotations import annotate

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "deploy/rollback.sh"
OLD_UNIT = "old-gateway.service"
TIMEOUT = 30.0
HIVE_UNIT = "paseka-hive-mcp.service"
TIMER_UNIT = "paseka-uncertain.timer"
STOP_THREE = "--user disable --now paseka-tg.service paseka-inbox.service paseka-engine.service"
STOP = f"{STOP_THREE} {HIVE_UNIT} {TIMER_UNIT}"
SHOW = f"--user show -p LoadState --value -- {OLD_UNIT}"
SHOW_HIVE = f"--user show -p LoadState --value -- {HIVE_UNIT}"
SHOW_TIMER = f"--user show -p LoadState --value -- {TIMER_UNIT}"
START = f"--user enable --now -- {OLD_UNIT}"
CALLS = [SHOW, SHOW_HIVE, SHOW_TIMER, STOP, START]
CONFIG = """# Synthetic config of the rollback test.
[inbox]
root = "{home}/live/owner-inbox"
socket = "/run/example/inbox.sock"
deliver = true

[engine]
journal = "{home}/.local/state/paseka/engine/journal.sqlite3"
c6_socket = "/run/example/c6.sock"

[telegram]
token_file = "{home}/secrets/bot.token"
"""

# The fake answers `show` of the hive tools' unit with $FAKE_HIVE_LOADSTATE, of the uncertain timer
# with $FAKE_UNCERTAIN_LOADSTATE (an empty value answers an empty line), any other `show` with
# $FAKE_LOADSTATE, and fails any call whose arguments contain $FAKE_FAIL.
FAKE_SYSTEMCTL = """#!/bin/sh
echo "$*" >> "{calls}"
case "$*" in
  *"${{FAKE_FAIL:-//}}"*) echo "Failed to $1 $2: synthetic failure" >&2; exit 1 ;;
esac
case "$*" in
  "--user show -p LoadState --value -- paseka-hive-mcp.service")
    echo "${{FAKE_HIVE_LOADSTATE:-loaded}}" ;;
  "--user show -p LoadState --value -- paseka-uncertain.timer")
    echo "${{FAKE_UNCERTAIN_LOADSTATE-loaded}}" ;;
  "--user show -p LoadState --value -- "*) echo "${{FAKE_LOADSTATE:-loaded}}" ;;
esac
"""


class Failure(Exception):
    pass


def skipped_note(unit: str) -> str:
    return f"skipped {unit}: not installed"


def snapshot(home: Path) -> dict[str, tuple[str, int, int, int]]:
    """Every file under ``home`` by relative path: its SHA-256, mode, inode and mtime."""
    found = {}
    for path in sorted(home.rglob("*")):
        if path.is_dir() and not path.is_symlink():
            continue
        st = path.lstat()
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        mode = st.st_mode & 0o7777
        found[str(path.relative_to(home))] = (digest, mode, st.st_ino, st.st_mtime_ns)
    return found


def fake_home(work: Path, name: str) -> Path:
    """A home with the config, an inbox root holding a marker file, a journal and a secret."""
    home = work / name
    root = home / "live/owner-inbox"
    root.mkdir(parents=True, mode=0o700)
    (root / "events.sqlite3").write_bytes(b"synthetic events database\n")
    (root / "producer.key").write_bytes(bytes(range(32)))
    (root / "consumer.lock").write_bytes(b"")
    (root / "MARKER").write_text("synthetic marker\n")
    journal = home / ".local/state/paseka/engine/journal.sqlite3"
    journal.parent.mkdir(parents=True)
    journal.write_bytes(b"synthetic journal\n")
    secret = home / "secrets/bot.token"
    secret.parent.mkdir()
    secret.write_text("synthetic-token-0001\n")
    config = home / ".config/paseka/paseka.toml"
    config.parent.mkdir(parents=True)
    config.write_text(CONFIG.format(home=home))
    for path in (root / "producer.key", secret, config):
        path.chmod(0o600)
    return home


class Rollback:
    def __init__(self, work: Path) -> None:
        self.bindir = work / "fake-bin"
        self.bindir.mkdir()
        self.calls = work / "calls"
        tool = self.bindir / "systemctl"
        tool.write_text(FAKE_SYSTEMCTL.format(calls=self.calls))
        tool.chmod(0o755)

    def run(
        self, home: Path, *args: str, **fake: str
    ) -> tuple[subprocess.CompletedProcess, list[str]]:
        """Runs the script under ``home``; returns its result and the `systemctl` calls."""
        self.calls.unlink(missing_ok=True)
        env = {k: v for k, v in os.environ.items() if k not in ("XDG_CONFIG_HOME", "FAKE_FAIL")}
        env.update(HOME=str(home), PATH=f"{self.bindir}{os.pathsep}{env.get('PATH', '')}", **fake)
        done = subprocess.run(
            ["sh", str(SCRIPT), *args], env=env, capture_output=True, text=True,
            timeout=TIMEOUT, check=False,
        )
        print(f"$ HOME={home} {' '.join(f'{k}={v}' for k, v in fake.items())} sh {SCRIPT} "
              f"{' '.join(args)}: exit {done.returncode}")
        print(done.stdout + done.stderr, flush=True)
        calls = self.calls.read_text().splitlines() if self.calls.exists() else []
        return done, calls


def expect_refused(
    rollback: Rollback, home: Path, step: str, want: str, *args: str, **fake: str
) -> str:
    """Exit 1 with one stderr line of ``step`` naming ``want``, no change, at most the `show`s."""
    before = snapshot(home)
    done, calls = rollback.run(home, *args, **fake)
    lines = done.stderr.strip().splitlines()
    named = len(lines) == 1 and lines[0].startswith(f"rollback.sh: {step}: ")
    if done.returncode != 1 or not named:
        raise Failure(f"exit {done.returncode}, stderr {done.stderr!r}, not one {step} line")
    if want not in lines[0]:
        raise Failure(f"{lines[0]!r} does not name {want!r}")
    if set(calls) - {SHOW, SHOW_HIVE, SHOW_TIMER}:
        raise Failure(f"called systemctl {calls} before refusing")
    if snapshot(home) != before:
        raise Failure("changed files before refusing")
    return f"exit 1 with {lines[0]!r}, systemctl calls {calls}, no file changed"


def check(title: str, body: Callable[[], str]) -> bool:
    try:
        message = body()
    except (Failure, OSError, subprocess.SubprocessError) as e:
        annotate("error", title, str(e))
        return False
    annotate("notice", title, message)
    return True


def run(work: Path) -> bool:
    work.mkdir(parents=True, exist_ok=True)
    rollback = Rollback(work)
    home = fake_home(work, "home")
    root = home / "live/owner-inbox"
    config = home / ".config/paseka/paseka.toml"

    def first() -> str:
        before = snapshot(home)
        done, calls = rollback.run(home, OLD_UNIT)
        if done.returncode != 0 or done.stderr:
            raise Failure(f"exit {done.returncode}: {done.stderr.strip()}")
        if calls != CALLS:
            raise Failure(f"systemctl calls {calls}, not {CALLS}")
        if f"stopped and disabled {STOP.split('--now ')[1]}" not in done.stdout.splitlines():
            raise Failure(f"stdout {done.stdout!r} does not name the five stopped units")
        if "skipped " in done.stdout:
            raise Failure(f"stdout {done.stdout!r} skips an installed unit")
        want = CONFIG.format(home=home).replace("deliver = true", "deliver = false")
        if config.read_text() != want:
            raise Failure(f"the config reads {config.read_text()!r}, not {want!r}")
        if config.stat().st_mode & 0o7777 != 0o600:
            raise Failure(f"the config has mode {config.stat().st_mode & 0o7777:o}, not 600")
        after = snapshot(home)
        gone = sorted(set(before) - set(after))
        if gone:
            raise Failure(f"deleted {gone}")
        changed = sorted(k for k in before if k != str(config.relative_to(home))
                         and before[k][:2] != after[k][:2])
        if changed:
            raise Failure(f"changed {changed}")
        added = sorted(set(after) - set(before))
        if added != [str((root / "ENABLED").relative_to(home))]:
            raise Failure(f"created {added}, not only the inbox root's ENABLED")
        return (f"systemctl calls in order {calls}, {HIVE_UNIT} and {TIMER_UNIT} stopped with "
                "the three; "
                "inbox.deliver set to false and nothing else "
                "of the config changed; ENABLED created; the inbox root, its marker, the journal "
                "and the secret kept with their bytes and modes")

    def again() -> str:
        before = snapshot(home)
        done, calls = rollback.run(home, OLD_UNIT)
        if done.returncode != 0 or done.stderr:
            raise Failure(f"exit {done.returncode}: {done.stderr.strip()}")
        if calls != CALLS:
            raise Failure(f"systemctl calls {calls}, not {CALLS}")
        after = snapshot(home)
        if after != before:
            keys = before.keys() | after.keys()
            changed = sorted(k for k in keys if before.get(k) != after.get(k))
            raise Failure(f"the second run changed {changed}")
        return (f"the second run exits 0 with the same calls and leaves all {len(after)} files "
                "with the same bytes, mode, inode and mtime")

    def skipping(name: str, *skipped: str, **fake: str) -> Callable[[], str]:
        """A run whose ``skipped`` optional units are not installed, then a second run."""
        def body() -> str:
            bare = fake_home(work, name)
            bare_config = bare / ".config/paseka/paseka.toml"
            stop = " ".join([STOP_THREE, *(u for u in (HIVE_UNIT, TIMER_UNIT) if u not in skipped)])
            want_calls = [SHOW, SHOW_HIVE, SHOW_TIMER, stop, START]
            notes = [skipped_note(unit) for unit in skipped]
            done, calls = rollback.run(bare, OLD_UNIT, **fake)
            if done.returncode != 0 or done.stderr:
                raise Failure(f"exit {done.returncode}: {done.stderr.strip()}")
            if calls != want_calls:
                raise Failure(f"systemctl calls {calls}, not {want_calls}")
            lines = done.stdout.splitlines()
            if lines[:len(notes)] != notes:
                raise Failure(f"stdout {done.stdout!r} does not start with the notes {notes}")
            named = [u for u in skipped for line in lines[len(notes):] if u in line]
            if named:
                raise Failure(f"stdout {done.stdout!r} names {named} beyond the notes")
            want = CONFIG.format(home=bare).replace("deliver = true", "deliver = false")
            if bare_config.read_text() != want:
                raise Failure(f"the config reads {bare_config.read_text()!r}, not {want!r}")
            before = snapshot(bare)
            done, calls = rollback.run(bare, OLD_UNIT, **fake)
            if done.returncode != 0 or done.stderr or calls != want_calls:
                raise Failure(f"second run: exit {done.returncode}, calls {calls}, "
                              f"stderr {done.stderr.strip()!r}")
            if snapshot(bare) != before:
                raise Failure("the second run changed files")
            return (f"{' and '.join(skipped)} not-found: exit 0 with {notes}, systemctl calls "
                    f"{calls}, inbox.deliver set to false; a second run the same calls and no "
                    "file changed")
        return body

    def refused() -> str:
        no_config = fake_home(work, "home-no-config")
        (no_config / ".config/paseka/paseka.toml").unlink()
        no_events = fake_home(work, "home-no-events")
        (no_events / "live/owner-inbox/events.sqlite3").unlink()
        no_unit = fake_home(work, "home-no-unit")
        no_show = fake_home(work, "home-hive-show-fails")
        no_state = fake_home(work, "home-timer-no-loadstate")
        results = [
            expect_refused(rollback, no_config, "check", "no config", OLD_UNIT),
            expect_refused(rollback, no_events, "check", "no events.sqlite3", OLD_UNIT),
            expect_refused(rollback, no_unit, "check", f"{OLD_UNIT} is not-found", OLD_UNIT,
                           FAKE_LOADSTATE="not-found"),
            expect_refused(rollback, no_show, "check", "synthetic failure", OLD_UNIT,
                           FAKE_FAIL=f"-- {HIVE_UNIT}"),
            expect_refused(rollback, no_state, "check", f"{TIMER_UNIT} has no LoadState",
                           OLD_UNIT, FAKE_UNCERTAIN_LOADSTATE=""),
        ]
        for args in ((), ("paseka-inbox.service",)):
            done, calls = rollback.run(no_unit, *args)
            if done.returncode != 2 or calls:
                raise Failure(
                    f"arguments {args}: exit {done.returncode}, calls {calls}, not a usage error"
                )
        return "; ".join(results) + "; no argument or a paseka unit: exit 2 with no call"

    def failed_step() -> str:
        fresh = fake_home(work, "home-fail")
        done, calls = rollback.run(fresh, OLD_UNIT, FAKE_FAIL="enable --now")
        lines = done.stderr.strip().splitlines()
        named = len(lines) == 1 and lines[0].startswith("rollback.sh: start: ")
        if done.returncode != 1 or not named:
            raise Failure(f"exit {done.returncode}, stderr {done.stderr!r}, not one start line")
        if calls != CALLS:
            raise Failure(f"systemctl calls {calls}, not {CALLS}")
        return f"a failing start of {OLD_UNIT}: exit 1 with {lines[0]!r}"

    results = [
        check("rollback", first),
        check("rollback idempotent", again),
        check("rollback without hive-mcp",
              skipping("home-no-hive-mcp", HIVE_UNIT, FAKE_HIVE_LOADSTATE="not-found")),
        check("rollback without the uncertain timer",
              skipping("home-no-timer", TIMER_UNIT, FAKE_UNCERTAIN_LOADSTATE="not-found")),
        check("rollback without hive-mcp and the uncertain timer",
              skipping("home-no-optional", HIVE_UNIT, TIMER_UNIT,
                       FAKE_HIVE_LOADSTATE="not-found", FAKE_UNCERTAIN_LOADSTATE="not-found")),
        check("rollback refused", refused),
        check("rollback failed step", failed_step),
    ]
    return all(results)


def main(argv: list[str]) -> int:
    if len(argv) != 1:
        print("usage: rollback_run.py WORKDIR", file=sys.stderr)
        return 2
    return 0 if run(Path(argv[0])) else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
