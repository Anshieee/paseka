"""An install of a released paseka upgraded in place to this checkout (ADR-0173, ADR-0153).

``python3 ci/upgrade_run.py [--from TAG] [--install-only] BASELINE RELEASE_DIR WORKDIR`` runs as an
account with password-less sudo under the runner's real systemd. ``TAG`` is the release installed
first: by default the compatibility baseline v0.1.0-alpha.9 (job ``upgrade`` of ``ci.yml``), with
``--from`` another published release, such as the previous release that workflow
``release-gate.yml`` upgrades from (ADR-0153 section 6, amendment of 2026-12-08). BASELINE caches
what the install of ``TAG`` downloads: its release archive and the garden's e5-small model asset,
each with its ``.sha256`` line, checked against the digests GitHub lists for them (``ASSETS`` for
the baseline, the release's asset digests of GitHub's API for another tag), and qb's binary and
source archive at the pins of ``TAG``'s and this checkout's ``ecosystem.lock``; what it lacks is
downloaded from GitHub. With ``--install-only`` (RELEASE_DIR then ``-``) the run is the clean
install of ``TAG`` by the install command of the README, this checkout's ``deploy/bootstrap.sh``
piped into ``sudo sh -s`` with no ``--tag``, so it takes ``TAG`` as the newest stable release and
runs ``TAG``'s own script; it ends after step 1 and its checks.
Loopback servers stand for GitHub and its API, for the model vendor on port 443 (the OAuth token
endpoint of ``qb login`` and a Messages API that answers each turn with one synthetic text) and for
the Telegram Bot API (it hands out the owner's messages and records the bot's). ``/etc/hosts``
sends the vendor's hosts nowhere: no request reaches a paid API.

1. ``TAG`` installed as its owner installs it: the tag's ``deploy/bootstrap.sh`` piped into
   ``sudo sh -s`` with ``--user``, profile full and no terminal, downloading the release, its
   source archive, the model and qb from the fake GitHub; the account made before the install
   with a ``paseka.toml`` naming the fake Bot API and a ``hive.toml`` made from the release's
   example; qb signed in through ``--qb-code-file -`` with the URL the run prints, its login
   pointed at the fake vendor by a ``base_url`` line put into ``gateway.toml``. When ``TAG``
   records the sha256 of qb's config, its install command runs again before the upgrade (not with
   ``--install-only``), which takes that line as merged and records the file's new sha256.
2. Data written while ``TAG`` runs: an owner turn through the fake Bot API, a garden fact, an
   archive entry, a nutrition meal and a held hive card.
3. The upgrade: this checkout's ``deploy/bootstrap.sh --user`` with ``--release-dir RELEASE_DIR``
   and no answer, as the owner reruns the install command.
4. One line per check after it: the token, the owner, the bot's name and the qb sign-in kept,
   every key of ``paseka.toml`` kept, each record of step 2 read through the new daemons, every
   unit of the install active, ``paseka doctor`` and ``paseka status`` exit 0, doctor with no
   ``ok rollout`` line (no hive service left on the release before), qb's config of
   ``TAG``, untouched but for the login's ``base_url``, replaced with this checkout's templates
   filled with the host's values and its sha256 recorded, the engine stopped before qb restarted
   and started after it, and a new owner turn answered.

A check in ``EXPECTED_FAILURES`` fails as ``xfail`` with a warning naming its compatibility bug
and does not fail the run; once it passes, its stale entry fails the run. Exit 0 when every other
check passed.
"""

from __future__ import annotations

import base64
import datetime
import hashlib
import http.server
import itertools
import json
import os
import pwd
import re
import shutil
import subprocess
import sys
import tarfile
import threading
import time
import tomllib
import urllib.request
from collections.abc import Callable
from pathlib import Path

from annotations import annotate
from inbox_load import Failure

ROOT = Path(__file__).resolve().parent.parent
# The release installed first: the compatibility baseline, or --from.
BASELINE_TAG = "v0.1.0-alpha.9"
TAG = BASELINE_TAG
# --install-only: the clean install of TAG by the README's command, without the upgrade.
INSTALL_ONLY = False
REPO = "/pasekahq/paseka"
ASSET = "paseka-x86_64-unknown-linux-musl.tar.gz"
MODEL_ASSET = "paseka-garden-e5-small.paseka-infer"
# The sha256 of each release asset of BASELINE_TAG the install downloads, as GitHub lists them;
# another TAG takes them from GitHub's API (release_digests).
ASSETS = {
    ASSET: "2e4bc719c6c5c08f170641f82455f4462670657b7ebaa6522c23f583b7124f0a",
    f"{ASSET}.sha256": "81459e54c5429fc685ebf30150897b0c60929808aef509a9d5f1b78bd78e31f7",
    MODEL_ASSET: "d067657400a175297b0cfa916ab28d2e04841c5194ec194e0239c8e2efe5c787",
    f"{MODEL_ASSET}.sha256": "2f939cdac85ff2d9fbb99f9ce52acd96fa35bf23a7d9572a3c36cf1a74b2cf51",
}
ACCOUNT = "pasekaup"
OWNER = 4242
TOKEN = "987654321:SyntheticTokenOfTheUpgradeCheck_x-1"
BOT = {"id": 987654321, "is_bot": True, "first_name": "Buzz", "username": "buzz_upgrade_bot"}
BOT_NAME = "Buzz"
QB_LOGIN = "anthropic-1"
QBD_TOML = "/etc/qb/qbd.toml"
# What bootstrap.sh prints when it stops the engine for qb's restart (ADR-0114, 2026-12-07).
ENGINE_STOPPED = "stopped the engine, which drained its turns, before qb restarts; it starts again once qb is back"
VENDOR = ("127.0.0.1", 443)
VENDOR_HOSTS = ("api.anthropic.com", "console.anthropic.com", "claude.ai", "platform.claude.com")
QB_CODE = "SyntheticUpgradeSignInCode"
QB_ACCESS = "at:synthetic-access-of-the-upgrade-check"
QB_REFRESH = "rt:synthetic-refresh-of-the-upgrade-check"
# Every answer of the fake vendor ends with this.
ANSWER = "of the fake vendor."
POLL_HOLD = 1.0
TURN_TIMEOUT = 150
FIRST_TURN = "Remember: the spare key of the bee shed is in the blue jar on the porch."
SECOND_TURN = "Where is the spare key of the bee shed?"
FACT = "Orsolya Varga keeps the spare key of the bee shed in the blue jar on the porch."
FACT_QUERY = "spare key bee shed"
NOTE = b"Synthetic note of the upgrade check: the bee shed key moved to the blue jar.\n"
CARD = "Synthetic upgrade check: look after the bee shed"
# What no output may hold, by kind; the qbd bearer joins once it is read.
SECRETS = {"bot token": TOKEN.split(":")[1], "sign-in code": QB_CODE, "access token": QB_ACCESS,
           "refresh token": QB_REFRESH}
# The checks a known compatibility bug of the upgrade from TAG fails, by title, each with the bug:
# such a check prints `xfail` with a warning and does not fail the run; once it passes, its entry
# is stale and fails the run.
EXPECTED_FAILURES: dict[str, str] = {}

# One request as the account, argv[1] a JSON object naming it: `http` (C7, C10, C6: `POST /v1/op`
# over a Unix socket), `line` (C12 clients: one JSON line each way), `sql` (rows of a query on a
# SQLite file that exists) or `insert` (a line put after another line of a text file). Prints
# {"result": ...} or {"error": ...}.
ACCOUNT_PY = r"""
import json, os, socket, sqlite3, sys

def http(path, op, body):
    data = json.dumps(body).encode()
    head = ("POST /v1/%s HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n"
            "Content-Length: %d\r\nConnection: close\r\n\r\n" % (op, len(data))).encode()
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(120)
        conn.connect(path)
        conn.sendall(head + data)
        raw, want = b"", None
        while want is None or len(raw) < want:
            chunk = conn.recv(65536)
            if not chunk:
                break
            raw += chunk
            if want is None and b"\r\n\r\n" in raw:
                top = raw.split(b"\r\n\r\n", 1)[0]
                want = 1 << 62
                for line in top.split(b"\r\n")[1:]:
                    name, _, value = line.partition(b":")
                    if name.strip().lower() == b"content-length":
                        want = len(top) + 4 + int(value.strip())
    top, _, payload = raw.partition(b"\r\n\r\n")
    try:
        body = json.loads(payload) if payload.strip() else None
    except ValueError:
        body = payload[:500].decode(errors="replace")
    return {"status": int(top.split(b" ", 2)[1]) if top else 0, "body": body}

def line(path, body):
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(120)
        conn.connect(path)
        conn.sendall(json.dumps(body).encode() + b"\n")
        raw = b""
        while not raw.endswith(b"\n"):
            chunk = conn.recv(65536)
            if not chunk:
                break
            raw += chunk
    return json.loads(raw)

def sql(path, query, args):
    if not os.path.isfile(path):
        raise FileNotFoundError(path)
    conn = sqlite3.connect(path, timeout=30)
    try:
        return [list(row) for row in conn.execute(query, args)]
    finally:
        conn.close()

def insert(path, after, text):
    with open(path, encoding="utf-8") as f:
        lines = f.read().split("\n")
    if text in lines:
        return "present"
    lines.insert(lines.index(after) + 1, text)
    with open(path, "w", encoding="utf-8") as f:
        f.write("\n".join(lines))
    return "inserted"

spec = json.loads(sys.argv[1])
try:
    if "http" in spec:
        result = http(spec["http"], spec["op"], spec["body"])
    elif "line" in spec:
        result = line(spec["line"], spec["body"])
    elif "sql" in spec:
        result = sql(spec["sql"], spec["query"], spec["args"])
    else:
        result = insert(spec["insert"], spec["after"], spec["text"])
except Exception as e:
    print(json.dumps({"error": "%s: %s" % (type(e).__name__, e)}))
    sys.exit(1)
print(json.dumps({"result": result}))
"""

# The owner session's messages of each turn in the engine's journal (C8), as ci/units_run.py reads it.
JOURNAL = ("SELECT m.session, m.turn, m.message FROM messages m JOIN sessions s ON s.id = m.session "
           "WHERE s.key = ? AND s.parent IS NULL AND m.origin = 'turn' ORDER BY m.session, m.turn, m.seq")


class GitHub(http.server.BaseHTTPRequestHandler):
    """GitHub's release downloads, source archives and releases listing from ``routes``."""

    routes: dict[str, bytes | Path] = {}
    seen: list[str] = []

    def do_GET(self) -> None:  # noqa: N802 - the handler's name is fixed by http.server
        self.seen.append(self.path)
        body = self.routes.get(self.path)
        if body is None:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Length", str(body.stat().st_size if isinstance(body, Path) else len(body)))
        self.end_headers()
        if isinstance(body, Path):
            with body.open("rb") as f:
                shutil.copyfileobj(f, self.wfile, 1 << 20)
        else:
            self.wfile.write(body)

    def log_message(self, *_: object) -> None:
        return


def streamed(model: str, text: str, number: int) -> bytes:
    """The Messages API event stream of one text answer, as the vendor sends it."""
    usage = {"input_tokens": 25, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0,
             "output_tokens": 1}
    events = [
        {"type": "message_start", "message": {
            "id": f"msg_upgrade_{number}", "type": "message", "role": "assistant", "model": model,
            "content": [], "stop_reason": None, "stop_sequence": None, "usage": usage}},
        {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}},
        {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}},
        {"type": "content_block_stop", "index": 0},
        {"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": None},
         "usage": {"output_tokens": 12}},
        {"type": "message_stop"},
    ]
    return "".join(f"event: {e['type']}\ndata: {json.dumps(e)}\n\n" for e in events).encode()


class Vendor(http.server.BaseHTTPRequestHandler):
    """The model vendor on loopback port 443: the OAuth token endpoint answers the synthetic
    tokens and records the grant; the Messages API answers each call with one synthetic text,
    streamed when asked; anything else is 404 and recorded."""

    protocol_version = "HTTP/1.1"
    lock = threading.Lock()
    grants: list[tuple[str, str]] = []
    models: list[str] = []
    other: list[str] = []
    numbers = itertools.count(1)

    def do_POST(self) -> None:  # noqa: N802 - the handler's name is fixed by http.server
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        try:
            sent = json.loads(body) if body else {}
        except ValueError:
            sent = {}
        path = self.path.split("?", 1)[0]
        if path == "/v1/oauth/token":
            with self.lock:
                self.grants.append((str(sent.get("grant_type")), str(sent.get("code"))))
            self.reply(200, "application/json", json.dumps({
                "access_token": QB_ACCESS, "refresh_token": QB_REFRESH, "expires_in": 31536000}).encode())
        elif path == "/v1/messages/count_tokens":
            self.reply(200, "application/json", b'{"input_tokens": 10}')
        elif path == "/v1/messages":
            number = next(self.numbers)
            model = str(sent.get("model", "model"))
            with self.lock:
                self.models.append(model)
            text = f"Synthetic answer {number} {ANSWER}"
            if sent.get("stream"):
                self.reply(200, "text/event-stream", streamed(model, text, number))
            else:
                self.reply(200, "application/json", json.dumps({
                    "id": f"msg_upgrade_{number}", "type": "message", "role": "assistant",
                    "model": model, "content": [{"type": "text", "text": text}],
                    "stop_reason": "end_turn", "stop_sequence": None,
                    "usage": {"input_tokens": 25, "output_tokens": 12}}).encode())
        else:
            self.refuse(f"POST {path}")

    def do_GET(self) -> None:  # noqa: N802 - the handler's name is fixed by http.server
        self.refuse(f"GET {self.path.split('?', 1)[0]}")

    def refuse(self, what: str) -> None:
        with self.lock:
            self.other.append(what)
        self.reply(404, "application/json",
                   b'{"type": "error", "error": {"type": "not_found_error", "message": "not found"}}')

    def reply(self, status: int, kind: str, data: bytes) -> None:
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(data)
        self.close_connection = True

    def log_message(self, *_: object) -> None:
        return


class BotApi(http.server.ThreadingHTTPServer):
    """The Telegram Bot API of the bot TOKEN: ``push`` queues a private message of the owner,
    which ``getUpdates`` hands out until an offset confirms it, holding a poll without one up to
    POLL_HOLD seconds; ``sendMessage`` is recorded in ``sent`` and its receipt time in ``sent_at``;
    a method it does not know is 404 and recorded in ``other``."""

    daemon_threads = True

    def __init__(self) -> None:
        super().__init__(("127.0.0.1", 0), BotHandler)
        self.cond = threading.Condition()
        self.updates: list[dict] = []
        self.confirmed = 0
        self.polls = 0
        self.sent: list[dict] = []
        self.sent_at: list[float] = []
        self.other: list[str] = []
        self.ids = itertools.count(1001)

    def push(self, text: str) -> None:
        with self.cond:
            number = next(self.ids)
            person = {"id": OWNER, "is_bot": False, "first_name": "Owner", "language_code": "en"}
            self.updates.append({"update_id": number, "message": {
                "message_id": number, "date": int(time.time()), "text": text, "from": person,
                "chat": {"id": OWNER, "type": "private", "first_name": "Owner"}}})
            self.cond.notify_all()

    def answers(self, since: int) -> list[str]:
        """The texts the bot sent the owner after the first ``since`` messages it sent, the
        escapes of a MarkdownV2 text undone."""
        return [text for _, text in self.timed_answers(since)]

    def timed_answers(self, since: int) -> list[tuple[float, str]]:
        """The receipt time and text of each message of :meth:`answers`."""
        with self.cond:
            sent = [(at, m) for at, m in zip(self.sent_at[since:], self.sent[since:], strict=True)
                    if str(m.get("chat_id")) == str(OWNER)]
        return [(at, re.sub(r"\\([\x01-\x7e])", r"\1", str(m.get("text")))
                 if m.get("parse_mode") == "MarkdownV2" else str(m.get("text"))) for at, m in sent]


class BotHandler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server: BotApi

    def do_POST(self) -> None:  # noqa: N802 - the handler's name is fixed by http.server
        raw = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        try:
            params = json.loads(raw) if raw else {}
        except ValueError:
            params = {}
        prefix = f"/bot{TOKEN}/"
        method = self.path.removeprefix(prefix) if self.path.startswith(prefix) else ""
        api = self.server
        if method == "getMe":
            self.answer(BOT)
        elif method == "getUpdates":
            with api.cond:
                api.polls += 1
                if isinstance(params.get("offset"), int):
                    api.confirmed = max(api.confirmed, params["offset"])
                if not any(u["update_id"] >= api.confirmed for u in api.updates):
                    api.cond.wait(POLL_HOLD)
                batch = [u for u in api.updates if u["update_id"] >= api.confirmed]
            self.answer(batch)
        elif method == "sendMessage":
            with api.cond:
                api.sent.append(params)
                api.sent_at.append(time.time())
                number = len(api.sent)
            self.answer({"message_id": 5000 + number, "date": int(time.time()), "text": params.get("text"),
                         "chat": {"id": params.get("chat_id"), "type": "private"}})
        elif method in ("deleteWebhook", "sendChatAction", "setMessageReaction"):
            self.answer(True)
        else:
            with api.cond:
                api.other.append(method or "a path outside the bot's")
            self.reply(404, {"ok": False, "error_code": 404, "description": "Not Found"})

    def answer(self, result: object) -> None:
        self.reply(200, {"ok": True, "result": result})

    def reply(self, status: int, envelope: dict) -> None:
        body = json.dumps(envelope).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_: object) -> None:
        return


class Checks:
    """One line per check: ``ok``, ``FAIL`` with an error annotation, ``xfail`` with a warning
    for a check of EXPECTED_FAILURES, or ``XPASS``, which fails the run as a stale entry."""

    def __init__(self) -> None:
        self.failed: list[str] = []
        self.passed: list[str] = []

    def run(self, title: str, probe: Callable[[], str]) -> bool:
        bug = EXPECTED_FAILURES.get(title)
        try:
            detail = probe()
        except (Failure, OSError, subprocess.SubprocessError, KeyError, IndexError, ValueError,
                TypeError) as e:
            why = str(e) if isinstance(e, Failure) else f"{type(e).__name__}: {e}"
            if bug:
                print(f"xfail {title}: {why} (expected: {bug})", flush=True)
                annotate("warning", f"expected failure: {title}", f"{bug}; now: {why}")
            else:
                print(f"FAIL  {title}: {why}", flush=True)
                annotate("error", title, why)
                self.failed.append(title)
            return False
        if bug:
            print(f"XPASS {title}: {detail}", flush=True)
            annotate("error", f"stale expected failure: {title}",
                     f"passes now ({detail}); remove its entry of EXPECTED_FAILURES: {bug}")
            self.failed.append(title)
            return True
        print(f"ok    {title}: {detail}", flush=True)
        self.passed.append(f"{title}: {detail}")
        return True


class Written(dict):
    """What the checks before the upgrade wrote for the checks after it to read again."""

    def __missing__(self, key: str) -> object:
        raise Failure(f"nothing to read: the check before the upgrade that writes the {key} failed")


def info(text: str) -> None:
    print(f"info  {text}", flush=True)


def decoded(done: subprocess.CompletedProcess[bytes]) -> subprocess.CompletedProcess[str]:
    """``done`` with its output as text; a Failure when the output holds one of ``SECRETS``."""
    result = subprocess.CompletedProcess(done.args, done.returncode,
                                         done.stdout.decode("utf-8", "replace"),
                                         done.stderr.decode("utf-8", "replace"))
    for kind, secret in SECRETS.items():
        if secret in result.stdout + result.stderr:
            raise Failure(f"the output of {' '.join(map(str, done.args[2:5]))} holds the {kind}")
    return result


def sudo(*command: str, stdin: bytes | None = None, cwd: Path | None = None,
         timeout: int = 300) -> subprocess.CompletedProcess[str]:
    """``command`` as root, without a terminal."""
    return decoded(subprocess.run(["sudo", "-n", *command], input=stdin, cwd=cwd,
                                  capture_output=True, check=False, timeout=timeout,
                                  start_new_session=True))


def account() -> tuple[int, Path]:
    entry = pwd.getpwnam(ACCOUNT)
    return entry.pw_uid, Path(entry.pw_dir)


def as_account(*command: str, stdin: bytes | None = None,
               timeout: int = 180) -> subprocess.CompletedProcess[str]:
    """``command`` as the account with its manager's XDG_RUNTIME_DIR, as root runs it."""
    uid, home = account()
    return sudo("runuser", "-u", ACCOUNT, "--", "env", "-i", f"HOME={home}",
                f"XDG_RUNTIME_DIR=/run/user/{uid}", "PATH=/usr/bin:/bin", "LANG=C.UTF-8",
                *command, stdin=stdin, timeout=timeout)


def on_account(spec: dict) -> object:
    """The result of the request ``spec`` of ACCOUNT_PY, run as the account."""
    done = as_account("python3", "-I", "-c", ACCOUNT_PY, json.dumps(spec))
    try:
        answer = json.loads(done.stdout)
    except ValueError:
        answer = {"error": f"exit {done.returncode}: {done.stdout[-300:]} {done.stderr[-300:]}"}
    if "error" in answer:
        what = spec.get("op") or spec.get("query") or spec.get("insert") or spec.get("body")
        raise Failure(f"{what}: {answer['error']}")
    return answer["result"]


def c_http(path: str, op: str, body: dict) -> dict:
    """The 200 answer of ``op`` with ``body`` on the socket ``path``."""
    answer = on_account({"http": path, "op": op, "body": body})
    if answer["status"] != 200:
        raise Failure(f"{op}: {answer['status']} {answer['body']}")
    return answer["body"]


def plugin(socket: str, request: dict) -> object:
    """The result of the C12 client request ``request`` on ``socket``."""
    answer = on_account({"line": socket, "body": request})
    if not answer.get("ok"):
        raise Failure(f"{request.get('op')} {request.get('tool', '')}: {answer}")
    return answer.get("result")


def root_read(path: str) -> str:
    """The text of ``path`` read as root, kept out of the output checks."""
    done = subprocess.run(["sudo", "-n", "cat", path], capture_output=True, encoding="utf-8",
                          check=False, timeout=30)
    if done.returncode != 0:
        raise Failure(f"sudo cat {path}: exit {done.returncode} {done.stderr.strip()}")
    return done.stdout


def root_sha(path: str) -> str:
    done = sudo("sha256sum", path)
    if done.returncode != 0:
        raise Failure(f"sha256sum {path}: {done.stderr.strip()}")
    return done.stdout.split()[0]


def git(*args: str) -> bytes:
    done = subprocess.run(["git", "-C", str(ROOT), *args], capture_output=True, check=False, timeout=300)
    if done.returncode != 0:
        raise Failure(f"git {' '.join(args)}: {done.stderr.decode(errors='replace').strip()}")
    return done.stdout


def poll(what: str, timeout: float, probe: Callable[[], str]) -> str:
    """``probe``'s answer once it raises no Failure, trying every 2 s for ``timeout`` seconds."""
    deadline = time.monotonic() + timeout
    while True:
        try:
            return probe()
        except (Failure, OSError, KeyError, IndexError, ValueError, TypeError) as e:
            if time.monotonic() > deadline:
                raise Failure(f"{what} within {timeout:.0f} s: {e}") from e
        time.sleep(2)


def show(title: str, done: subprocess.CompletedProcess[str]) -> None:
    """The output of ``done`` in a folded group of the log."""
    print(f"::group::{title}: exit {done.returncode}", flush=True)
    print(done.stdout.rstrip())
    if done.stderr.strip():
        print(done.stderr.rstrip())
    print("::endgroup::", flush=True)


def digest(path: Path) -> str:
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def fetch(url: str, path: Path) -> None:
    """``url`` downloaded to ``path`` through a temporary file, with retries."""
    path.parent.mkdir(parents=True, exist_ok=True)
    partial = path.with_name(f"{path.name}.part")
    last: Exception | None = None
    for attempt in range(5):
        try:
            request = urllib.request.Request(url, headers={"User-Agent": "paseka-ci"})
            with urllib.request.urlopen(request, timeout=60) as answer, partial.open("wb") as out:
                shutil.copyfileobj(answer, out, 1 << 20)
            partial.replace(path)
            return
        except OSError as e:
            last = e
            time.sleep(5 * (attempt + 1))
    raise Failure(f"cannot download {url}: {last}")


def release_digests(tag: str) -> dict[str, str]:
    """The sha256 GitHub's API lists for each asset of the release ``tag`` that ``ASSETS`` names
    for the baseline; a Failure when one lacks its digest."""
    url = f"https://api.github.com/repos{REPO}/releases/tags/{tag}"
    headers = {"User-Agent": "paseka-ci", "Accept": "application/vnd.github+json"}
    if os.environ.get("GH_TOKEN"):
        headers["Authorization"] = f"Bearer {os.environ['GH_TOKEN']}"
    try:
        with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=60) as answer:
            listed = json.load(answer)
    except (OSError, ValueError) as e:
        raise Failure(f"cannot read the release {tag} from {url}: {e}") from e
    found = {a.get("name"): a.get("digest") for a in listed.get("assets", []) if isinstance(a, dict)}
    digests = {}
    for name in ASSETS:
        value = found.get(name)
        if not isinstance(value, str) or not re.fullmatch(r"sha256:[0-9a-f]{64}", value):
            raise Failure(f"the release {tag} lists no sha256 digest of {name}: {value!r}")
        digests[name] = value.removeprefix("sha256:")
    return digests


def baseline(cache: Path) -> dict[str, bytes | Path]:
    """The fake GitHub's downloads: the assets of TAG, and qb's binary and source archive at the
    pins of TAG's and this checkout's ``ecosystem.lock``, from ``cache`` or downloaded into it."""
    routes: dict[str, bytes | Path] = {}
    wanted = ASSETS if TAG == BASELINE_TAG else release_digests(TAG)
    for name, want in wanted.items():
        path = cache / TAG / name
        if not path.is_file() or digest(path) != want:
            fetch(f"https://github.com{REPO}/releases/download/{TAG}/{name}", path)
            if digest(path) != want:
                raise Failure(f"{name} of {TAG} does not match its sha256 {want}")
        routes[f"{REPO}/releases/download/{TAG}/{name}"] = path
    locks = (git("show", f"{TAG}:ecosystem.lock").decode(), (ROOT / "ecosystem.lock").read_text(encoding="utf-8"))
    for lock in locks:
        pin = tomllib.loads(lock)["products"]["qb"]
        binary = cache / "qb" / pin["commit"] / "qb"
        if not binary.is_file() or digest(binary) != pin["sha256"]:
            fetch(pin["artifact"], binary)
            if digest(binary) != pin["sha256"]:
                raise Failure(f"{pin['artifact']} does not match the sha256 of its pin")
        source = binary.with_name("source.tar.gz")
        if not source.is_file():
            fetch(f"{pin['repo']}/archive/{pin['commit']}.tar.gz", source)
        routes[pin["artifact"].removeprefix("https://github.com")] = binary
        routes[pin["repo"].removeprefix("https://github.com") + f"/archive/{pin['commit']}.tar.gz"] = source
    return routes


def fetch_tag() -> None:
    """TAG in this checkout, fetched unless it is there."""
    if subprocess.run(["git", "-C", str(ROOT), "rev-parse", "-q", "--verify", f"refs/tags/{TAG}"],
                      capture_output=True, check=False, timeout=60).returncode != 0:
        git("fetch", "--no-tags", "origin", f"refs/tags/{TAG}:refs/tags/{TAG}")


def tag_source() -> bytes:
    """GitHub's source archive of TAG, of the files the install reads: ``deploy/`` and
    ``ecosystem.lock`` under one top directory."""
    return git("archive", "--format=tar.gz", f"--prefix=paseka-{TAG.removeprefix('v')}/", TAG,
               "deploy", "ecosystem.lock")


def serve(routes: dict[str, bytes | Path]) -> str:
    """The fake GitHub on a loopback port; its base URL."""
    GitHub.routes = {
        # Both pages: the checkout's bootstrap.sh lists 30 releases, the older release's, per_page=1.
        f"/repos{REPO}/releases?per_page=30": json.dumps([{"tag_name": TAG, "prerelease": True}]).encode(),
        f"/repos{REPO}/releases?per_page=1": json.dumps([{"tag_name": TAG, "prerelease": True}]).encode(),
        f"/repos{REPO}/releases/latest": json.dumps({"tag_name": TAG, "prerelease": False}).encode(),
        f"{REPO}/archive/refs/tags/{TAG}.tar.gz": tag_source(),
        **routes,
    }
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), GitHub)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_address[1]}"


def paths() -> dict[str, str]:
    uid, home = account()
    conf = f"{home}/.config/paseka"
    creds = f"{home}/.config/qb/credentials"
    return {"conf": conf, "toml": f"{conf}/paseka.toml", "token": f"{conf}/telegram.token",
            "record": f"{conf}/bootstrap.record", "hive": f"{conf}/hive.toml",
            "gateway": f"{home}/.config/qb/gateway.toml", "cred": f"{creds}/{QB_LOGIN}.json",
            "bearer": f"{creds}/qbd-bearer", "bin": f"{home}/.local/bin",
            "kept": f"/var/lib/paseka/bootstrap.{ACCOUNT}.sh", "hive_root": f"{home}/hive",
            "sums": f"/var/lib/paseka/bootstrap.{ACCOUNT}.sha256", "account_sums": f"{conf}/bootstrap.sha256",
            "runtime": f"/run/user/{uid}", "creds": creds, "usage": f"{home}/.config/qb/usage"}


def config() -> dict:
    return tomllib.loads(root_read(paths()["toml"]))


def make_account(work: Path, api_port: int, archive: Path) -> Path:
    """The account as an owner may have it before the install: made by useradd, with a
    ``paseka.toml`` naming the fake Bot API (the install keeps the keys it holds) and a
    ``hive.toml`` from TAG's example with the texts beside it, delivering to the owner inbox and
    keeping its store under ``~/hive``. Returns the token file of the install's answers."""
    try:
        pwd.getpwnam(ACCOUNT)
    except KeyError:
        pass
    else:
        raise Failure(f"the account {ACCOUNT} exists before the test")
    done = sudo("useradd", "--create-home", "--user-group", "--shell", "/bin/bash", ACCOUNT)
    if done.returncode != 0:
        raise Failure(f"useradd {ACCOUNT}: {done.stderr.strip()}")
    uid, home = account()
    where = paths()
    seed = work / "seed"
    (seed / "texts").mkdir(parents=True)
    (seed / "paseka.toml").write_text(f'[telegram]\nbase_url = "http://127.0.0.1:{api_port}/bot"\n',
                                      encoding="utf-8")
    example = ""
    with tarfile.open(archive, "r:gz") as tar:
        for member in tar.getmembers():
            name = member.name.removeprefix("./")
            data = tar.extractfile(member) if member.isfile() else None
            if data is None:
                continue
            if name == "hive-py/config.example.toml":
                example = data.read().decode("utf-8")
            elif name.startswith("hive-py/texts/") and "/" not in name.removeprefix("hive-py/texts/"):
                (seed / "texts" / Path(name).name).write_bytes(data.read())
    hive_root = where["hive_root"]
    text = example
    for old, new in (('delivery = "drop"', 'delivery = "paseka"'),
                     ('"/srv/hive/run/paseka-inbox.sock"', f'"/run/user/{uid}/paseka/inbox.sock"'),
                     ('"/srv/hive/run/qb-gateway.sock"', f'"/run/user/{uid}/qb-gateway/gateway.sock"'),
                     ("/srv/hive", hive_root)):
        if old not in text:
            raise Failure(f"the hive's config.example.toml of {TAG} lacks {old!r}")
        text = text.replace(old, new)
    (seed / "hive.toml").write_text(text, encoding="utf-8")
    (seed / "producer.key").write_bytes(os.urandom(32))
    texts = sorted(p.name for p in (seed / "texts").iterdir())
    if not texts:
        raise Failure(f"the release archive of {TAG} holds no hive-py/texts")
    owned = ("-o", ACCOUNT, "-g", ACCOUNT)
    steps = [("install", "-d", *owned, "-m", "0700", f"{home}/.config", where["conf"], f"{where['conf']}/texts",
              hive_root, f"{hive_root}/data", f"{hive_root}/keys"),
             ("install", *owned, "-m", "0600", str(seed / "paseka.toml"), where["toml"]),
             ("install", *owned, "-m", "0600", str(seed / "hive.toml"), where["hive"]),
             ("install", *owned, "-m", "0600", str(seed / "producer.key"), f"{hive_root}/keys/hive-producer.key"),
             ("install", *owned, "-m", "0600", *(str(seed / "texts" / t) for t in texts), f"{where['conf']}/texts/")]
    for step in steps:
        done = sudo(*step)
        if done.returncode != 0:
            raise Failure(f"sudo {' '.join(step[:4])}: {done.stderr.strip()}")
    token = work / "token"
    token.write_text(TOKEN + "\n", encoding="utf-8")
    return token


def unit_logs(units: list[str]) -> str:
    """The account's last journal lines of each of ``units``."""
    uid, _ = account()
    found = []
    for unit in units:
        done = sudo("journalctl", "--no-pager", "-o", "cat", "-n", "12", f"_UID={uid}",
                    f"_SYSTEMD_USER_UNIT={unit}", "+", f"USER_UNIT={unit}")
        found.append(f"{unit}: " + " | ".join(done.stdout.splitlines()[-12:]))
    return "; ".join(found)


def enabled() -> list[str]:
    """The units the account's ``bootstrap.record`` names enabled."""
    return [line.split(" ", 1)[1] for line in root_read(paths()["record"]).splitlines()
            if line.startswith("enabled ")]


def units_active(units: list[str]) -> str:
    """Every unit of ``units`` and the account's qb gateway active, and qbd's socket."""
    names = [*units, "qb-gateway.service"]
    states = as_account("systemctl", "--user", "is-active", *names).stdout.split()
    qbd = subprocess.run(["systemctl", "is-active", "qbd.socket"], capture_output=True, text=True,
                         check=False, timeout=30).stdout.strip()
    down = [f"{u} {s}" for u, s in zip(names, states, strict=False) if s != "active"]
    if len(states) != len(names) or down or qbd != "active":
        raise Failure(f"not active: {down or states}, qbd.socket {qbd}")
    return f"{len(names)} user units and qbd.socket active: {', '.join(names)}"


def healthy(units: list[str], timeout: float) -> str:
    """``units_active`` within ``timeout`` seconds; else a Failure with their journals."""
    try:
        return poll("every unit active", timeout, lambda: units_active(units))
    except Failure as e:
        states = as_account("systemctl", "--user", "is-active", *units).stdout.split()
        raise Failure(f"{e}; {unit_logs([u for u, s in zip(units, states, strict=False) if s != 'active'])}") from e


def paseka(*args: str) -> subprocess.CompletedProcess[str]:
    return as_account(f"{paths()['bin']}/paseka", *args)


def doctor(timeout: float) -> str:
    """``paseka doctor`` as the account exiting 0 within ``timeout`` seconds."""
    def probe() -> str:
        done = paseka("doctor")
        if done.returncode != 0:
            failed = [x for x in done.stdout.splitlines() if not x.startswith("ok ")]
            raise Failure(f"exit {done.returncode}: {failed or done.stdout[-500:]} {done.stderr.strip()[-300:]}")
        return f"exit 0, {len(done.stdout.splitlines())} lines ok"
    return poll("paseka doctor exit 0", timeout, probe)


def start_times() -> dict[str, int]:
    """The monotonic start of the main process of qb's gateway and of the engine, by unit."""
    done = as_account("systemctl", "--user", "show", "--property=Id,ExecMainStartTimestampMonotonic",
                      "qb-gateway.service", "paseka-engine.service")
    found: dict[str, int] = {}
    for block in done.stdout.strip().split("\n\n"):
        values = dict(line.split("=", 1) for line in block.splitlines() if "=" in line)
        if "Id" in values:
            found[values["Id"]] = int(values.get("ExecMainStartTimestampMonotonic") or 0)
    return found


def schema_versions(cfg: dict) -> dict[str, str]:
    """``PRAGMA user_version`` of each store of the install."""
    hive = tomllib.loads(root_read(paths()["hive"]))["db"]
    stores = {"engine journal": cfg["engine"]["journal"], "garden": cfg["garden"]["store"],
              "memory archive": cfg["memory"]["archive"], "hive": hive}
    versions = {}
    for name, path in stores.items():
        try:
            versions[name] = str(on_account({"sql": path, "query": "PRAGMA user_version", "args": []})[0][0])
        except (Failure, IndexError, TypeError) as e:
            versions[name] = f"unreadable ({e})"
    return versions


def leaves(table: dict, prefix: str = "") -> dict[str, object]:
    """Every value of a TOML table by its dotted key."""
    found: dict[str, object] = {}
    for key, value in table.items():
        if isinstance(value, dict):
            found.update(leaves(value, f"{prefix}{key}."))
        else:
            found[f"{prefix}{key}"] = value
    return found


def login_of(gateway: dict) -> dict:
    return next((x for x in gateway.get("logins", []) if x.get("name") == QB_LOGIN), {})


def snapshot() -> dict:
    """What the upgrade must keep or may change, read as root and as the account."""
    where = paths()
    cfg = config()
    files = {"telegram.token": where["token"], "SOUL.md": cfg["engine"]["soul_file"],
             "qb credential": where["cred"], "qbd bearer": where["bearer"],
             QBD_TOML: QBD_TOML, "hive.toml": where["hive"], "paseka.toml": where["toml"]}
    qb = {path: root_read(path) for path in (where["gateway"], QBD_TOML)}
    return {"config": cfg, "leaves": leaves(cfg), "sha": {k: root_sha(v) for k, v in files.items()},
            "gateway": tomllib.loads(qb[where["gateway"]]), "qb": qb, "enabled": enabled(),
            "versions": schema_versions(cfg), "started": start_times(),
            "version": paseka("--version").stdout.strip(), "at": time.monotonic_ns() // 1000}


def journal_turn(cfg: dict, marker: str) -> tuple[str, list[dict]]:
    """The id ``s<session>-t<turn>`` of the last turn of the owner session whose messages hold
    ``marker``, and those messages."""
    rows = on_account({"sql": cfg["engine"]["journal"], "query": JOURNAL,
                       "args": [cfg["engine"]["owner_session"]]})
    turns: dict[tuple[int, int], list[str]] = {}
    for session, turn, message in rows:
        turns.setdefault((session, turn), []).append(message)
    held = [key for key, messages in turns.items() if any(marker in m for m in messages)]
    if not held:
        raise Failure(f"no turn of {cfg['engine']['owner_session']} in the journal holds {marker!r} "
                      f"({len(turns)} turns)")
    key = held[-1]
    return f"s{key[0]}-t{key[1]}", [json.loads(m) for m in turns[key]]


def owner_turn(api: BotApi, text: str) -> str:
    """The bot's answer to the owner's message ``text``, sent through the fake Bot API."""
    since = len(api.sent)
    models = len(Vendor.models)
    api.push(text)
    deadline = time.monotonic() + TURN_TIMEOUT
    while time.monotonic() < deadline:
        answered = [a for a in api.answers(since) if ANSWER in a]
        if answered:
            return answered[0]
        time.sleep(0.5)
    raise Failure(f"no answer {ANSWER!r} to the owner within {TURN_TIMEOUT} s: the bot sent "
                  f"{api.answers(since)}, getUpdates polled {api.polls} times, the vendor answered "
                  f"{len(Vendor.models) - models} calls, other vendor requests {Vendor.other[-5:]}; "
                  f"{unit_logs(['paseka-tg.service', 'paseka-inbox.service', 'paseka-engine.service', 'qb-gateway.service'])}")


def record_base_url(base: str, script: bytes, work: Path) -> str:
    """Runs TAG's bootstrap.sh ``script`` again when TAG records the sha256 of qb's config, so that
    gateway.toml with the login's base_url reaches the upgrade as TAG's own file, not as an edited
    one. A TAG without that record, the baseline, is left as it is: the upgrade compares its file
    with its template."""
    where = paths()
    if sudo("test", "-e", where["sums"]).returncode != 0:
        return f"{TAG} records no sha256 of qb's config"
    done = sudo("sh", "-s", "--", "--user", ACCOUNT, "--github", base, "--github-api", base,
                stdin=script, cwd=work, timeout=900)
    show(f"bootstrap.sh of {TAG} as root again", done)
    if done.returncode != 0:
        raise Failure(f"the rerun of {TAG}: exit {done.returncode}: {done.stdout.strip()[-300:]} "
                      f"{done.stderr.strip()[-500:]}")
    recorded, found = sums_of(where["sums"]).get(where["gateway"]), root_sha(where["gateway"])
    if recorded != found:
        raise Failure(f"after the rerun of {TAG} {where['sums']} holds {recorded} for {where['gateway']}, "
                      f"not its sha256 {found}")
    return f"{TAG} run again, which recorded the sha256 of gateway.toml with the base_url"


def install(base: str, token: Path, work: Path) -> str:
    """TAG's bootstrap.sh piped into ``sudo sh -s`` as the owner runs it (with --install-only
    this checkout's, the README's, which runs TAG's), then the qb sign-in through the root command
    it prints with the paste of the URL it prints, the gateway's login pointed at the fake vendor
    before it; without --install-only ``record_base_url`` last."""
    token_url = f"http://{VENDOR[0]}:{VENDOR[1]}/v1/oauth/token"
    script = (ROOT / "deploy/bootstrap.sh").read_bytes() if INSTALL_ONLY else \
        git("show", f"{TAG}:deploy/bootstrap.sh")
    done = sudo("sh", "-s", "--", "--user", ACCOUNT, "--profile", "full", "--github", base,
                "--github-api", base, "--qb-token-url", token_url, "--lang", "en", "--token-file",
                str(token), "--owner-id", str(OWNER), "--bot-name", BOT_NAME,
                stdin=script, cwd=work, timeout=900)
    show(f"bootstrap.sh of {TAG} as root", done)
    lines = [x for x in done.stdout.splitlines() if x.strip()]
    if INSTALL_ONLY and f"running bootstrap.sh of {TAG}" not in lines:
        raise Failure(f"the README's command did not run the bootstrap.sh of {TAG}, the newest stable "
                      f"release: exit {done.returncode}: {lines[:3]} {done.stderr.strip()[-500:]}")
    if done.returncode != 0 or not lines or \
            not lines[-1].startswith(f"installed for the account {ACCOUNT}, profile full"):
        raise Failure(f"exit {done.returncode}: {lines[-3:]} {done.stderr.strip()[-500:]}")
    where = paths()
    finish = f"sh {where['kept']} --user {ACCOUNT} --qb-code-file -"
    said = [x for x in lines if x.startswith("no terminal for qb login: ") and x.endswith(f"as root: {finish}")]
    state = next((m.group(1) for x in lines
                  if (m := re.fullmatch(r"https://\S*[?&]state=([A-Za-z0-9_-]+)\S*", x))), None)
    if not said or state is None:
        raise Failure(f"no line naming {finish!r} with the authorize URL after it: {lines[-4:]}")
    inserted = on_account({"insert": where["gateway"], "after": 'kind = "oauth_anthropic"',
                           "text": f'base_url = "http://{VENDOR[0]}:{VENDOR[1]}"'})
    grants = len(Vendor.grants)
    signed = sudo("sh", where["kept"], "--user", ACCOUNT, "--qb-code-file", "-",
                  stdin=f"{QB_CODE}#{state}\n".encode())
    show("qb sign-in with --qb-code-file -", signed)
    if signed.returncode != 0 or not signed.stdout.rstrip().endswith(
            f"signed the qb gateway of {ACCOUNT} in; reloaded qb-gateway.service of {ACCOUNT}"):
        raise Failure(f"{finish!r}: exit {signed.returncode} {signed.stdout.strip()[-300:]} {signed.stderr.strip()[-300:]}")
    if Vendor.grants[grants:] != [("authorization_code", QB_CODE)]:
        raise Failure(f"the fake vendor got the grants {Vendor.grants[grants:]}")
    restart = as_account("systemctl", "--user", "restart", "qb-gateway.service")
    if restart.returncode != 0:
        raise Failure(f"restart of qb-gateway.service: {restart.stderr.strip()}")
    SECRETS["qbd bearer"] = root_read(where["bearer"]).strip()
    downloads = len(GitHub.seen)
    recorded = "" if INSTALL_ONLY else f"; {record_base_url(base, script, work)}"
    return (f"exit 0, profile full, {downloads} downloads from the fake GitHub; the login's "
            f"base_url {inserted} in gateway.toml, signed in through {finish!r}{recorded}")


def write_data(api: BotApi, state: dict) -> list[tuple[str, Callable[[], str]]]:
    """The checks that write the data of the install while TAG runs; each keeps in ``state`` what
    the checks after the upgrade read again."""
    def turn() -> str:
        answer = owner_turn(api, FIRST_TURN)
        cfg = config()
        turn_id, messages = poll("the owner's turn in the journal", 30, lambda: journal_turn(cfg, FIRST_TURN))
        status = c_http(cfg["engine"]["c6_socket"], "status",
                        {"session": cfg["engine"]["owner_session"], "turn": turn_id})
        state["turn"], state["messages"] = turn_id, messages
        return (f"the bot answered {answer!r}; turn {turn_id} of {len(messages)} messages in the "
                f"journal, C6 status {status.get('turn')}")

    def fact() -> str:
        socket = config()["garden"]["socket"]
        proposed = c_http(socket, "propose", {"fact": FACT, "entity": "Orsolya Varga", "kind": "person",
                                              "source_kind": "owner", "source_ref": "msg:1"})
        outcome = proposed
        if proposed.get("status") == "seeded":
            took = c_http(socket, "seedbed_take", {"limit": 100})
            refs = [r["ref"] for r in took["records"] if r["candidate"]["fact"] == FACT]
            done = c_http(socket, "seedbed_done", {"items": [{"ref": ref} for ref in refs]})
            outcome = next((o for item in done["items"] for o in item["outcomes"]), {})
        if outcome.get("status") != "accepted":
            raise Failure(f"propose answered {proposed}, then {outcome}")
        state["fact"] = outcome.get("fact_id")
        found = poll("the fact found", 60, lambda: find_fact(socket))
        return f"proposed {proposed.get('status')}, fact {state['fact']} accepted; search: {found}"

    def entry() -> str:
        socket = config()["memory"]["socket"]
        stored = c_http(socket, "put", {"source": "notes", "external_id": "upgrade-check-note",
                                        "who": "owner", "at": int(time.time()), "kind": "text/plain",
                                        "text": NOTE.decode(), "bytes_b64": base64.b64encode(NOTE).decode()})
        if stored.get("status") != "stored":
            raise Failure(f"put answered {stored}")
        state["entry"] = stored["id"]
        return f"entry {stored['id'][:16]} stored, {read_entry(socket, stored['id'])}"

    def meal() -> str:
        socket = config()["plugins"]["socket"]
        plugin(socket, {"op": "toggle", "plugin": "nutrition", "enabled": True})
        # Its program answers once the host migrated and seeded its store.
        poll("nutrition_day of the plugin turned on", 60, lambda: str(plugin(
            socket, {"op": "call", "plugin": "nutrition", "tool": "nutrition_day", "args": {}})))
        day = (datetime.date.today() - datetime.timedelta(days=1)).isoformat()
        logged = plugin(socket, {"op": "call", "plugin": "nutrition", "tool": "nutrition_log", "args": {
            "words": "a synthetic soup", "at": f"{day} 12:00", "force": True,
            "items": [{"description": "soup", "values": {
                "energy_kcal": 321, "protein_g": 12.5, "fat_g": 8, "carbs_g": 30, "sat_fat_g": 2,
                "free_sugar_g": 4, "fibre_g": 5}}]}})
        state["day"], state["meal"] = logged["meal"].get("day", day), logged["meal"]["meal_id"]
        return f"nutrition on, meal {state['meal']} of {state['day']} logged; {day_meals(socket, state['day'])}"

    def card() -> str:
        created = hive("create", "--title", CARD, "--goal", "Synthetic goal of the upgrade check.",
                       "--step", "1", "--source", "msg:1", "--created-by", "owner", "--hold",
                       "--acceptance", "true", "--json")
        state["card"] = created["id"]
        shown = hive("show", created["id"], "--json")
        return f"card {created['id']} {created.get('state')}, shown with the title {shown.get('title')!r}"

    return [(f"{TAG}: owner turn through the Bot API", turn), (f"{TAG}: garden fact", fact),
            (f"{TAG}: archive entry", entry), (f"{TAG}: nutrition meal", meal),
            (f"{TAG}: held hive card", card)]


def find_fact(socket: str) -> str:
    found = c_http(socket, "search", {"q": FACT_QUERY, "no_miss": True})
    facts = [f.get("fact") for f in found.get("facts", [])]
    if FACT not in facts:
        raise Failure(f"search {FACT_QUERY!r} found {facts}")
    return f"{len(facts)} facts, the fact among them, lexical_only {found.get('lexical_only', False)}"


def read_entry(socket: str, entry: str) -> str:
    read = c_http(socket, "read", {"id": entry})
    if base64.b64decode(read.get("bytes_b64", "")) != NOTE:
        raise Failure(f"read {entry} answered other bytes: {read}")
    return f"read back, {read.get('len')} bytes"


def day_meals(socket: str, day: str) -> str:
    shown = plugin(socket, {"op": "call", "plugin": "nutrition", "tool": "nutrition_day", "args": {"day": day}})
    meals = shown.get("meals", [])
    if not meals:
        raise Failure(f"nutrition_day {day} answered no meal: {shown}")
    return f"nutrition_day {day}: {len(meals)} meal(s)"


def hive(*args: str) -> dict:
    """The JSON a ``paseka-hive`` command prints as the account."""
    done = as_account(f"{paths()['bin']}/paseka-hive", *args)
    if done.returncode != 0:
        raise Failure(f"paseka-hive {args[0]}: exit {done.returncode} {done.stderr.strip()[-500:]}")
    return json.loads(done.stdout)


def fill(template: str, keep: tuple[str, ...], **values: str) -> str:
    """``template`` filled as bootstrap.sh's ``fill`` fills it: a line ``#<tag> ...`` kept without
    that prefix when ``keep`` names the tag and dropped otherwise, each ``@KEY@`` replaced."""
    lines = []
    for line in template.splitlines():
        tagged = re.match(r"#([a-z_]+)( |$)", line)
        if tagged:
            if tagged.group(1) not in keep:
                continue
            line = re.sub(r"^#[a-z_]+ ?", "", line)
        for key, value in values.items():
            line = line.replace(f"@{key}@", value)
        lines.append(line + "\n")
    return "".join(lines)


def qb_files(template: Callable[[str], str], login: dict, bearer: str) -> dict[str, str]:
    """gateway.toml and qbd.toml as bootstrap.sh fills ``template(name)`` for this host: the
    account's paths, the login, ``bearer``, the sha256 of the gateway's bearer, the token_url and
    base_url (bootstrap.sh's ``with_base``) of ``login``, and the latest models, which a template
    of a release that names its models has no place for."""
    where = paths()
    keep = ("token_url",) if login.get("token_url") else ()
    gateway = fill(template("gateway.toml.in"), keep, RUNTIME_DIR=where["runtime"], CREDENTIALS=where["creds"],
                   LOGIN=QB_LOGIN, TOKEN_URL=login.get("token_url", ""), USAGE=where["usage"])
    if login.get("base_url"):
        kind = 'kind = "oauth_anthropic"\n'
        gateway = gateway.replace(kind, f'{kind}base_url = "{login["base_url"]}"\n')
    return {where["gateway"]: gateway,
            QBD_TOML: fill(template("qbd.toml.in"), (), LOGIN=QB_LOGIN, BEARER_SHA256=bearer,
                           SMALL_MODEL='family = "sonnet", version = "latest"',
                           MAIN_MODEL='family = "opus", version = "latest"')}


def gateway_client(qbd: str) -> list[str]:
    """The bearer_sha256 of each client ``gateway`` of the qbd.toml text ``qbd``."""
    return [x.get("bearer_sha256", "") for x in tomllib.loads(qbd).get("clients", []) if x.get("name") == "gateway"]


def sums_of(path: str) -> dict[str, str]:
    """The paths and sha256 of the sums file ``path`` bootstrap.sh writes, in sha256sum's format."""
    found = {}
    for line in root_read(path).splitlines():
        value, sep, name = line.partition("  ")
        if not sep or not re.fullmatch(r"[0-9a-f]{64}", value):
            raise Failure(f"{path} holds the line {line!r}")
        found[name] = value
    return found


def unit_times(unit: str, user: bool) -> dict[str, int]:
    """The monotonic timestamps (µs) of ``unit``'s last transitions, a unit of the account's
    manager when ``user``; ``active`` 1 while it runs."""
    keys = ("ActiveState", "ActiveEnterTimestampMonotonic", "ActiveExitTimestampMonotonic",
            "InactiveEnterTimestampMonotonic", "InactiveExitTimestampMonotonic")
    command = ("systemctl", *(("--user",) if user else ()), "show", "-p", ",".join(keys), unit)
    done = as_account(*command) if user else sudo(*command)
    values = dict(x.split("=", 1) for x in done.stdout.splitlines() if "=" in x)
    return {"active": int(values.get("ActiveState") == "active"),
            **{k.removesuffix("TimestampMonotonic"): int(values.get(k) or 0) for k in keys[1:]}}


def qb_upgrade_checks(before: dict, after: dict, run: subprocess.CompletedProcess[str]) -> list[tuple[str, Callable[[], str]]]:
    """The checks of the qb part of the upgrade (ADR-0114, amendment of 2026-12-07): TAG's qb
    files, untouched but for the login's base_url the install put in, replaced with this
    checkout's templates filled with the host's values; their sha256 recorded, and paseka.toml's
    when the upgrade rewrote it; the engine stopped before qb went down and started once it was
    up. ``before`` and ``after`` are snapshots, ``after`` filled by the units check."""

    def now() -> dict:
        if not after:
            after.update(snapshot())
        return after

    def config() -> str:
        snap = now()
        login = login_of(before["gateway"])
        bearers = gateway_client(before["qb"][QBD_TOML])
        was = qb_files(lambda name: git("show", f"{TAG}:deploy/qb/{name}").decode("utf-8"), login,
                       bearers[0] if bearers else "")
        edited = [path for path, text in was.items() if before["qb"][path] != text]
        if edited:
            raise Failure(f"{edited} of the {TAG} install are not {TAG}'s templates filled for this host "
                          "with the login's base_url, so the upgrade rightly keeps them; this check needs them untouched")
        bearer = hashlib.sha256(root_read(paths()["bearer"]).encode()).hexdigest()
        want = qb_files(lambda name: (ROOT / "deploy/qb" / name).read_text(encoding="utf-8"), login, bearer)
        wrong = [path for path, text in want.items() if snap["qb"][path] != text]
        if wrong:
            raise Failure(f"{wrong} are not this checkout's templates filled with this host's values, "
                          f"the login's token_url and base_url among them")
        said = [f"upgraded {path} to this release's file for this host: it was as bootstrap.sh wrote it"
                for path in want if want[path] != was[path]]
        missing = [x for x in said if x not in run.stdout.splitlines()]
        if missing:
            raise Failure(f"the upgrade does not say {missing}")
        return (f"{', '.join(want)}: {len(said)} of {TAG}'s untouched files replaced with this checkout's "
                f"templates for this host, base_url {login.get('base_url')!r} and token_url "
                f"{login.get('token_url')!r} carried over")

    def recorded() -> str:
        snap = now()
        where = paths()
        want = {path: hashlib.sha256(text.encode()).hexdigest() for path, text in snap["qb"].items()}
        found = sums_of(where["sums"])
        if found != want:
            raise Failure(f"{where['sums']} holds {found}, not {want}")
        toml = snap["sha"]["paseka.toml"]
        rewritten = before["sha"]["paseka.toml"] != toml
        if sudo("test", "-e", where["account_sums"]).returncode == 0:
            if sums_of(where["account_sums"]).get(where["toml"]) != toml:
                raise Failure(f"{where['account_sums']} lacks the sha256 {toml} of paseka.toml")
            told = f"{where['account_sums']} with paseka.toml's"
        elif rewritten:
            raise Failure(f"the upgrade rewrote paseka.toml and {where['account_sums']} is missing")
        else:
            told = f"paseka.toml not rewritten, no {where['account_sums']}"
        return f"{where['sums']} with the sha256 of both files; {told}"

    def drained() -> str:
        snap = now()
        engine = unit_times("paseka-engine.service", True)
        stopped, started = engine["InactiveEnter"], engine["InactiveExit"]
        restarted, note = {}, ""
        gateway = "qb-gateway.service"
        if snap["started"].get(gateway, 0) > before["started"].get(gateway, 0):
            restarted[gateway] = unit_times(gateway, True)
        qbd = unit_times("qbd.service", False)
        if before["at"] < qbd["ActiveExit"] <= started:
            restarted["qbd.service"] = qbd
        elif qbd["ActiveExit"] > started:
            note = f"; qbd.service last exited at {qbd['ActiveExit']} µs, after the engine's start"
        if not restarted:
            return f"qb not restarted; the engine started at {started} µs{note}"
        if ENGINE_STOPPED not in run.stdout.splitlines():
            raise Failure(f"qb restarted ({sorted(restarted)}) and the upgrade does not say {ENGINE_STOPPED!r}")
        if not engine["active"] or not before["at"] < stopped <= started:
            raise Failure(f"the engine did not stop and start again in the upgrade: {engine}")
        for unit, times in restarted.items():
            if not stopped <= times["ActiveExit"] < times["ActiveEnter"] <= started:
                raise Failure(f"{unit} went down at {times['ActiveExit']} and up at {times['ActiveEnter']} µs, "
                              f"not between the engine's stop at {stopped} and its start at {started} µs")
        return (f"the engine stopped at {stopped} µs, then {' and '.join(sorted(restarted))} restarted, "
                f"then the engine started at {started} µs{note}")

    return [("upgrade: qb's config brought to this release", config),
            ("upgrade: qb's config sha256 recorded", recorded),
            ("upgrade: the engine stopped while qb restarted", drained)]


def upgrade_checks(before: dict, state: dict, api: BotApi,
                   run: subprocess.CompletedProcess[str]) -> list[tuple[str, Callable[[], str]]]:
    """The checks after the upgrade, against ``before``, the snapshot of TAG's install, and
    ``state``, what was written while it ran."""
    after: dict = {}

    def ran() -> str:
        lines = [x for x in run.stdout.splitlines() if x.strip()]
        if run.returncode != 0 or not lines or not lines[-1].startswith(f"installed for the account {ACCOUNT}, profile full"):
            raise Failure(f"exit {run.returncode}: {lines[-3:]} {run.stderr.strip()[-500:]}")
        return lines[-1]

    def units() -> str:
        now = enabled()
        lost = [u for u in before["enabled"] if u not in now]
        if lost:
            raise Failure(f"the upgrade no longer enables {lost}")
        active = healthy(now, 120)
        after.update(snapshot())
        new = [u for u in now if u not in before["enabled"]]
        return f"{active}{'; newly enabled ' + ', '.join(new) if new else ''}"

    def doctor_after() -> str:
        return doctor(120)

    def hive_rollout() -> str:
        done = paseka("doctor")
        stale = [x for x in done.stdout.splitlines() if x.startswith("ok rollout: ")]
        if stale:
            raise Failure(f"a hive service still runs another release: {stale}")
        return "no ok rollout line: the hive's services run the release the upgrade made current"

    def status() -> str:
        done = paseka("status")
        if done.returncode != 0:
            raise Failure(f"exit {done.returncode}: {done.stdout.strip()[-500:]} {done.stderr.strip()[-300:]}")
        session = next((x for x in done.stdout.splitlines() if x.startswith("session: ")), "")
        return f"exit 0, {session or done.stdout.splitlines()[:1]}"

    def owner() -> str:
        snap = after or snapshot()
        keys = ("telegram.owner_ids", "engine.owner_session", "engine.bot_name", "engine.language",
                "telegram.token_file")
        changed = [f"{k}: {before['leaves'].get(k)!r} -> {snap['leaves'].get(k)!r}" for k in keys
                   if before["leaves"].get(k) != snap["leaves"].get(k)]
        changed += [f"{name} changed" for name in ("telegram.token", "SOUL.md", "hive.toml")
                    if before["sha"][name] != snap["sha"][name]]
        if changed:
            raise Failure("; ".join(changed))
        return (f"token file, SOUL.md and hive.toml unchanged; owner {snap['leaves']['telegram.owner_ids']}, "
                f"session {snap['leaves']['engine.owner_session']}, bot {snap['leaves']['engine.bot_name']!r}")

    def sign_in() -> str:
        snap = after or snapshot()
        changed = [name for name in ("qb credential", "qbd bearer")
                   if before["sha"][name] != snap["sha"][name]]
        clients = [gateway_client(x["qb"][QBD_TOML]) for x in (before, snap)]
        if clients[0] != clients[1]:
            changed.append(f"qbd.toml's client gateway {clients[0]} -> {clients[1]}")
        old, new = login_of(before["gateway"]), login_of(snap["gateway"])
        changed += [f"gateway.toml {key}: {old.get(key)!r} -> {new.get(key)!r}"
                    for key in ("kind", "credentials", "base_url", "token_url") if old.get(key) != new.get(key)]
        changed += [f"gateway.toml {key}" for key in ("socket", "qbd_socket", "qbd_bearer_file")
                    if before["gateway"].get(key) != snap["gateway"].get(key)]
        if changed:
            raise Failure(f"changed: {changed}")
        return (f"the credential of {QB_LOGIN}, the qbd bearer, qbd.toml's client gateway by its "
                f"sha256 and the login and sockets of gateway.toml unchanged")

    def toml_kept() -> str:
        snap = after or snapshot()
        lost = sorted(k for k in before["leaves"] if k not in snap["leaves"])
        changed = sorted(k for k in before["leaves"] if k in snap["leaves"] and before["leaves"][k] != snap["leaves"][k])
        if lost or changed:
            raise Failure(f"lost {lost}, changed {[(k, before['leaves'][k], snap['leaves'][k]) for k in changed]}")
        added = sorted(k for k in snap["leaves"] if k not in before["leaves"])
        return f"all {len(before['leaves'])} keys kept with their values, {len(added)} added {added}"

    def journal() -> str:
        cfg = config()
        turn_id, messages = journal_turn(cfg, FIRST_TURN)
        if (turn_id, messages) != (state["turn"], state["messages"]):
            raise Failure(f"the journal holds turn {turn_id} with other messages than turn {state['turn']}")
        status = poll("C6 status of the turn", 60, lambda: str(c_http(
            cfg["engine"]["c6_socket"], "status",
            {"session": cfg["engine"]["owner_session"], "turn": state["turn"]})["turn"]))
        return f"turn {turn_id} with its {len(messages)} messages; C6 status {status}"

    def fact() -> str:
        cfg = config()
        found = poll("the fact found", 60, lambda: find_fact(cfg["garden"]["socket"]))
        health = c_http(cfg["garden"]["socket"], "health", {})
        if health.get("dense") != "ready":
            raise Failure(f"search: {found}; health {health}, the dense side not ready")
        return f"{found}; health dense ready"

    def entry() -> str:
        socket = config()["memory"]["socket"]
        return f"entry {state['entry'][:16]} " + poll("the entry read", 60, lambda: read_entry(socket, state["entry"]))

    def meal() -> str:
        socket = config()["plugins"]["socket"]
        return poll("the meal read", 60, lambda: day_meals(socket, state["day"]))

    def card() -> str:
        shown = hive("show", state["card"], "--json")
        if shown.get("title") != CARD:
            raise Failure(f"card {state['card']} shows {shown}")
        return f"card {state['card']} {shown.get('state')} with its title"

    def turn() -> str:
        answer = owner_turn(api, SECOND_TURN)
        cfg = config()
        turn_id, _ = poll("the new turn in the journal", 30, lambda: journal_turn(cfg, SECOND_TURN))
        return f"the bot answered {answer!r}; turn {turn_id} in the journal after {state['turn']}"

    checks = [("upgrade: bootstrap.sh of this checkout", ran),
              ("upgrade: every unit of the install active", units),
              ("upgrade: paseka doctor", doctor_after),
              ("upgrade: hive services on the new release", hive_rollout),
              ("upgrade: paseka status", status),
              ("upgrade: token, owner and bot name kept", owner),
              ("upgrade: qb sign-in kept", sign_in),
              ("upgrade: paseka.toml keeps every key", toml_kept),
              ("upgrade: journal keeps the owner turn", journal),
              ("upgrade: garden finds the fact", fact),
              ("upgrade: archive reads the entry", entry),
              ("upgrade: nutrition keeps the meal", meal),
              ("upgrade: hive keeps the card", card)]
    checks += qb_upgrade_checks(before, after, run)
    checks.append(("upgrade: a new owner turn answered", turn))
    return checks


def run(cache: Path, release: Path, work: Path) -> int:
    started = time.monotonic()
    for command in (("sysctl", "-w", "net.ipv4.ip_unprivileged_port_start=443"),
                    ("tee", "-a", "/etc/hosts")):
        done = sudo(*command, stdin=f"127.0.0.9 {' '.join(VENDOR_HOSTS)}\n".encode())
        if done.returncode != 0:
            raise Failure(f"sudo {' '.join(command)}: {done.stderr.strip()}")
    fetch_tag()
    routes = baseline(cache)
    base = serve(routes)
    try:
        vendor = http.server.ThreadingHTTPServer(VENDOR, Vendor)
    except OSError as e:
        raise Failure(f"bind {VENDOR}: {e}") from e
    vendor.daemon_threads = True
    threading.Thread(target=vendor.serve_forever, daemon=True).start()
    api = BotApi()
    threading.Thread(target=api.serve_forever, daemon=True).start()
    token = make_account(work, api.server_port, routes[f"{REPO}/releases/download/{TAG}/{ASSET}"])
    checks = Checks()
    timings = [f"assets {time.monotonic() - started:.0f} s"]

    mark = time.monotonic()
    if not checks.run(f"{TAG}: install as root, profile full, qb signed in",
                      lambda: install(base, token, work)):
        return 1
    units = enabled()
    checks.run(f"{TAG}: every unit of the install active", lambda: healthy(units, 120))
    checks.run(f"{TAG}: paseka doctor", lambda: doctor(120))
    timings.append(f"{TAG} install {time.monotonic() - mark:.0f} s")
    mark = time.monotonic()
    state = Written()
    for title, probe in write_data(api, state):
        checks.run(title, probe)
    before = snapshot()
    timings.append(f"data {time.monotonic() - mark:.0f} s")
    if INSTALL_ONLY:
        info(f"durations: {', '.join(timings)}, all {time.monotonic() - started:.0f} s")
        if checks.passed:
            annotate("notice", f"clean install of {TAG} passed", "\n".join(checks.passed))
        return 1 if checks.failed else 0

    mark = time.monotonic()
    upgraded = sudo("sh", "deploy/bootstrap.sh", "--user", ACCOUNT, "--release-dir", str(release),
                    "--github", base, "--github-api", base, cwd=ROOT, timeout=900)
    show("bootstrap.sh of this checkout as root", upgraded)
    timings.append(f"upgrade {time.monotonic() - mark:.0f} s")
    mark = time.monotonic()
    for title, probe in upgrade_checks(before, state, api, upgraded):
        checks.run(title, probe)
    timings.append(f"checks {time.monotonic() - mark:.0f} s")

    try:
        after = snapshot()
    except Failure as e:
        info(f"no snapshot after the upgrade: {e}")
    else:
        info(f"paseka --version: {before['version']} -> {after['version']}")
        info("store schema versions: " + ", ".join(
            f"{k} {v} -> {after['versions'].get(k)}" for k, v in before["versions"].items()))
        info("main process started (monotonic us): " + ", ".join(
            f"{k} {v} -> {after['started'].get(k)}" for k, v in before["started"].items()))
    info(f"the fake vendor answered {len(Vendor.models)} Messages calls on {sorted(set(Vendor.models))}, "
         f"refused {Vendor.other[:10]}; the Bot API: {api.polls} polls, methods it lacks {sorted(set(api.other))}")
    info(f"durations: {', '.join(timings)}, all {time.monotonic() - started:.0f} s")
    if checks.passed:
        annotate("notice", f"upgrade from {TAG} passed", "\n".join(checks.passed))
    return 1 if checks.failed else 0


def main(argv: list[str]) -> int:
    global TAG, INSTALL_ONLY
    usage = "usage: upgrade_run.py [--from TAG] [--install-only] BASELINE RELEASE_DIR|- WORKDIR"
    while argv and argv[0].startswith("--"):
        if argv[0] == "--from" and len(argv) > 1 and re.fullmatch(r"v[0-9][0-9A-Za-z.-]*", argv[1]):
            TAG, argv = argv[1], argv[2:]
        elif argv[0] == "--install-only":
            INSTALL_ONLY, argv = True, argv[1:]
        else:
            print(usage, file=sys.stderr)
            return 2
    if len(argv) != 3 or (argv[1] == "-") != INSTALL_ONLY:
        print(usage, file=sys.stderr)
        return 2
    cache, release, work = (Path(a).resolve() for a in argv)
    work.mkdir(parents=True, exist_ok=True)
    try:
        return run(cache, release, work)
    except (Failure, OSError, subprocess.SubprocessError) as e:
        annotate("error", f"upgrade from {TAG}", str(e))
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
