"""The backup ``paseka-backup`` (ADR-0118) under the runner's user manager, in two modes.

``python3 ci/backup_run.py round-trip WORKDIR`` needs a user manager with
``paseka-backup.service`` and the binary ``~/.local/bin/paseka-backup`` that ``deploy/install.sh``
installs, restic on PATH, and no default repository directory, spool, ``backup.toml``,
``backup.d``, ``backup.env`` or drop-in of the unit yet. Under WORKDIR it fills a synthetic paseka state, config and model directory and a qb
config and data directory, names them as ``dir`` states with ``scan_sqlite`` and one optional
``sqlite`` state in a module manifest under ``backup.d``, beside a ``backup.toml`` that leaves the
core's manifest out and names a local repository and a second one by ``copy_from`` with the keep
tag ``final-2026``. The ``ReadWritePaths=`` lines ``paseka-backup plan`` prints become the drop-in
``20-paths.conf``, and the unit's properties must be those of ADR-0118 section 12.

The first start copies a 64 MiB WAL database while a thread commits rows to another WAL database;
it must end ``Result=success`` with a ``backup`` snapshot of exactly the directories, the spool
copies and ``manifest.json`` in the first repository, a copy of it in the second, a 0600 key, and
its own ``VmHWM`` in its final journal line at most 14 MiB. That snapshot is tagged
``final-2026`` by hand. The directories are deleted and ``paseka-backup restore local TARGET``
brings them back: every plain file with its bytes and mode, every database at its source path with
its rows and ``integrity_check``, the WAL database with every row committed before the start and
none past the end. ``restore-test`` gives ``ok`` for an unchanged file, ``ok`` for ``a[1].txt``
beside ``a1.txt`` with that file alone restored, and exit 1 for one changed under its old
modification time. Two snapshots made by hand with the tagged snapshot's host and
tags, earlier on its day, make a group of three whose middle one the retention keeps only by
``--keep-tag``. The second start runs with the optional database removed and skips it with its
line; the third, with one database changed, reuses the copies of the unchanged
ones (same inode and modification time) and skips a found database removed while the changed one
is being copied, ``Result=success``. After each start both repositories hold exactly what
``forget --group-by host,tags`` with the default retention and the keep tag leaves, the tagged
snapshot and the one only ``--keep-tag`` keeps among them. A run without restic on PATH and a
restore into a non-empty directory each fail with one stderr line naming their step, and a start with a ``backup.env`` fails with the one
config line refusing it. Last, the replication check (ADR-0118 section 16) downloads the
Litestream tarball of ``deploy/litestream.toml``, fails unless its sha256 is the pinned one, and names three synthetic WAL
databases as the core's ``memory.archive``, ``engine.journal`` and ``garden.store`` in a synthetic
``paseka.toml`` beside a ``backup.toml`` with ``[replication] enabled``, a file replica directory
and a sync interval of one second. ``init`` writes the 0600 age key without printing it, and
``paseka-backup replicate`` runs while a thread commits rows stamped with their time to each
database; its config file is 0600 without the key. After the writes stop, each database's
``replica-restore`` to the latest position holds every row committed one sync interval before the
stop, and one at a time in the middle of the writes holds rows and none stamped after it, both
with ``integrity_check`` ok. Then the fresh host check rehearses
``docs/runbooks/fresh-host-restore.md`` on a synthetic home under WORKDIR with a file repository and a
file replica directory beside it for the bucket: old host A, with replication on, runs ``init``, the
replicator and one ``backup`` while a thread commits stamped rows to its three WAL databases, before
and after the snapshot. A's home is moved aside and new host B gets a fresh home at the same path with
the kept password, ``backup.toml`` and, before its databases, the age key; there ``restore`` of A's
snapshot and the moves of the runbook's step 5, then per database of ``plan`` its ``replica-restore``
moved into place. B's files must equal A's at the snapshot, each database must hold every row
committed one sync interval before A's replicator stopped and rows written after the snapshot, and
B's replicator must start on them; one notice of its own gives the counts. The rows check (ADR-0118
section 7.5) gives another synthetic home a ``hive.toml`` whose store holds 2,000 cards and an
append-only journal of 400,000 events with an index out of insert order: ``plan`` lists the store
as a rows copy and the workspaces with their build output excluded and not walked; after a first
run, 0.5 % more events and 0.5 % changed cards, the second run's restic ``data_added`` is at most
15 % of the rows copy, and ``restore`` rebuilds the store with every row and ``integrity_check``.
That second run has ``[budget] max_added_packed = 1`` and a synthetic owner inbox (ADR-0176): it
exits 0, prints one ``warning: budget over`` line whose paths start with the rows copy from
restic's own ``verbose_status`` bytes, and publishes one ``backup_warning`` whose MAC verifies
under the producer key. The passed checks fold
into one notice, a failed check is an error of its own; the config files, the drop-in, the
repositories and the cache are removed at the end.

``python3 ci/backup_run.py host-states WORKDIR RELEASE_DIR`` (ADR-0118 section 12) needs the same
and sudo, and no ``paseka-priv`` installed as root. It installs the release's ``paseka-priv`` with
its system unit and a policy that allows the account one ``stdout = "caller"`` command printing 20
MiB of synthetic bytes, and a manifest of two command states: that output through ``paseka-priv
run``, and the mount and user namespaces of the run's children. With
``kernel.apparmor_restrict_unprivileged_userns=1`` and the clients' drop-in
``90-system-engine.conf`` the start ends ``Result=success`` with those bytes in the spool, in the
user manager's namespaces; without the drop-in the state fails with the refused connect in its
line, keeps its previous output and reaches no audit line; with ``=0`` and no drop-in the start
ends ``Result=success`` with the bytes again in its own mount namespace. A runner that refuses
``=1`` says so with the command's output in the notice. The passed checks fold into one notice;
the sysctl's value is set back and the helper, its files and the backup's are removed at the end.
"""

from __future__ import annotations

import hashlib
import hmac
import json
import os
import re
import shutil
import socket
import sqlite3
import subprocess
import sys
import threading
import time
from datetime import date, datetime, timezone
from pathlib import Path

from annotations import Notices, annotate
from inbox_load import Failure
from install_run import path_without
from litestream_pin import VERSION as LITESTREAM_VERSION
from litestream_pin import unpack as litestream_unpack
from units_run import journal_cause, show, systemctl

UNIT = "paseka-backup.service"
HOME = Path.home()
BINARY = HOME / ".local/bin/paseka-backup"
BACKUP_DIR = HOME / ".local/share/paseka-backup"
REPOSITORIES = {"local": BACKUP_DIR / "repo", "copy": BACKUP_DIR / "copy"}
KEY = BACKUP_DIR / "password"
CONFIG = HOME / ".config"
BACKUP_TOML = CONFIG / "paseka/backup.toml"
MANIFEST_DIR = CONFIG / "paseka/backup.d"
ENV_FILE = CONFIG / "paseka/backup.env"
DROPIN_DIR = CONFIG / "systemd/user" / f"{UNIT}.d"
DROPIN = DROPIN_DIR / "20-paths.conf"
CACHE = HOME / ".cache/paseka-backup"
SPOOL = CACHE / "spool"
SPOOL_MANIFEST = SPOOL / "manifest.json"
# The directories the unit gives the binary, so that a run by hand reads the same files.
UNIT_ENV = {"XDG_CONFIG_HOME": str(CONFIG), "XDG_STATE_HOME": str(HOME / ".local/state"),
            "XDG_CACHE_HOME": str(HOME / ".cache")}
KEEP_TAG = "final-2026"
# ADR-0118 section 12, as `systemctl show` prints them; a scheduling class may print as a number.
PROPERTIES = {
    "Nice": {"19"}, "IOSchedulingClass": {"3", "idle"}, "CPUSchedulingPolicy": {"3", "batch"},
    "MemoryHigh": {str(2 << 30)}, "MemoryMax": {str(3 << 30)}, "TasksMax": {"128"},
    "TimeoutStartUSec": {"8h"}, "ProtectSystem": {"strict"}, "ProtectHome": {"read-only"},
    "PrivateTmp": {"yes"}, "NoNewPrivileges": {"yes"},
}
FAMILIES = {"AF_UNIX", "AF_INET", "AF_INET6", "AF_NETLINK"}
# ADR-0118 section 13: the run's own VmHWM on a run that copies a 64 MiB WAL database.
BIG_BYTES = 64 << 20
VMHWM_MAX_KB = 14 << 10
ROWS_BEFORE = 1000
INBOX_ROWS = 100
SMALL_ROWS = 10
BIG_ROWS = 360_000
TIMEOUT = 300.0
FOLD = "backup round trip"
ROOT = Path(__file__).resolve().parent.parent
CLIENT_SOURCE = ROOT / "deploy/systemd/system/client-no-userns.conf"
CLIENT_DROPIN = DROPIN_DIR / "90-system-engine.conf"
PRIV_UNIT = "paseka-priv.service"
PRIV_UNIT_FILE = Path("/etc/systemd/system") / PRIV_UNIT
PRIV_BINARY = Path("/usr/local/lib/paseka/paseka-priv")
PRIV_ETC = Path("/etc/paseka")
PRIV_POLICY = PRIV_ETC / "priv.toml"
PRIV_OUTPUT = PRIV_ETC / "backup-synthetic.bin"
PRIV_SOCKET = Path("/run/paseka-priv/priv.sock")
PRIV_LOGS = Path("/var/log/paseka-priv")
PRIV_ID = "backup-synthetic"
OUTPUT_BYTES = 20 << 20
USERNS = "kernel.apparmor_restrict_unprivileged_userns"
HOST_MODULE = "hoststate"
OUTPUT_STATE = f"{HOST_MODULE}/synthetic.bin"
NAMESPACES_STATE = f"{HOST_MODULE}/namespaces"
HOST_FOLD = "backup root output on both host states"
LITESTREAM_CONFIG = CACHE / "litestream.yml"
AGE_KEY = BACKUP_DIR / "age-identity"
# The core's replicated databases of paseka.toml: key, its table and its name.
REPLICATED = (("memory.archive", "memory", "archive"), ("engine.journal", "engine", "journal"),
              ("garden.store", "garden", "store"))
SYNC_S = 1
WRITE_S = 6.0


def payload(n: int) -> str:
    return hashlib.sha256(str(n).encode()).hexdigest() * 3


class Writer(threading.Thread):
    """Commits one row at a time to the WAL database at ``path`` until halted; ``committed`` is
    the id of the last committed row."""

    def __init__(self, path: Path) -> None:
        super().__init__(daemon=True)
        self.path = path
        self.committed = ROWS_BEFORE
        self.error = ""
        self.halted = threading.Event()

    def run(self) -> None:
        try:
            conn = sqlite3.connect(self.path, isolation_level=None)
            conn.execute("PRAGMA busy_timeout = 5000")
            n = self.committed
            while not self.halted.is_set():
                n += 1
                conn.execute("INSERT INTO rows (id, payload) VALUES (?, ?)", (n, payload(n)))
                self.committed = n
                time.sleep(0.002)
            conn.close()
        except sqlite3.Error as e:
            self.error = str(e)

    def halt(self) -> None:
        self.halted.set()
        self.join(timeout=30)


class FakeInbox(threading.Thread):
    """The owner inbox of C1 at ``path``: takes one ``POST /v1/publish`` and answers ``200`` with
    the packet's id; ``packet`` is the packet it took, ``error`` why it took none."""

    def __init__(self, path: Path) -> None:
        super().__init__(daemon=True)
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.bind(str(path))
        self.listener.listen(1)
        self.listener.settimeout(TIMEOUT)
        self.packet: dict | None = None
        self.error = ""

    def run(self) -> None:
        try:
            conn, _ = self.listener.accept()
            with conn:
                conn.settimeout(30)
                data = b""
                while b"\r\n\r\n" not in data:
                    chunk = conn.recv(65536)
                    if not chunk:
                        raise OSError("the request ended in its head")
                    data += chunk
                head, _, body = data.partition(b"\r\n\r\n")
                length = int(re.search(rb"(?im)^content-length: *(\d+)", head)[1])
                while len(body) < length:
                    chunk = conn.recv(65536)
                    if not chunk:
                        raise OSError("the request ended in its body")
                    body += chunk
                self.packet = json.loads(body[:length])["packet"]
                answer = json.dumps({"id": self.packet["id"]}).encode()
                conn.sendall(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n"
                             b"Content-Length: " + str(len(answer)).encode()
                             + b"\r\nConnection: close\r\n\r\n" + answer)
        except (OSError, ValueError, KeyError, TypeError) as e:
            self.error = f"{type(e).__name__}: {e}"
        finally:
            self.listener.close()


def budget_warning(lines: list[str], inbox: FakeInbox, key: bytes, copy: Path) -> str:
    """The id of the one ``backup_warning`` a run over ``max_added_packed`` printed and published,
    its paths led by ``copy`` and its MAC verified under ``key``."""
    over = [line for line in lines if line.startswith("warning: budget over: max_added_packed ")]
    if len(over) != 1 or not over[0].partition("; most added: ")[2].startswith(f"{copy} "):
        raise Failure(f"the run over budget printed no line led by {copy}: {over or lines[-5:]}")
    sent = [line for line in lines
            if line.startswith("budget warning sent to the owner inbox as backup:budget:")]
    packet = inbox.packet
    if packet is None or len(sent) != 1:
        raise Failure(f"no budget warning reached the inbox: {inbox.error or lines[-5:]}")
    signed = {k: v for k, v in packet.items() if k != "mac"}
    canonical = json.dumps(signed, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    mac = hmac.new(key, canonical.encode(), hashlib.sha256).hexdigest()
    if packet.get("kind") != "backup_warning" or packet.get("mac") != mac:
        raise Failure(f"the inbox took a packet that is no signed backup_warning: {packet}")
    if sent[0].rsplit(" ", 1)[1] != packet["id"]:
        raise Failure(f"the run named {sent[0]} for the packet {packet['id']}")
    top = json.loads(packet["payload"])["top"]
    if not top or top[0]["path"] != str(copy):
        raise Failure(f"the warning's paths are not led by {copy}: {top}")
    return packet["id"]


class Remover(threading.Thread):
    """Removes ``doomed`` as soon as a temporary copy of ``copying`` shows in the spool, that is
    after the run's plan found ``doomed`` and before its copy opens it."""

    def __init__(self, copying: Path, doomed: Path) -> None:
        super().__init__(daemon=True)
        self.spool_dir = spool_copy(copying).parent
        self.pattern = f".{copying.name}.tmp-*"
        self.doomed = doomed
        self.removed = False
        self.halted = threading.Event()

    def run(self) -> None:
        while not self.halted.is_set():
            if self.spool_dir.is_dir() and any(self.spool_dir.glob(self.pattern)):
                self.doomed.unlink()
                self.removed = True
                return
            time.sleep(0.0005)

    def halt(self) -> None:
        self.halted.set()
        self.join(timeout=30)


def database(path: Path, wal: bool, rows: int) -> None:
    """A database of ``rows`` rows with their payloads, in WAL or rollback journal mode."""
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    conn = sqlite3.connect(path, isolation_level=None)
    conn.execute(f"PRAGMA journal_mode = {'WAL' if wal else 'DELETE'}")
    conn.execute("CREATE TABLE rows (id INTEGER PRIMARY KEY, payload TEXT NOT NULL)")
    conn.execute("BEGIN")
    conn.executemany("INSERT INTO rows VALUES (?, ?)", ((n, payload(n)) for n in range(1, rows + 1)))
    conn.execute("COMMIT")
    conn.close()


def synthetic(work: Path) -> tuple[dict[str, Path], dict[Path, tuple[bytes, int]], dict[str, Path]]:
    """The directories, the plain files with their bytes and modes, and the databases: ``big``,
    the 64 MiB WAL one, ``garden``, the WAL one the writer commits to, ``inbox`` in rollback
    journal mode, ``cache``, removed during the third run, and ``sessions``, the optional
    ``sqlite`` state removed before the second."""
    dirs = {
        "state": work / "state/paseka", "config": work / "config/paseka",
        "models": work / "share/paseka", "qb": work / "qb-config", "qb_data": work / "qb-data",
    }
    data = dirs["qb_data"]
    gateway = (
        "# Synthetic gateway config of the backup round trip.\n"
        'socket = "/run/example/qb-gateway/gateway.sock"\n'
        f'spend_file = "{data}/spend.json"\n\n'
        "[[logins]]\n"
        'name = "login-1"\n'
        'kind = "oauth_anthropic"\n'
        f'credentials = "{data}/credentials/login-1.json"\n\n'
        "[usage]\n"
        f'file = "{data}/usage/usage.jsonl"\n'
    )
    files = {
        dirs["state"] / "engine/memory.md": (b"# Synthetic memory\n" * 50, 0o600),
        dirs["state"] / "telegram/attachments/photo.bin": (os.urandom(65536), 0o600),
        dirs["state"] / "night/runs/run.jsonl": (b'{"type": "total"}\n', 0o644),
        dirs["config"] / "paseka.toml": (b"# Synthetic config of the backup round trip.\n", 0o600),
        dirs["config"] / "secrets/telegram.token": (b"synthetic-token-0123456789\n", 0o600),
        dirs["config"] / "glob/a[1].txt": (b"bracketed name\n", 0o600),
        dirs["config"] / "glob/a1.txt": (b"plain name\n", 0o600),
        dirs["models"] / "models/e5-small/weights.bin": (os.urandom(4 << 20), 0o644),
        dirs["qb"] / "gateway.toml": (gateway.encode(), 0o600),
        data / "credentials/login-1.json": (b'{"access_token": "synthetic"}\n', 0o600),
        data / "spend.json": (b"{}\n", 0o600),
        data / "usage/usage.jsonl": (b'{"usd": 0}\n', 0o600),
    }
    for path, (content, mode) in files.items():
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        path.write_bytes(content)
        path.chmod(mode)
    # The walk copies in byte order of names: the big database before the one removed during
    # the third run.
    dbs = {
        "big": dirs["state"] / "archive/archive.sqlite3",
        "garden": dirs["state"] / "garden/garden.sqlite3",
        "inbox": dirs["state"] / "inbox/events.sqlite3",
        "cache": dirs["state"] / "telegram/cache.sqlite3",
        "sessions": dirs["state"] / "engine/sessions.sqlite3",
    }
    for name, path in dbs.items():
        rows = {"big": BIG_ROWS, "garden": ROWS_BEFORE, "inbox": INBOX_ROWS}.get(name, SMALL_ROWS)
        database(path, name in ("big", "garden"), rows)
    size = dbs["big"].stat().st_size
    if size < BIG_BYTES:
        raise Failure(f"the big database has {size} bytes, fewer than {BIG_BYTES}")
    return dirs, files, dbs


def configure(dirs: dict[str, Path], sessions: Path) -> None:
    """``backup.toml`` without the core's manifest, with two repositories and the keep tag, and
    one module manifest naming ``dirs`` and the optional database ``sessions``."""
    BACKUP_TOML.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    BACKUP_TOML.write_text(
        "# Synthetic config of the backup round trip: its manifest under backup.d names the core's\n"
        "# states.\n"
        "[backup]\ncore = false\n\n"
        f'[[repository]]\nname = "local"\nurl = "~/{REPOSITORIES["local"].relative_to(HOME)}"\n\n'
        f'[[repository]]\nname = "copy"\nurl = "~/{REPOSITORIES["copy"].relative_to(HOME)}"\n'
        'copy_from = "local"\n\n'
        f'[retention]\nkeep_tags = ["{KEEP_TAG}"]\n', encoding="utf-8")
    MANIFEST_DIR.mkdir(mode=0o700)
    states = "".join(
        f'[[state]]\nmodule = "{"qb" if name.startswith("qb") else "paseka"}"\n'
        f'path = "{path}"\nkind = "dir"\nscan_sqlite = true\n\n'
        for name, path in dirs.items())
    states += f'[[state]]\nmodule = "paseka"\npath = "{sessions}"\nkind = "sqlite"\noptional = true\n'
    (MANIFEST_DIR / "round-trip.toml").write_text(
        "# Synthetic module manifest of the backup round trip.\n" + states, encoding="utf-8")


def spool_copy(db: Path) -> Path:
    """The spool path of the copy of ``db``: the declared ``sessions`` state by its name, any
    other a database found under a ``paseka`` dir state."""
    if db.name == "sessions.sqlite3":
        return SPOOL / "paseka" / db.name
    return SPOOL / "paseka/.found" / db.relative_to("/")


def restic(repository: str, *args: str) -> str:
    """restic's stdout of ``args`` on one of the two repositories."""
    done = subprocess.run(
        ["restic", "--repo", str(REPOSITORIES[repository]), "--password-file", str(KEY),
         "--no-cache", *args],
        capture_output=True, text=True, check=False, timeout=60,
    )
    if done.returncode != 0:
        raise Failure(f"restic {args[0]} of {repository}: exit {done.returncode}: "
                      f"{done.stderr.strip()}")
    return done.stdout


def snapshots(repository: str) -> list[dict]:
    """The repository's snapshots, oldest first."""
    out = restic(repository, "snapshots", "--json")
    try:
        return sorted(json.loads(out), key=lambda s: s["time"])
    except ValueError as e:
        raise Failure(f"restic snapshots --json of {repository}: {e}: {out[:200]!r}") from e


def journal(*args: str) -> list[str]:
    done = subprocess.run(
        ["sudo", "-n", "journalctl", "--no-pager", "-o", "cat", *args],
        capture_output=True, text=True, check=False, timeout=30,
    )
    if done.returncode != 0:
        raise Failure(f"journalctl {' '.join(args)}: exit {done.returncode}: {done.stderr.strip()}")
    return done.stdout.splitlines()


def journal_cursor() -> str:
    """The cursor of the journal's last entry, after which a start's lines follow."""
    for line in reversed(journal("-n", "1", "--show-cursor")):
        if line.startswith("-- cursor: "):
            return line.removeprefix("-- cursor: ")
    raise Failure("journalctl --show-cursor printed no cursor")


def unit_lines(cursor: str, until: str) -> list[str]:
    """The unit's journal lines after ``cursor`` once one starts with ``until``."""
    deadline = time.monotonic() + 10
    while True:
        lines = journal(f"--after-cursor={cursor}", f"_SYSTEMD_USER_UNIT={UNIT}")
        if any(line.startswith(until) for line in lines):
            return lines
        if time.monotonic() > deadline:
            raise Failure(f"no journal line starting {until!r} after the start: {lines[-5:]}")
        time.sleep(0.5)


def started() -> tuple[str, list[str]]:
    """Starts the unit and waits for its end, which must be ``Result=success`` and exit 0;
    returns that and the run's journal lines up to its final line."""
    cursor = journal_cursor()
    done = systemctl("start", UNIT)
    state = show(UNIT, "Result", "ExecMainStatus")
    if done.returncode != 0 or state["Result"] != "success" or state["ExecMainStatus"] != "0":
        raise Failure(
            f"systemctl --user start {UNIT}: exit {done.returncode} {done.stderr.strip()}; "
            f"{state}; journal: {journal_cause(UNIT)}"
        )
    return f"Result=success, exit {state['ExecMainStatus']}", unit_lines(cursor, "done in ")


def has(lines: list[str], *wanted: str) -> None:
    """Each of ``wanted`` is a line of the run, or the start of one when it ends with a blank."""
    for want in wanted:
        if not any(line == want or (want.endswith(" ") and line.startswith(want))
                   for line in lines):
            raise Failure(f"the run printed no line {want!r}: {lines[-10:]}")


def one_line(done: subprocess.CompletedProcess, step: str) -> str:
    """Exit 1 with one stderr line of ``step``; returns the line."""
    lines = done.stderr.strip().splitlines()
    one = len(lines) == 1 and lines[0].startswith(f"paseka-backup: {step}: ")
    if done.returncode != 1 or not one:
        raise Failure(f"exit {done.returncode}, stderr is not one {step} line: {done.stderr!r}")
    return lines[0]


def binary(*args: str, path: str | None = None,
           extra: dict[str, str] | None = None) -> subprocess.CompletedProcess:
    """The installed binary run by hand with the unit's directories, ``path`` as PATH and the
    variables ``extra``."""
    env = {**os.environ, **UNIT_ENV, "PATH": path or os.environ["PATH"], **(extra or {})}
    return subprocess.run(
        [str(BINARY), *args], capture_output=True, text=True, check=False, timeout=TIMEOUT,
        env=env,
    )


def preconditions() -> str:
    for path in (BACKUP_DIR, BACKUP_TOML, MANIFEST_DIR, ENV_FILE, DROPIN_DIR, CACHE):
        if path.exists():
            raise Failure(f"{path} exists; the round trip needs an account without a backup")
    if not os.access(BINARY, os.X_OK):
        raise Failure(f"{BINARY} is not installed")
    versions = []
    for tool in ([str(BINARY), "--version"], ["restic", "version"]):
        done = subprocess.run(tool, capture_output=True, text=True, check=False, timeout=30)
        if done.returncode != 0:
            raise Failure(f"{' '.join(tool)}: exit {done.returncode}: {done.stderr.strip()}")
        versions.append(done.stdout.strip())
    if not versions[0].startswith("paseka-backup "):
        raise Failure(f"{BINARY} --version answers {versions[0]!r}")
    return "; ".join(versions)


def paths_dropin(dbs: dict[str, Path]) -> str:
    """``paseka-backup plan`` names each database's directory, outside the unit's writable paths,
    as a ``ReadWritePaths=`` line; those lines become the drop-in ``20-paths.conf``."""
    done = binary("plan")
    if done.returncode != 0:
        raise Failure(f"paseka-backup plan: exit {done.returncode}: {done.stderr.strip()}")
    got = [line for line in done.stdout.splitlines() if line.startswith("ReadWritePaths=")]
    want = {f"ReadWritePaths=-{db.parent}" for db in dbs.values()}
    if sorted(got) != sorted(want):
        raise Failure(f"plan printed {got}, not {sorted(want)}")
    DROPIN_DIR.mkdir(parents=True)
    DROPIN.write_text("[Service]\n" + "".join(f"{line}\n" for line in got), encoding="utf-8")
    reload = systemctl("daemon-reload")
    if reload.returncode != 0:
        raise Failure(f"systemctl --user daemon-reload: {reload.stderr.strip()}")
    return f"plan printed the {len(got)} database directories, written as {DROPIN.name}"


def unit_properties(dbs: dict[str, Path]) -> str:
    """The installed unit's properties are those of ADR-0118 section 12, its writable paths the
    built-in ones and those of the drop-in."""
    got = show(UNIT, *PROPERTIES, "RestrictAddressFamilies", "ReadWritePaths", "CacheDirectory")
    wrong = {k: got.get(k) for k, values in PROPERTIES.items() if got.get(k) not in values}
    families = set(got["RestrictAddressFamilies"].split())
    if families != FAMILIES:
        wrong["RestrictAddressFamilies"] = got["RestrictAddressFamilies"]
    writable = set(got["ReadWritePaths"].split())
    want = {str(BACKUP_DIR), f"-{HOME / '.local/state/paseka'}"} | {
        f"-{db.parent}" for db in dbs.values()}
    if writable != want:
        wrong["ReadWritePaths"] = got["ReadWritePaths"]
    if got["CacheDirectory"] != "paseka-backup":
        wrong["CacheDirectory"] = got["CacheDirectory"]
    if wrong:
        raise Failure(f"{UNIT} has {wrong}")
    return (", ".join(f"{k}={got[k]}" for k in PROPERTIES)
            + f", RestrictAddressFamilies={got['RestrictAddressFamilies']}, "
            f"{len(writable)} ReadWritePaths")


def new_snapshot(found: list[dict], made: list[dict], repository: str, run: str) -> dict:
    """The one snapshot of ``found`` that is not among ``made``."""
    known = {snap["id"] for snap in made}
    new = [snap for snap in found if snap["id"] not in known]
    if len(new) != 1:
        raise Failure(f"the {run} run left {len(new)} new snapshots in {repository}, not 1")
    return new[0]


def kept(found: list[dict], keep_tag: str | None = KEEP_TAG) -> set[str]:
    """The ids that restic 0.16's ``forget --group-by host,tags --keep-daily 7 --keep-weekly 4
    --keep-monthly 6 --keep-tag <keep_tag>`` keeps of ``found``, without ``--keep-tag`` when
    ``keep_tag`` is None: per group a snapshot with the tag, and per bucket the newest snapshot of
    each day, ISO week or month while the bucket has counts left, and the oldest snapshot too
    while it has."""
    def day(snap: dict) -> str:
        return snap["time"][:10]

    def week(snap: dict) -> tuple[int, int]:
        return date.fromisoformat(day(snap)).isocalendar()[:2]

    def month(snap: dict) -> str:
        return snap["time"][:7]

    groups: dict[tuple, list[dict]] = {}
    for snap in found:
        key = (snap["hostname"], tuple(sorted(snap.get("tags") or [])))
        groups.setdefault(key, []).append(snap)
    out = set()
    for group in groups.values():
        buckets = [[7, None, day], [4, None, week], [6, None, month]]
        newest_first = sorted(group, key=lambda s: s["time"], reverse=True)
        for nr, snap in enumerate(newest_first):
            if keep_tag is not None and keep_tag in (snap.get("tags") or []):
                out.add(snap["id"])
            for bucket in buckets:
                if bucket[0] <= 0:
                    continue
                value = bucket[2](snap)
                if value != bucket[1] or nr == len(newest_first) - 1:
                    out.add(snap["id"])
                    bucket[1] = value
                    bucket[0] -= 1
    return out


def stored(seen: dict, run: str) -> str:
    """The run's ``backup`` snapshot in the first repository and its copy in the second; each
    repository then holds exactly what the retention keeps of every snapshot made in it."""
    made = seen["made"]
    found = {name: snapshots(name) for name in REPOSITORIES}
    backup = new_snapshot(found["local"], made["local"], "local", run)
    copied = new_snapshot(found["copy"], made["copy"], "copy", run)
    if "original" in backup:
        raise Failure(f"the {run} snapshot {backup['short_id']} of local is not a backup: {backup}")
    if copied.get("original") != backup["id"] or copied["tree"] != backup["tree"]:
        raise Failure(f"the {run} snapshot {copied['short_id']} of copy is not a copy of "
                      f"{backup['short_id']}: {copied}")
    made["local"].append(backup)
    made["copy"].append(copied)
    left = []
    for name in REPOSITORIES:
        want = kept(made[name])
        got = {snap["id"] for snap in found[name]}
        if got != want:
            raise Failure(f"the {run} run left {sorted(got)} in {name}, not the {len(want)} the "
                          f"retention keeps of {len(made[name])}: {sorted(want)}")
        if seen.get("tagged") and name == "local" and seen["tagged"] not in got:
            raise Failure(f"the {run} run forgot the snapshot tagged {KEEP_TAG}")
        if name == "local" and not seen["spared"] <= got:
            raise Failure(f"the {run} run forgot a snapshot that only --keep-tag {KEEP_TAG} keeps")
        removed = [snap["short_id"] for snap in made[name] if snap["id"] not in want]
        left.append(f"{name} {len(got)} of {len(made[name])} (forgotten: "
                    f"{', '.join(removed) or 'none'})")
    seen["backup"] = backup
    return (f"backup {backup['short_id']} in local, its copy {copied['short_id']} in copy; "
            f"left by the retention: {'; '.join(left)}")


def final_line(lines: list[str]) -> str:
    final = [line for line in lines if line.startswith("done in ")][-1]
    if ", 0 failures," not in final:
        raise Failure(f"the run's final line counts failures: {final!r}")
    return final


def first_run(writer: Writer, dirs: dict[str, Path], dbs: dict[str, Path], seen: dict) -> str:
    """The service's first run under the writer: success, a snapshot of the expected paths in
    the first repository and its copy in the second, and the run's own VmHWM within budget."""
    deadline = time.monotonic() + 10
    while writer.committed < ROWS_BEFORE + 10:
        if writer.error or time.monotonic() > deadline:
            raise Failure(f"the writer committed no rows: {writer.error or 'timeout'}")
        time.sleep(0.01)
    before = writer.committed
    result, lines = started()
    after = writer.committed
    if writer.error or after <= before:
        raise Failure(f"the writer committed rows {before} to {after} during the run: "
                      f"{writer.error}")
    seen.update(before=before, after=after, made={name: [] for name in REPOSITORIES},
                spared=set())
    snapshots_line = stored(seen, "first")
    paths = seen["backup"]["paths"]
    want = sorted([str(d) for d in dirs.values()] + [str(spool_copy(db)) for db in dbs.values()]
                  + [str(SPOOL_MANIFEST)])
    if sorted(paths) != want:
        raise Failure(f"the snapshot holds {sorted(paths)}, not {want}")
    mode = KEY.stat().st_mode & 0o7777
    if mode != 0o600:
        raise Failure(f"the repository key {KEY} has mode {mode:o}, not 600")
    has(lines, f"copied {dbs['big']} -> {spool_copy(dbs['big'])} ")
    final = final_line(lines)
    hwm = re.search(r", VmHWM (\d+) kB$", final)
    if hwm is None:
        raise Failure(f"the final line has no VmHWM in kB: {final!r}")
    if int(hwm[1]) > VMHWM_MAX_KB:
        raise Failure(f"the run's own VmHWM is {hwm[1]} kB, above {VMHWM_MAX_KB} kB, copying "
                      f"{dbs['big'].stat().st_size} bytes: {final!r}")
    seen["config"] = {name: (repo / "config").read_bytes() for name, repo in REPOSITORIES.items()}
    return (f"{result} while rows {before + 1} to {after} were committed; {snapshots_line}; "
            f"{len(want)} paths: {len(dirs)} directories, {len(dbs)} database copies and "
            f"manifest.json; key mode 0600; copied the {dbs['big'].stat().st_size} byte WAL "
            f"database with VmHWM {hwm[1]} kB, at most {VMHWM_MAX_KB}")


def tagged(seen: dict) -> str:
    """The first snapshot of the first repository tagged by hand with the keep tag."""
    first = seen["made"]["local"][0]
    restic("local", "tag", "--add", KEEP_TAG, first["id"])
    found = snapshots("local")
    marked = [snap for snap in found if KEEP_TAG in (snap.get("tags") or [])]
    if len(found) != 1 or len(marked) != 1 or marked[0].get("original") != first["id"]:
        raise Failure(f"restic tag --add {KEEP_TAG} left {found}")
    seen["made"]["local"][0] = marked[0]
    seen["tagged"] = marked[0]["id"]
    return f"{first['short_id']} is {marked[0]['short_id']} with tags {marked[0]['tags']}"


def rows_of(path: Path) -> list[tuple]:
    """``integrity_check`` must pass; the rows must be 1 to n with their payloads."""
    try:
        conn = sqlite3.connect(f"file:{path}?mode=ro", uri=True)
        try:
            check = conn.execute("PRAGMA integrity_check").fetchall()
            rows = conn.execute("SELECT id, payload FROM rows ORDER BY id").fetchall()
        finally:
            conn.close()
    except sqlite3.Error as e:
        raise Failure(f"{path}: {e}") from e
    if check != [("ok",)]:
        raise Failure(f"{path}: integrity_check {check}")
    if rows != [(n, payload(n)) for n in range(1, len(rows) + 1)]:
        raise Failure(f"{path}: the rows are not 1 to {len(rows)} with their payloads")
    return rows


def restored(
    work: Path, dirs: dict[str, Path], files: dict[Path, tuple[bytes, int]],
    dbs: dict[str, Path], seen: dict,
) -> str:
    """Deletes the directories, restores the latest snapshot into a fresh directory, moves them
    back and checks every file and database."""
    for path in dirs.values():
        shutil.rmtree(path)
    target = work / "restored"
    done = binary("restore", "local", str(target))
    if done.returncode != 0:
        raise Failure(f"paseka-backup restore: exit {done.returncode}: {done.stderr.strip()}")
    moved = {line for line in done.stdout.splitlines() if line.startswith("moved ")}
    want_moved = {
        f"moved {target / spool_copy(db).relative_to('/')} -> {target / db.relative_to('/')}: "
        "integrity_check ok" for db in dbs.values()}
    if moved != want_moved:
        raise Failure(f"restore moved {sorted(moved)}, not {sorted(want_moved)}: {done.stdout!r}")
    spool = target / SPOOL.relative_to("/")
    left = sorted(str(p.relative_to(spool)) for p in spool.rglob("*") if not p.is_dir())
    if left != [SPOOL_MANIFEST.name]:
        raise Failure(f"the restored spool holds {left}, not only {SPOOL_MANIFEST.name}")
    for path in dirs.values():
        (target / path.relative_to("/")).rename(path)
    want = set(files) | set(dbs.values())
    got = {p for d in dirs.values() for p in d.rglob("*") if not p.is_dir()}
    if got != want:
        raise Failure(f"restored files differ: {sorted(map(str, got ^ want))}")
    for path, (content, mode) in files.items():
        if path.read_bytes() != content:
            raise Failure(f"{path} has other bytes")
        if path.stat().st_mode & 0o7777 != mode:
            raise Failure(f"{path} has mode {path.stat().st_mode & 0o7777:o}, not {mode:o}")
    counts = {name: len(rows_of(path)) for name, path in dbs.items()}
    if not seen["before"] <= counts["garden"] <= seen["after"]:
        raise Failure(f"the WAL database holds {counts['garden']} rows, outside "
                      f"{seen['before']} to {seen['after']}")
    fixed = {"big": BIG_ROWS, "inbox": INBOX_ROWS, "cache": SMALL_ROWS, "sessions": SMALL_ROWS}
    wrong = {name: counts[name] for name, rows in fixed.items() if counts[name] != rows}
    if wrong:
        raise Failure(f"restored databases hold {wrong} rows, not {fixed}")
    return (f"{len(files)} plain files with their bytes and modes, no -wal or -shm file, the "
            f"{len(dbs)} database copies moved out of the restored spool; integrity_check ok; "
            f"the WAL database written during the run holds rows 1 to {counts['garden']}, every "
            f"row committed before the start ({seen['before']}) and none past the end "
            f"({seen['after']}); the others their {fixed}")


def restore_test(work: Path, dirs: dict[str, Path]) -> str:
    """``restore-test`` of an unchanged file is ``ok``; of ``a[1].txt`` beside ``a1.txt``, ``ok``
    with that file alone restored; of a file changed under its old modification time, exit 1
    with one line."""
    glob = restore_test_glob(work, dirs["config"] / "glob")
    path = dirs["config"] / "paseka.toml"
    done = binary("restore-test", "local", str(path), str(work / "restore-test-same"))
    ok = f"restore-test: ok, {path} has the same sha256"
    if done.returncode != 0 or ok not in done.stdout.splitlines():
        raise Failure(f"restore-test of the unchanged {path}: exit {done.returncode}, no line "
                      f"{ok!r}: {done.stdout!r} {done.stderr!r}")
    before = path.stat()
    content = path.read_bytes()
    path.write_bytes(content + b"# changed\n")
    os.utime(path, ns=(before.st_atime_ns, before.st_mtime_ns))
    try:
        line = one_line(
            binary("restore-test", "local", str(path), str(work / "restore-test-changed")),
            "restore-test")
    finally:
        path.write_bytes(content)
        os.utime(path, ns=(before.st_atime_ns, before.st_mtime_ns))
    if f" and {path} differ (snapshot " not in line:
        raise Failure(f"the line of a changed file names no difference: {line!r}")
    return f"unchanged: {ok}; {glob}; changed: exit 1, {line}"


def restore_test_glob(work: Path, glob: Path) -> str:
    """``restore-test`` of ``a[1].txt``, which restic's unescaped pattern reads as ``a1.txt``."""
    path = glob / "a[1].txt"
    dest = work / "restore-test-glob"
    done = binary("restore-test", "local", str(path), str(dest))
    ok = f"restore-test: ok, {path} has the same sha256"
    if done.returncode != 0 or ok not in done.stdout.splitlines():
        raise Failure(f"restore-test of {path}: exit {done.returncode}, no line {ok!r}: "
                      f"{done.stdout!r} {done.stderr!r}")
    names = sorted(p.name for p in (dest / glob.relative_to("/")).iterdir())
    if names != ["a[1].txt"]:
        raise Failure(f"restore-test of {path} restored {names}, not a[1].txt alone")
    return f"{path.name} beside a1.txt: {ok}, that file alone restored"


def same_tags(work: Path, seen: dict) -> str:
    """Two snapshots made by hand with the tagged snapshot's host and tags, earlier on its day:
    the three are one group of ``--group-by host,tags``, whose middle one the retention without
    ``--keep-tag`` would forget."""
    marked = next(snap for snap in seen["made"]["local"] if snap["id"] == seen["tagged"])
    path = work / "same-tags.txt"
    path.write_text("Synthetic file of the snapshots that share the keep tag.\n", encoding="utf-8")
    for second in (1, 2):
        restic("local", "backup", "--host", marked["hostname"],
               *(f"--tag={tag}" for tag in marked["tags"]),
               "--time", f"{marked['time'][:10]} 00:00:0{second}", str(path))
    made = seen["made"]["local"]
    known = {snap["id"] for snap in made}
    new = [snap for snap in snapshots("local") if snap["id"] not in known]
    if len(new) != 2 or any(sorted(snap.get("tags") or []) != sorted(marked["tags"])
                            for snap in new):
        raise Failure(f"restic backup by hand left {new}, not two snapshots with the tags "
                      f"{marked['tags']}")
    made.extend(new)
    spared = kept(made) - kept(made, keep_tag=None)
    if not spared:
        raise Failure(f"the retention keeps the same of {len(made)} snapshots with and without "
                      f"--keep-tag {KEEP_TAG}")
    seen["spared"] = spared
    shown = ", ".join(snap["short_id"] for snap in made if snap["id"] in spared)
    return (f"{', '.join(snap['short_id'] for snap in new)} with host {marked['hostname']} and "
            f"tags {marked['tags']} beside {marked['short_id']}; without --keep-tag the "
            f"retention would forget {shown}")


def second_run(dbs: dict[str, Path], seen: dict) -> str:
    """The optional database removed before the run is skipped with its line."""
    dbs["sessions"].unlink()
    result, lines = started()
    has(lines, f"skipped sqlite paseka {dbs['sessions']}: it does not exist")
    final_line(lines)
    seen["copies"] = {name: os.stat(spool_copy(dbs[name])) for name in ("garden", "inbox")}
    spared = ", ".join(snap["short_id"] for snap in seen["made"]["local"]
                       if snap["id"] in seen["spared"])
    return (f"{result}; skipped the removed optional database; {stored(seen, 'second')}; kept "
            f"only by --keep-tag {KEEP_TAG}: {spared}")


def third_run(dbs: dict[str, Path], seen: dict) -> str:
    """With the big database and ``cache`` changed, the copies of the unchanged ones are reused
    as they are, and ``cache``, removed while the big one is copied, is skipped with its line."""
    # A changed database is copied, not reused, so its copy opens it after the removal.
    for name, rows in (("big", BIG_ROWS), ("cache", SMALL_ROWS)):
        try:
            conn = sqlite3.connect(dbs[name], isolation_level=None)
            conn.execute("INSERT INTO rows VALUES (?, ?)", (rows + 1, payload(rows + 1)))
            conn.close()
        except sqlite3.Error as e:
            raise Failure(f"{dbs[name]}: {e}") from e
    remover = Remover(dbs["big"], dbs["cache"])
    remover.start()
    try:
        result, lines = started()
    finally:
        remover.halt()
    if not remover.removed:
        raise Failure(f"no copy of {dbs['big']} was seen in progress, so {dbs['cache']} was not "
                      "removed during the run")
    has(lines, f"copied {dbs['big']} -> {spool_copy(dbs['big'])} ",
        f"skipped {dbs['cache']}: it no longer exists",
        *(f"reused {dbs[name]} -> {spool_copy(dbs[name])}" for name in ("garden", "inbox")))
    final_line(lines)
    for name, before in seen["copies"].items():
        now = os.stat(spool_copy(dbs[name]))
        if (now.st_ino, now.st_mtime_ns) != (before.st_ino, before.st_mtime_ns):
            raise Failure(f"the copy of {dbs[name]} was written again: inode and modification "
                          f"time {before.st_ino} {before.st_mtime_ns}, now {now.st_ino} "
                          f"{now.st_mtime_ns}")
    if spool_copy(dbs["cache"]).exists():
        raise Failure(f"the copy of the removed {dbs['cache']} is still in the spool")
    for name, config in seen["config"].items():
        if (REPOSITORIES[name] / "config").read_bytes() != config:
            raise Failure(f"repository {name} was initialised again")
    return (f"{result}; the copies of garden and inbox reused with the same inode and "
            f"modification time; the database removed during the run skipped and its copy "
            f"deleted; {stored(seen, 'third')}; the repository configs unchanged")


def without_restic(work: Path) -> str:
    """The binary with every tool of PATH but restic fails with one restic line."""
    fake = path_without(work / "path-without-restic", ("restic",), os.environ["PATH"])
    return one_line(binary("backup", path=str(fake)), "restic")


def restore_refused(work: Path) -> str:
    return one_line(binary("restore", "local", str(work)), "restore")


def refused_env() -> str:
    """A start while ``backup.env`` exists fails, its journal holding the one config line that
    refuses it."""
    ENV_FILE.write_text("# Synthetic env-file of the backup round trip.\n", encoding="utf-8")
    cursor = journal_cursor()
    try:
        done = systemctl("start", UNIT)
        state = show(UNIT, "Result")
    finally:
        ENV_FILE.unlink()
        systemctl("reset-failed", UNIT)
    if done.returncode == 0 or state["Result"] != "exit-code":
        raise Failure(f"start exit {done.returncode}, {state}, not a failed start")
    lines = unit_lines(cursor, "paseka-backup: config: ")
    want = (f"paseka-backup: config: {ENV_FILE} is the format of ADR-0115; write its values into "
            "backup.toml (ADR-0118) and remove it")
    if [line for line in lines if line.startswith("paseka-backup: ")] != [want]:
        raise Failure(f"the journal holds {lines[-5:]}, not the one line {want!r}")
    return f"Result=exit-code; {want}"


class Stamper(threading.Thread):
    """Commits one row stamped with its time to each database of ``paths`` in turn until halted."""

    def __init__(self, paths: list[Path]) -> None:
        super().__init__(daemon=True)
        self.paths = paths
        self.error = ""
        self.halted = threading.Event()

    def run(self) -> None:
        try:
            conns = [sqlite3.connect(path, isolation_level=None) for path in self.paths]
            for conn in conns:
                conn.execute("PRAGMA busy_timeout = 5000")
            while not self.halted.is_set():
                for conn in conns:
                    conn.execute("INSERT INTO stamps (at) VALUES (?)", (time.time(),))
                time.sleep(0.02)
            for conn in conns:
                conn.close()
        except sqlite3.Error as e:
            self.error = str(e)

    def halt(self) -> None:
        self.halted.set()
        self.join(timeout=30)


def replication_setup(work: Path) -> tuple[dict[str, Path], dict[str, str]]:
    """The core's three WAL databases under WORKDIR named by a synthetic ``paseka.toml``, and a
    ``backup.toml`` with replication on, a file replica directory and a sync of ``SYNC_S``."""
    (MANIFEST_DIR / "round-trip.toml").unlink(missing_ok=True)
    base = work / "replicated"
    dbs = {key: base / table / f"{name}.sqlite3" for key, table, name in REPLICATED}
    for path in dbs.values():
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        conn = sqlite3.connect(path, isolation_level=None)
        conn.execute("PRAGMA journal_mode = WAL")
        conn.execute("CREATE TABLE stamps (id INTEGER PRIMARY KEY, at REAL NOT NULL)")
        conn.close()
    toml = work / "paseka.toml"
    toml.write_text("# Synthetic paseka.toml of the replication round trip.\n" + "".join(
        f'[{table}]\n{name} = "{dbs[key]}"\n\n' for key, table, name in REPLICATED),
        encoding="utf-8")
    BACKUP_TOML.write_text(
        "# Synthetic config of the replication round trip.\n"
        f'[replication]\nenabled = true\nsync_interval = "{SYNC_S}s"\n'
        f'dir = "{work / "replica"}"\n', encoding="utf-8")
    return dbs, {"PASEKA_CONFIG": str(toml)}


def stamps(path: Path) -> list[tuple[int, float]]:
    try:
        conn = sqlite3.connect(f"file:{path}?mode=ro", uri=True)
        try:
            return conn.execute("SELECT id, at FROM stamps ORDER BY id").fetchall()
        finally:
            conn.close()
    except sqlite3.Error as e:
        raise Failure(f"{path}: {e}") from e


def replica_restore(db: Path, output: Path, path: str, extra: dict[str, str], *at: str) -> str:
    """``replica-restore`` of ``db`` into ``output`` with ``path`` as PATH; its success line."""
    done = binary("replica-restore", str(db), str(output), *at, path=path, extra=extra)
    lines = done.stdout.strip().splitlines()
    if done.returncode != 0 or not lines or not lines[-1].endswith("integrity_check ok"):
        raise Failure(f"replica-restore {db} {' '.join(at)}: exit {done.returncode}, "
                      f"stdout {done.stdout.strip()!r}, stderr {done.stderr.strip()!r}")
    return lines[-1]


def replication(work: Path) -> str:
    """``paseka-backup replicate`` under the real Litestream while a thread commits stamped rows,
    then per database a restore of the latest position and one at a time in the middle."""
    bindir = litestream_unpack(work, work / "litestream-bin").parent
    dbs, extra = replication_setup(work)
    path = f"{bindir}:{os.environ['PATH']}"
    init = binary("init", path=path, extra=extra)
    if init.returncode != 0 or not AGE_KEY.is_file() or AGE_KEY.stat().st_mode & 0o777 != 0o600:
        raise Failure(f"init exit {init.returncode}, {init.stderr.strip()!r}, no 0600 {AGE_KEY}")
    identity = AGE_KEY.read_text(encoding="utf-8").strip()
    if identity in init.stdout + init.stderr:
        raise Failure("init printed the age identity")
    log = work / "replicate.log"
    env = {**os.environ, **UNIT_ENV, "PATH": path, **extra}
    with log.open("wb") as out:
        replicate = subprocess.Popen([str(BINARY), "replicate"], stdout=out,
                                     stderr=subprocess.STDOUT, env=env)
    stamper = Stamper(list(dbs.values()))
    try:
        time.sleep(2 * SYNC_S)
        if replicate.poll() is not None:
            raise Failure(f"replicate exited {replicate.returncode}: "
                          f"{log.read_text(errors='replace')[-2000:]}")
        mode = LITESTREAM_CONFIG.stat().st_mode & 0o777
        if mode != 0o600 or identity in LITESTREAM_CONFIG.read_text(encoding="utf-8"):
            raise Failure(f"{LITESTREAM_CONFIG} has mode {mode:o} or holds the identity")
        stamper.start()
        time.sleep(WRITE_S / 2)
        middle = datetime.now(timezone.utc)
        time.sleep(WRITE_S / 2)
        stamper.halt()
        stopped = time.time()
        if stamper.error:
            raise Failure(f"the writer failed: {stamper.error}")
        time.sleep(3 * SYNC_S)
        at = middle.isoformat(timespec="microseconds").replace("+00:00", "Z")
        counts = []
        for key, db in dbs.items():
            live = stamps(db)
            latest_out = work / "restored" / f"{key}.latest"
            middle_out = work / "restored" / f"{key}.middle"
            replica_restore(db, latest_out, path, extra)
            replica_restore(db, middle_out, path, extra, at)
            latest = {row[0] for row in stamps(latest_out)}
            wanted = {n for n, stamp in live if stamp <= stopped - SYNC_S}
            if not wanted or not wanted <= latest:
                raise Failure(f"{key}: the latest restore lacks {len(wanted - latest)} of the "
                              f"{len(wanted)} rows committed {SYNC_S}s before the stop")
            early = stamps(middle_out)
            late = [n for n, stamp in early if stamp > middle.timestamp()]
            if not early or late:
                raise Failure(f"{key}: the restore at {at} holds {len(early)} rows, "
                              f"{len(late)} of them after it")
            counts.append(f"{key} {len(latest)}/{len(live)} latest, {len(early)} at {at}")
    finally:
        stamper.halt()
        replicate.terminate()
        try:
            replicate.wait(timeout=30)
        except subprocess.TimeoutExpired:
            replicate.kill()
            replicate.wait(timeout=30)
    return (f"litestream v{LITESTREAM_VERSION} sha256 ok; {'; '.join(counts)}; "
            "integrity_check ok")


FRESH_FOLD = "fresh host restore"
# The rows copy's check (ADR-0118 section 7.5): the hive's cards and its append-only journal.
HIVE_CARDS = 2_000
HIVE_EVENTS = 400_000
# The second run adds 0.5 % of the journal's rows and changes 0.5 % of the cards; restic must store
# at most this share of the rows copy's bytes again.
HIVE_ADDED_MAX = 0.15
# The repository standing in for the bucket's: `r2` is the stash's, and backup.toml may not name it.
BUCKET_REPO = "bucket"


def host_env(home: Path, bindir: Path) -> dict[str, str]:
    """The environment of one synthetic host's account at ``home``, Litestream in ``bindir``."""
    env = {k: v for k, v in os.environ.items() if k != "PASEKA_CONFIG"}
    env.update(HOME=str(home), XDG_CONFIG_HOME=str(home / ".config"),
               XDG_STATE_HOME=str(home / ".local/state"), XDG_CACHE_HOME=str(home / ".cache"),
               PATH=f"{bindir}:{os.environ['PATH']}")
    return env


def on_host(env: dict[str, str], *args: str) -> str:
    """The binary's stdout of ``args`` on the host of ``env``; a Failure unless it exits 0."""
    done = subprocess.run([str(BINARY), *args], capture_output=True, text=True, check=False,
                          timeout=TIMEOUT, env=env)
    if done.returncode != 0:
        raise Failure(f"paseka-backup {' '.join(args)} on {env['HOME']}: exit {done.returncode}: "
                      f"{done.stdout.strip()[-500:]} {done.stderr.strip()[-500:]}")
    return done.stdout


def start_replicator(env: dict[str, str], log: Path) -> subprocess.Popen:
    """``paseka-backup replicate`` on the host of ``env``, still running after two sync intervals."""
    with log.open("wb") as out:
        replicator = subprocess.Popen([str(BINARY), "replicate"], stdout=out,
                                      stderr=subprocess.STDOUT, env=env)
    time.sleep(2 * SYNC_S)
    if replicator.poll() is not None:
        raise Failure(f"replicate on {env['HOME']} exited {replicator.returncode}: "
                      f"{log.read_text(errors='replace')[-2000:]}")
    return replicator


def stop(replicator: subprocess.Popen | None) -> None:
    if replicator is None or replicator.poll() is not None:
        return
    replicator.terminate()
    try:
        replicator.wait(timeout=30)
    except subprocess.TimeoutExpired:
        replicator.kill()
        replicator.wait(timeout=30)


def core_files(home: Path, skipped: set[Path]) -> dict[Path, tuple[bytes, int]]:
    """Every file of the core's directories under ``home`` with its bytes and mode, but
    ``skipped`` and what lies under it."""
    found = {}
    for root in (home / ".local/state/paseka", home / ".config/paseka",
                 home / ".local/share/paseka"):
        for path in root.rglob("*"):
            if path.is_file() and not any(s == path or s in path.parents for s in skipped):
                found[path] = (path.read_bytes(), path.stat().st_mode & 0o7777)
    return found


def old_host(home: Path, bucket: Path) -> tuple[dict[str, Path], Path, Path]:
    """Host A's account: plain files, a rollback journal database, the core's three WAL
    databases named by ``paseka.toml``, and a ``backup.toml`` with one repository and the replica
    directory in ``bucket`` and replication on. Returns the databases, the other one and the
    password file."""
    state, config = home / ".local/state/paseka", home / ".config/paseka"
    for path, content in ((state / "engine/memory.md", b"# Synthetic memory\n" * 50),
                          (state / "telegram/attachments/photo.bin", os.urandom(65536)),
                          (config / "SOUL.md", b"# Synthetic soul\n"),
                          (home / ".local/share/paseka/models/model.bin", os.urandom(8192))):
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        path.write_bytes(content)
        path.chmod(0o600)
    inbox = state / "inbox/inbox.sqlite3"
    database(inbox, wal=False, rows=INBOX_ROWS)
    dbs = {key: state / table / f"{name}.sqlite3" for key, table, name in REPLICATED}
    for path in dbs.values():
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        conn = sqlite3.connect(path, isolation_level=None)
        conn.execute("PRAGMA journal_mode = WAL")
        conn.execute("CREATE TABLE stamps (id INTEGER PRIMARY KEY, at REAL NOT NULL)")
        conn.close()
    (config / "paseka.toml").write_text(
        "# Synthetic paseka.toml of the fresh host check.\n" + "".join(
            f'[{table}]\n{name} = "{dbs[key]}"\n\n' for key, table, name in REPLICATED),
        encoding="utf-8")
    (config / "backup.toml").write_text(
        "# Synthetic config of the fresh host check: the bucket is a local directory.\n"
        f'[[repository]]\nname = "{BUCKET_REPO}"\nurl = "{bucket / "restic"}"\n\n'
        f'[replication]\nenabled = true\nsync_interval = "{SYNC_S}s"\n'
        f'dir = "{bucket / "litestream"}"\n', encoding="utf-8")
    (config / "backup.toml").chmod(0o600)
    return dbs, inbox, home / ".local/share/paseka-backup/password"


def skipped_files(dbs: dict[str, Path], inbox: Path) -> set[Path]:
    """The live files of the databases and Litestream's shadow directories."""
    paths = {Path(f"{db}{suffix}") for db in dbs.values() for suffix in ("", "-wal", "-shm")}
    paths |= {db.with_name(f".{db.name}-litestream") for db in dbs.values()}
    return paths | {inbox, Path(f"{inbox}-journal")}


def keep(src: Path, dest: Path) -> None:
    """Copies ``src`` to ``dest`` with mode 0600 in a 0700 directory, as the runbook installs it."""
    dest.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    shutil.copyfile(src, dest)
    dest.chmod(0o600)


def move_into_place(restore_dir: Path, paths: list[Path], stamp: str) -> None:
    """``docs/runbooks/backup-restore.md`` part 6: each path's current file and its database
    suffixes kept aside, the restored one moved in."""
    for path in paths:
        for suffix in ("", "-wal", "-shm", "-journal"):
            current = Path(f"{path}{suffix}")
            if current.exists():
                current.rename(f"{current}.before-restore-{stamp}")
        # A synthetic home lacks the parents the bootstrap makes on a real host.
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        (restore_dir / path.relative_to("/")).rename(path)


def fresh_host(work: Path) -> str:
    """The runbook ``docs/runbooks/fresh-host-restore.md`` from A's backup to B's databases."""
    base = work / "fresh-host"
    home, bucket, kept = base / "home", base / "bucket", base / "kept"
    base.mkdir(mode=0o700)
    bindir = litestream_unpack(base, base / "litestream-bin").parent
    env = host_env(home, bindir)
    dbs, inbox, key = old_host(home, bucket)
    age_key = key.with_name("age-identity")
    skipped = skipped_files(dbs, inbox)
    replicator = stamper = None
    try:
        on_host(env, "init")
        replicator = start_replicator(env, base / "replicate-a.log")
        stamper = Stamper(list(dbs.values()))
        stamper.start()
        time.sleep(WRITE_S / 2)
        on_host(env, "backup")
        snapshot_end = time.time()
        expected = core_files(home, skipped)
        time.sleep(WRITE_S / 2)
        stamper.halt()
        if stamper.error:
            raise Failure(f"the writer failed: {stamper.error}")
        time.sleep(3 * SYNC_S)
        stopped = time.time()
        stop(replicator)
        live = {name: stamps(db) for name, db in dbs.items()}
    finally:
        if stamper is not None:
            stamper.halt()
        stop(replicator)
    # Step 1: what is kept off the host.
    for src in (key, age_key, home / ".config/paseka/backup.toml"):
        keep(src, kept / src.name)
    home.rename(base / "host-a")
    # Step 2: the new host's fresh home at the same path with the kept password and config.
    home.mkdir(mode=0o700)
    keep(kept / key.name, key)
    keep(kept / "backup.toml", home / ".config/paseka/backup.toml")
    # Step 5: the old host's last snapshot restored and moved into place.
    on_host(env, "snapshots", BUCKET_REPO)
    found = json.loads(subprocess.run(
        ["restic", "--repo", str(bucket / "restic"), "--password-file", str(key), "--no-cache",
         "snapshots", "--json", "--host", "paseka", "--tag", "nightly"],
        capture_output=True, text=True, check=True, timeout=60).stdout)
    if len(found) != 1:
        raise Failure(f"the bucket holds {len(found)} nightly snapshots of host paseka, not 1")
    snapshot = found[0]
    restore_dir = home / "paseka-restore"
    out = on_host(env, "restore", BUCKET_REPO, str(restore_dir), snapshot["id"])
    has(out.splitlines(), "restore: 1 of 1 databases moved and checked",
        f"restore {BUCKET_REPO}: snapshot {snapshot['id']} into {restore_dir}, 0 failures")
    # The replica directory is in the snapshot only because a directory stands in for R2.
    left = (home / ".cache/paseka-backup/spool", bucket / "litestream")
    paths = [Path(p) for p in snapshot["paths"]
             if not any(Path(p) == d or d in Path(p).parents for d in left)]
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    move_into_place(restore_dir, paths, stamp)
    # Step 6: the age key, then each database of plan restored beside its path and moved in.
    keep(kept / age_key.name, age_key)
    planned = [Path(line.split()[2]) for line in on_host(env, "plan").splitlines()
               if line.startswith("replicated ")]
    if sorted(planned) != sorted(dbs.values()):
        raise Failure(f"plan on B lists {planned}, not {sorted(dbs.values())}")
    for db in planned:
        output = Path(f"{db}.replica-restore")
        db.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        has(on_host(env, "replica-restore", str(db), str(output)).splitlines(),
            f"replica-restore: {db} -> {output} (latest): integrity_check ok")
        for current in (db, Path(f"{db}-wal"), Path(f"{db}-shm"),
                        db.with_name(f".{db.name}-litestream")):
            if current.exists():
                current.rename(f"{current}.before-restore-{stamp}")
        output.rename(db)
        # Litestream applies the WAL to OUTPUT.tmp, checkpoints it and renames only the database,
        # leaving that file's emptied -wal and its -shm behind.
        left = Path(f"{output}.tmp-wal")
        if left.exists() and left.stat().st_size != 0:
            raise Failure(f"{left} holds {left.stat().st_size} bytes after the restore")
        for suffix in ("-wal", "-shm"):
            Path(f"{output}.tmp{suffix}").unlink(missing_ok=True)
    got = core_files(home, skipped)
    if got != expected:
        differ = sorted(str(p) for p in set(got) ^ set(expected)
                        | {p for p in set(got) & set(expected) if got[p] != expected[p]})
        raise Failure(f"B's files differ from A's snapshot: {differ}")
    inbox_rows = len(rows_of(inbox))
    if inbox_rows != INBOX_ROWS:
        raise Failure(f"B's {inbox.name} holds {inbox_rows} rows, not {INBOX_ROWS}")
    counts = []
    for name, db in dbs.items():
        restored = {n for n, _ in stamps(db)}
        wanted = {n for n, at in live[name] if at <= stopped - SYNC_S}
        after = {n for n, at in live[name] if at > snapshot_end}
        if not wanted or not wanted <= restored:
            raise Failure(f"{name}: B lacks {len(wanted - restored)} of the {len(wanted)} rows "
                          f"committed {SYNC_S}s before A's replicator stopped")
        if not after or not after <= restored:
            raise Failure(f"{name}: B lacks {len(after - restored)} of the {len(after)} rows "
                          "written after the snapshot")
        counts.append(f"{name} {len(restored)}/{len(live[name])} rows, {len(after)} after the "
                      "snapshot")
    # Step 7: B's replicator starts on the restored databases.
    stop(start_replicator(env, base / "replicate-b.log"))
    return (f"snapshot {snapshot['id'][:8]} of A restored on B: {len(got)} files equal to A's, "
            f"{inbox.name} {inbox_rows} rows; {'; '.join(counts)}, every row committed {SYNC_S}s "
            "before A's replicator stopped; B's replicator runs on them")


def hive_store(db: Path) -> None:
    """The hive's store as the rows check models it: cards whose status changes, an append-only
    journal of events with an index on a column that is not in insert order, in WAL mode."""
    db.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    conn = sqlite3.connect(db, isolation_level=None)
    conn.execute("PRAGMA journal_mode = WAL")
    conn.executescript(
        "CREATE TABLE cards (id INTEGER PRIMARY KEY, title TEXT NOT NULL, status TEXT NOT NULL);\n"
        "CREATE TABLE events (id INTEGER PRIMARY KEY, card INTEGER NOT NULL, body TEXT NOT NULL);\n"
        "CREATE INDEX events_card ON events (card, id);\n")
    conn.execute("BEGIN")
    conn.executemany("INSERT INTO cards VALUES (?, ?, 'open')",
                     ((n, payload(n)) for n in range(1, HIVE_CARDS + 1)))
    conn.executemany("INSERT INTO events VALUES (?, ?, ?)",
                     ((n, n * 7919 % HIVE_CARDS + 1, payload(n)) for n in range(1, HIVE_EVENTS + 1)))
    conn.execute("COMMIT")
    conn.close()


def hive_rows(db: Path) -> tuple[int, int, list[tuple]]:
    """The journal's row count and largest id, and every card."""
    conn = sqlite3.connect(db)
    try:
        count, last = conn.execute("SELECT count(*), max(id) FROM events").fetchone()
        return count, last, conn.execute("SELECT * FROM cards ORDER BY id").fetchall()
    finally:
        conn.close()


def rows_increment(work: Path) -> str:
    """The core's manifest takes the hive of ``hive.toml``: its store as a rows copy, its
    workspaces without their build output and not walked for databases. A second run after the
    journal grew by 0.5 % and 0.5 % of the cards changed stores a small share of the copy, and
    ``restore`` rebuilds the store with every row and ``integrity_check``. That run is over a
    1 MiB budget and warns a synthetic owner inbox (ADR-0176)."""
    base = work / "rows-host"
    home, repo = base / "home", base / "repo"
    home.mkdir(mode=0o700, parents=True)
    env = host_env(home, base)
    state = home / ".local/state/paseka/hive"
    db, workspaces = state / "hive.db", state / "workspaces"
    hive_store(db)
    database(workspaces / "card-1/app.sqlite3", False, SMALL_ROWS)
    (workspaces / "card-1/target").mkdir()
    (workspaces / "card-1/target/build.bin").write_bytes(os.urandom(1 << 20))
    config = home / ".config/paseka"
    config.mkdir(mode=0o700, parents=True)
    (config / "hive.toml").write_text(
        "# Synthetic hive config of the rows check.\n"
        f'db = "{db}"\nworkspaces = "{workspaces}"\n\n[delivery]\nmode = "paseka"\n',
        encoding="utf-8")
    (config / "backup.toml").write_text(
        f'[[repository]]\nname = "local"\nurl = "{repo}"\n', encoding="utf-8")
    copy = home / ".cache/paseka-backup/spool/hive/hive.db.sql"
    plan = on_host(env, "plan").splitlines()
    has(plan, f"sqlite hive {db} -> {copy} (rows)", f"dir hive {workspaces}",
        f"  exclude {workspaces}/**/target")
    walked = [line for line in plan if "sqlite found" in line and str(workspaces) in line]
    if walked:
        raise Failure(f"plan walked the hive's workspaces for databases: {walked}")
    on_host(env, "init")
    first = on_host(env, "backup").splitlines()
    has(first, f"copied {db} -> {copy} (rows, ")
    size = copy.stat().st_size
    conn = sqlite3.connect(db, isolation_level=None)
    conn.execute("BEGIN")
    grown = HIVE_EVENTS // 200
    conn.executemany("INSERT INTO events VALUES (?, ?, ?)",
                     ((n, n * 7919 % HIVE_CARDS + 1, payload(n))
                      for n in range(HIVE_EVENTS + 1, HIVE_EVENTS + grown + 1)))
    changed = HIVE_CARDS // 200
    conn.executemany("UPDATE cards SET status = 'done' WHERE id = ?",
                     ((n * HIVE_CARDS // changed + 1,) for n in range(changed)))
    conn.execute("COMMIT")
    conn.close()
    inbox, key, sock = base / "inbox", os.urandom(32), base / "inbox.sock"
    inbox.mkdir(mode=0o700)
    (inbox / "producer.key").write_bytes(key)
    (inbox / "producer.key").chmod(0o600)
    (config / "paseka.toml").write_text(
        f'[inbox]\nroot = "{inbox}"\nsocket = "{sock}"\n', encoding="utf-8")
    (config / "backup.toml").write_text(
        f'[[repository]]\nname = "local"\nurl = "{repo}"\n\n[budget]\nmax_added_packed = 1\n',
        encoding="utf-8")
    fake = FakeInbox(sock)
    fake.start()
    second = on_host(env, "backup").splitlines()
    fake.join(timeout=TIMEOUT)
    warned = budget_warning(second, fake, key, copy)
    has(second, f"copied {db} -> {copy} (rows, ")
    summary = [line for line in second
               if line.startswith("backup local: ") and "data_added=" in line]
    added = re.search(r" data_added=(\d+) ", summary[-1] if summary else "")
    if added is None:
        raise Failure(f"the second run printed no summary with data_added: {second[-5:]}")
    share = int(added[1]) / copy.stat().st_size
    if share > HIVE_ADDED_MAX:
        raise Failure(f"the second run stored {added[1]} bytes, {share:.1%} of the "
                      f"{copy.stat().st_size} byte rows copy, above {HIVE_ADDED_MAX:.0%}")
    target = base / "restore"
    restored = on_host(env, "restore", "local", str(target)).splitlines()
    rebuilt = target / db.relative_to("/")
    spooled = target / copy.relative_to("/")
    has(restored, f"rebuilt {spooled} -> {rebuilt}: integrity_check ok")
    if hive_rows(rebuilt) != hive_rows(db):
        raise Failure(f"the rebuilt store {rebuilt} differs from {db}: "
                      f"{hive_rows(rebuilt)[:2]} against {hive_rows(db)[:2]}")
    return (f"the first rows copy of {HIVE_CARDS} cards and {HIVE_EVENTS} events was {size} "
            f"bytes; after {grown} events and {changed} cards the second run stored {added[1]} "
            f"bytes, {share:.1%} of its {copy.stat().st_size}; restore rebuilt it with every row "
            f"and integrity_check ok; the workspaces' build output excluded and not walked; over a "
            f"1 MiB budget it sent {warned}, led by the rows copy")


def cleanup() -> None:
    for path in (ENV_FILE, BACKUP_TOML, MANIFEST_DIR / "round-trip.toml",
                 MANIFEST_DIR / "host-states.toml", DROPIN, CLIENT_DROPIN):
        path.unlink(missing_ok=True)
    for path in (MANIFEST_DIR, DROPIN_DIR):
        if path.exists():
            path.rmdir()
    systemctl("daemon-reload")
    for path in (BACKUP_DIR, CACHE):
        shutil.rmtree(path, ignore_errors=True)


def round_trip(notices: Notices, work: Path) -> bool:
    dirs, files, dbs = synthetic(work)
    configure(dirs, dbs["sessions"])
    ok = notices.check(FOLD, "drop-in from plan", lambda: paths_dropin(dbs))
    ok = ok and notices.check(FOLD, "unit properties", lambda: unit_properties(dbs))
    seen: dict = {}
    writer = Writer(dbs["garden"])
    writer.start()
    try:
        ok = ok and notices.check(FOLD, "first run", lambda: first_run(writer, dirs, dbs, seen))
    finally:
        writer.halt()
    ok = ok and notices.check(FOLD, "keep tag", lambda: tagged(seen))
    ok = ok and notices.check(FOLD, "restore", lambda: restored(work, dirs, files, dbs, seen))
    ok = ok and notices.check(FOLD, "restore-test", lambda: restore_test(work, dirs))
    ok = ok and notices.check(FOLD, "keep tag apart from grouping", lambda: same_tags(work, seen))
    ok = ok and notices.check(FOLD, "second run", lambda: second_run(dbs, seen))
    ok = ok and notices.check(FOLD, "third run", lambda: third_run(dbs, seen))
    ok = notices.check(FOLD, "no restic", lambda: without_restic(work)) and ok
    ok = notices.check(FOLD, "restore refused", lambda: restore_refused(work)) and ok
    ok = notices.check(FOLD, "backup.env refused", refused_env) and ok
    ok = notices.check(FOLD, "rows copy increment", lambda: rows_increment(work)) and ok
    ok = notices.check(FOLD, "replication", lambda: replication(work)) and ok
    return notices.check(FRESH_FOLD, "fresh host", lambda: fresh_host(work)) and ok


def root(*command: str) -> str:
    """``command`` as root; its stdout."""
    done = subprocess.run(["sudo", "-n", *command], capture_output=True, text=True, check=False,
                          timeout=60)
    if done.returncode != 0:
        raise Failure(f"sudo {' '.join(command)}: exit {done.returncode}: {done.stderr.strip()}")
    return done.stdout


def restrict_userns(value: str) -> subprocess.CompletedProcess:
    return subprocess.run(["sudo", "-n", "sysctl", "-w", f"{USERNS}={value}"],
                          capture_output=True, text=True, check=False, timeout=30)


def host_preconditions(release: Path, seen: dict) -> str:
    """The round trip's preconditions, no ``paseka-priv`` installed as root yet, and the
    release's ``paseka-priv``; keeps the sysctl's value in ``seen`` to set it back."""
    versions = preconditions()
    for path in (PRIV_UNIT_FILE, PRIV_BINARY, PRIV_ETC, PRIV_LOGS):
        if path.exists():
            raise Failure(f"{path} exists; the check installs paseka-priv itself")
    if not os.access(release / "paseka-priv", os.X_OK):
        raise Failure(f"{release / 'paseka-priv'} is not an executable")
    seen["found"] = root("sysctl", "-n", USERNS).strip()
    return f"{versions}; {USERNS} = {seen['found']}"


def install_priv(work: Path, release: Path, seen: dict) -> str:
    """``paseka-priv.service`` as root with the release's binary and a policy that allows this
    account one ``stdout = "caller"`` command printing ``OUTPUT_BYTES`` synthetic bytes."""
    output = work / "synthetic.bin"
    data = os.urandom(OUTPUT_BYTES)
    output.write_bytes(data)
    seen["sha256"] = hashlib.sha256(data).hexdigest()
    policy = work / "priv.toml"
    policy.write_text(
        "# Synthetic policy of the backup's host-state check.\n"
        f"allowed_uids = [{os.getuid()}]\n\n"
        f'[[command]]\nid = "{PRIV_ID}"\nargv = ["/usr/bin/cat", "{PRIV_OUTPUT}"]\n'
        'timeout_s = 120\nstdout = "caller"\n', encoding="ascii")
    owned = ("-o", "root", "-g", "root")
    root("install", "-d", "-m", "0755", *owned, str(PRIV_ETC), str(PRIV_BINARY.parent))
    for source, dest, mode in (
        (release / "paseka-priv", PRIV_BINARY, "0755"), (policy, PRIV_POLICY, "0644"),
        (output, PRIV_OUTPUT, "0644"),
        (ROOT / "deploy/systemd/system" / PRIV_UNIT, PRIV_UNIT_FILE, "0644"),
    ):
        root("install", "-m", mode, *owned, str(source), str(dest))
    root("systemctl", "daemon-reload")
    root("systemctl", "start", PRIV_UNIT)
    deadline = time.monotonic() + 10
    while not PRIV_SOCKET.is_socket():
        if time.monotonic() > deadline:
            raise Failure(f"{PRIV_UNIT} bound no {PRIV_SOCKET}: {journal('-u', PRIV_UNIT)[-5:]}")
        time.sleep(0.2)
    listed = subprocess.run([str(PRIV_BINARY), "list"], capture_output=True, text=True,
                            check=False, timeout=30)
    if listed.returncode != 0 or listed.stdout != f"paseka-priv run {PRIV_ID}\n":
        raise Failure(f"paseka-priv list: exit {listed.returncode}: {listed.stdout!r} "
                      f"{listed.stderr!r}")
    return (f"{PRIV_UNIT} active on {PRIV_SOCKET} with one command {PRIV_ID}, stdout caller, "
            f"/usr/bin/cat of {OUTPUT_BYTES} synthetic bytes, for uid {os.getuid()}")


def configure_host_states() -> None:
    """``backup.toml`` without the core's manifest, and a manifest of two command states: the
    root output through ``paseka-priv run``, and the namespaces the run's children are in."""
    BACKUP_TOML.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    BACKUP_TOML.write_text("# Synthetic config of the backup's host-state check.\n"
                           "[backup]\ncore = false\n", encoding="utf-8")
    MANIFEST_DIR.mkdir(mode=0o700)
    (MANIFEST_DIR / "host-states.toml").write_text(
        "# Synthetic module manifest of the backup's host-state check.\n"
        f'[[state]]\nmodule = "{HOST_MODULE}"\npath = "{PRIV_OUTPUT}"\nkind = "command"\n'
        f'name = "{Path(OUTPUT_STATE).name}"\nmax_mb = 32\n'
        f'argv = ["{PRIV_BINARY}", "run", "{PRIV_ID}"]\n\n'
        f'[[state]]\nmodule = "{HOST_MODULE}"\npath = "/proc/self/ns"\nkind = "command"\n'
        f'name = "{Path(NAMESPACES_STATE).name}"\nmax_mb = 1\n'
        'argv = ["/usr/bin/readlink", "/proc/self/ns/mnt", "/proc/self/ns/user"]\n',
        encoding="utf-8")


def audit_lines() -> int:
    return len(root("cat", str(PRIV_LOGS / "audit.jsonl")).splitlines())


def namespaces() -> tuple[list[str], list[str]]:
    """The mount and user namespaces the run's children were in, and the user manager's."""
    manager = show(f"user@{os.getuid()}.service", "MainPID", system=True)["MainPID"]
    own = root("readlink", f"/proc/{manager}/ns/mnt", f"/proc/{manager}/ns/user").split()
    return (SPOOL / NAMESPACES_STATE).read_text(encoding="utf-8").split(), own


def host_run(dropin: bool, status: str) -> tuple[list[str], int]:
    """One start with or without the clients' drop-in, which must end in exit ``status``; the
    run's journal lines and the audit lines it added."""
    if dropin:
        DROPIN_DIR.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(CLIENT_SOURCE, CLIENT_DROPIN)
    else:
        CLIENT_DROPIN.unlink(missing_ok=True)
    reload = systemctl("daemon-reload")
    if reload.returncode != 0:
        raise Failure(f"systemctl --user daemon-reload: {reload.stderr.strip()}")
    audited = audit_lines()
    cursor = journal_cursor()
    done = systemctl("start", UNIT)
    state = show(UNIT, "Result", "ExecMainStatus")
    systemctl("reset-failed", UNIT)
    result = "success" if status == "0" else "exit-code"
    if (done.returncode == 0) != (status == "0") or state != {"Result": result,
                                                             "ExecMainStatus": status}:
        raise Failure(f"systemctl --user start {UNIT}: exit {done.returncode}; {state}, not "
                      f"Result={result} with exit {status}; journal: {journal_cause(UNIT)}")
    return unit_lines(cursor, "done in "), audit_lines() - audited


def output_whole(seen: dict) -> str:
    """The spool file of the root output holds the synthetic bytes."""
    got = hashlib.sha256((SPOOL / OUTPUT_STATE).read_bytes()).hexdigest()
    if got != seen["sha256"]:
        raise Failure(f"{SPOOL / OUTPUT_STATE} has sha256 {got}, not {seen['sha256']}")
    return f"{SPOOL / OUTPUT_STATE} holds the {OUTPUT_BYTES} bytes (sha256 {got[:12]})"


def output_line(lines: list[str]) -> None:
    has(lines, f"command {OUTPUT_STATE} -> {SPOOL / OUTPUT_STATE}: {OUTPUT_BYTES} B ")


def restricted_with_dropin(seen: dict, sysctl: str) -> str:
    """Under the restriction the drop-in takes the unit out of a user namespace and the client
    reaches the socket."""
    lines, audited = host_run(dropin=True, status="0")
    output_line(lines)
    final_line(lines)
    whole = output_whole(seen)
    inside, manager = namespaces()
    if inside != manager:
        raise Failure(f"with {CLIENT_DROPIN.name} the run's children are in {inside}, not the "
                      f"user manager's {manager}")
    if audited != 1:
        raise Failure(f"{audited} audit lines of paseka-priv for the run's one call")
    return (f"{sysctl}, {CLIENT_DROPIN.name} the bytes of {CLIENT_SOURCE.name}: Result=success; "
            f"{whole}; the run's children in the user manager's namespaces {manager}; one audit "
            "line")


def restricted_without_dropin(seen: dict, sysctl: str) -> str:
    """Under the restriction without the drop-in the client's connect is refused in the unit's
    user namespace: the state fails with the refusal in its line and keeps its previous output;
    the daemon sees no call."""
    cursor = journal_cursor()
    lines, audited = host_run(dropin=False, status="1")
    prefix = f"command {OUTPUT_STATE} stderr: paseka-priv: daemon unavailable at {PRIV_SOCKET}: "
    refusal = [line for line in lines if line.startswith(prefix)]
    if len(refusal) != 1 or "Permission denied" not in refusal[0]:
        raise Failure(f"no one line {prefix!r} with Permission denied: {lines[-10:]}")
    failed = f"paseka-backup: command: {OUTPUT_STATE}: exited 69; the previous output is kept"
    has(lines, failed)
    final = [line for line in lines if line.startswith("done in ")][-1]
    if ", 1 failures," not in final:
        raise Failure(f"the run's final line does not count the one failure: {final!r}")
    whole = output_whole(seen)
    if audited != 0:
        raise Failure(f"{audited} audit lines of paseka-priv for a refused connect")
    denied = [line for line in journal("-k", f"--after-cursor={cursor}")
              if 'apparmor="DENIED"' in line and 'operation="connect"' in line]
    kernel = denied[-1] if denied else "no AppArmor connect line in the kernel journal"
    inside, _ = namespaces()
    return (f"{sysctl}, no drop-in: Result=exit-code; {refusal[0]}; {failed}; {whole}; no audit "
            f"line; the run's children in {inside}; kernel: {kernel}")


def unrestricted_without_dropin(seen: dict, sysctl: str) -> str:
    """Without the restriction the unit runs in its own mount namespace and connects by path."""
    (SPOOL / OUTPUT_STATE).unlink()
    lines, audited = host_run(dropin=False, status="0")
    output_line(lines)
    final_line(lines)
    whole = output_whole(seen)
    inside, manager = namespaces()
    if inside[0] == manager[0]:
        raise Failure(f"the run's children are in the user manager's mount namespace {inside[0]}")
    if audited != 1:
        raise Failure(f"{audited} audit lines of paseka-priv for the run's one call")
    return (f"{sysctl}, no drop-in: Result=success; {whole}; the run's children in {inside}, "
            f"the user manager in {manager}; one audit line")


def host_states(notices: Notices, work: Path, release: Path, seen: dict) -> bool:
    if not notices.check(HOST_FOLD, "paseka-priv as root",
                         lambda: install_priv(work, release, seen)):
        return False
    configure_host_states()
    ok = True
    restricted = restrict_userns("1")
    said = (restricted.stdout + restricted.stderr).strip()
    if restricted.returncode != 0:
        notices.add(HOST_FOLD, f"{USERNS}=1 refused",
                    f"sudo sysctl -w {USERNS}=1: exit {restricted.returncode}: {said}; the "
                    "restricted host state is not checked on this runner")
    else:
        ok = notices.check(HOST_FOLD, "restricted, with the drop-in",
                           lambda: restricted_with_dropin(seen, said))
        ok = notices.check(HOST_FOLD, "restricted, without the drop-in",
                           lambda: restricted_without_dropin(seen, said)) and ok
    unrestricted = restrict_userns("0")
    if unrestricted.returncode != 0:
        raise Failure(f"sudo sysctl -w {USERNS}=0: exit {unrestricted.returncode}: "
                      f"{unrestricted.stderr.strip()}")
    said = unrestricted.stdout.strip()
    return notices.check(HOST_FOLD, "unrestricted, without the drop-in",
                         lambda: unrestricted_without_dropin(seen, said)) and ok


def remove_priv() -> None:
    subprocess.run(["sudo", "-n", "systemctl", "stop", PRIV_UNIT], capture_output=True,
                   check=False, timeout=60)
    subprocess.run(["sudo", "-n", "rm", "-rf", str(PRIV_UNIT_FILE), str(PRIV_BINARY),
                    str(PRIV_ETC), str(PRIV_LOGS)], capture_output=True, check=False, timeout=60)
    subprocess.run(["sudo", "-n", "rmdir", "--ignore-fail-on-non-empty", str(PRIV_BINARY.parent)],
                   capture_output=True, check=False, timeout=60)
    subprocess.run(["sudo", "-n", "systemctl", "daemon-reload"], capture_output=True,
                   check=False, timeout=60)


def run_round_trip(work: Path) -> bool:
    notices = Notices()
    ok = notices.check(FOLD, "preconditions", preconditions)
    if ok:
        try:
            ok = round_trip(notices, work)
        except (Failure, OSError, subprocess.SubprocessError, sqlite3.Error) as e:
            annotate("error", "backup setup", str(e))
            ok = False
        finally:
            cleanup()
    notices.write()
    return ok


def run_host_states(work: Path, release: Path) -> bool:
    notices = Notices()
    seen: dict = {}
    ok = notices.check(HOST_FOLD, "preconditions", lambda: host_preconditions(release, seen))
    if ok:
        try:
            ok = host_states(notices, work, release, seen)
        except (Failure, OSError, subprocess.SubprocessError) as e:
            annotate("error", "backup host states setup", str(e))
            ok = False
        finally:
            restrict_userns(seen["found"])
            remove_priv()
            cleanup()
    notices.write()
    return ok


def main(argv: list[str]) -> int:
    if argv[1:2] == ["round-trip"] and len(argv) == 3:
        return 0 if run_round_trip(Path(argv[2]).resolve()) else 1
    if argv[1:2] == ["host-states"] and len(argv) == 4:
        return 0 if run_host_states(Path(argv[2]).resolve(), Path(argv[3]).resolve()) else 1
    print("usage: python3 ci/backup_run.py round-trip WORKDIR\n"
          "       python3 ci/backup_run.py host-states WORKDIR RELEASE_DIR", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
