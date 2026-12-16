"""Start test of the systemd user units of ``deploy/systemd`` (ADR-0042 section 9).

``python3 ci/units_run.py MODE WORKDIR BINDIR`` needs a running user manager reachable over the
user bus with the seven units and their release binaries installed, and ``paseka-connector-test`` and
``paseka-hive-mcp-fake-hive`` in BINDIR. It clears the units' state directory, writes a synthetic ``paseka.toml`` into the manager's
config directory with every written path in the layout of ADR-0042 section 3, serves a fake qb
gateway at the gateway's own path ``qb-gateway/gateway.sock`` of the runtime directory and a
loopback fake Bot API, and starts ``paseka-memory.service`` alone, which must run and answer C10
`health` naming its failed pull while no engine runs (ADR-0070), and must take a 40 MiB original
through ``paseka-memory import`` in parts within its MemoryMax and give it back by ranges
(ADR-0076), then the units. WORKDIR must lie outside ``/tmp`` and ``/var/tmp``, which PrivateTmp
hides from the units.
It then checks that ``paseka status`` exits 0, that each unit's ReadWritePaths hold exactly the
paths ``paseka.toml`` names for it and that the daemon wrote them, that each process runs with
NoNewPrivs, a seccomp filter and its cgroup limits, and that a stop is clean. ``paseka-engine``
is the exception in MODE ``default``, installed without ``--sandbox`` (ADR-0117): it must load no
drop-in of its own and run as a plain process, NoNewPrivs 0, no seccomp filter, CAP_SETUID in its
bounding set, in the host's mount and user namespace with the home writable, within its cgroup
limits; MODE ``sandbox`` needs the release installed with ``--sandbox`` and requires its drop-in
``05-sandbox.conf`` loaded.
``paseka-connectors.service`` must run the enabled test connector to ``ok`` into the archive of
``paseka-memory.service``, and a stop of it during the run of the enabled ``slow`` connector must
stop that run's unit and leave its record (ADR-0056 section 4).
``paseka-hive-mcp.service`` must answer ``initialize`` and a ``hive_list`` call over its loopback
address, running the fake hive CLI inside the unit, which writes its log in the hive's root
(ADR-0071 section 8), and ``paseka status`` must show it up (ADR-0074) with the version the
installed ``paseka-hive-mcp --version`` prints (ADR-0109). ``paseka-garden.service``
runs without the embedder, its model or ONNX Runtime and must answer C7 `health` with
`dense: off` and a lexical `search` (ADR-0075).
``paseka-night.service``, the night gardener's oneshot, started once by hand on that garden must
end with ``Result=success`` and a run report without a model call (ADR-0078).
``paseka-uncertain.service``, the uncertain alerter's oneshot, started once by hand on the running
inbox with no uncertain event must end with ``Result=success`` and send nothing (ADR-0097).
Then the inbox's ``ENABLED`` is removed, so the alerts' events below stay pending.
``paseka-backup.service``, started by hand twice while a ``backup.env`` refuses every command,
must end ``Result=exit-code`` each time, and ``paseka-alert@paseka-backup.service``, which
its ``OnFailure=`` starts, must succeed each time and leave one ``unit_failed`` event of the unit
in the owner inbox with that ``Result``, the host and a journal, and send nothing; with
``paseka-inbox.service`` stopped, after a ``reset-failed``, while the fake Bot API refuses
``sendMessage``, the next failed run must leave the alert ``failed`` with ``Result=exit-code`` and
``ExecMainStatus=1``, the exit of ``paseka-tg notify`` for a failed send, once, and nothing sent;
then, with ``sendMessage`` answered, two failed runs must make the alert send one ``sendMessage``
to the owner naming the unit and the inbox that did not take the event, the fallback's bound of
one notice per unit, ``Result`` and UTC day; the inbox is started again (ADR-0097 section 6).
``paseka-backup-replicate.service`` (ADR-0118 section 16) gets a ``backup.toml`` with replication
on, a file replica directory and a sync interval of one second, a manifest replicating one
synthetic WAL database under WORKDIR, the age key of ``paseka-backup init``, the drop-in
``20-paths.conf`` of the two directories ``paseka-backup plan`` names for it, and the Litestream
release of ``deploy/litestream.toml`` in ``~/.local/bin``: with the properties of
that section it starts, stays active without a restart, and a row committed to the database is in
the output of ``paseka-backup replica-restore`` within a few sync intervals. Its ``OnFailure=`` is
``paseka-alert@paseka-backup-replicate.service``; with the database out of WAL mode it ends failed
at its start limit and that alert leaves one ``unit_failed`` event of the unit with its
``Result``. Before that,
``paseka-backup-replica-watch.service`` and ``paseka-backup-replica-check.service`` must name their
own ``paseka-alert@`` instance in ``OnFailure=``; the watch, started by hand, must succeed and send
nothing while the replicate unit is active and in sync; with that unit stopped the second watch in
a row must end ``Result=exit-code`` with the stopped unit as its cause in its journal and one
``unit_failed`` event of the watch, and a third must succeed and add none; once the
replicate unit runs again a watch must succeed with its episode-ended line. The check must restore
and check the database with one line and remove the copy, and ``replica-restore`` at a time after
the replica's last segment must restore the latest position through the real Litestream's no-match
answer and its ``generations`` table. Those files are removed at the end.
``paseka-hive-watchdog.service``, the hive's stall watchdog, runs the repository's ``hive.py`` on a
fresh synthetic hive in its default root, named by its env-file: started by hand on the healthy
hive it must end with ``Result=success`` and no alert, and after a vendor cooldown is put into the
store with ``Result=success`` and one ``watchdog_alert`` card due, without calling ``paseka-tg``
(ADR-0101).

MODE ``default`` runs on the runner's own user namespace setting: a unit the manager starts
without its mount namespace is a notice quoting the journal, and a fatal exit of ``paseka-tg``
(exit 1 on a revoked token) must be restarted. Then a ``systemctl --user stop`` of
``paseka-engine`` while a turn of a session of its own runs a ``terminal`` call must drain it
(ADR-0170): the unit has ``KillMode=mixed``, the engine prints its stopping line, refuses a new
turn and keeps the call's process running, both with the C6 error of v0.1.0-alpha.9; once the call
is let go the turn ends ``completed`` and is read to its end, the session's turn queued behind it
is handed back unstarted, and the unit ends ``inactive`` within its ``TimeoutStopSec``
with ``Result=success`` and exit 0, the stopped line without a cut turn, no line of the manager on
a timeout, a killed or a remaining process, and no process left in its cgroup; the engine's
journal holds the call's output and the answer, and started again the engine reads that turn back
as its session's last and ``paseka status`` exits 0. MODE ``sandbox`` needs
``kernel.apparmor_restrict_unprivileged_userns=0``: each unit must run in its own mount namespace
with ``/`` and the home read-only, its ReadWritePaths writable and a private ``/tmp``; then
a turn of ``paseka-engine`` must end ``completed``, and after the fake qb is stopped, its directory
and socket deleted and made again and the fake qb started, the next turn too, with the same main
pid and no restart; then SIGABRT, what a panic raises under ``panic = "abort"``, must get
``paseka-engine`` restarted with the owner session's turn in flight and the session idle in
``paseka status``, and ``paseka-alert@paseka-engine.service``, which each crash of a unit with
``RestartMode=normal`` starts, must succeed and leave one ``unit_failed`` event of the engine with
a signal's ``Result`` (delivery stays off); a second SIGABRT must start it again and add none; then
``paseka-tg`` must be restarted after its SIGABRT.

MODE ``system`` installs with ``sudo`` the system units of ``deploy/systemd/system`` with their
placeholders filled for the runner's account (ADR-0069 section 4) and starts the engine there
with the fake qb at the gateway's path, twice: first the units of the base revision ``BASE_SHA``
(the engine's and, where the base has them, the gateway proxy's; the commit fetched when the
checkout lacks it), whose turn after the re-created gateway directory is recorded whatever its
outcome, as is a base without the engine's unit of this name; then this checkout's engine unit
and gateway proxy, installed by ``deploy/install.sh --system``, twice: without ``--sandbox``,
whose engine must run with NoNewPrivs 0, no seccomp filter and CAP_SETUID in its bounding set
(ADR-0117), and with ``--sandbox`` keeping only its drop-in 05, whose engine must run with
NoNewPrivs 1 and an empty bounding set; both must pass the same turns as the user
unit. A base with the engine's unit that cannot be set up fails the mode; the units are removed
after each run. Before that it installs this checkout's units with every drop-in through
``deploy/install.sh --system --sandbox`` with synthetic parameters and ``--owner-full-access``:
``systemd-analyze verify`` must accept the engine's unit and the proxy's with them, and the
manager must load the five in order, 40 resetting the home's tmpfs and the deny lists of the
others, and without 40 those of 05, 10, 20 and 30 in force (ADR-0111). Last, with this checkout's
units from ``deploy/install.sh --system`` and ``paseka-priv.service`` beside them, each of the
engine, the root helper and the gateway proxy must name ``paseka-system-alert@<name>.service`` in
``OnFailure=``, which must load from ``paseka-system-alert@.service`` as a oneshot of the runner's
account; with the account's ``paseka-inbox.service`` running, a SIGABRT of the system engine must
make it succeed and leave one ``unit_failed`` event of the engine with a signal's ``Result``
(ADR-0097 section 6).

The passed checks are folded into four notices (three in MODE ``system``), one line per check with
its measured value; a failed check is an error annotation of its own. Every check whose units
started runs, and any failed check makes the exit status 1. The log names each check's seconds as
it ends, which shows where the CI job ``systemd-units`` spends its time.
"""

from __future__ import annotations

import base64
import grp
import hashlib
import http.client
import json
import os
import pwd
import re
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import threading
import time
from contextlib import closing
from pathlib import Path
from typing import Callable

import status_run
from annotations import Notices, annotate
from connectors_run import Bed, run_records, script
from engine_idle import turn_stream
from inbox_load import Failure, call, proc_field
from litestream_pin import unpack as litestream_unpack
from status_run import ANSWERS, read_target
from tg_idle import OWNER_ID, OWNER_SESSION, TOKEN, FakeBotApi

ENGINE = "paseka-engine.service"
# The engine's sandbox drop-in, which deploy/install.sh writes only with --sandbox (ADR-0117).
ENGINE_SANDBOX = "05-sandbox.conf"
CONNECTORS = "paseka-connectors.service"
MEMORY = "paseka-memory.service"
HIVE_MCP = "paseka-hive-mcp.service"
GARDEN = "paseka-garden.service"
NIGHT = "paseka-night.service"
UNCERTAIN = "paseka-uncertain.service"
INBOX = "paseka-inbox.service"
WATCHDOG = "paseka-hive-watchdog.service"
BACKUP = "paseka-backup.service"
# The instance of the failure alert that the backup's OnFailure= starts (ADR-0097 section 6).
ALERT = "paseka-alert@paseka-backup.service"
# Continuous replication (ADR-0118 section 16) and its failure alert.
REPLICATE = "paseka-backup-replicate.service"
REPLICATE_ALERT = "paseka-alert@paseka-backup-replicate.service"
# The watch and the check of the replicas, oneshots their timers start, and their failure alerts.
REPLICA_WATCH = "paseka-backup-replica-watch.service"
REPLICA_CHECK = "paseka-backup-replica-check.service"
REPLICA_ALERTS = {REPLICA_WATCH: "paseka-alert@paseka-backup-replica-watch.service",
                  REPLICA_CHECK: "paseka-alert@paseka-backup-replica-check.service"}
# ADR-0118 section 16, as `systemctl show` prints them; a scheduling class may print as a number.
REPLICATE_PROPERTIES = {
    "Slice": {"background.slice"}, "Nice": {"19"}, "IOSchedulingClass": {"3", "idle"},
    "MemoryHigh": {str(1 << 30)}, "Restart": {"on-failure"}, "StartLimitBurst": {"5"},
    "StartLimitIntervalUSec": {"10min"},
}
REPLICA_SYNC_S = 1
REPLICA_HOLD_SECONDS = 5.0
REPLICA_TIMEOUT = 10.0
# Five starts RestartSec=5s apart before the start limit fails the unit.
REPLICA_FAIL_TIMEOUT = 90.0
ROOT = Path(__file__).resolve().parent.parent
UNITS = (
    "paseka-engine.service", "paseka-inbox.service", "paseka-tg.service", CONNECTORS, MEMORY, HIVE_MCP,
    GARDEN,
)
# The units on the path of an owner turn, in `paseka.slice` without IO limits (ADR-0042 section 11);
# the connector runner in the background class (ADR-0103).
INTERACTIVE = (
    "paseka-engine.service", "paseka-inbox.service", "paseka-tg.service", MEMORY, HIVE_MCP, GARDEN,
)
SLICE = "paseka.slice"
BACKGROUND = "background.slice"
# The keys whose paths each daemon writes (ADR-0042 section 3).
WRITES = {
    "paseka-inbox.service": ("inbox.root", "inbox.socket"),
    "paseka-engine.service": (
        "engine.journal", "engine.terminal_output", "engine.web_store", "engine.no_ask_guard.log",
        "engine.memory_file", "engine.user_file", "engine.skills_dir", "engine.c6_socket",
    ),
    "paseka-tg.service": ("telegram.attachments_dir",),
    CONNECTORS: ("connectors.state", "connectors.log", "connectors.run_dir"),
    MEMORY: ("memory.archive", "memory.socket"),
    # The fake hive CLI writes `<hive_config>.log` beside the config, in the hive's root.
    HIVE_MCP: ("hive_mcp.hive_config",),
    GARDEN: ("garden.store", "garden.socket", "garden.core_file"),
}
# The directories a daemon writes under the user's state home by a fixed path, not a paseka.toml
# key: `paseka-tg` runs `paseka-feedback` for /bug and /feedback, whose store is
# `$XDG_STATE_HOME/paseka/feedback` (ADR-0131, ADR-0134), and `paseka-api login` for /dashboard,
# whose login file goes to `$XDG_STATE_HOME/paseka/api` (ADR-0130 section 12).
STATE_WRITES = {"paseka-tg.service": ("paseka/feedback", "paseka/api")}
# The bearer token of `paseka-hive-mcp` in the synthetic config.
HIVE_TOKEN = "synthetic-units-hive-token-0123456789abcdef"
MODES = ("default", "sandbox", "system")
# The engine's system unit and the gateway proxy it requires (ADR-0069 section 2).
SYSTEM_UNITS = ("paseka-engine.service", "paseka-qb-proxy.socket", "paseka-qb-proxy.service")
SYSTEM_UNIT_DIR = Path("/etc/systemd/system")
# The system units' failure alert, which deploy/install.sh --system installs beside them, the root
# helper it alerts for too, and the system units that name it (ADR-0097 section 6).
SYSTEM_ALERT = "paseka-system-alert@.service"
PRIV = "paseka-priv.service"
ALERTED_SYSTEM_UNITS = ("paseka-engine.service", PRIV, "paseka-qb-proxy.service")
DROPIN_DIR = SYSTEM_UNIT_DIR / "paseka-engine.service.d"
DROPINS = (
    "05-sandbox.conf", "10-host.conf", "20-home-allowlist.conf", "30-secretary-health.conf",
    "40-owner-full-access.conf",
)
# The session of the turns around the gateway's re-created directory, apart from the owner's.
GATEWAY_SESSION = "units-gateway"
# The session of the turn a stop of the engine drains (ADR-0170), apart from the owner's.
DRAIN_SESSION = "units-drain"
# The engine's line at the start of that drain, with the session's second turn queued.
DRAIN_STOPPING = (
    "paseka-engine: stopping: 1 attached and 0 detached turns may run to their end within 120 s; "
    "1 queued turns are handed back unstarted"
)
# The status line of the drain's C6 error, code `internal`: a turn submitted during the drain, and
# the events of the queued turn it handed back unstarted. Compatibility with v0.1.0-alpha.9: its
# channel matches the code and the start of the message, DRAIN_TEXT, and its C6 client does not
# parse the code `stopping` (C6 0.23.0, ADR-0170 amendment of 2026-12-06).
DRAIN_STATUS = "HTTP/1.1 500 Internal Server Error"
# How the message of each starts: serve::STOPPING and serve::HANDED_BACK.
DRAIN_TEXT = "the engine is stopping"
# serve::STOPPING, the C6 error of a turn submitted during the drain.
DRAIN_REFUSED = "the engine is stopping; send it again once the engine is back"
# From the turn's release to the unit's end: the turn ends at once, then the drain lingers for the
# connection being served at most 5 s. Far below the unit's TimeoutStopSec.
DRAIN_TIMEOUT = 30.0
# Words of the manager's lines on a unit whose stop timed out, a process it killed or one it
# left behind.
KILL_WORDS = ("timed out", "Killing", "remains running", "still around")
SPAN_SECONDS = {"h": 3600.0, "min": 60.0, "s": 1.0, "ms": 1e-3, "us": 1e-6}
QB_TEXT = "Synthetic answer of the fake qb."
START_TIMEOUT = 20.0
STATUS_TIMEOUT = 30.0
RESTART_TIMEOUT = 40.0
POLL_SECONDS = 0.1
POLL_HOLD_SECONDS = 1.0
TURN_TIMEOUT = 20.0
PRIVATE_TMP = (Path("/tmp"), Path("/var/tmp"))
USERNS_SYSCTL = Path("/proc/sys/kernel/apparmor_restrict_unprivileged_userns")
# The connectors the runner's unit runs: once each within the test, so no second period falls in.
EVERY = 3600
# The items of one run of the test connector: the runner's C11 `limit`.
ITEMS = 100
RUN_TIMEOUT = 60.0
JOURNAL_TIMEOUT = 10.0
ALERT_TIMEOUT = 30.0
# How long a failed alert must stay as it ended: no second run within it.
ALERT_HOLD_SECONDS = 2.0
# The direct notice's line saying the owner inbox did not take the event (ADR-0097 section 6).
INBOX_DOWN_LINE = "The owner inbox could not take its event."
# The manager's `Result` of a service whose main process died of a signal, with or without a core.
SIGNAL_RESULTS = ("signal", "core-dump")


class FakeQb:
    """The fake qb gateway on ``path``, a socket in a directory of its own as the gateway's: it
    answers each `POST /v1/model/turn` with the next stream of ``replies`` while there is one,
    else holds it unanswered, or ends it `end` with one text while ``answer`` is set."""

    def __init__(self, path: Path) -> None:
        self.path = path
        self.held: list[socket.socket] = []
        self.turn = threading.Event()
        self.answer = False
        self.replies: list[bytes] = []
        self.listener: socket.socket | None = None

    def start(self) -> None:
        """Makes the socket's directory, which must not exist, and serves on a new socket in it."""
        self.path.parent.mkdir(mode=0o700)
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.bind(str(self.path))
        self.listener.listen()
        threading.Thread(target=serve_qb, args=(self.listener, self), daemon=True).start()

    def stop(self) -> None:
        """Stops accepting; the socket file stays."""
        if self.listener is not None:
            # Wakes the blocked accept, which a close from another thread does not.
            self.listener.shutdown(socket.SHUT_RDWR)
            self.listener.close()
            self.listener = None

    def close(self) -> None:
        self.stop()
        for conn in self.held:
            conn.close()
        if self.path.parent.exists():
            shutil.rmtree(self.path.parent)


def serve_qb(listener: socket.socket, qb: FakeQb) -> None:
    """Answers, holds or ends each model turn on ``listener`` as ``qb`` says, answers each other
    C4G request from ``ANSWERS["qb"]``, any other with a C4G `bad_request` error and one notice
    naming the first such request, until closed."""
    noted = False
    while True:
        try:
            conn, _ = listener.accept()
        except OSError:
            return
        try:
            target = read_target(conn)
        except (status_run.Failure, OSError):
            conn.close()
            continue
        if target == "POST /v1/model/turn" and qb.replies:
            with conn:
                conn.sendall(qb.replies.pop(0))
            continue
        if target == "POST /v1/model/turn" and qb.answer:
            with conn:
                conn.sendall(turn_stream({"type": "text_delta", "text": QB_TEXT}, "end", 1))
            continue
        if target == "POST /v1/model/turn":
            qb.held.append(conn)
            qb.turn.set()
            continue
        with conn:
            answer = ANSWERS["qb"].get(target)
            status = "200 OK"
            if answer is None:
                status = "404 Not Found"
                answer = {"class": "bad_request", "retryable": False,
                          "message": f"unknown request {target}"}
                if not noted:
                    annotate("notice", "fake qb", f"answered the unknown request {target} with 404")
                    noted = True
            body = json.dumps(answer).encode()
            conn.sendall(
                f"HTTP/1.1 {status}\r\nContent-Type: application/json\r\n"
                f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n".encode() + body
            )


def host() -> str:
    """The runner settings the units' namespace options depend on."""
    userns = USERNS_SYSCTL.read_text().strip() if USERNS_SYSCTL.exists() else "absent"
    version = subprocess.run(
        ["systemctl", "--version"], capture_output=True, text=True, check=True, timeout=10
    ).stdout.splitlines()[0]
    return f"kernel.apparmor_restrict_unprivileged_userns={userns}, {version}"


def journal_cause(unit: str) -> str:
    """The last line of ``unit``'s journal, the manager's lines on it included, that reads as a
    failure, a namespace failure before any other."""
    done = subprocess.run(
        ["sudo", "-n", "journalctl", "--no-pager", "-o", "cat", "-n", "500",
         f"_SYSTEMD_USER_UNIT={unit}", "+", f"USER_UNIT={unit}"],
        capture_output=True, text=True, check=False, timeout=30,
    )
    words = ("fail", "error", "denied", "not permitted")
    lines = [line for line in done.stdout.splitlines() if any(w in line.lower() for w in words)]
    namespace = [line for line in lines if "namespac" in line.lower()]
    if namespace or lines:
        return (namespace or lines)[-1]
    return f"no failure line in the journal (journalctl exit {done.returncode})"


def layout() -> dict[str, Path]:
    """The directories the units' specifiers `%E`, `%S` and `%t` and `%h/.local/bin` name."""
    home = Path.home()
    runtime = os.environ.get("XDG_RUNTIME_DIR", "")
    if not runtime.startswith("/"):
        raise Failure("XDG_RUNTIME_DIR is not an absolute path: no user manager to reach")

    def xdg(name: str, default: Path) -> Path:
        value = os.environ.get(name, "")
        return Path(value) if value.startswith("/") else default

    return {
        "home": home,
        "config": xdg("XDG_CONFIG_HOME", home / ".config") / "paseka",
        "state": xdg("XDG_STATE_HOME", home / ".local/state") / "paseka",
        "runtime": Path(runtime) / "paseka",
        "connectors_run": Path(runtime) / "paseka-connectors",
        "qb": Path(runtime) / "qb-gateway" / "gateway.sock",
        "bin": home / ".local/bin",
    }


def free_port() -> int:
    """A loopback TCP port free right now."""
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def settings(
    dirs: dict[str, Path], port: int, qb: Path, bed: Bed, bindir: Path,
) -> dict[str, str | int | bool]:
    """The synthetic `paseka.toml` by dotted key."""
    state, engine, run = dirs["state"], dirs["state"] / "engine", dirs["runtime"]
    return {
        "inbox.root": str(state / "inbox"),
        "inbox.socket": str(run / "inbox.sock"),
        "inbox.deliver": True,
        "engine.journal": str(engine / "journal.sqlite3"),
        "engine.c6_socket": str(run / "c6.sock"),
        "engine.owner_session": OWNER_SESSION,
        "engine.default_route": "main",
        "engine.service_unit": "paseka-engine.service",
        "engine.terminal_output": str(engine / "terminal"),
        "engine.web_store": str(engine / "web"),
        "engine.soul_file": str(dirs["config"] / "SOUL.md"),
        "engine.memory_file": str(engine / "brain/MEMORY.md"),
        "engine.user_file": str(engine / "brain/USER.md"),
        "engine.skills_dir": str(engine / "skills"),
        "engine.no_ask_guard.log": str(engine / "no-ask.jsonl"),
        "qb.socket": str(qb),
        "telegram.token_file": str(dirs["config"] / "telegram.token"),
        "telegram.owner_ids": OWNER_ID,
        "telegram.attachments_dir": str(state / "telegram/attachments"),
        "telegram.base_url": f"http://127.0.0.1:{port}/bot",
        "memory.archive": str(state / "memory/memory.archive"),
        "memory.socket": str(run / "memory.sock"),
        "connectors.dir": str(bed.dir),
        "connectors.state": str(state / "connectors/state"),
        "connectors.log": str(state / "connectors/runs.jsonl"),
        "connectors.run_dir": str(dirs["connectors_run"]),
        "connectors.enabled": "test,slow",
        "connectors.sync_every": EVERY,
        "hive_mcp.listen": f"127.0.0.1:{free_port()}",
        "hive_mcp.token_file": str(dirs["config"] / "hive-mcp.token"),
        "hive_mcp.hive_command": str(bindir / "paseka-hive-mcp-fake-hive"),
        "hive_mcp.hive_config": str(state / "hive/config.toml"),
        # The inbox creates its producer key at its first start; until then the garden exits 1
        # and is restarted.
        "garden.store": str(state / "garden/garden.sqlite3"),
        "garden.socket": str(run / "garden.sock"),
        "garden.producer_key_file": str(state / "inbox/producer.key"),
        "garden.core_file": str(state / "garden/core.md"),
        # The unit's PASEKA_NIGHT_STATE names the same directory.
        "night.state": str(state / "night"),
    }


def write_config(dirs: dict[str, Path], values: dict[str, str | int | bool]) -> Path:
    """Writes `paseka.toml`, the token file, the engine's soul file and the inbox's `ENABLED`;
    returns the config path."""
    dirs["config"].mkdir(parents=True, exist_ok=True)
    Path(str(values["engine.soul_file"])).write_text(
        "You are the synthetic assistant of the units start test.\n", encoding="utf-8"
    )
    token = Path(str(values["telegram.token_file"]))
    token.touch(mode=0o600)
    token.write_text(TOKEN + "\n", encoding="ascii")
    hive_token = Path(str(values["hive_mcp.token_file"]))
    hive_token.touch(mode=0o600)
    hive_token.write_text(HIVE_TOKEN + "\n", encoding="ascii")
    sections: dict[str, list[str]] = {}
    for key, value in values.items():
        section, _, name = key.rpartition(".")
        if isinstance(value, bool):
            text = "true" if value else "false"
        elif isinstance(value, int):
            text = str(value)
        else:
            text = f'"{value}"'
        sections.setdefault(section, []).append(f"{name} = {text}\n")
    path = dirs["config"] / "paseka.toml"
    path.write_text(
        "".join(f"[{section}]\n" + "".join(lines) + "\n" for section, lines in sections.items()),
        encoding="utf-8",
    )
    root = Path(str(values["inbox.root"]))
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    (root / "ENABLED").touch()
    return path


def systemctl(*args: str) -> subprocess.CompletedProcess:
    return subprocess.run(
        ["systemctl", "--user", *args], capture_output=True, text=True, check=False, timeout=60
    )


def system_ctl(*args: str) -> subprocess.CompletedProcess:
    """`systemctl` of the system manager, as root."""
    return subprocess.run(
        ["sudo", "-n", "systemctl", *args], capture_output=True, text=True, check=False,
        timeout=60,
    )


def show(unit: str, *names: str, system: bool = False) -> dict[str, str]:
    done = (system_ctl if system else systemctl)(
        "show", unit, *(f"--property={name}" for name in names)
    )
    if done.returncode != 0:
        raise Failure(f"systemctl show {unit}: {done.stderr.strip()}")
    return dict(line.partition("=")[::2] for line in done.stdout.splitlines())


def running(unit: str, timeout: float, system: bool = False) -> str:
    """The main pid of ``unit`` once it runs."""
    deadline = time.monotonic() + timeout
    while True:
        state = show(unit, "ActiveState", "SubState", "MainPID", system=system)
        if state["SubState"] == "running" and state["MainPID"] != "0":
            return state["MainPID"]
        if time.monotonic() > deadline:
            raise Failure(f"{unit} not running within {timeout} s: {state}")
        time.sleep(POLL_SECONDS)


def status_up(paseka: Path, config: Path) -> str:
    """The output of the first `paseka status` that exits 0 within STATUS_TIMEOUT."""
    deadline = time.monotonic() + STATUS_TIMEOUT
    while True:
        done = subprocess.run(
            [str(paseka), "status", "--config", str(config)],
            capture_output=True, text=True, check=False, timeout=15,
        )
        if done.returncode == 0:
            return done.stdout
        if time.monotonic() > deadline:
            raise Failure(
                f"paseka status exited {done.returncode} for {STATUS_TIMEOUT} s:\n"
                f"{done.stdout}{done.stderr}"
            )
        time.sleep(0.5)


def writable(unit: str) -> list[Path]:
    """The unit's ReadWritePaths as the user manager expanded them."""
    value = show(unit, "ReadWritePaths")["ReadWritePaths"]
    return [Path(entry.lstrip("-+")) for entry in value.split()]


def within(path: Path, directory: Path) -> bool:
    return path == directory or directory in path.parents


def check_writes(unit: str, values: dict[str, str | int | bool], dirs: list[Path]) -> None:
    """Every path `paseka.toml` names for ``unit`` lies in one of ``dirs``, and every one of
    ``dirs`` holds such a path."""
    written = [Path(str(values[key])) for key in WRITES[unit]]
    for key, path in zip(WRITES[unit], written):
        if not any(within(path, d) for d in dirs):
            raise Failure(f"{unit}: {key} {path} is outside ReadWritePaths {dirs}")
    fixed = STATE_WRITES.get(unit, ())
    for d in dirs:
        if any(d.as_posix().endswith("/" + rel) for rel in fixed):
            continue
        if not any(within(path, d) for path in written):
            raise Failure(f"{unit}: ReadWritePaths entry {d} holds no path paseka.toml names for it")


def mounts(pid: str) -> list[tuple[Path, str, bool]]:
    """Mount point, mount root and read-only flag of each mount of ``pid``, in mountinfo order."""
    table = []
    for line in Path(f"/proc/{pid}/mountinfo").read_text(encoding="utf-8").splitlines():
        fields = line.split()
        point = fields[4].encode().decode("unicode_escape")
        table.append((Path(point), fields[3], "ro" in fields[5].split(",")))
    return table


def read_only(table: list[tuple[Path, str, bool]], path: Path) -> bool:
    """Whether the topmost mount holding ``path`` is read-only."""
    best: tuple[Path, str, bool] | None = None
    for entry in table:
        if within(path, entry[0]) and (best is None or len(entry[0].parts) >= len(best[0].parts)):
            best = entry
    if best is None:
        raise Failure(f"no mount holds {path}")
    return best[2]


def check_process(unit: str, pid: str) -> str:
    """NoNewPrivs, the seccomp filter and the cgroup limits of ``unit``'s process ``pid``."""
    nnp = proc_field(int(pid), "status", "NoNewPrivs")
    seccomp = proc_field(int(pid), "status", "Seccomp")
    if (nnp, seccomp) != (1, 2):
        raise Failure(f"NoNewPrivs {nnp}, Seccomp {seccomp}; expected 1 and 2 (filter)")
    return f"NoNewPrivs 1, seccomp filter, {check_limits(unit, pid)}"


def cap_bounding(pid: int) -> int:
    """The capability bounding set of ``pid``, which /proc gives in hexadecimal."""
    for line in Path(f"/proc/{pid}/status").read_text(encoding="ascii").splitlines():
        key, _, value = line.partition(":")
        if key == "CapBnd":
            return int(value.strip(), 16)
    raise Failure(f"/proc/{pid}/status has no CapBnd")


def no_sandbox(pid: int) -> str:
    """``pid`` runs as a plain process (ADR-0117): NoNewPrivs 0, no seccomp filter and a bounding
    set with CAP_SETUID, so a set-uid sudo can gain root where sudoers allows it."""
    nnp = proc_field(pid, "status", "NoNewPrivs")
    seccomp = proc_field(pid, "status", "Seccomp")
    bounding = cap_bounding(pid)
    setuid = 1 << 7
    if (nnp, seccomp) != (0, 0) or not bounding & setuid:
        raise Failure(f"NoNewPrivs {nnp}, Seccomp {seccomp}, CapBnd {bounding:x}; expected 0, 0 "
                      "and CAP_SETUID in the bounding set")
    return f"NoNewPrivs 0, Seccomp 0, CapBnd {bounding:x}"


def engine_dropins() -> list[str]:
    """The names of the drop-ins the user manager loaded from the engine's own drop-in directory,
    not the distribution's for every service."""
    paths = show(ENGINE, "DropInPaths")["DropInPaths"]
    return [Path(path).name for path in paths.split()
            if Path(path).parent.name == f"{ENGINE}.d"]


def engine_plain(values: dict[str, str | int | bool], home: Path) -> str:
    """The engine's user unit as deploy/install.sh writes it without --sandbox (ADR-0117): no
    drop-in, a plain process in the host's mount namespace that writes its files, within its cgroup
    limits."""
    dropins = engine_dropins()
    if dropins:
        raise Failure(f"{ENGINE} loads the drop-ins {dropins} after an install without --sandbox")
    missing = [str(path) for path in written(ENGINE, values) if not path.exists()]
    if missing:
        raise Failure(f"the daemon did not write {' '.join(missing)}")
    pid = show(ENGINE, "MainPID")["MainPID"]
    if os.readlink(f"/proc/{pid}/ns/mnt") != os.readlink("/proc/self/ns/mnt") or \
            os.readlink(f"/proc/{pid}/ns/user") != os.readlink("/proc/self/ns/user"):
        raise Failure(f"pid {pid} runs in a mount or user namespace of its own")
    if read_only(mounts(pid), home):
        raise Failure(f"the home {home} is read-only in pid {pid}")
    return (f"pid {pid}: no drop-in, host mount and user namespace, home writable; "
            f"{no_sandbox(int(pid))}, {check_limits(ENGINE, pid)}")


def check_limits(unit: str, pid: str) -> str:
    """The cgroup limits and slice of ``unit``'s process ``pid``."""
    cgroup = next(
        line.removeprefix("0::")
        for line in Path(f"/proc/{pid}/cgroup").read_text(encoding="utf-8").splitlines()
        if line.startswith("0::")
    )
    limits = show(unit, "MemoryMax", "TasksMax")
    for name, prop in (("memory.max", "MemoryMax"), ("pids.max", "TasksMax")):
        file = Path("/sys/fs/cgroup" + cgroup) / name
        if not file.exists():
            raise Failure(f"{unit}: {file} is missing, the user manager has no such controller")
        if file.read_text(encoding="ascii").strip() != limits[prop]:
            raise Failure(f"{unit}: {file} is {file.read_text().strip()}, {prop} is {limits[prop]}")
    placed = check_slice(unit, cgroup)
    return f"memory.max {limits['MemoryMax']}, pids.max {limits['TasksMax']}; {placed}"


def check_slice(unit: str, cgroup: str) -> str:
    """An interactive ``unit``'s process, in cgroup ``cgroup``, runs in `paseka.slice`, whose io.max
    holds no limit (ADR-0042 section 11); the connector runner's in `background.slice`
    (ADR-0103)."""
    parent = Path(cgroup).parent
    if unit == CONNECTORS:
        if parent.name != BACKGROUND:
            raise Failure(f"{unit}: cgroup {cgroup} is not in {BACKGROUND}")
        return f"in {BACKGROUND}"
    if unit not in INTERACTIVE:
        return f"cgroup {cgroup}"
    if parent.name != SLICE:
        slice_ = show(unit, "Slice")["Slice"]
        raise Failure(f"{unit}: cgroup {cgroup} is not in {SLICE}, Slice= is {slice_}")
    io_max = Path("/sys/fs/cgroup" + str(parent)) / "io.max"
    limits = io_max.read_text(encoding="ascii").strip() if io_max.exists() else ""
    if limits:
        raise Failure(f"{unit}: {io_max} limits the owner turn's IO: {limits}")
    return f"in {SLICE}, io.max empty"


def check_mounts(unit: str, pid: str, home: Path, dirs: list[Path]) -> str:
    """The mount namespace of ``unit``'s process ``pid``: `/` and the home read-only, ``dirs``
    writable, a private `/tmp`."""
    table = mounts(pid)
    for path, want in ((Path("/"), True), (home, True), *((d, False) for d in dirs)):
        if read_only(table, path) != want:
            raise Failure(f"{unit}: {path} is {'writable' if want else 'read-only'} in pid {pid}")
    tmp = [entry for entry in table if entry[0] == Path("/tmp")]
    if not tmp or tmp[-1][1] == "/tmp":
        raise Failure(f"{unit}: /tmp of pid {pid} is the host's, PrivateTmp is not applied")
    return (
        f"own mount namespace, / and home read-only, {' '.join(map(str, dirs))} writable, "
        "private /tmp"
    )


def written(unit: str, values: dict[str, str | int | bool]) -> list[Path]:
    """The paths the daemon of ``unit`` creates at start."""
    if unit == "paseka-inbox.service":
        root = Path(str(values["inbox.root"]))
        return [root / "events.sqlite3", Path(str(values["inbox.socket"]))]
    if unit == "paseka-engine.service":
        return [Path(str(values["engine.journal"])), Path(str(values["engine.c6_socket"]))]
    if unit == MEMORY:
        return [Path(str(values["memory.archive"])), Path(str(values["memory.socket"]))]
    if unit == CONNECTORS:
        state = Path(str(values["connectors.state"]))
        return [state / "test/runner.json", Path(str(values["connectors.log"]))]
    if unit == HIVE_MCP:
        return [Path(str(values["hive_mcp.hive_config"]) + ".log")]
    if unit == GARDEN:
        return [Path(str(values[key])) for key in WRITES[GARDEN]]
    return [Path(str(values["telegram.attachments_dir"]))]


def restarted(unit: str, before: dict[str, str]) -> tuple[dict[str, str], dict[str, str]]:
    """Waits for systemd to restart ``unit`` once after its ``before`` MainPID and NRestarts; the
    state the process ended in and the state of the restarted one."""
    deadline = time.monotonic() + RESTART_TIMEOUT
    ended: dict[str, str] | None = None
    while True:
        state = show(unit, "SubState", "MainPID", "NRestarts", "ExecMainCode", "ExecMainStatus")
        if state["SubState"] == "auto-restart":
            ended = state
        if (
            ended is not None
            and state["SubState"] == "running"
            and state["MainPID"] not in ("0", before["MainPID"])
            and int(state["NRestarts"]) == int(before["NRestarts"]) + 1
        ):
            break
        if time.monotonic() > deadline:
            raise Failure(f"{unit} was not restarted within {RESTART_TIMEOUT} s: {state}")
        time.sleep(POLL_SECONDS)
    return ended, state


def fatal_restart(api: FakeBotApi) -> str:
    """Revokes the token once, so `paseka-tg` exits 1, and waits for systemd to restart it."""
    unit = "paseka-tg.service"
    before = show(unit, "MainPID", "NRestarts")
    api.revoke.set()
    ended, state = restarted(unit, before)
    # ExecMainCode 1 is CLD_EXITED: the process exited rather than died of a signal.
    if (ended["ExecMainCode"], ended["ExecMainStatus"]) != ("1", "1"):
        raise Failure(
            f"{unit} ended with code {ended['ExecMainCode']} status {ended['ExecMainStatus']}, "
            "expected exit status 1"
        )
    return f"pid {before['MainPID']} exited 1, restarted as pid {state['MainPID']}"


def aborted(unit: str) -> str:
    """Sends SIGABRT to ``unit``'s process and waits for systemd to restart it."""
    before = show(unit, "MainPID", "NRestarts")
    os.kill(int(before["MainPID"]), signal.SIGABRT)
    ended, state = restarted(unit, before)
    # ExecMainCode 2 is CLD_KILLED and 3 CLD_DUMPED: the process died of the signal.
    if ended["ExecMainCode"] not in ("2", "3") or ended["ExecMainStatus"] != str(int(signal.SIGABRT)):
        raise Failure(
            f"{unit} ended with code {ended['ExecMainCode']} status {ended['ExecMainStatus']}, "
            f"expected signal {int(signal.SIGABRT)}"
        )
    return f"pid {before['MainPID']} died of SIGABRT, restarted as pid {state['MainPID']}"


def engine_abort(
    qb: FakeQb, api: FakeBotApi, values: dict[str, str | int | bool], paseka: Path, config: Path,
) -> str:
    """Starts a turn of the owner session that the fake qb holds, aborts `paseka-engine` and checks
    that `paseka status` exits 0 with the session idle after the restart, that the failure alert
    the crash started stored one `unit_failed` event of the engine with a signal's `Result`, and
    that a second crash the same day starts the alert again and adds none."""
    socket_path = str(values["engine.c6_socket"])
    session = str(values["engine.owner_session"])
    submitted, _ = call(socket_path, "submit_turn", {"session": session, "prompt": "abort probe"})
    if not submitted["accepted"]:
        raise Failure(f"submit_turn refused: {submitted}")
    turn = submitted["turn"]
    if not qb.turn.wait(TURN_TIMEOUT):
        report, _ = call(socket_path, "status", {"session": session, "turn": turn})
        raise Failure(
            f"turn {turn} did not reach the fake qb in {TURN_TIMEOUT} s: {report['turn']}"
        )
    before, _ = call(socket_path, "status", {"session": session})
    if not before["running"]:
        raise Failure(f"the session does not run turn {turn}: {before}")
    alert = f"paseka-alert@{ENGINE}"
    cursor = journal_cursor()
    restart_line = aborted(ENGINE)
    lines = status_up(paseka, config).splitlines()
    session_line = next((line for line in lines if line.startswith("session: ")), "")
    if not session_line.startswith(f"session: {session} idle "):
        raise Failure(f"{restart_line}; paseka status shows {session_line!r}")
    last = next((line for line in lines if line.startswith("last turn: ")), "")
    alert_ended(ENGINE, alert, True, api, cursor, ALERT_TIMEOUT)
    first = crash_event(values, ENGINE)
    cursor = journal_cursor()
    again = aborted(ENGINE)
    alert_ended(ENGINE, alert, True, api, cursor, ALERT_TIMEOUT)
    second = crash_event(values, ENGINE)
    if second != first:
        raise Failure(f"{again}; the second crash's alert left {second}, not {first}")
    return (
        f"turn {turn} reached the fake qb and runs; {restart_line}; paseka status exit 0, "
        f"{session_line}; {last}; {alert} succeeded, one event {first}; {again}, {alert} "
        "succeeded again, no second event"
    )


def crash_event(values: dict[str, str | int | bool], unit: str) -> tuple[str, str, str]:
    """The id, `Result` and status of the one `unit_failed` event of ``unit``, which died of a
    signal; a failure unless there is exactly one with a signal's `Result`, this host and a
    journal."""
    events = unit_events(values, unit)
    if len(events) != 1:
        raise Failure(f"{len(events)} unit_failed events of {unit}: {events}")
    eid, payload, status = events[0]
    host = os.uname().nodename
    if payload["result"] not in SIGNAL_RESULTS or payload["host"] != host or not payload["journal"]:
        raise Failure(f"unit_failed event {eid} {status}: {payload}, want a result of "
                      f"{SIGNAL_RESULTS}, host {host} and a journal")
    return eid, payload["result"], status


def span_seconds(span: str) -> float:
    """The seconds of a time span as `systemctl show` prints it, such as `3min` or `1min 30s`."""
    parts = re.findall(r"(\d+(?:\.\d+)?)(h|min|ms|us|s)", span)
    if not parts:
        raise Failure(f"no time span in {span!r}")
    return sum(float(count) * SPAN_SECONDS[unit] for count, unit in parts)


def cgroup_dir(pid: str) -> Path:
    """The cgroup directory of process ``pid``."""
    cgroup = next(
        line.removeprefix("0::")
        for line in Path(f"/proc/{pid}/cgroup").read_text(encoding="utf-8").splitlines()
        if line.startswith("0::")
    )
    return Path("/sys/fs/cgroup" + cgroup)


def cgroup_pids(group: Path) -> list[int]:
    """The processes of cgroup ``group``; none once the manager removed it."""
    try:
        return [int(pid) for pid in (group / "cgroup.procs").read_text(encoding="ascii").split()]
    except FileNotFoundError:
        return []


def command_line(pid: int) -> str:
    """The command line of ``pid``; empty once it is gone."""
    try:
        line = Path(f"/proc/{pid}/cmdline").read_bytes()
    except OSError:
        return ""
    return line.replace(b"\0", b" ").decode(errors="replace")


def read_turn(socket_path: str, session: str, turn: str) -> list[dict]:
    """The events of ``turn`` read with `turn_events` as a channel reads them, up to its `end`."""
    events: list[dict] = []
    while not events or events[-1]["type"] not in ("end", "dropped"):
        after = events[-1]["seq"] if events else 0
        page, _ = call(socket_path, "turn_events",
                       {"session": session, "turn": turn, "after": after}, TURN_TIMEOUT)
        if not page["events"] and page["state"] not in ("queued", "running"):
            raise Failure(f"turn {turn} is {page['state']} without an end after {events}")
        events.extend(page["events"])
    return events


def journaled_turn(values: dict[str, str | int | bool], session: str) -> tuple[str, list[dict]]:
    """The id `s<session>-t<turn>` of the last turn of ``session`` in the engine's journal, as
    C6 `status` names it after a restart, and the messages of that turn."""
    with closing(sqlite3.connect(str(values["engine.journal"]))) as db:
        rows = db.execute(
            "SELECT m.session, m.turn, m.message FROM messages m JOIN sessions s "
            "ON s.id = m.session WHERE s.key = ? AND s.parent IS NULL AND m.origin = 'turn' "
            "ORDER BY m.session, m.turn, m.seq", (session,),
        ).fetchall()
    if not rows:
        raise Failure(f"the engine's journal holds no message of session {session}")
    last = rows[-1][:2]
    return (f"s{last[0]}-t{last[1]}",
            [json.loads(message) for sid, number, message in rows if (sid, number) == last])


def drain_error(failure: Failure, op: str) -> str:
    """The message of ``failure``, a refused ``op`` that `call` raised, when it is the drain's C6
    error with its status and code; anything else is a Failure."""
    head = f"{op}: {DRAIN_STATUS} "
    text = str(failure)
    try:
        error = json.loads(text[len(head):]) if text.startswith(head) else {}
    except ValueError:
        error = {}
    message = str(error.get("message"))
    if error.get("code") != "internal" or not message.startswith(DRAIN_TEXT):
        raise Failure(f"{op} during the drain: {text}, not the drain's C6 error")
    return message


def engine_back() -> None:
    """After a failed drain check: every process of the engine's unit killed and the unit started
    again, so that no turn of the check is left running and the checks after it find the engine."""
    systemctl("kill", "--signal=SIGKILL", ENGINE)
    systemctl("reset-failed", ENGINE)
    systemctl("start", ENGINE)


def engine_drain(
    qb: FakeQb, values: dict[str, str | int | bool], dirs: dict[str, Path], paseka: Path,
    config: Path,
) -> str:
    """A `systemctl --user stop` of the engine while a turn of DRAIN_SESSION runs a `terminal`
    call drains it as ADR-0170 says, and the engine started again is healthy."""
    unit = show(ENGINE, "KillMode", "TimeoutStopUSec", "MainPID")
    if unit["KillMode"] != "mixed":
        raise Failure(f"{ENGINE} has KillMode={unit['KillMode']}, not mixed (ADR-0170 section 6)")
    timeout = span_seconds(unit["TimeoutStopUSec"])
    gate = dirs["state"] / "engine" / "work" / "drain"
    gate.mkdir(parents=True)
    calls, go = gate / "calls.txt", gate / "go"
    # Only the call's output holds `tool finished`.
    command = (f"echo started >> {calls}; while [ ! -e {go} ]; do sleep 0.05; done; "
               f"echo finished >> {calls}; printf 'tool %s\\n' finished")
    qb.replies = [
        turn_stream({"type": "tool_call", "tool_call": {
            "id": "call-drain", "name": "terminal", "input": {"command": command}}}, "tool_use", 1),
        turn_stream({"type": "text_delta", "text": QB_TEXT}, "end", 1),
    ]
    # Any further model call ends at once.
    qb.answer = True
    try:
        return drained(values, (calls, go), timeout, unit["MainPID"], paseka, config)
    except (Failure, OSError, subprocess.SubprocessError, KeyError):
        go.touch()
        engine_back()
        raise
    finally:
        go.touch()
        qb.replies = []
        qb.answer = False


def drained(
    values: dict[str, str | int | bool], gate: tuple[Path, Path], timeout: float, pid: str,
    paseka: Path, config: Path,
) -> str:
    """The steps of ``engine_drain``: the turn and its `terminal` call that runs until ``gate``'s
    file `go` exists, the stop, the call let go, the end of the unit, the journal and the start."""
    socket_path = str(values["engine.c6_socket"])
    calls, go = gate
    submitted, _ = call(socket_path, "submit_turn",
                        {"session": DRAIN_SESSION, "prompt": "drain probe"})
    if not submitted["accepted"]:
        raise Failure(f"submit_turn refused: {submitted}")
    turn = submitted["turn"]
    try:
        poll(f"the terminal call of turn {turn}", TURN_TIMEOUT,
             lambda: [True] if calls.exists() and calls.read_text() == "started\n" else [])
    except Failure as e:
        report = call(socket_path, "status", {"session": DRAIN_SESSION, "turn": turn})[0]
        raise Failure(f"{e}: {report['turn']}") from None
    group = cgroup_dir(pid)
    tools = [p for p in cgroup_pids(group) if str(go) in command_line(p)]
    if not tools:
        raise Failure(f"no process of {group} runs the terminal call of turn {turn}")
    queued, _ = call(socket_path, "submit_turn", {"session": DRAIN_SESSION, "prompt": "queued"})
    if not queued["accepted"] or queued.get("position") != 1:
        raise Failure(f"the second turn of {DRAIN_SESSION} was not queued: {queued}")

    cursor = journal_cursor()
    stop = time.monotonic()
    done = systemctl("stop", "--no-block", ENGINE)
    if done.returncode != 0:
        raise Failure(f"systemctl --user stop --no-block {ENGINE}: {done.stderr.strip()}")
    stopping_line = poll("the engine's stopping line", JOURNAL_TIMEOUT, lambda: [
        x for x in unit_lines_after(cursor, ENGINE) if x.startswith("paseka-engine: stopping: ")
    ])[0]
    if stopping_line != DRAIN_STOPPING:
        raise Failure(f"the engine printed {stopping_line!r}, not {DRAIN_STOPPING!r}")
    state = show(ENGINE, "ActiveState", "SubState")
    if state != {"ActiveState": "deactivating", "SubState": "stop-sigterm"}:
        raise Failure(f"{ENGINE} is {state} while it drains turn {turn}")
    gone = [p for p in tools if not Path(f"/proc/{p}").exists()]
    if gone:
        raise Failure(f"the stop's SIGTERM ended the terminal call's processes {gone}")
    try:
        late, _ = call(socket_path, "submit_turn",
                       {"session": f"{DRAIN_SESSION}-late", "prompt": "late"})
    except Failure as e:
        refused = drain_error(e, "submit_turn")
        if refused != DRAIN_REFUSED:
            raise Failure(f"submit_turn during the drain: {refused!r}, not {DRAIN_REFUSED!r}")
    else:
        raise Failure(f"submit_turn during the drain answered {late}")

    release = time.monotonic()
    go.touch()
    events = read_turn(socket_path, DRAIN_SESSION, turn)
    finals = [e["text"] for e in events if e["type"] == "final"]
    if events[-1].get("outcome") != "completed" or finals[-1:] != [QB_TEXT]:
        raise Failure(f"turn {turn} during the drain: {events}")
    # The queued turn did not start once the first ended: its reader gets it back to resubmit.
    try:
        page, _ = call(socket_path, "turn_events",
                       {"session": DRAIN_SESSION, "turn": queued["turn"], "after": 0}, TURN_TIMEOUT)
    except Failure as e:
        handed = drain_error(e, "turn_events")
    else:
        raise Failure(f"the queued turn {queued['turn']} during the drain answered {page}")

    def ended() -> list[dict[str, str]]:
        state = show(ENGINE, "ActiveState", "SubState", "Result", "ExecMainCode", "ExecMainStatus")
        return [state] if state["ActiveState"] in ("inactive", "failed") else []

    try:
        end = poll(f"the end of {ENGINE}", DRAIN_TIMEOUT, ended)[0]
    except Failure as e:
        raise Failure(f"{e}: {show(ENGINE, 'ActiveState', 'SubState')}; journal: "
                      f"{unit_lines_after(cursor, ENGINE)[-15:]}") from None
    took, after_release = time.monotonic() - stop, time.monotonic() - release
    # ExecMainCode 1 is CLD_EXITED: the engine exited rather than died of a signal.
    if (end["ActiveState"], end["Result"], end["ExecMainCode"], end["ExecMainStatus"]) != \
            ("inactive", "success", "1", "0") or took >= timeout:
        raise Failure(f"{ENGINE} ended {end} {took:.1f} s after the stop, TimeoutStopSec "
                      f"{timeout:.0f} s; journal: {unit_lines_after(cursor, ENGINE)[-15:]}")
    stopped = poll("the engine's stopped line", JOURNAL_TIMEOUT, lambda: [
        x for x in unit_lines_after(cursor, ENGINE) if x.startswith("paseka-engine: stopped")
    ])
    lines = unit_lines_after(cursor, ENGINE)
    killed = [x for x in lines if x.startswith(f"{ENGINE}: ") and any(w in x for w in KILL_WORDS)]
    if stopped != ["paseka-engine: stopped"] or killed:
        raise Failure(f"stopped lines {stopped}, the manager's {killed}")
    left = [p for p in tools if Path(f"/proc/{p}").exists()] + cgroup_pids(group)
    if left:
        raise Failure(f"processes {left} are left after the stop of {ENGINE}")
    if calls.read_text() != "started\nfinished\n":
        raise Failure(f"the terminal call wrote {calls.read_text()!r}")

    kept, messages = journaled_turn(values, DRAIN_SESSION)
    results = [b.get("content", "") for m in messages if m["role"] == "user"
               for b in m["content"] if b["type"] == "tool_result"]
    answers = [b["text"] for m in messages if m["role"] == "assistant"
               for b in m["content"] if b["type"] == "text"]
    if not any("tool finished" in r for r in results) or answers[-1:] != [QB_TEXT]:
        raise Failure(f"the journal's turn {kept}: {messages}")

    done = systemctl("start", ENGINE)
    if done.returncode != 0:
        raise Failure(f"systemctl --user start {ENGINE}: {done.stderr.strip()}")
    again = running(ENGINE, START_TIMEOUT)

    def answered() -> list[dict]:
        try:
            return [call(socket_path, "status", {"session": DRAIN_SESSION})[0]]
        except (Failure, OSError):
            return []

    status = poll("C6 status after the start", START_TIMEOUT, answered)[0]
    last = status.get("last_turn") or {}
    if status["running"] or (last.get("turn"), last.get("state")) != (kept, "ended"):
        raise Failure(f"after the start the session reads {status}, not the ended turn {kept}")
    status_up(paseka, config)
    return (
        f"KillMode mixed, TimeoutStopUSec {timeout:.0f} s; turn {turn} ran its terminal call "
        f"(pids {tools}) when the stop came: {stopping_line!r}, the unit deactivating "
        f"stop-sigterm, the call still running, a new turn refused ({refused!r}); "
        f"the call let go: the turn ended completed and was read to its end, the queued turn "
        f"{queued['turn']} handed back ({handed!r}); the unit inactive "
        f"{took:.1f} s after the stop ({after_release:.1f} s after the release), Result success, "
        f"exit 0, {stopped[0]!r}, no timeout, kill or remaining line, cgroup empty; the journal "
        f"keeps turn {kept} with the call's output and the answer; started again as pid {again}: "
        f"C6 last turn {kept} ended, paseka status exit 0"
    )


def turn_ended(values: dict[str, str | int | bool], prompt: str) -> dict:
    """Submits ``prompt`` as a turn of GATEWAY_SESSION; its C6 report once it ended."""
    socket_path = str(values["engine.c6_socket"])
    submitted, _ = call(socket_path, "submit_turn", {"session": GATEWAY_SESSION, "prompt": prompt})
    if not submitted["accepted"]:
        raise Failure(f"submit_turn refused: {submitted}")
    turn = submitted["turn"]

    def ended() -> list[dict]:
        report = call(socket_path, "status", {"session": GATEWAY_SESSION, "turn": turn})[0]
        return [report["turn"]] if report["turn"]["state"] == "ended" else []

    return poll(f"end of turn {turn}", TURN_TIMEOUT, ended)[0]


def turn_completed(values: dict[str, str | int | bool], prompt: str) -> str:
    """Submits ``prompt`` as a turn of GATEWAY_SESSION; the turn once it ended `completed`."""
    report = turn_ended(values, prompt)
    if report["outcome"] != "completed":
        raise Failure(
            f"turn {report['turn']} ended {report['outcome']}: {report.get('line', 'no line')}"
        )
    return report["turn"]


def recreate(qb: FakeQb) -> None:
    """Stops the fake qb, deletes its directory with the socket, makes both again and serves."""
    qb.stop()
    shutil.rmtree(qb.path.parent)
    qb.start()


def gateway_recreated(
    qb: FakeQb, values: dict[str, str | int | bool], unit: str, system: bool = False,
) -> str:
    """A turn ends `completed`; the fake qb stops, its directory and socket are deleted and made
    again and it serves again; the next turn ends `completed` while ``unit`` keeps its main pid
    and has never restarted."""
    before = show(unit, "MainPID", "NRestarts", system=system)
    qb.answer = True
    try:
        first = turn_completed(values, "gateway probe before")
        recreate(qb)
        second = turn_completed(values, "gateway probe after")
    finally:
        qb.answer = False
    after = show(unit, "MainPID", "NRestarts", system=system)
    if after != before or after["NRestarts"] != "0":
        raise Failure(f"turns {first} and {second} completed; {unit} was {before}, is {after}")
    return (
        f"turn {first} completed; fake qb stopped, {qb.path.parent} deleted and made again with "
        f"its socket, fake qb serving; turn {second} completed; pid {after['MainPID']} kept, "
        f"NRestarts 0"
    )


def gateway_lost(qb: FakeQb, values: dict[str, str | int | bool]) -> str:
    """The turns of ``gateway_recreated`` under a unit that may lose the gateway: the first must
    end `completed`; the second's outcome and line, whatever it is."""
    qb.answer = True
    try:
        first = turn_completed(values, "gateway probe before")
        recreate(qb)
        second = turn_ended(values, "gateway probe after")
    finally:
        qb.answer = False
    if second["outcome"] == "completed":
        return (
            f"turn {first} completed; turn {second['turn']} completed too, so this unit already "
            f"keeps the gateway across a re-created directory"
        )
    return (
        f"turn {first} completed; turn {second['turn']} {second['outcome']} "
        f"({second.get('line', 'no line')})"
    )


def system_journal() -> str:
    """The last lines of the system units' journal."""
    done = subprocess.run(
        ["sudo", "-n", "journalctl", "--no-pager", "-o", "cat", "-n", "8",
         *(f"--unit={unit}" for unit in SYSTEM_UNITS)],
        capture_output=True, text=True, check=False, timeout=30,
    )
    lines = done.stdout.strip().splitlines()
    return " | ".join(lines) if lines else f"empty, journalctl exit {done.returncode}"


def git(*args: str) -> subprocess.CompletedProcess:
    return subprocess.run(
        ["git", *args], cwd=ROOT, capture_output=True, text=True, check=False, timeout=120
    )


def base_units() -> tuple[str, dict[str, str]]:
    """The base revision ``BASE_SHA`` and the system units of ``SYSTEM_UNITS`` it ships, by name.
    The commit is fetched when the shallow checkout lacks it."""
    base = os.environ.get("BASE_SHA", "")
    if not base.strip("0"):
        raise Failure(f"BASE_SHA is {base!r}: no base revision to run the system unit of")
    if git("cat-file", "-e", f"{base}^{{commit}}").returncode != 0:
        fetched = git("fetch", "--no-tags", "--depth=1", "origin", base)
        if fetched.returncode != 0:
            raise Failure(f"git fetch origin {base}: {fetched.stderr.strip()}")
    units = {}
    for name in SYSTEM_UNITS:
        shown = git("show", f"{base}:deploy/systemd/system/{name}")
        if shown.returncode == 0:
            units[name] = shown.stdout
    return base, units


def own_group() -> str:
    """The runner's account, with its own group, the units' ``Group=``, made when it has none."""
    account = pwd.getpwuid(os.getuid()).pw_name
    try:
        grp.getgrnam(account)
    except KeyError:
        root(["groupadd", account])
    return account


def install_system(home: Path, units: dict[str, str]) -> None:
    """Installs ``units``, unit texts by name, filled for the runner's account by plain
    replacement of their placeholders."""
    account = own_group()
    fills = {"<PASEKA_USER>": account, "<PASEKA_UID>": str(os.getuid()), "<PASEKA_HOME>": str(home)}
    for name, text in units.items():
        for placeholder, value in fills.items():
            text = text.replace(placeholder, value)
        if "<PASEKA_" in text:
            raise Failure(f"{name}: a placeholder is left after filling {sorted(fills)}")
        root(["tee", str(SYSTEM_UNIT_DIR / name)], text)
    root(["systemctl", "daemon-reload"])


def install_script(*args: str) -> str:
    """Runs ``deploy/install.sh --system`` as root for the runner's account; returns its output."""
    command = ["sh", str(ROOT / "deploy/install.sh"), "--system", own_group(), *args]
    done = subprocess.run(
        ["sudo", "-n", *command], capture_output=True, text=True, check=False, timeout=60,
    )
    if done.returncode != 0:
        raise Failure(f"sudo {' '.join(command)}: exit {done.returncode} {done.stderr.strip()}")
    root(["systemctl", "daemon-reload"])
    return done.stdout


def lists() -> dict[str, str]:
    return show(
        "paseka-engine.service", "DropInPaths", "TemporaryFileSystem", "InaccessiblePaths",
        "BindPaths", "BindReadOnlyPaths", system=True,
    )


def dropins_loaded(home: Path, work: Path) -> str:
    """Every drop-in through ``deploy/install.sh --system`` with synthetic parameters:
    ``systemd-analyze verify`` accepts the units with them, and the manager applies them in order,
    with 40 and then without it, ``paseka-web`` of the home bound read-only in both."""
    synthetic = work / "dropins"
    paths = {
        "PASEKA_SECRETARY_CHECKOUT": synthetic / "agent",
        "PASEKA_SECRETARY_BRAIN": synthetic / "brain",
        "PASEKA_HEALTH_LOG": synthetic / "health-log",
        "PASEKA_HEALTH_DATA": synthetic / "health",
    }
    for path in (*paths.values(), paths["PASEKA_SECRETARY_CHECKOUT"] / "brain"):
        path.mkdir(parents=True, exist_ok=True)
    deny = synthetic / "token"
    params = work / "dropins.params"
    params.write_text(
        f"PASEKA_HOST_DENY=-{deny}\n" + "".join(f"{k}={v}\n" for k, v in paths.items()),
        encoding="utf-8",
    )
    install_script("--sandbox", "--params", str(params), "--owner-full-access")
    verified = subprocess.run(
        ["sudo", "-n", "systemd-analyze", "verify", str(SYSTEM_UNIT_DIR / "paseka-engine.service"),
         str(SYSTEM_UNIT_DIR / "paseka-qb-proxy.service")],
        capture_output=True, text=True, check=False, timeout=60,
    )
    named = [line for line in (verified.stdout + verified.stderr).splitlines() if "paseka-" in line]
    if verified.returncode != 0 or named:
        raise Failure(f"systemd-analyze verify: exit {verified.returncode}: {named}")
    full = lists()
    loaded = [Path(p).name for p in full["DropInPaths"].split() if Path(p).parent == DROPIN_DIR]
    if loaded != list(DROPINS):
        raise Failure(f"DropInPaths names {loaded}, not {list(DROPINS)}")
    uid = os.getuid()
    if f"{home}:ro" in full["TemporaryFileSystem"] or \
            f"/run/user/{uid}:ro" not in full["TemporaryFileSystem"]:
        raise Failure(f"with 40, TemporaryFileSystem={full['TemporaryFileSystem']}")
    if str(deny) in full["InaccessiblePaths"] or "/run/docker.sock" not in full["InaccessiblePaths"]:
        raise Failure(f"with 40, InaccessiblePaths={full['InaccessiblePaths']}")
    if str(paths["PASEKA_SECRETARY_BRAIN"]) not in full["BindPaths"]:
        raise Failure(f"with 40, BindPaths={full['BindPaths']} lost drop-in 30's")
    web = home / ".local/bin/paseka-web"
    if str(web) not in full["BindReadOnlyPaths"]:
        raise Failure(f"with 40, BindReadOnlyPaths={full['BindReadOnlyPaths']} lacks {web}")
    root(["rm", "-f", str(DROPIN_DIR / DROPINS[-1])])
    root(["systemctl", "daemon-reload"])
    tight = lists()
    if f"{home}:ro" not in tight["TemporaryFileSystem"]:
        raise Failure(f"without 40, TemporaryFileSystem={tight['TemporaryFileSystem']}")
    if str(web) not in tight["BindReadOnlyPaths"]:
        raise Failure(f"without 40, BindReadOnlyPaths={tight['BindReadOnlyPaths']} lacks {web}")
    for path in (deny, home / ".ssh", paths["PASEKA_SECRETARY_CHECKOUT"] / "secrets"):
        if str(path) not in tight["InaccessiblePaths"]:
            raise Failure(f"without 40, InaccessiblePaths={tight['InaccessiblePaths']} lacks {path}")
    return (f"verify accepts {', '.join(DROPINS)}; with 40 TemporaryFileSystem="
            f"{full['TemporaryFileSystem']} and InaccessiblePaths={full['InaccessiblePaths']}; "
            f"without it TemporaryFileSystem={tight['TemporaryFileSystem']} and the deny lists of "
            f"05, 10 and 30; {web} bound read-only with and without 40")


def remove_system() -> None:
    system_ctl("stop", *SYSTEM_UNITS, PRIV, "paseka-system-alert@*")
    root(["rm", "-rf", str(DROPIN_DIR)])
    root(["rm", "-f",
          *(str(SYSTEM_UNIT_DIR / name) for name in (*SYSTEM_UNITS, SYSTEM_ALERT, PRIV))])
    system_ctl("daemon-reload")
    system_ctl("reset-failed")


def root(command: list[str], stdin: str | None = None) -> None:
    done = subprocess.run(
        ["sudo", "-n", *command], input=stdin, capture_output=True, text=True, check=False,
        timeout=60,
    )
    if done.returncode != 0:
        raise Failure(f"sudo {' '.join(command)}: exit {done.returncode} {done.stderr.strip()}")


def system_engine(check: Callable[[], str], values: dict[str, str | int | bool]) -> str:
    """Starts the engine's system unit, waits for C6 on its socket and runs ``check``."""
    unit = "paseka-engine.service"
    done = system_ctl("start", unit)
    if done.returncode != 0:
        raise Failure(
            f"systemctl start {unit}: exit {done.returncode} {done.stderr.strip()}; "
            f"journal: {system_journal()}"
        )
    try:
        pid = running(unit, START_TIMEOUT, system=True)
    except Failure as e:
        raise Failure(f"{e}; journal: {system_journal()}") from None
    socket_path = str(values["engine.c6_socket"])

    def answered() -> list[dict]:
        try:
            return [call(socket_path, "status", {"session": GATEWAY_SESSION})[0]]
        except (Failure, OSError):
            return []

    poll("C6 status on engine.c6_socket", START_TIMEOUT, answered)
    try:
        result = check()
    except Failure as e:
        raise Failure(f"{e}; journal: {system_journal()}") from None
    return f"pid {pid}: {result}"


def no_new_privs(want: int) -> str:
    """The system engine's main process: without the sandbox (``want`` 0) a plain process, with
    drop-in 05 (``want`` 1) NoNewPrivs 1 and an empty bounding set."""
    pid = int(show("paseka-engine.service", "MainPID", system=True)["MainPID"])
    if want == 0:
        return no_sandbox(pid)
    nnp = proc_field(pid, "status", "NoNewPrivs")
    bounding = cap_bounding(pid)
    if (nnp, bounding) != (1, 0):
        raise Failure(f"NoNewPrivs {nnp}, CapBnd {bounding:x} of pid {pid}, expected 1 and 0")
    return "NoNewPrivs 1, CapBnd 0"


def base_and_candidate(qb: FakeQb, values: dict[str, str | int | bool], home: Path) -> str:
    """The gateway turns under the base revision's system units, whose second turn may fail, then
    under this checkout's from ``deploy/install.sh --system``, without the sandbox and with only
    its drop-in 05, whose second turns must complete. Drop-in 20 hides the home, where the
    synthetic config keeps the soul file."""
    base, units = base_units()
    if "paseka-engine.service" in units:
        install_system(home, units)
        try:
            lost = system_engine(lambda: gateway_lost(qb, values), values)
        finally:
            remove_system()
    else:
        lost = "no paseka-engine.service to run"
    install_script()
    if DROPIN_DIR.exists():
        raise Failure(f"deploy/install.sh --system without --sandbox wrote {DROPIN_DIR}")
    plain = system_engine(
        lambda: f"{no_new_privs(0)}, "
        + gateway_recreated(qb, values, "paseka-engine.service", system=True), values
    )
    remove_system()
    install_script("--sandbox")
    for name in DROPINS[1:]:
        root(["rm", "-f", str(DROPIN_DIR / name)])
    root(["systemctl", "daemon-reload"])
    sandboxed = system_engine(
        lambda: f"{no_new_privs(1)}, "
        + gateway_recreated(qb, values, "paseka-engine.service", system=True), values
    )
    return (f"base {base[:12]} ({', '.join(units)}), {lost}; candidate without the sandbox, "
            f"{plain}; candidate with drop-in 05, {sandboxed}")


def system_lines_after(cursor: str, unit: str) -> list[str]:
    """The journal lines of the system unit ``unit`` and of the system manager on it after
    ``cursor``."""
    done = subprocess.run(
        ["sudo", "-n", "journalctl", "--no-pager", "-o", "cat", f"--after-cursor={cursor}",
         f"_SYSTEMD_UNIT={unit}", "+", f"UNIT={unit}"],
        capture_output=True, text=True, check=False, timeout=30,
    )
    return done.stdout.splitlines()


def system_alert(values: dict[str, str | int | bool]) -> str:
    """This checkout's system units from ``deploy/install.sh --system`` and ``paseka-priv.service``
    name the system alert in ``OnFailure=``, which loads from its template as the runner's account;
    a SIGABRT of the system engine starts it, and with the account's inbox running it stores one
    `unit_failed` event of the engine with a signal's `Result`, this host and a journal."""
    account = own_group()
    install_script()
    root(["install", "-m", "0644", str(ROOT / "deploy/systemd/system" / PRIV),
          str(SYSTEM_UNIT_DIR / PRIV)])
    root(["systemctl", "daemon-reload"])
    for unit in ALERTED_SYSTEM_UNITS:
        alert = f"paseka-system-alert@{unit}"
        named = show(unit, "OnFailure", system=True)["OnFailure"].split()
        if alert not in named:
            raise Failure(f"{unit}: OnFailure={' '.join(named)}, without {alert}")
    alert = f"paseka-system-alert@{ENGINE}"
    loaded = show(alert, "LoadState", "FragmentPath", "User", "Type", system=True)
    want = {"LoadState": "loaded", "FragmentPath": str(SYSTEM_UNIT_DIR / SYSTEM_ALERT),
            "User": account, "Type": "oneshot"}
    if loaded != want:
        raise Failure(f"{alert}: {loaded}, want {want}")
    # The event stays pending: a delivered one would start a turn the fake qb holds.
    (Path(str(values["inbox.root"])) / "ENABLED").unlink(missing_ok=True)
    done = systemctl("start", INBOX)
    if done.returncode != 0:
        raise Failure(f"systemctl --user start {INBOX}: {done.stderr.strip()}")
    try:
        inbox = Path(str(values["inbox.socket"]))
        poll(f"{INBOX}'s socket", START_TIMEOUT, lambda: [inbox] if inbox.is_socket() else [])
        engine = system_engine(lambda: "C6 answers", values)
        pid = show(ENGINE, "MainPID", system=True)["MainPID"]
        cursor = journal_cursor()
        root(["kill", "-ABRT", pid])
        end = f"{alert}: Deactivated successfully"
        try:
            poll(f"{end!r} in the journal", ALERT_TIMEOUT,
                 lambda: [x for x in system_lines_after(cursor, alert) if end in x])
        except Failure as e:
            raise Failure(f"{e}: {show(alert, 'ActiveState', 'Result', system=True)}; journal: "
                          f"{system_lines_after(cursor, alert)[-10:]}") from None
        event = crash_event(values, ENGINE)
    finally:
        systemctl("stop", INBOX)
    return (f"{', '.join(ALERTED_SYSTEM_UNITS)} name it; {alert} loads from {SYSTEM_ALERT} as "
            f"{account}; system engine {engine}, SIGABRT: {alert} succeeded, one event {event}")


def tg_abort(paseka: Path, config: Path) -> str:
    restart_line = aborted("paseka-tg.service")
    status_up(paseka, config)
    return f"{restart_line}; paseka status exit 0 again"


def stop_clean(api: FakeBotApi) -> str:
    """Stops the units; each must end inactive with result success, and the fake Bot API must
    have seen no unexpected request."""
    done = systemctl("stop", *UNITS)
    if done.returncode != 0:
        raise Failure(f"systemctl --user stop: {done.stderr.strip()}")
    for unit in UNITS:
        state = show(unit, "ActiveState", "Result")
        if state != {"ActiveState": "inactive", "Result": "success"}:
            raise Failure(f"{unit} after stop: {state}")
    if api.errors:
        raise Failure("fake Bot API: " + "; ".join(api.errors))
    return "every unit inactive with result success"


def records(values: dict[str, str | int | bool]) -> list[dict]:
    return run_records(Path(str(values["connectors.log"])))


def poll(what: str, timeout: float, probe: Callable[[], list]) -> list:
    """The first non-empty answer of ``probe`` within ``timeout`` seconds."""
    deadline = time.monotonic() + timeout
    while True:
        found = probe()
        if found:
            return found
        if time.monotonic() > deadline:
            raise Failure(f"no {what} within {timeout} s")
        time.sleep(POLL_SECONDS)


def journal(unit: str, since: int, needle: str) -> list[str]:
    """The lines of ``unit`` in the journal from the Unix time ``since`` that hold ``needle``."""
    done = subprocess.run(
        ["sudo", "-n", "journalctl", "--no-pager", "-o", "cat", f"--since=@{since}",
         f"_SYSTEMD_USER_UNIT={unit}"],
        capture_output=True, text=True, check=False, timeout=30,
    )
    return [line for line in done.stdout.splitlines() if needle in line]


def health(values: dict[str, str | int | bool]) -> dict:
    """The archive's C10 `health` on `memory.socket`."""
    return call(str(values["memory.socket"]), "health", {})[0]


def memory_alone(values: dict[str, str | int | bool], settings_line: str) -> str:
    """`paseka-memory.service` started while no engine runs: it runs, binds `memory.socket` and
    answers `health` with an empty archive and its failed pull."""
    line = start(MEMORY, settings_line)
    engine = show("paseka-engine.service", "ActiveState")["ActiveState"]
    if engine == "active":
        raise Failure(f"paseka-engine.service is active before the start of {MEMORY}")

    def answered() -> list[dict]:
        try:
            return [health(values)]
        except (Failure, OSError):
            return []

    try:
        answer = poll("C10 health on memory.socket", START_TIMEOUT, answered)[0]
    except Failure as e:
        raise Failure(f"{e}; journal: {journal_cause(MEMORY)}") from None
    if answer["items"] != 0 or not answer.get("sync_error"):
        raise Failure(f"health without the engine: {answer}")
    return (
        f"paseka-engine.service {engine}; {MEMORY} {line}; health: version {answer['version']}, "
        f"items 0, sync_error {answer['sync_error']!r}"
    )


BIG_ITEM = 40 * 1024 * 1024
RANGE = 512 * 1024
IMPORT_TIMEOUT = 600


def memory_big(values: dict[str, str | int | bool], paseka_memory: Path, config: Path,
               work: Path) -> str:
    """A 40 MiB original through `paseka-memory import` with `bytes_path` goes in parts into the
    archive of the unit, which stays within its MemoryMax without a restart; `read` by ranges
    gives back its SHA-256, and the owner's delete removes it again."""
    original = os.urandom(BIG_ITEM)
    item_id = hashlib.sha256(original).hexdigest()
    path = work / "big-item.bin"
    path.write_bytes(original)
    del original
    pid = show(MEMORY, "MainPID")["MainPID"]
    line = json.dumps({
        "source": "library", "external_id": "ci/big-item.bin", "kind": "application/octet-stream",
        "text": "synthetic big item", "bytes_path": str(path), "id": item_id,
    })
    started = time.monotonic()
    done = subprocess.run(
        [str(paseka_memory), "import", "--config", str(config)], input=line + "\n",
        capture_output=True, text=True, check=False, timeout=IMPORT_TIMEOUT,
    )
    took = time.monotonic() - started
    path.unlink()
    if done.returncode != 0 or done.stderr != "import: 1 lines, 1 stored, 0 duplicate, 0 refused\n":
        raise Failure(f"import exit {done.returncode}: {done.stderr.strip()}")
    digest, offset, size = hashlib.sha256(), 0, None
    while size is None or offset < size:
        answer = call(str(values["memory.socket"]), "read",
                      {"id": item_id, "offset": offset, "length": RANGE})[0]
        try:
            chunk = base64.b64decode(answer["bytes_b64"], validate=True)
        except ValueError as e:
            raise Failure(f"read at {offset}: {e}") from None
        size = answer["len"]
        if not chunk:
            break
        digest.update(chunk)
        offset += len(chunk)
    if (offset, digest.hexdigest()) != (BIG_ITEM, item_id):
        raise Failure(f"read back {offset} bytes with SHA-256 {digest.hexdigest()}")
    hwm = proc_field(int(pid), "status", "VmHWM")
    cgroup = next(
        line.removeprefix("0::")
        for line in Path(f"/proc/{pid}/cgroup").read_text(encoding="utf-8").splitlines()
        if line.startswith("0::")
    )
    group = Path("/sys/fs/cgroup" + cgroup)
    peak = (group / "memory.peak").read_text(encoding="ascii").strip()
    events = dict(
        line.split() for line in (group / "memory.events").read_text(encoding="ascii").splitlines()
    )
    state = show(MEMORY, "MainPID", "NRestarts", "MemoryMax")
    if state["MainPID"] != pid or state["NRestarts"] != "0" or events.get("oom_kill") != "0":
        raise Failure(f"{MEMORY} after the import: {state}, memory.events {events}")
    if hwm * 1024 * 2 > int(state["MemoryMax"]):
        raise Failure(f"VmHWM {hwm} kB is over half of MemoryMax {state['MemoryMax']} B")
    removed = subprocess.run(
        [str(paseka_memory), "delete", item_id, "--reason", "ci", "--config", str(config)],
        capture_output=True, text=True, check=False, timeout=60,
    )
    if removed.returncode != 0 or health(values)["items"] != 0:
        raise Failure(f"delete exit {removed.returncode}: {removed.stderr.strip()}")
    return (
        f"40 MiB in {took:.1f} s through paseka-memory import in parts, read back by ranges with "
        f"its SHA-256; pid {pid} VmHWM {hwm} kB, memory.peak {peak} B of MemoryMax "
        f"{state['MemoryMax']} B, oom_kill 0, no restart; deleted again"
    )


def connector_ok(values: dict[str, str | int | bool]) -> str:
    """The unit's `serve` runs the enabled test connector, never run before, to `ok`, and the
    archive of `paseka-memory.service` holds its items."""
    try:
        ran = poll("run record of test", RUN_TIMEOUT, lambda: [
            r for r in records(values) if r["connector"] == "test"
        ])
    except Failure as e:
        raise Failure(f"{e}; journal: {journal_cause(CONNECTORS)}") from None
    record = ran[0]
    answer = health(values)
    if record["outcome"] != "ok" or record["stored"] != ITEMS or answer["items"] != ITEMS:
        raise Failure(f"run record {record}; archive health {answer}")
    pid = show(CONNECTORS, "MainPID")["MainPID"]
    return (
        f"pid {pid} ran test in the unit {record['unit']}: outcome ok, stored {record['stored']} "
        f"in {MEMORY}, whose health counts {answer['items']} items, "
        f"landlock_abi {record['landlock_abi']}, "
        f"{record['duration_ms']} ms; systemd-run reached the manager, and the manager the broker "
        f"socket in {values['connectors.run_dir']} through OpenFile="
    )


def connector_stop(values: dict[str, str | int | bool]) -> str:
    """`systemctl --user stop` of the runner's unit while the slow connector runs stops that
    run's unit, and `serve` writes its record and exits 0."""
    found = poll("running unit of slow", RUN_TIMEOUT, lambda: systemctl(
        "list-units", "--plain", "--no-legend", "--state=active", "paseka-connector-slow-*.service",
    ).stdout.split()[:1])
    unit = found[0]
    pid = show(CONNECTORS, "MainPID")["MainPID"]
    since = int(time.time())
    done = systemctl("stop", CONNECTORS)
    if done.returncode != 0:
        raise Failure(f"systemctl --user stop {CONNECTORS}: {done.stderr.strip()}")
    state = show(CONNECTORS, "ActiveState", "Result")
    if state != {"ActiveState": "inactive", "Result": "success"}:
        raise Failure(f"{CONNECTORS} after stop: {state}")
    left = systemctl("is-active", unit).stdout.strip()
    if left == "active":
        raise Failure(f"{unit} is still active after the stop of {CONNECTORS}")
    mine = [r for r in records(values) if r.get("unit") == unit]
    if not mine:
        raise Failure(f"no run record of {unit} in {values['connectors.log']}")
    line = poll(
        "journal line of the stopped run", JOURNAL_TIMEOUT,
        lambda: journal(CONNECTORS, since, "stopped at the runner's shutdown"),
    )[-1]
    # serve writes this line only on the way to exit 0 after its handler stopped the runs.
    stopped = poll(
        "journal line of serve's exit", JOURNAL_TIMEOUT,
        lambda: journal(CONNECTORS, since, "paseka-connectors: stopped"),
    )[-1]
    return (
        f"{unit} ran; {CONNECTORS} pid {pid} after the stop: inactive with result success, "
        f"journal {stopped!r}; {unit} {left or 'gone'}; its record: outcome "
        f"{mine[0]['outcome']}, {mine[0]['duration_ms']} ms; journal: {line}"
    )


def start(unit: str, settings_line: str) -> str:
    try:
        pid = running(unit, START_TIMEOUT)
    except Failure as e:
        raise Failure(f"{e}; journal: {journal_cause(unit)}; {settings_line}") from None
    return f"active, pid {pid}; {settings_line}"


def status(paseka: Path, config: Path) -> str:
    return "exit 0\n" + status_up(paseka, config)


def sandbox(unit: str, values: dict[str, str | int | bool], home: Path, mode: str) -> str:
    if unit == ENGINE and mode == "default":
        return engine_plain(values, home)
    if unit == ENGINE and ENGINE_SANDBOX not in engine_dropins():
        raise Failure(f"{ENGINE} loads {engine_dropins()}, not its sandbox {ENGINE_SANDBOX}: "
                      "install the release with deploy/install.sh --sandbox before this mode")
    dirs = writable(unit)
    check_writes(unit, values, dirs)
    missing = [str(path) for path in written(unit, values) if not path.exists()]
    if missing:
        raise Failure(f"the daemon did not write {' '.join(missing)}")
    pid = show(unit, "MainPID")["MainPID"]
    process = check_process(unit, pid)
    wrote = f"wrote {' '.join(str(path) for path in written(unit, values))}"
    if os.readlink(f"/proc/{pid}/ns/mnt") != os.readlink("/proc/self/ns/mnt"):
        return f"pid {pid}: {check_mounts(unit, pid, dirs=dirs, home=home)}; {wrote}; {process}"
    cause = f"journal: {journal_cause(unit)}; {host()}"
    if mode == "sandbox":
        raise Failure(
            f"pid {pid} runs in the host mount namespace, so ProtectSystem=strict, "
            f"ProtectHome=read-only, ReadWritePaths and PrivateTmp are not applied; {cause}"
        )
    return (
        f"pid {pid}: host mount namespace, the four namespace options not applied; {cause}; "
        f"{wrote}; {process}"
    )


def mcp_post(port: int, message: dict, session: str | None) -> tuple[int, dict[str, str], dict]:
    """One MCP POST to `paseka-hive-mcp` on ``port`` with the bearer token."""
    headers = {
        "Host": f"127.0.0.1:{port}", "Authorization": f"Bearer {HIVE_TOKEN}",
        "Content-Type": "application/json", "Accept": "application/json, text/event-stream",
    }
    if session:
        headers["Mcp-Session-Id"] = session
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=15)
    try:
        conn.request("POST", "/mcp", body=json.dumps(message), headers=headers)
        answer = conn.getresponse()
        body = answer.read()
        return answer.status, {k.lower(): v for k, v in answer.getheaders()}, (
            json.loads(body) if body else {}
        )
    finally:
        conn.close()


def hive_call(values: dict[str, str | int | bool], paseka: Path, config: Path) -> str:
    """`initialize` and a `hive_list` call through the unit's server: the fake hive CLI runs
    inside the unit and writes its log in the hive's root; then `paseka status` shows it up with
    the version the installed binary prints."""
    port = int(str(values["hive_mcp.listen"]).rpartition(":")[2])
    deadline = time.monotonic() + START_TIMEOUT
    while True:
        try:
            status, headers, _ = mcp_post(port, {
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": "2025-11-25", "capabilities": {}},
            }, None)
            break
        except OSError:
            if time.monotonic() > deadline:
                raise Failure(f"paseka-hive-mcp did not accept on port {port}") from None
            time.sleep(POLL_SECONDS)
    session = headers.get("mcp-session-id")
    if status != 200 or not session:
        raise Failure(f"initialize answered {status} without a session")
    status, _, answer = mcp_post(port, {
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "hive_list", "arguments": {}},
    }, session)
    result = answer.get("result", {})
    if status != 200 or result.get("isError") is not False:
        raise Failure(f"hive_list answered {status}: {answer}")
    cards = len(result["structuredContent"]["cards"])
    version = subprocess.run(
        [str(paseka.with_name("paseka-hive-mcp")), "--version"],
        capture_output=True, text=True, check=True, timeout=15,
    ).stdout.strip()
    want = f"hive-mcp: up {values['hive_mcp.listen']} ({version})"
    lines = status_up(paseka, config).splitlines()
    if want not in lines:
        raise Failure(f"paseka status has no line {want!r}: {lines}")
    return (f"initialize and hive_list on port {port}: {cards} cards from the fake hive CLI; "
            f"paseka status: {want!r}")


def garden_lexical(values: dict[str, str | int | bool]) -> str:
    """C7 `health` and `search` of `paseka-garden.service` without the embedder: the dense side
    off, so the search is lexical and, the dense side not being down, carries no `lexical_only`."""
    socket_path = str(values["garden.socket"])

    def answered() -> list[dict]:
        try:
            return [call(socket_path, "health", {})[0]]
        except (Failure, OSError):
            return []

    try:
        answer = poll("C7 health on garden.socket", START_TIMEOUT, answered)[0]
    except Failure as e:
        raise Failure(f"{e}; journal: {journal_cause(GARDEN)}") from None
    if answer.get("dense") != "off":
        raise Failure(f"health without the embedder: {answer}")
    found = call(socket_path, "search", {"q": "synthetic garden query", "no_miss": True})[0]
    if "facts" not in found or "lexical_only" in found:
        raise Failure(f"search without the embedder: {found}")
    return (
        f"health: version {answer['version']}, dense off; search answered lexically with "
        f"{len(found['facts'])} facts"
    )


def night_once(values: dict[str, str | int | bool]) -> str:
    """`paseka-night.service` started once by hand on the running garden: the oneshot ends with
    `Result=success` and exit 0, and its run report in the state directory ends with a `total`
    line that stopped `done`; with no seedbed record and no history source it calls no model."""
    done = systemctl("start", NIGHT)
    state = show(NIGHT, "Result", "ExecMainStatus", "ActiveState")
    if done.returncode != 0 or state["Result"] != "success" or state["ExecMainStatus"] != "0":
        raise Failure(
            f"systemctl --user start {NIGHT}: exit {done.returncode} {done.stderr.strip()}; "
            f"{state}; journal: {journal_cause(NIGHT)}"
        )
    runs = sorted(Path(str(values["night.state"]), "runs").glob("*.jsonl"))
    if not runs:
        raise Failure(f"{NIGHT} wrote no run report in {values['night.state']}/runs")
    total = json.loads(runs[-1].read_text(encoding="utf-8").splitlines()[-1])
    if total.get("type") != "total" or total.get("stop") != "done" or total.get("calls") != 0:
        raise Failure(f"{NIGHT} report {runs[-1]} ends with {total}")
    return (
        f"oneshot Result=success, exit 0, {state['ActiveState']} after the run; report "
        f"{runs[-1].name}: stop done, {total['forget_rows']} forget rows, {total['taken']} "
        f"seedbed records, {total['calls']} model calls"
    )


def uncertain_once(api: FakeBotApi) -> str:
    """`paseka-uncertain.service` started once by hand on the running inbox, which holds no
    uncertain event: the oneshot ends with `Result=success` and exit 0 and the fake Bot API gets
    no `sendMessage`."""
    done = systemctl("start", UNCERTAIN)
    state = show(UNCERTAIN, "Result", "ExecMainStatus", "ActiveState")
    if done.returncode != 0 or state["Result"] != "success" or state["ExecMainStatus"] != "0":
        raise Failure(
            f"systemctl --user start {UNCERTAIN}: exit {done.returncode} "
            f"{done.stderr.strip()}; {state}; journal: {journal_cause(UNCERTAIN)}"
        )
    if api.sent:
        raise Failure(f"{UNCERTAIN} called the Bot API: {api.sent}")
    return f"oneshot Result=success, exit 0, {state['ActiveState']} after the run; no notice"


def backup_fails() -> None:
    """Starts `paseka-backup.service`, whose `OnFailure=` must name `ALERT` before the start, and
    which must run anew and end `Result=exit-code`."""
    deps = show(BACKUP, "OnFailure", "LoadState")
    if ALERT not in deps["OnFailure"].split():
        raise Failure(f"{BACKUP} before its start: {deps}, without {ALERT}")
    before = show(BACKUP, "InvocationID")["InvocationID"]
    done = systemctl("start", BACKUP)
    state = show(BACKUP, "Result", "InvocationID")
    if done.returncode == 0 or state["Result"] != "exit-code" or state["InvocationID"] == before:
        raise Failure(
            f"systemctl --user start {BACKUP}: exit {done.returncode} {done.stderr.strip()}; "
            f"{state}, invocation before {before!r}"
        )


def manager_lines(since: int, *units: str) -> list[str]:
    """The journal lines from the Unix time ``since`` of ``units`` and of the manager on them."""
    fields = [f for u in units for f in ("+", f"_SYSTEMD_USER_UNIT={u}", "+", f"USER_UNIT={u}")]
    done = subprocess.run(
        ["sudo", "-n", "journalctl", "--no-pager", "-o", "cat", f"--since=@{since}", *fields[1:]],
        capture_output=True, text=True, check=False, timeout=30,
    )
    # Each `systemctl show` of an unloaded unit parses its file again and logs these.
    noise = ("System call riscv_hwprobe", "Collecting.")
    return [line for line in done.stdout.splitlines() if not line.endswith(noise[1])
            and noise[0] not in line]


def alert_ended(
    unit: str, alert: str, ok: bool, api: FakeBotApi, cursor: str, timeout: float,
) -> None:
    """Waits within ``timeout`` seconds for the manager's line on the end of the run of ``alert``,
    the failure alert of ``unit``, after the journal ``cursor``: a success when ``ok``, else an
    exit code; else a failure naming its state, the pending jobs, the messages the fake Bot API
    got and the journal of the unit and the alert after ``cursor``."""
    want = f"{alert}: Deactivated successfully" if ok else f"{alert}: Failed with result 'exit-code'"
    try:
        poll(f"{want!r} in the journal", timeout,
             lambda: [x for x in unit_lines_after(cursor, alert) if want in x])
    except Failure as e:
        state = show(
            alert, "LoadState", "ActiveState", "SubState", "Result", "ExecMainStatus",
            "InvocationID",
        )
        jobs = systemctl("list-jobs", "--no-legend").stdout.strip()
        raise Failure(
            f"{e}: {state}; jobs: {jobs!r}; Bot API sent {api.sent}; journal: "
            f"{unit_lines_after(cursor, unit)[-10:]} {unit_lines_after(cursor, alert)[-10:]}"
        ) from None


def unit_events(values: dict[str, str | int | bool], unit: str) -> list[tuple[str, dict, str]]:
    """The `unit_failed` events of ``unit`` in the owner inbox's store: id, payload and status."""
    db = Path(str(values["inbox.root"])) / "events.sqlite3"
    with closing(sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=30)) as conn:
        rows = conn.execute("SELECT id, packet, status FROM events ORDER BY created").fetchall()
    found = []
    for eid, packet, status in rows:
        packet = json.loads(packet)
        if packet["kind"] != "unit_failed":
            continue
        payload = json.loads(packet["payload"])
        if payload["unit"] == unit:
            found.append((eid, payload, status))
    return found


def stored_event(values: dict[str, str | int | bool], unit: str, result: str) -> tuple[str, str]:
    """The id and the status of the one `unit_failed` event of ``unit`` in the owner inbox; a
    failure unless there is exactly one and it names ``result``, this host and a journal."""
    events = unit_events(values, unit)
    if len(events) != 1:
        raise Failure(f"{len(events)} unit_failed events of {unit}: {events}")
    eid, payload, status = events[0]
    want = {"unit": unit, "host": os.uname().nodename, "result": result}
    if {k: payload[k] for k in want} != want or not payload["journal"]:
        raise Failure(f"unit_failed event {eid} {status}: {payload}, want {want} and a journal")
    return eid, status


def backup_alert(api: FakeBotApi, values: dict[str, str | int | bool]) -> str:
    """`paseka-backup.service` started twice while a `backup.env` refuses every command, with no
    `reset-failed` between, fails twice; the alert its `OnFailure=` starts ends with success after
    each run, and the owner inbox holds one `unit_failed` event of the unit with `Result`
    `exit-code`, the host and its journal, the same after both runs; nothing goes to the owner.
    The owner session has no journaled turn here, so the inbox keeps the event for the agent."""
    before = len(api.sent)
    found = []
    for _ in (1, 2):
        cursor = journal_cursor()
        backup_fails()
        alert_ended(BACKUP, ALERT, True, api, cursor, ALERT_TIMEOUT)
        found.append(stored_event(values, BACKUP, "exit-code"))
    if found[0][0] != found[1][0] or api.sent[before:]:
        raise Failure(f"{ALERT} published {found}; the Bot API got {api.sent[before:]}")
    return (f"{BACKUP} failed twice in a row; {ALERT} succeeded each time; one event "
            f"{found[1][0]}, {found[1][1]}; nothing sent")


def backup_alert_unsent(api: FakeBotApi) -> str:
    """With `paseka-inbox.service` stopped and the fake Bot API refusing `sendMessage`, a failed
    backup makes the alert end `failed` with `Result=exit-code` and `paseka-tg notify`'s exit 1
    for a failed send, with the refused request recorded, none accepted, and no second run."""
    systemctl("reset-failed", BACKUP, ALERT)
    api.refuse.set()
    try:
        before = len(api.sent)
        cursor = journal_cursor()
        backup_fails()
        alert_ended(BACKUP, ALERT, False, api, cursor, ALERT_TIMEOUT)
        names = ("ActiveState", "Result", "ExecMainStatus", "InvocationID")
        state = show(ALERT, *names)
        time.sleep(ALERT_HOLD_SECONDS)
        again = show(ALERT, *names)
        if (state["Result"], state["ExecMainStatus"]) != ("exit-code", "1") or again != state:
            raise Failure(f"{ALERT} refused by the Bot API ended {state}, then {again}")
        if len(api.sent) != before or not api.refused:
            raise Failure(f"{ALERT} refused: sent {api.sent[before:]}, refused {api.refused}")
        return f"{ALERT} {state}, {len(api.refused)} refused sends, none accepted, one run"
    finally:
        api.refuse.clear()


def backup_alert_fallback(api: FakeBotApi, values: dict[str, str | int | bool]) -> str:
    """With the inbox still stopped, the next failed backup's alert cannot publish its event and
    sends the owner one notice naming the unit, its `Result`, the inbox that did not take the
    event and its journal command, and ends with success; the failed run after it, the same unit,
    `Result` and UTC day, makes the alert end with success and send nothing."""
    systemctl("reset-failed", BACKUP, ALERT)
    want = (f"paseka: {BACKUP} failed on ", "Result exit-code", INBOX_DOWN_LINE,
            f"journalctl --user -u {BACKUP}")
    owner = values["telegram.owner_ids"]
    before = len(api.sent)
    for _ in (1, 2):
        cursor = journal_cursor()
        backup_fails()
        alert_ended(BACKUP, ALERT, True, api, cursor, ALERT_TIMEOUT)
    sent = api.sent[before:]
    if len(sent) != 1 or sent[0]["chat_id"] != owner or not all(w in sent[0]["text"] for w in want):
        raise Failure(f"{ALERT} with the inbox stopped sent {sent} for two failed runs, want one "
                      f"to {owner} with {want}")
    return f"{INBOX} stopped, two failed runs: {ALERT} sent one notice {sent[0]['text']!r}"


class Replication:
    """A synthetic WAL database outside the replicate unit's writable paths, replicated by the real
    Litestream into a file replica directory beside it: ``backup.toml`` without the core's
    manifest, a manifest of one ``replicate = true`` state, the age key of ``init``, the drop-in of
    the lines ``plan`` names for the unit, and Litestream in the bin directory."""

    def __init__(self, dirs: dict[str, Path], work: Path) -> None:
        self.dirs = dirs
        self.work = work / "replication"
        self.db = self.work / "data" / "synthetic.sqlite3"
        self.replica = self.work / "replica"
        self.backup_toml = dirs["config"] / "backup.toml"
        self.manifests = dirs["config"] / "backup.d"
        self.dropin = dirs["config"].parent / "systemd/user" / f"{REPLICATE}.d" / "20-paths.conf"
        self.litestream = dirs["bin"] / "litestream"
        self.binary = dirs["bin"] / "paseka-backup"
        # The age key, the default repository of init and the cache with litestream.yml.
        self.made = [d for d in (dirs["home"] / ".local/share/paseka-backup",
                                 dirs["home"] / ".cache/paseka-backup") if not d.exists()]

    def run(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run([str(self.binary), *args], capture_output=True, text=True,
                              check=False, timeout=120)

    def setup(self) -> str:
        for path in (self.backup_toml, self.manifests, self.dropin, self.litestream):
            if path.exists():
                raise Failure(f"{path} exists; the replication check needs an account without it")
        self.db.parent.mkdir(parents=True)
        self.replica.mkdir()
        conn = sqlite3.connect(self.db, isolation_level=None)
        conn.execute("PRAGMA journal_mode = WAL")
        conn.execute("CREATE TABLE rows (id INTEGER PRIMARY KEY, body TEXT NOT NULL)")
        conn.close()
        self.backup_toml.write_text(
            "# Synthetic config of the replicate unit's check.\n[backup]\ncore = false\n\n"
            f'[replication]\nenabled = true\nsync_interval = "{REPLICA_SYNC_S}s"\n'
            f'dir = "{self.replica}"\n', encoding="utf-8")
        self.manifests.mkdir(mode=0o700)
        (self.manifests / "replicated.toml").write_text(
            "# Synthetic module manifest of the replicate unit's check.\n"
            f'[[state]]\nmodule = "synthetic"\npath = "{self.db}"\nkind = "sqlite"\n'
            "replicate = true\n", encoding="utf-8")
        litestream_unpack(self.work, self.dirs["bin"])
        init = self.run("init")
        if init.returncode != 0:
            raise Failure(f"paseka-backup init: exit {init.returncode}: {init.stderr.strip()}")
        plan = self.run("plan")
        prefix = f"{REPLICATE}.d/20-paths.conf "
        lines = [x.removeprefix(prefix) for x in plan.stdout.splitlines() if x.startswith(prefix)]
        want = sorted(f"ReadWritePaths=-{d}" for d in (self.db.parent, self.replica))
        keyed = [x for x in plan.stdout.splitlines() if x.startswith("age key ")]
        if sorted(lines) != want or len(keyed) != 1 or ":" in keyed[0]:
            raise Failure(f"paseka-backup plan exit {plan.returncode} printed {lines} and {keyed}, "
                          f"not {want} and the age key: {plan.stderr.strip()}")
        self.dropin.parent.mkdir(parents=True)
        self.dropin.write_text("[Service]\n" + "".join(f"{x}\n" for x in lines), encoding="utf-8")
        reload = systemctl("daemon-reload")
        if reload.returncode != 0:
            raise Failure(f"systemctl --user daemon-reload: {reload.stderr.strip()}")
        return f"plan named {lines} for {self.dropin.name}, the age key present"

    def cleanup(self) -> None:
        systemctl("stop", REPLICATE, *REPLICA_ALERTS)
        systemctl("reset-failed", REPLICATE, REPLICATE_ALERT, *REPLICA_ALERTS,
                  *REPLICA_ALERTS.values())
        for path in (self.backup_toml, self.dropin, self.litestream):
            path.unlink(missing_ok=True)
        for path in (self.manifests, self.dropin.parent, *self.made):
            if path.exists():
                shutil.rmtree(path)
        systemctl("daemon-reload")


def replica_holds(replication: Replication, row: int) -> str:
    """The replica restored by ``replica-restore`` holds ``row`` within ``REPLICA_TIMEOUT``."""
    deadline = time.monotonic() + REPLICA_TIMEOUT
    tries = 0
    while True:
        tries += 1
        out = replication.work / f"restored-{tries}.sqlite3"
        done = replication.run("replica-restore", str(replication.db), str(out))
        if done.returncode == 0:
            conn = sqlite3.connect(f"file:{out}?mode=ro", uri=True)
            try:
                ids = [r[0] for r in conn.execute("SELECT id FROM rows")]
            finally:
                conn.close()
            if row in ids:
                return done.stdout.strip().splitlines()[-1]
        if time.monotonic() > deadline:
            raise Failure(f"no replica holding row {row} within {REPLICA_TIMEOUT} s, {tries} "
                          f"restores; the last: exit {done.returncode} {done.stderr.strip()}")
        time.sleep(REPLICA_SYNC_S)


def replicate_runs(replication: Replication) -> str:
    """`paseka-backup-replicate.service` with the values of ADR-0118 section 16 starts, stays
    active without a restart, and a committed row reaches its replica."""
    got = show(REPLICATE, *REPLICATE_PROPERTIES)
    wrong = {k: got.get(k) for k, values in REPLICATE_PROPERTIES.items() if got.get(k) not in values}
    if wrong:
        raise Failure(f"{REPLICATE} has {wrong}, not {REPLICATE_PROPERTIES}")
    done = systemctl("start", REPLICATE)
    if done.returncode != 0:
        raise Failure(f"systemctl --user start {REPLICATE}: {done.stderr.strip()}; journal: "
                      f"{journal_cause(REPLICATE)}")
    pid = running(REPLICATE, START_TIMEOUT)
    time.sleep(REPLICA_HOLD_SECONDS)
    state = show(REPLICATE, "ActiveState", "MainPID", "NRestarts")
    if state != {"ActiveState": "active", "MainPID": pid, "NRestarts": "0"}:
        raise Failure(f"{REPLICATE} after {REPLICA_HOLD_SECONDS} s: {state}, not active as pid "
                      f"{pid}; journal: {journal_cause(REPLICATE)}")
    conn = sqlite3.connect(replication.db, isolation_level=None)
    conn.execute("INSERT INTO rows (id, body) VALUES (1, 'synthetic row')")
    conn.close()
    restored = replica_holds(replication, 1)
    return (f"active as pid {pid} for {REPLICA_HOLD_SECONDS} s, no restart; a committed row in "
            f"the replica: {restored!r}")


def journal_cursor() -> str:
    """The cursor of the journal's last entry, after which a new run's lines follow."""
    done = subprocess.run(
        ["sudo", "-n", "journalctl", "--no-pager", "-o", "cat", "-n", "1", "--show-cursor"],
        capture_output=True, text=True, check=False, timeout=30,
    )
    cursors = [x.removeprefix("-- cursor: ") for x in done.stdout.splitlines()
               if x.startswith("-- cursor: ")]
    if not cursors:
        raise Failure(f"journalctl --show-cursor exit {done.returncode}: {done.stderr.strip()}")
    return cursors[-1]


def unit_lines_after(cursor: str, unit: str) -> list[str]:
    """The journal lines of ``unit`` and of the manager on it after ``cursor``."""
    done = subprocess.run(
        ["sudo", "-n", "journalctl", "--no-pager", "-o", "cat", f"--after-cursor={cursor}",
         f"_SYSTEMD_USER_UNIT={unit}", "+", f"USER_UNIT={unit}"],
        capture_output=True, text=True, check=False, timeout=30,
    )
    return done.stdout.splitlines()


def printed(cursor: str, needle: str) -> list[str]:
    """The lines `paseka-backup` wrote to the journal after ``cursor`` that hold ``needle``. They
    are matched by the identifier of the stream the manager opens for a unit's output, which a
    short oneshot's lines carry even when journald cannot tie them to the unit's cgroup."""
    done = subprocess.run(
        ["sudo", "-n", "journalctl", "--no-pager", "-o", "cat", f"--after-cursor={cursor}",
         "SYSLOG_IDENTIFIER=paseka-backup"],
        capture_output=True, text=True, check=False, timeout=30,
    )
    return [x for x in done.stdout.splitlines() if needle in x]


def printed_line(cursor: str, needle: str, unit: str) -> list[str]:
    """The lines of [`printed`] within ``ALERT_TIMEOUT``; a Failure quoting the journal after
    ``cursor`` without them."""
    try:
        return poll(f"a line of {unit} holding {needle!r}", ALERT_TIMEOUT,
                    lambda: printed(cursor, needle))
    except Failure as e:
        done = subprocess.run(
            ["sudo", "-n", "journalctl", "--no-pager", "-o", "verbose",
             f"--after-cursor={cursor}", "SYSLOG_IDENTIFIER=paseka-backup"],
            capture_output=True, text=True, check=False, timeout=30,
        )
        raise Failure(f"{e}; paseka-backup's entries after the start: "
                      f"{done.stdout.splitlines()[-40:]}; the unit's: "
                      f"{unit_lines_after(cursor, unit)[-10:]}") from None


def oneshot(unit: str, ok: bool) -> str:
    """Starts the oneshot ``unit`` and waits for it; a Failure unless this run ended successfully
    when ``ok``, else with an exit code. Returns the journal cursor taken before the start. The
    manager drops a finished oneshot that nothing references, so its properties read as never
    run; the manager's journal line on this run is the proof."""
    cursor = journal_cursor()
    done = systemctl("start", unit)
    want = f"{unit}: Deactivated successfully" if ok else f"{unit}: Failed with result 'exit-code'"
    try:
        ended = poll(f"{want!r} in the journal", ALERT_TIMEOUT,
                     lambda: [x for x in unit_lines_after(cursor, unit) if want in x])
    except Failure as e:
        raise Failure(f"systemctl --user start {unit}: exit {done.returncode} "
                      f"{done.stderr.strip()}; {e}; journal: "
                      f"{unit_lines_after(cursor, unit)[-10:]}") from None
    if (done.returncode == 0) != ok:
        raise Failure(f"systemctl --user start {unit}: exit {done.returncode} after {ended}")
    return cursor


def replica_units() -> str:
    """Each replica unit's `OnFailure=` names its own alert."""
    for unit, alert in REPLICA_ALERTS.items():
        deps = show(unit, "OnFailure")["OnFailure"]
        if deps != alert:
            raise Failure(f"{unit} has OnFailure={deps}, not {alert}")
    return ", ".join(f"{u} OnFailure={a}" for u, a in REPLICA_ALERTS.items())


def watch_in_sync(api: FakeBotApi) -> str:
    """With the replicate unit active and its replica in sync, the watch ends with success and
    nothing is sent."""
    before = len(api.sent)
    cursor = oneshot(REPLICA_WATCH, ok=True)
    line = printed_line(cursor, "databases within lag_alert", REPLICA_WATCH)[-1]
    time.sleep(ALERT_HOLD_SECONDS)
    if api.sent[before:]:
        raise Failure(f"{REPLICA_WATCH} in sync, yet the Bot API got {api.sent[before:]}")
    return f"{REPLICA_WATCH} success, nothing sent: {line!r}"


def watch_episode(api: FakeBotApi, values: dict[str, str | int | bool]) -> str:
    """With the replicate unit stopped, the first watch succeeds, the second exits 1, its journal
    naming the stopped replicate unit as the cause, and its alert puts one `unit_failed` event of
    the watch into the owner inbox; a third run adds none and nothing goes to the owner."""
    alert = REPLICA_ALERTS[REPLICA_WATCH]
    systemctl("stop", REPLICATE)
    before = len(api.sent)
    oneshot(REPLICA_WATCH, ok=True)
    cursor = oneshot(REPLICA_WATCH, ok=False)
    alert_ended(REPLICA_WATCH, alert, True, api, cursor, ALERT_TIMEOUT)
    eid, _ = stored_event(values, REPLICA_WATCH, "exit-code")
    cause = f"paseka-backup: replica-watch: {REPLICATE} is inactive, not active"
    caused = printed_line(cursor, cause, REPLICA_WATCH)
    oneshot(REPLICA_WATCH, ok=True)
    time.sleep(ALERT_HOLD_SECONDS)
    events = unit_events(values, REPLICA_WATCH)
    if len(events) != 1 or api.sent[before:]:
        raise Failure(f"three bad watches left events {events}; the Bot API got {api.sent[before:]}")
    return (f"{REPLICATE} stopped: three watches, one event {eid}, nothing sent; the journal: "
            f"{caused[-1]!r}")


def watch_ended(api: FakeBotApi) -> str:
    """After the replicate unit starts again, a good watch prints the episode-ended line and
    sends nothing."""
    done = systemctl("start", REPLICATE)
    if done.returncode != 0:
        raise Failure(f"systemctl --user start {REPLICATE}: {done.stderr.strip()}")
    running(REPLICATE, START_TIMEOUT)
    before = len(api.sent)
    cursor = oneshot(REPLICA_WATCH, ok=True)
    line = printed_line(cursor, "replica-watch: the episode ended", REPLICA_WATCH)[-1]
    time.sleep(ALERT_HOLD_SECONDS)
    if api.sent[before:]:
        raise Failure(f"the episode's end sent {api.sent[before:]}")
    return f"{REPLICATE} active again: {line!r}"


def replica_check(replication: Replication) -> str:
    """With the replicate unit active, the check restores and checks the one replicated database
    with one line, removes the copy and ends with success."""
    cursor = oneshot(REPLICA_CHECK, ok=True)
    want = f" {replication.db}: the latest position restored, integrity check ok"
    lines = printed_line(cursor, "replica-check: ", REPLICA_CHECK)
    if len(lines) != 1 or not lines[0].startswith("replica-check: synthetic/") \
            or not lines[0].endswith(want):
        raise Failure(f"{REPLICA_CHECK} printed {lines}, not one line ending {want!r}")
    copies = replication.dirs["home"] / ".cache/paseka-backup/replica-check"
    if copies.exists():
        raise Failure(f"{REPLICA_CHECK} left {copies}: {sorted(copies.iterdir())}")
    return f"{REPLICA_CHECK} success: {lines[0]!r}, {copies} removed"


def replica_restore_after_end(replication: Replication) -> str:
    """The real Litestream answers a time after the replica's last segment with no match;
    `replica-restore` then restores the latest position, read from its `generations` table."""
    at = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + 3600))
    out = replication.work / "restored-after-end.sqlite3"
    done = replication.run("replica-restore", str(replication.db), str(out), at)
    want = [f"replica-restore: {replication.db}: the replica ends before {at}; restoring its "
            "latest position",
            f"replica-restore: {replication.db} -> {out} (latest): integrity_check ok"]
    if done.returncode != 0 or done.stdout.splitlines() != want:
        raise Failure(f"replica-restore at {at}: exit {done.returncode}, stdout "
                      f"{done.stdout.splitlines()}, not {want}; stderr {done.stderr.strip()}")
    return f"{want[0]!r}, then {want[1]!r}"


def replicate_alert(replication: Replication, api: FakeBotApi,
                    values: dict[str, str | int | bool]) -> str:
    """With the database out of WAL mode `paseka-backup replicate` refuses it; the unit's restarts
    end failed at its start limit and `REPLICATE_ALERT`, which its `OnFailure=` names, puts one
    `unit_failed` event of the unit with `Result` `exit-code`, its last run's, into the owner
    inbox; nothing goes to the owner."""
    deps = show(REPLICATE, "OnFailure")["OnFailure"]
    if deps != REPLICATE_ALERT:
        raise Failure(f"{REPLICATE} has OnFailure={deps}, not {REPLICATE_ALERT}")
    systemctl("stop", REPLICATE)
    conn = sqlite3.connect(replication.db, isolation_level=None)
    conn.execute("PRAGMA journal_mode = DELETE")
    conn.close()
    before = len(api.sent)
    since = int(time.time())
    cursor = journal_cursor()
    systemctl("start", REPLICATE)
    alert_ended(REPLICATE, REPLICATE_ALERT, True, api, cursor, REPLICA_FAIL_TIMEOUT + ALERT_TIMEOUT)
    state = show(REPLICATE, "ActiveState", "Result", "NRestarts")
    eid, _ = stored_event(values, REPLICATE, "exit-code")
    time.sleep(ALERT_HOLD_SECONDS)
    if state["ActiveState"] != "failed" or len(unit_events(values, REPLICATE)) != 1:
        raise Failure(f"{REPLICATE} ended {state}; events {unit_events(values, REPLICATE)}")
    if api.sent[before:]:
        raise Failure(f"{REPLICATE_ALERT} made the Bot API get {api.sent[before:]}")
    refused = [x for x in manager_lines(since, REPLICATE) if "is not in WAL mode" in x]
    if not refused:
        raise Failure(f"no refusal of the non-WAL database in the journal of {REPLICATE}")
    return (f"{REPLICATE} ended {state} after {refused[-1]!r}; {REPLICATE_ALERT} published one "
            f"event {eid}; nothing sent")


def watchdog_hive(dirs: dict[str, Path]) -> Path:
    """A synthetic hive in the watchdog unit's default root, `%S/paseka/hive`: the example config with
    its paths moved there, the hive tests' inbox library, a `paseka-tg` that records any call and
    fails, and no outside source; the unit's env-file names this repository's `hive.py`. Returns
    the hive's root."""
    hive = ROOT / "hive-py"
    root = dirs["state"] / "hive" / "watchdog"
    (root / "data").mkdir(parents=True)
    (root / "bin").mkdir()
    shutil.copytree(hive / "texts", root / "texts")
    tg = root / "bin" / "paseka-tg"
    tg.write_text(f'#!/bin/sh\necho "$*" >> "{root}/tg-calls"\nexit 1\n', encoding="utf-8")
    tg.chmod(0o755)
    lines = (hive / "config.example.toml").read_text(encoding="utf-8").replace("/srv/hive", str(root))
    kept = [
        f'inbox_library = "{hive / "tests/hive/fake_inbox_library"}"' if line.startswith("inbox_library =")
        else line
        for line in lines.splitlines()
        if not line.startswith(("escalations_command", "bridge_unit"))
    ]
    (root / "config.toml").write_text("\n".join(kept) + "\n", encoding="utf-8")
    (dirs["config"] / "hive-watchdog.env").write_text(
        f"HIVE_CLI={sys.executable} {hive / 'scripts/hive.py'}\nHIVE_CONFIG={root / 'config.toml'}\n",
        encoding="utf-8",
    )
    return root


def watchdog_start(root: Path) -> list[tuple[str, str, str]]:
    """One start of `paseka-hive-watchdog.service`, which must end `Result=success` and exit 0;
    the watchdog's cards in the store as (id, state, wait_reason)."""
    done = systemctl("start", WATCHDOG)
    state = show(WATCHDOG, "Result", "ExecMainStatus")
    if done.returncode != 0 or state["Result"] != "success" or state["ExecMainStatus"] != "0":
        raise Failure(
            f"systemctl --user start {WATCHDOG}: exit {done.returncode} {done.stderr.strip()}; "
            f"{state}; journal: {journal_cause(WATCHDOG)}"
        )
    with sqlite3.connect(root / "data" / "hive.db") as db:
        return db.execute(
            "SELECT id, state, wait_reason FROM cards WHERE created_by='watchdog'"
        ).fetchall()


def watchdog_twice(dirs: dict[str, Path]) -> str:
    """`paseka-hive-watchdog.service` started on the healthy synthetic hive makes no alert; after a
    vendor cooldown is put into its store, the next start makes one, due as a reminder; neither
    calls `paseka-tg`."""
    root = watchdog_hive(dirs)
    healthy = watchdog_start(root)
    if healthy:
        raise Failure(f"{WATCHDOG} on a healthy hive made {healthy}")
    with sqlite3.connect(root / "data" / "hive.db") as db:
        db.execute(
            "INSERT INTO meta(key, value, at) VALUES('provider_cooldown:claude', ?, ?)",
            (json.dumps({"failures": 3, "until": time.time() + 3600}), time.time()),
        )
    alerts = watchdog_start(root)
    if len(alerts) != 1 or alerts[0][1:] != ("blocked", "reminder"):
        raise Failure(f"{WATCHDOG} after a vendor cooldown made {alerts}, not one due alert")
    if (root / "tg-calls").exists():
        raise Failure(f"{WATCHDOG} called paseka-tg: {(root / 'tg-calls').read_text().strip()}")
    return f"oneshot Result=success twice: no alert on the healthy hive, then alert {alerts[0][0]} due"


def restart(api: FakeBotApi, paseka: Path, config: Path) -> str:
    restarted = fatal_restart(api)
    status_up(paseka, config)
    return f"{restarted}; paseka status exit 0 again"


class Timed(Notices):
    """Notices that also print each check's seconds to the log as it ends."""

    def check(self, fold: str, title: str, probe: Callable[[], str]) -> bool:
        began = time.monotonic()
        try:
            return super().check(fold, title, probe)
        finally:
            print(f"{title}: {time.monotonic() - began:.1f} s", flush=True)


def run(mode: str, work: Path, bindir: Path) -> bool:
    """Runs every check of ``mode`` whose units started; whether all passed."""
    notices = Timed()
    try:
        if mode == "system":
            return system_checks(notices, work, bindir)
        return run_checks(notices, mode, work, bindir)
    finally:
        notices.write()


def system_checks(notices: Notices, work: Path, bindir: Path) -> bool:
    """The base revision's and this checkout's system units, installed for the runner's account,
    with the fake qb at the gateway's path: turns across a re-created gateway directory."""
    dirs = layout()
    if dirs["state"].exists():
        shutil.rmtree(dirs["state"])
    # The unit's namespace needs its ReadWritePaths and BindPaths to exist before its
    # ExecStartPre runs; on the host the user units' StateDirectory and RuntimeDirectory made them
    # (the cutover runbook runs the units in 6.1, before 6.3 installs this one).
    for made in (dirs["state"] / "engine", dirs["runtime"]):
        made.mkdir(mode=0o700, parents=True, exist_ok=True)
    fake_qb = FakeQb(dirs["qb"])
    fake_qb.start()
    title = "system paseka-engine.service: qb gateway re-created"
    loaded = "system paseka-engine.service: drop-ins"
    alerted = "system units: failure alert"
    try:
        values = settings(dirs, free_port(), dirs["qb"], Bed(bindir, work), bindir)
        write_config(dirs, values)
        passed = notices.check(loaded, loaded, lambda: dropins_loaded(dirs["home"], work))
        remove_system()
        passed &= notices.check(
            title, title, lambda: base_and_candidate(fake_qb, values, dirs["home"]),
        )
        remove_system()
        return passed & notices.check(alerted, alerted, lambda: system_alert(values))
    finally:
        remove_system()
        fake_qb.close()


def run_checks(notices: Notices, mode: str, work: Path, bindir: Path) -> bool:
    dirs = layout()
    if mode == "sandbox" and USERNS_SYSCTL.read_text().strip() != "0":
        raise Failure(f"{USERNS_SYSCTL} is {USERNS_SYSCTL.read_text().strip()}, expected 0")
    hidden = [d for d in PRIVATE_TMP if work.resolve().is_relative_to(d)]
    if hidden:
        raise Failure(f"WORKDIR {work} is under {hidden[0]}, which PrivateTmp hides from the units")
    if dirs["state"].exists():
        shutil.rmtree(dirs["state"])
    bed = Bed(bindir, work)
    test = bed.connector("test", ["bin/paseka-connector-test"], every=EVERY)
    shutil.copy2(bed.test, test / "bin" / "paseka-connector-test")
    script(bed, "slow", "exec sleep 3600", timeout=3600, every=EVERY)
    fake_qb = FakeQb(dirs["qb"])
    fake_qb.start()
    api = FakeBotApi(POLL_HOLD_SECONDS)
    threading.Thread(target=api.serve_forever, daemon=True).start()
    starts, sandboxes, ends = (
        f"{mode} units: start and paseka status", f"{mode} units: sandbox",
        f"{mode} units: restarts and stop",
    )
    runs = f"{mode} {CONNECTORS}: a run and a stop during a run"
    try:
        values = settings(dirs, api.server_port, dirs["qb"], bed, bindir)
        config = write_config(dirs, values)
        paseka = dirs["bin"] / "paseka"
        settings_line = host()
        done = systemctl("start", MEMORY)
        print(f"systemctl --user start {MEMORY}: exit {done.returncode} {done.stderr.strip()}")
        alone = notices.check(
            starts, f"{mode} start {MEMORY} without the engine",
            lambda: memory_alone(values, settings_line),
        )
        if alone:
            alone = notices.check(
                starts, f"{mode} {MEMORY} takes a 40 MiB item in parts",
                lambda: memory_big(values, dirs["bin"] / "paseka-memory", config, work),
            )
        done = systemctl("start", *UNITS)
        print(f"systemctl --user start: exit {done.returncode} {done.stderr.strip()}", flush=True)
        started = [u for u in UNITS if notices.check(
            starts, f"{mode} start {u}", lambda u=u: start(u, settings_line)
        )]
        passed = alone and len(started) == len(UNITS)
        passed &= notices.check(starts, f"{mode} paseka status", lambda: status(paseka, config))
        if HIVE_MCP in started:
            passed &= notices.check(
                starts, f"{mode} {HIVE_MCP} call", lambda: hive_call(values, paseka, config),
            )
        if GARDEN in started:
            passed &= notices.check(
                starts, f"{mode} {GARDEN} without the model", lambda: garden_lexical(values),
            )
            passed &= notices.check(
                starts, f"{mode} {NIGHT} once", lambda: night_once(values),
            )
        if "paseka-inbox.service" in started:
            passed &= notices.check(
                starts, f"{mode} {UNCERTAIN} once", lambda: uncertain_once(api),
            )
        passed &= notices.check(starts, f"{mode} {WATCHDOG} twice", lambda: watchdog_twice(dirs))
        # The alerts' events must stay pending: once a turn of the owner session is journaled the
        # inbox would deliver them, and the fake qb holds each turn into the engine's stop.
        (Path(str(values["inbox.root"])) / "ENABLED").unlink()
        backup_env = dirs["config"] / "backup.env"
        backup_env.write_text("SYNTHETIC_REFUSED=1\n", encoding="utf-8")
        # The empty repository and cache directories the unit makes before its refused command;
        # the backup's own start test needs an account without them.
        made = [d for d in (dirs["home"] / ".local/share/paseka-backup",
                            dirs["home"] / ".cache/paseka-backup") if not d.exists()]
        try:
            alerted = notices.check(
                starts, f"{mode} {BACKUP} failed twice: one inbox event",
                lambda: backup_alert(api, values),
            )
            passed &= alerted
            if alerted:
                systemctl("stop", INBOX)
                try:
                    unsent = notices.check(
                        starts, f"{mode} {ALERT} without the inbox and telegram",
                        lambda: backup_alert_unsent(api),
                    )
                    passed &= unsent
                    if unsent:
                        passed &= notices.check(
                            starts, f"{mode} {ALERT} with the inbox stopped: one notice a day",
                            lambda: backup_alert_fallback(api, values),
                        )
                finally:
                    systemctl("start", INBOX)
                    passed &= notices.check(
                        starts, f"{mode} {INBOX} started again",
                        lambda: start(INBOX, settings_line),
                    )
        finally:
            backup_env.unlink()
            systemctl("reset-failed", BACKUP, ALERT)
            for d in made:
                if d.exists():
                    d.rmdir()
        replication = Replication(dirs, work)
        try:
            if notices.check(starts, f"{mode} {REPLICATE} config", replication.setup):
                passed &= notices.check(
                    starts, f"{mode} replica units' alerts", replica_units,
                )
                replicates = notices.check(
                    starts, f"{mode} {REPLICATE} replicates",
                    lambda: replicate_runs(replication),
                )
                passed &= replicates
                if replicates:
                    passed &= notices.check(
                        starts, f"{mode} {REPLICA_WATCH} in sync", lambda: watch_in_sync(api),
                    )
                    passed &= notices.check(
                        starts, f"{mode} {REPLICA_WATCH} episode: one inbox event",
                        lambda: watch_episode(api, values),
                    )
                    passed &= notices.check(
                        starts, f"{mode} {REPLICA_WATCH} episode ended",
                        lambda: watch_ended(api),
                    )
                    passed &= notices.check(
                        starts, f"{mode} {REPLICA_CHECK} restores",
                        lambda: replica_check(replication),
                    )
                    passed &= notices.check(
                        starts, f"{mode} replica-restore after the replica's end",
                        lambda: replica_restore_after_end(replication),
                    )
                passed &= notices.check(
                    starts, f"{mode} {REPLICATE} failed: one inbox event",
                    lambda: replicate_alert(replication, api, values),
                )
            else:
                passed = False
        finally:
            replication.cleanup()
        if CONNECTORS in started:
            passed &= notices.check(
                runs, f"{mode} {CONNECTORS} runs test", lambda: connector_ok(values),
            )
        for unit in started:
            passed &= notices.check(
                sandboxes, f"{mode} sandbox {unit}",
                lambda u=unit: sandbox(u, values, dirs["home"], mode),
            )
        if mode == "default" and "paseka-tg.service" in started:
            passed &= notices.check(
                ends, "fatal exit of paseka-tg.service", lambda: restart(api, paseka, config),
            )
        if mode == "default" and len(started) == len(UNITS):
            passed &= notices.check(
                ends, "stop of paseka-engine.service during a turn: drained",
                lambda: engine_drain(fake_qb, values, dirs, paseka, config),
            )
        if mode == "sandbox" and len(started) == len(UNITS):
            passed &= notices.check(
                ends, "sandbox paseka-engine.service: qb gateway re-created",
                lambda: gateway_recreated(fake_qb, values, "paseka-engine.service"),
            )
            passed &= notices.check(
                ends, "SIGABRT of paseka-engine.service",
                lambda: engine_abort(fake_qb, api, values, paseka, config),
            )
            passed &= notices.check(
                ends, "SIGABRT of paseka-tg.service", lambda: tg_abort(paseka, config),
            )
        if CONNECTORS in started:
            passed &= notices.check(
                runs, f"{mode} stop of {CONNECTORS} during a run", lambda: connector_stop(values),
            )
        passed &= notices.check(ends, f"{mode} stop", lambda: stop_clean(api))
        return passed
    finally:
        systemctl("stop", *UNITS, NIGHT, UNCERTAIN, WATCHDOG, BACKUP, ALERT, REPLICATE,
                  REPLICATE_ALERT, *REPLICA_ALERTS, *REPLICA_ALERTS.values(),
                  *(f"paseka-alert@{unit}" for unit in UNITS))
        systemctl("stop", "paseka-connector-*.service")
        api.release.set()
        api.shutdown()
        api.server_close()
        fake_qb.close()


def main(argv: list[str]) -> int:
    if len(argv) != 3 or argv[0] not in MODES:
        print("usage: units_run.py default|sandbox|system WORKDIR BINDIR", file=sys.stderr)
        return 2
    try:
        passed = run(argv[0], Path(argv[1]), Path(argv[2]).resolve())
    except (Failure, OSError, subprocess.SubprocessError) as e:
        annotate("error", f"{argv[0]} start test", f"setup failed: {e}")
        return 1
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
