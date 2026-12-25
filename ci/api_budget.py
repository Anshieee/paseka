"""Driver of the `paseka-api` budgets (ADR-0130 section 7) on the static musl release binary.

``python3 ci/api_budget.py PASEKA_API WORKDIR`` is the `paseka-api` section of ``ci/budgets.sh``.
It writes a synthetic ``paseka.toml`` whose ``[api]`` listens on a free loopback port and whose
``[hive_mcp]`` names a stdlib fake of the hive's CLI, and a fake of the plugin host on
``$XDG_RUNTIME_DIR/paseka/plugins.sock`` under WORKDIR, then measures the
median from spawn to the ready line over ``READY_RESTARTS`` starts, the voluntary context switches
of all threads of ``serve`` in ``IDLE_SECONDS`` idle, before which it must have read the hive's
board once by the CLI and have left no child process, the board's reader among them, and its VmHWM after ``REQUESTS`` requests of a
signed-in session: the client's files, the plugin list, the nutrition view and tool calls whose
answers carry ``ANSWER_BYTES``. It prints one ``<name> <value>`` line per measurement.
"""

from __future__ import annotations

import http.client
import json
import os
import select
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

from garden_run import READY_RESTARTS, alive, p50
from inbox_load import Failure, proc_field, stop, thread_switches

IDLE_SECONDS = 10
SETTLE_SECONDS = 1.0
READY = b"paseka-api: ready: "
READY_TIMEOUT = 10.0
REQUESTS = 200
ANSWER_BYTES = 256 * 1024
TARGETS = (
    ("GET", "/", None),
    ("GET", "/app.js", None),
    ("GET", "/views.js", None),
    ("GET", "/api/session", None),
    ("GET", "/api/plugins", None),
    ("GET", "/api/home", None),
    ("GET", "/api/plugins/nutrition/view/web", None),
    ("POST", "/api/plugins/nutrition/call/nutrition_period", {"days": 30, "to": "2026-11-30"}),
)
# The fake hive: it notes each of its runs in `runs` beside its config and answers `board --json`.
FAKE_HIVE = '''import json, os, sys
with open(os.path.join(os.path.dirname(os.environ["HIVE_CONFIG"]), "runs"), "a") as runs:
    print(*sys.argv[1:], file=runs)
if sys.argv[1:] != ["board", "--json"]:
    sys.exit("unexpected arguments")
print(json.dumps({"columns": {}}))
'''


def host_answer(request: dict) -> dict:
    """The fake host's answer to one client request."""
    op = request.get("op")
    if op == "plugins":
        return {"ok": True, "result": [{"name": "nutrition", "version": "0.1.0", "class": "product",
                                        "enabled": True, "title": "Nutrition", "summary": "Synthetic.",
                                        "has_program": True, "tabs": ["web"], "settings_count": 5,
                                        "reads": [], "writes": []}]}
    if op == "view":
        return {"ok": True, "result": {"view": "web", "components": [
            {"type": "stat", "id": f"s{n}", "title": {"en": f"Stat {n}"}, "tool": "nutrition_day",
             "args": {"day": "$day"}, "metric": "energy_kcal"} for n in range(5)]}}
    if op == "waiting":
        return {"ok": True, "result": []}
    if op == "call":
        days = [{"day": f"2026-11-{n:02d}", "energy_kcal": 1900.5, "note": "x" * (ANSWER_BYTES // 30)}
                for n in range(1, 31)]
        return {"ok": True, "result": {"days": days}}
    return {"ok": False, "refusal": {"code": "invalid", "message": "unexpected op"}}


def fake_host(path: Path) -> socket.socket:
    """A listening fake plugin host at ``path``, served by a daemon thread."""
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    server.bind(str(path))
    server.listen(16)

    def serve() -> None:
        while True:
            try:
                conn, _ = server.accept()
            except OSError:
                return
            with conn:
                data = b""
                while b"\n" not in data:
                    chunk = conn.recv(65536)
                    if not chunk:
                        break
                    data += chunk
                answer = host_answer(json.loads(data.split(b"\n")[0] or b"{}"))
                conn.sendall(json.dumps(answer).encode() + b"\n")

    threading.Thread(target=serve, daemon=True).start()
    return server


def bed(work: Path) -> tuple[Path, dict[str, str]]:
    """The config and the environment of a server on a free loopback port."""
    work.mkdir(mode=0o700, parents=True, exist_ok=True)
    config = work / "paseka.toml"
    hive = work / "hive"
    hive.mkdir()
    (hive / "fake_hive.py").write_text(FAKE_HIVE, encoding="utf-8")
    config.write_text(
        '[api]\nlisten = "127.0.0.1:0"\n\n[hive_mcp]\n'
        f'hive_command = "{sys.executable} {hive / "fake_hive.py"}"\n'
        f'hive_config = "{hive / "hive.toml"}"\n',
        encoding="utf-8",
    )
    env = {
        "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
        "XDG_RUNTIME_DIR": str(work / "run"),
        "PASEKA_API_STATE": str(work / "state"),
    }
    return config, env


def spawn(server: Path, config: Path, env: dict[str, str]) -> tuple[subprocess.Popen, float, int]:
    """A running ``serve``, the seconds from spawn to its ready line and its port."""
    spawned = time.perf_counter()
    daemon = subprocess.Popen(
        [str(server), "serve", "--config", str(config)],
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, env=env,
    )
    try:
        said = b""
        while b"\n" not in said:
            left = spawned + READY_TIMEOUT - time.perf_counter()
            if left <= 0 or not select.select([daemon.stderr], [], [], left)[0]:
                raise Failure(f"no ready line within {READY_TIMEOUT} s: {said!r}")
            chunk = os.read(daemon.stderr.fileno(), 4096)
            if not chunk:
                raise Failure(f"serve exited with status {daemon.wait()} before ready: {said!r}")
            said += chunk
        ready = time.perf_counter() - spawned
        line = said.split(b"\n")[0]
        if not line.startswith(READY):
            raise Failure(f"not a ready line: {line!r}")
        return daemon, ready, int(line.rpartition(b":")[2])
    except BaseException:
        stop(daemon)
        raise


def drain(daemon: subprocess.Popen) -> None:
    """Reads the daemon's stderr lines so it never blocks on a full pipe."""
    def read() -> None:
        while os.read(daemon.stderr.fileno(), 65536):
            pass
    threading.Thread(target=read, daemon=True).start()


def ask(port: int, method: str, target: str, body: dict | None, cookie: str | None) -> tuple[int, dict, bytes]:
    headers = {"Host": f"127.0.0.1:{port}", "Accept": "application/json"}
    if body is not None:
        headers["Content-Type"] = "application/json"
    if cookie:
        headers["Cookie"] = cookie
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
    try:
        conn.request(method, target, body=None if body is None else json.dumps(body), headers=headers)
        answer = conn.getresponse()
        return answer.status, dict(answer.getheaders()), answer.read()
    finally:
        conn.close()


def sign_in(server: Path, config: Path, env: dict[str, str], port: int) -> str:
    """The cookie of a session from a fresh ``paseka-api login`` link."""
    printed = subprocess.run([str(server), "login", "--config", str(config)], env=env, check=True,
                             capture_output=True, text=True, timeout=10).stdout.strip()
    token = printed.rpartition("/#/login/")[2]
    if len(token) != 64:
        raise Failure(f"login printed no link: {printed!r}")
    status, headers, body = ask(port, "POST", "/api/login", {"token": token}, None)
    if status != 204:
        raise Failure(f"login answered {status}: {body[:200]!r}")
    return headers.get("Set-Cookie", "").split(";")[0]


def requests(port: int, cookie: str) -> int:
    """``REQUESTS`` requests over TARGETS; the number sent."""
    for n in range(REQUESTS):
        method, target, body = TARGETS[n % len(TARGETS)]
        status, _, answer = ask(port, method, target, body, cookie)
        if status != 200:
            raise Failure(f"{method} {target} answered {status}: {answer[:200]!r}")
    return REQUESTS


def children(pid: int) -> list[str]:
    """The pids of the child processes of ``pid``."""
    return [child for task in Path(f"/proc/{pid}/task").iterdir()
            for child in (task / "children").read_text(encoding="ascii").split()]


def run(server: Path, work: Path) -> dict[str, int]:
    config, env = bed(work)
    host = fake_host(Path(env["XDG_RUNTIME_DIR"]) / "paseka/plugins.sock")
    try:
        samples = []
        for _ in range(READY_RESTARTS):
            daemon, ready, _ = spawn(server, config, env)
            stop(daemon)
            samples.append(ready)
        runs = work / "hive/runs"
        runs.unlink(missing_ok=True)
        daemon, _, port = spawn(server, config, env)
        try:
            drain(daemon)
            time.sleep(SETTLE_SECONDS)
            before = thread_switches(daemon.pid)
            time.sleep(IDLE_SECONDS)
            after = thread_switches(daemon.pid)
            alive(daemon, "while idle")
            left = children(daemon.pid)
            asked = runs.read_text(encoding="utf-8").splitlines() if runs.exists() else []
            if left or asked != ["board --json"]:
                raise Failure(f"idle with the child processes {left} after the hive's {asked}")
            cookie = sign_in(server, config, env, port)
            sent = requests(port, cookie)
            alive(daemon, "after the requests")
            hwm = proc_field(daemon.pid, "status", "VmHWM")
        finally:
            stop(daemon)
    finally:
        host.close()
    if before.keys() != after.keys():
        raise Failure(f"threads changed while idle: {sorted(before)} -> {sorted(after)}")
    return {
        "ready_us": p50(samples),
        "ready_restarts": READY_RESTARTS,
        "idle_wakeups": sum(after.values()) - sum(before.values()),
        "idle_threads": len(after),
        "idle_seconds": IDLE_SECONDS,
        "requests": sent,
        "vmhwm_kb": hwm,
    }


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("usage: api_budget.py PASEKA_API WORKDIR", file=sys.stderr)
        return 2
    try:
        results = run(Path(argv[0]).resolve(), Path(argv[1]).resolve())
    except (Failure, OSError, KeyError, ValueError, subprocess.SubprocessError) as e:
        print(f"api_budget: {e}", file=sys.stderr)
        return 1
    for name, value in results.items():
        print(name, value)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
