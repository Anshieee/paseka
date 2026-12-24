"""Driver of the `paseka-priv` budgets (ADR-0073) on the static musl release binary.

``python3 ci/priv_run.py PASEKA_PRIV WORKDIR`` is the `paseka-priv` section of ``ci/budgets.sh``: it
starts ``paseka-priv serve`` as the runner's user on a policy of WORKDIR that allows its uid
``/bin/echo``, a ``/usr/bin/head`` of ``CAPTURE_BYTES`` of a synthetic file of ``CALLER_BYTES``
captured with the default ``max_output_bytes``, and a ``stdout = "caller"`` ``/bin/cat`` of that
file, sends ``CALLS`` requests alternating ``run`` and ``list`` over the socket, runs the captured
command ``CAPTURES`` times and checks the ``CAPTURE_KEPT`` bytes kept, then runs the client
``paseka-priv run`` of the ``cat`` command into a pipe and checks the bytes it reads against the
file, checks one audit line per call, the last one ``"stdout":"caller"``, then reads the voluntary
context switches of all threads of ``serve`` over ``IDLE_SECONDS`` and its VmHWM (ADR-0118
section 12.1). It does so in ``ROUNDS`` rounds, each a fresh process, idle in the last one only, and
reports the lowest VmHWM: the same calls on the same binary peak up to 300 kB apart on CI. It
prints one ``<name> <value>`` line per measurement.
"""

from __future__ import annotations

import hashlib
import json
import os
import select
import socket
import subprocess
import sys
import time
from pathlib import Path

from inbox_load import Failure, proc_field, stop, thread_switches

CALLS = 200
ROUNDS = 5
CALLER_BYTES = 64 << 20
CAPTURES = 4
CAPTURE_BYTES = 1 << 20
CAPTURE_KEPT = 256 << 10
CALLER_TIMEOUT = 60.0
IDLE_SECONDS = 10
SETTLE_SECONDS = 1.0
READY = b"paseka-priv: ready: "
READY_TIMEOUT = 10.0


def request(path: str, body: dict) -> bytes:
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
        conn.settimeout(10)
        conn.connect(path)
        conn.sendall(json.dumps(body).encode() + b"\n")
        reply = b""
        while chunk := conn.recv(65536):
            reply += chunk
    return reply


def synthetic(path: Path) -> str:
    """Writes ``CALLER_BYTES`` random bytes to ``path``; their sha256."""
    digest = hashlib.sha256()
    with path.open("wb") as f:
        for _ in range(CALLER_BYTES >> 20):
            chunk = os.urandom(1 << 20)
            digest.update(chunk)
            f.write(chunk)
    return digest.hexdigest()


def captured_call(sock: Path, expected: bytes) -> None:
    """Runs the ``capture`` command, whose output is longer than the default cap."""
    header, _, body = request(str(sock), {"op": "run", "id": "capture", "args": []}).partition(b"\n")
    answer = json.loads(header)
    if (answer.get("decision"), answer.get("truncated")) != ("ok", True) or body != expected:
        raise Failure(f"captured call: {header[:200]!r} and {len(body)} bytes")


def caller_call(priv: str, sock: Path) -> str:
    """Runs ``paseka-priv run big`` into a pipe; the sha256 of what the pipe gave."""
    client = subprocess.Popen(
        [priv, "--socket", str(sock), "run", "big"],
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )
    digest, size = hashlib.sha256(), 0
    while chunk := client.stdout.read(1 << 20):
        digest.update(chunk)
        size += len(chunk)
    _, err = client.communicate(timeout=CALLER_TIMEOUT)
    if client.returncode != 0 or size != CALLER_BYTES:
        raise Failure(f"caller call: exit {client.returncode}, {size} bytes: {err[:200]!r}")
    return digest.hexdigest()


def serve_round(priv: str, root: Path, digest: str, idle_seconds: float) -> dict[str, int]:
    """One fresh ``serve`` over all the calls: its VmHWM, then its wake-ups over ``idle_seconds``."""
    big, sock, audit = root / "big", root / "priv.sock", root / "audit.jsonl"
    audit.unlink(missing_ok=True)
    daemon = subprocess.Popen(
        [priv, "serve", "--policy", str(root / "priv.toml"), "--socket", str(sock),
         "--audit", str(audit)],
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
    )
    try:
        said = b""
        deadline = time.monotonic() + READY_TIMEOUT
        while READY not in said:
            left = deadline - time.monotonic()
            if left <= 0 or not select.select([daemon.stderr], [], [], left)[0]:
                raise Failure(f"no ready line within {READY_TIMEOUT} s: {said!r}")
            chunk = os.read(daemon.stderr.fileno(), 65536)
            if not chunk:
                raise Failure(f"serve exited with status {daemon.wait()}: {said!r}")
            said += chunk
        for n in range(CALLS):
            body = {"op": "run", "id": "echo", "args": []} if n % 2 == 0 else {"op": "list"}
            reply = request(str(sock), body)
            if json.loads(reply.split(b"\n", 1)[0]).get("decision") != "ok":
                raise Failure(f"call {n}: {reply[:200]!r}")
            # Keep the audit lines on stderr drained.
            while select.select([daemon.stderr], [], [], 0)[0]:
                if not os.read(daemon.stderr.fileno(), 65536):
                    break
        with big.open("rb") as f:
            kept = f.read(CAPTURE_KEPT)
        for _ in range(CAPTURES):
            captured_call(sock, kept)
        if caller_call(priv, sock) != digest:
            raise Failure(f"caller call: the {CALLER_BYTES} bytes differ from the file")
        lines = audit.read_text(encoding="utf-8").splitlines()
        if len(lines) != CALLS + CAPTURES + 1:
            raise Failure(f"{len(lines)} audit lines for {CALLS + CAPTURES + 1} calls")
        last = json.loads(lines[-1])
        if (last.get("decision"), last.get("stdout")) != ("ok", "caller") or "stdout_bytes" in last:
            raise Failure(f"caller call audit line: {lines[-1]}")
        time.sleep(SETTLE_SECONDS)
        before = thread_switches(daemon.pid)
        time.sleep(idle_seconds)
        after = thread_switches(daemon.pid)
        if daemon.poll() is not None:
            raise Failure(f"serve exited with status {daemon.returncode} while idle")
        hwm = proc_field(daemon.pid, "status", "VmHWM")
    finally:
        stop(daemon)
    if before.keys() != after.keys():
        raise Failure(f"threads changed while idle: {sorted(before)} -> {sorted(after)}")
    return {
        "vmhwm_kb": hwm,
        "idle_wakeups": sum(after.values()) - sum(before.values()),
        "idle_threads": len(after),
    }


def measure(priv: str, work: Path) -> dict[str, int | str]:
    root = work / "priv"
    root.mkdir(mode=0o700)
    big = root / "big"
    digest = synthetic(big)
    policy = root / "priv.toml"
    policy.write_text(
        f'allowed_uids = [{os.getuid()}]\n\n[[command]]\nid = "echo"\n'
        'argv = ["/bin/echo", "hello"]\n\n[[command]]\nid = "capture"\n'
        f'argv = ["/usr/bin/head", "-c", "{CAPTURE_BYTES}", "{big}"]\n\n[[command]]\nid = "big"\n'
        f'argv = ["/bin/cat", "{big}"]\nstdout = "caller"\n',
        encoding="ascii",
    )
    policy.chmod(0o644)
    peaks = [serve_round(priv, root, digest, 0)["vmhwm_kb"] for _ in range(ROUNDS - 1)]
    last = serve_round(priv, root, digest, IDLE_SECONDS)
    big.unlink()
    peaks.append(last["vmhwm_kb"])
    return {
        "calls": CALLS,
        "captures": CAPTURES,
        "capture_bytes": CAPTURE_BYTES,
        "caller_bytes": CALLER_BYTES,
        **last,
        "vmhwm_kb": min(peaks),
        "rounds": ROUNDS,
        "vmhwm_rounds_kb": ",".join(map(str, peaks)),
        "idle_seconds": IDLE_SECONDS,
    }


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print("usage: ci/priv_run.py PASEKA_PRIV WORKDIR", file=sys.stderr)
        return 2
    try:
        for name, value in measure(argv[1], Path(argv[2])).items():
            print(name, value)
    except Failure as e:
        print(f"paseka-priv run: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
