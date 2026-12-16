"""Answer latency of a detached owner turn through the release's daemons (ADR-0140).

``python3 ci/answer_latency.py RELEASE_DIR WORKDIR`` runs ``paseka-engine serve``, ``paseka-hive-mcp
serve``, the release's ``hive.py daemon``, ``paseka-inbox serve`` with ``inbox.deliver`` and
``paseka-tg`` on one scratch root under WORKDIR, with a fake C4G gateway and the fake Bot API of
``ci/upgrade_run.py``. The owner's message runs past ``engine.detach_after`` until its hand-off is
sent, then its turn ends with an answer. The figure runs from the gateway's send of that answer to
the Bot API's receipt of the secretary's answer of the inbox turn the hive's ``task_result`` starts.
The hive's ``poll_s`` and the daemon's ``--interval`` are 3600 s, so only the end notice and the
wake can carry the turn's end on time. It prints the figure as one ``<name> <value>`` line and in a
``::notice`` with its stages, and exits 1 when it is LIMIT_S or more or the answer never comes.
"""

from __future__ import annotations

import argparse
import os
import select
import shlex
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
from collections import Counter
from contextlib import closing
from pathlib import Path
from typing import IO

from annotations import annotate
from engine_idle import SETTING_ENVS, read_turn, ready, text_of, turn_stream, write_config
from inbox_load import Failure, call, spawn, stop
from upgrade_run import OWNER, TOKEN, BotApi, poll

TITLE = "answer-latency"
FIGURE = "answer_latency_ms"
LIMIT_S = 10.0
DETACH_AFTER_S = 1
# The hive's poll of a turn card's run and the daemon's pass interval: longer than the run.
POLL_S = 3600
READY_TIMEOUT = 30.0
TURN_TIMEOUT = 60.0
ANSWER_TIMEOUT = 60.0
PROMPT_USAGE = 1000
MCP_TOKEN = "synthetic-latency-token-0123456789abcdef"
OWNER_SESSION = f"agent:main:telegram:dm:{OWNER}"
# The engine's English hand-off of a detached turn starts so.
HAND_OFF = "This will take a bit"
HEADER = "[INTERNAL BACKGROUND EVENT"
# No MarkdownV2 escapes in the texts, so the Bot API receives them as written.
OWNER_PROMPT = "Find the synthetic latency report and tell me what it says"
FINAL = "The synthetic latency report says every hive is calm"
ANSWER = "Your background task finished and the synthetic latency report says every hive is calm"
OTHER = "Synthetic answer"
LOG_LINES = 40

HIVE_CONFIG = """db = "{hive}/hive.db"
workspaces = "{hive}/cards"
delivery = "paseka"
inbox_socket = "{inbox_socket}"
inbox_producer_key_file = "{producer_key}"
results_dir = "{hive}/out"
owner_actor = "owner"
owner_tz = "UTC"
card_show_command = "hive.py show"
script_env_file = "{hive}/agent.env"
steward_dir = "{hive}/steward"
rotation_log = "{hive}/rotation.jsonl"
gateway_socket = "{hive}/judge.sock"
concurrency = 2
max_rounds = 2
heartbeat_stale_s = 120
spawn_grace_s = 90
gate_timeout_s = 300
held_long_s = 259200
pick_window = 12
launcher = "popen"

[ladder.5]
claude = {{ model = "claude-large", effort = "high" }}
codex = {{ model = "codex-large", effort = "high" }}
[ladder.4]
claude = {{ model = "claude-large", effort = "high" }}
codex = {{ model = "codex-large", effort = "high" }}
[ladder.3]
claude = {{ model = "claude-large", effort = "medium" }}
codex = {{ model = "codex-large", effort = "medium" }}
[ladder.2]
claude = {{ model = "claude-small", effort = "high" }}
codex = {{ model = "codex-large", effort = "medium" }}
[ladder.1]
claude = {{ model = "claude-small", effort = "medium" }}
codex = {{ model = "codex-small", effort = "medium" }}

[vendors.claude]
live_input = false
weight = 1.0
binary = ["/bin/false"]
home = "{hive}"
tag_launcher = true

[vendors.codex]
live_input = false
weight = 1.0
binary = ["/bin/false"]
home = "{hive}"
tag_launcher = false

[executors.engine]
command = ["{engine}", "turn", "--config", "{engine_config}"]
poll_s = {poll_s}
call_timeout_s = 30
timeout_s = 86400
cooldown_s = 300

[budget]
low_weekly_left_pct = 0
low_max_step = 2
limits_ttl_s = 900

[head_env]

[gate_env]

[script_env]

[texts]
workspace_context = "{texts}/workspace-context.md.sample"
report_request = "{texts}/report-request.txt.sample"
series_news_note = "{texts}/series-news-note.txt.sample"
result_note = "{texts}/result-note.txt.sample"
missed_note = "{texts}/missed-note.txt.sample"
steward_prompt = "{texts}/steward-prompt.txt.sample"
steward_alert = "{texts}/steward-alert.txt.sample"

[judge]
max_tokens = 1024
timeout_s = 30
retry_s = 300
routes = {{ 1 = "judge-light", 2 = "judge-light", 3 = "judge-standard", 4 = "judge-deep", 5 = "judge-deep" }}

[steward]
route = "steward"
max_tokens = 2048
timeout_s = 30

[reminders]
tg_binary = "{tg}"
tg_config = "{tg_config}"

[admission]
urgent_sources = []

[head_isolation]
enabled = false
"""

# Only the owner's turn on the main channel, paseka-tg's `telegram`, is seated for a detach.
ENGINE_SETTINGS = """c6_socket = "{c6}"
owner_session = "{owner}"
default_route = "main"
main_channel = "telegram"
detach_after = {detach_after}
mcp_servers = "hive"

[engine.mcp.hive]
url = "http://127.0.0.1:{port}/mcp"
env_file = "{env_file}"
timeout = 150
connect_timeout = 10
"""


class Exited(Exception):
    """A daemon of the run exited."""


class Gateway:
    """The fake C4G gateway on ``path``: the owner's turn gets FINAL once ``release`` is set, an
    inbox turn ANSWER and any other turn OTHER. It keeps the time it sent FINAL and the time an
    inbox turn's request arrived."""

    def __init__(self, path: Path) -> None:
        self.release = threading.Event()
        self.ended = threading.Event()
        self.lock = threading.Lock()
        self.end_at: float | None = None
        self.inbox_at: float | None = None
        self.counts: Counter[str] = Counter()
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.bind(str(path))
        self.listener.listen(16)
        threading.Thread(target=self.accept, daemon=True).start()

    def count(self, name: str) -> None:
        with self.lock:
            self.counts[name] += 1

    def accept(self) -> None:
        while True:
            conn, _ = self.listener.accept()
            threading.Thread(target=self.answer, args=(conn,), daemon=True).start()

    def answer(self, conn: socket.socket) -> None:
        with conn:
            try:
                request = read_turn(conn)
            except (Failure, OSError):
                self.count("cut")
                return
            if request is None:
                return
            users = [m for m in request["messages"] if m["role"] == "user"]
            text = text_of(users[-1]) if users else ""
            if HEADER in text:
                kind, reply = "inbox", ANSWER
                with self.lock:
                    self.inbox_at = self.inbox_at or time.time()
            elif OWNER_PROMPT in text:
                kind, reply = "owner", FINAL
                self.count("owner_held")
                if not self.release.wait(TURN_TIMEOUT):
                    self.count("owner_unreleased")
                    return
            else:
                kind, reply = "other", OTHER
            self.count(kind)
            try:
                conn.sendall(turn_stream({"type": "text_delta", "text": reply}, "end",
                                         PROMPT_USAGE))
            except OSError:
                self.count("cut")
                return
            if kind == "owner":
                with self.lock:
                    self.end_at = self.end_at or time.time()
                self.ended.set()


class Harness:
    """The daemons of one scratch root, the fakes and the run's figures."""

    def __init__(self, release: Path, root: Path) -> None:
        self.release, self.root = release, root
        self.hive_dir = root / "hive"
        self.hive_db = self.hive_dir / "hive.db"
        self.store = root / "inbox"
        self.inbox_sock = str(root / "inbox.sock")
        self.engine_sock = root / "c6" / "engine.sock"
        self.engine_config: Path | None = None
        self.procs: dict[str, subprocess.Popen] = {}
        self.logs: dict[str, Path] = {}
        self.api = BotApi()
        threading.Thread(target=self.api.serve_forever, daemon=True).start()
        self.gateway = Gateway(root / "qb.sock")

    def binary(self, name: str) -> str:
        return str(self.release / name)

    def log(self, name: str) -> IO[bytes]:
        self.logs[name] = self.root / f"{name}.log"
        return self.logs[name].open("wb")

    def drain(self, name: str, stream: IO[bytes]) -> None:
        """Copies the rest of ``stream`` into the log of ``name`` on a thread of its own."""
        log = self.log(name)

        def copy() -> None:
            with log as out:
                for line in stream:
                    out.write(line)
                    out.flush()
        threading.Thread(target=copy, daemon=True).start()

    def alive(self) -> None:
        for name, proc in self.procs.items():
            if proc.poll() is not None:
                raise Exited(f"{name} exited with status {proc.returncode}")

    def hive_rows(self, query: str, args: tuple = ()) -> list[tuple]:
        """The rows of ``query`` on the hive's store opened read-only."""
        try:
            with closing(sqlite3.connect(f"file:{self.hive_db}?mode=ro", uri=True)) as db:
                return db.execute(query, args).fetchall()
        except sqlite3.Error as e:
            raise Failure(f"hive store: {e}") from None

    def hive_command(self) -> Path:
        """The hive's command: the release's ``hive.py`` with its runtime wheels importable."""
        hive = self.release / "hive-py"
        wheels = ":".join(str(w) for w in sorted((hive / "wheels").glob("*.whl")))
        command = self.root / "bin" / "paseka-hive"
        command.parent.mkdir()
        command.write_text(
            f"#!/bin/sh\nPYTHONPATH={shlex.quote(wheels)}\nexport PYTHONPATH\n"
            f"exec {shlex.quote(sys.executable)} {shlex.quote(str(hive / 'scripts/hive.py'))} "
            '"$@"\n',
            encoding="utf-8",
        )
        command.chmod(0o755)
        return command

    def start_hive_mcp(self, command: Path, hive_config: Path) -> int:
        """Starts ``paseka-hive-mcp serve`` on a free loopback port; that port."""
        token = self.root / "hive-mcp.token"
        secret(token, MCP_TOKEN + "\n")
        config = self.root / "hive-mcp.toml"
        config.write_text(
            f'[hive_mcp]\nlisten = "127.0.0.1:0"\ntoken_file = "{token}"\n'
            f'hive_command = "{command}"\nhive_config = "{hive_config}"\n'
            'actor = "secretary"\ntimeout = 60\n',
            encoding="utf-8",
        )
        proc = subprocess.Popen(
            [self.binary("paseka-hive-mcp"), "serve", "--config", str(config)],
            cwd=self.root, env=base_env(self.root), stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
        )
        self.procs["paseka-hive-mcp"] = proc
        readable, _, _ = select.select([proc.stderr], [], [], READY_TIMEOUT)
        line = proc.stderr.readline().decode(errors="replace").strip() if readable else ""
        prefix = "paseka-hive-mcp: ready: "
        if not line.startswith(prefix):
            raise Failure(f"paseka-hive-mcp gave no ready line: {line or 'none'}")
        self.drain("paseka-hive-mcp", proc.stderr)
        return int(line.removeprefix(prefix).rsplit(":", 1)[1])

    def start_engine(self, port: int) -> Path:
        """Starts ``paseka-engine serve`` with the hive's tools on ``port``; its config."""
        work = self.root / "engine"
        skills = work / "skills"
        skills.mkdir(parents=True)
        self.engine_sock.parent.mkdir(mode=0o700)
        env_file = self.root / "hive-mcp.env"
        secret(env_file, f"Authorization=Bearer {MCP_TOKEN}\n")
        config = write_config(work, self.root / "qb.sock", skills)
        self.engine_config = config
        with config.open("a", encoding="utf-8") as f:
            f.write(ENGINE_SETTINGS.format(c6=self.engine_sock, owner=OWNER_SESSION,
                                           detach_after=DETACH_AFTER_S, port=port,
                                           env_file=env_file))
        env = {k: v for k, v in os.environ.items() if k not in SETTING_ENVS}
        engine = subprocess.Popen(
            [self.binary("paseka-engine"), "serve", "--config", str(config)],
            cwd=work, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self.procs["paseka-engine"] = engine
        ready(engine)
        self.drain("paseka-engine", engine.stderr)
        return config

    def start_inbox(self) -> None:
        self.store.mkdir(mode=0o700)
        (self.store / "ENABLED").touch(mode=0o600)
        self.procs["paseka-inbox"], _ = spawn(self.binary("paseka-inbox"), self.store,
                                              self.inbox_sock, str(self.engine_sock))

    def start_daemon(self, command: Path, config: Path) -> None:
        """Starts ``hive.py daemon`` and waits for its first pass."""
        env = {**base_env(self.root), "HIVE_CONFIG": str(config)}
        with self.log("hive-daemon") as out:
            self.procs["hive-daemon"] = subprocess.Popen(
                [str(command), "--config", str(config), "daemon", "--interval", str(POLL_S)],
                cwd=self.hive_dir, env=env, stdin=subprocess.DEVNULL, stdout=out,
                stderr=subprocess.STDOUT,
            )

        def ticked() -> str:
            self.alive()
            if not self.hive_db.exists():
                raise Failure("no hive store yet")
            if not self.hive_rows("SELECT at FROM meta WHERE key='dispatcher_tick'"):
                raise Failure("no pass of the daemon yet")
            return "ticked"

        poll("the hive daemon's first pass", READY_TIMEOUT, ticked)

    def start_tg(self) -> None:
        """Starts ``paseka-tg`` on the fake Bot API and waits for its first poll."""
        work = self.root / "tg"
        work.mkdir()
        token = work / "token"
        secret(token, TOKEN + "\n")
        config = work / "paseka.toml"
        config.write_text(
            f'[telegram]\ntoken_file = "{token}"\n'
            f'base_url = "http://127.0.0.1:{self.api.server_port}/bot"\n'
            f'owner_ids = {OWNER}\nattachments_dir = "{work / "attachments"}"\n\n'
            f'[engine]\nc6_socket = "{self.engine_sock}"\n',
            encoding="utf-8",
        )
        with self.log("paseka-tg") as out:
            self.procs["paseka-tg"] = subprocess.Popen(
                [self.binary("paseka-tg"), "--config", str(config)],
                cwd=work, env={}, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=out,
            )

        def polled() -> str:
            self.alive()
            if not self.api.polls:
                raise Failure("no getUpdates yet")
            return "polled"

        poll("paseka-tg's first getUpdates", READY_TIMEOUT, polled)

    def setup(self) -> None:
        self.hive_dir.mkdir()
        for name in ("cards", "out", "steward"):
            (self.hive_dir / name).mkdir()
        command = self.hive_command()
        hive_config = self.hive_dir / "config.toml"
        port = self.start_hive_mcp(command, hive_config)
        engine_config = self.start_engine(port)
        self.start_inbox()
        hive_config.write_text(HIVE_CONFIG.format(
            hive=self.hive_dir, inbox_socket=self.inbox_sock,
            producer_key=self.store / "producer.key", engine=self.binary("paseka-engine"),
            engine_config=engine_config, poll_s=POLL_S, texts=self.release / "hive-py/texts",
            tg=self.binary("paseka-tg"), tg_config=self.root / "tg/paseka.toml",
        ), encoding="utf-8")
        self.start_daemon(command, hive_config)
        self.start_tg()

    def run(self) -> dict[str, int]:
        started = time.monotonic()
        self.setup()
        progress(f"daemons up after {time.monotonic() - started:.1f} s")
        self.api.push(OWNER_PROMPT)

        def handed_off() -> str:
            self.alive()
            texts = self.api.answers(0)
            if not any(text.startswith(HAND_OFF) for text in texts):
                raise Failure(f"the bot sent {texts}")
            return "handed off"

        poll("the hand-off of the detached turn", TURN_TIMEOUT, handed_off)
        self.gateway.release.set()
        if not self.gateway.ended.wait(TURN_TIMEOUT):
            raise Failure(f"the detached turn got no answer from the gateway within "
                          f"{TURN_TIMEOUT:.0f} s")
        progress("the detached turn's answer sent")

        def answered() -> float:
            self.alive()
            for at, text in self.api.timed_answers(0):
                if ANSWER in text:
                    return at
            raise Failure(f"the bot sent {self.api.answers(0)}")

        sent_at = poll("the secretary's answer", ANSWER_TIMEOUT, answered)
        return self.figures(sent_at)

    def figures(self, sent_at: float) -> dict[str, int]:
        """The figure and its stages in ms: the turn's end, the hive's end notice, the
        ``task_result`` published, the inbox turn's request, the answer's send."""
        cards = self.hive_rows("SELECT DISTINCT card_id FROM runs WHERE vendor='engine'")
        if len(cards) != 1:
            raise Failure(f"expected one turn card run, found {cards}")
        card = cards[0][0]
        notice = self.hive_rows(
            "SELECT min(at) FROM events WHERE card_id=? AND kind='turn_end_notice'", (card,))[0][0]
        published = self.hive_rows(
            "SELECT max(published_at) FROM outbox WHERE card_id=? AND kind='task_result'",
            (card,))[0][0]
        end_at, inbox_at = self.gateway.end_at, self.gateway.inbox_at
        if None in (notice, published, end_at, inbox_at):
            raise Failure(f"a stage has no time: turn end {end_at}, hive notice {notice}, "
                          f"published {published}, inbox turn {inbox_at}")
        return {
            FIGURE: ms(end_at, sent_at),
            "end_to_notice_ms": ms(end_at, notice),
            "notice_to_publish_ms": ms(notice, published),
            "publish_to_inbox_turn_ms": ms(published, inbox_at),
            "inbox_turn_to_send_ms": ms(inbox_at, sent_at),
        }

    def snapshot(self) -> str:
        """What the run sees of the daemons, the fakes and the hive's card, for a failure."""
        parts = [f"{name} " + ("running" if proc.poll() is None else f"exit {proc.returncode}")
                 for name, proc in self.procs.items()]
        if self.engine_config is not None:
            with self.engine_config.open("rb") as f:
                engine = tomllib.load(f)["engine"]
            parts.append("engine " + ", ".join(
                f"{key} {engine.get(key)!r}"
                for key in ("owner_session", "main_channel", "detach_after", "mcp_servers")))
        parts.append("gateway " + ", ".join(f"{k} {v}" for k, v in sorted(
            self.gateway.counts.items())))
        parts.append(f"Bot API polls {self.api.polls}, sent {self.api.answers(0)}, "
                     f"unknown {self.api.other}")
        queries = {
            "hive runs": "SELECT card_id, job, status FROM runs",
            "hive events": "SELECT kind FROM events WHERE card_id IN (SELECT card_id FROM runs) "
                           "ORDER BY id",
            "hive outbox": "SELECT event_id, published_at, error FROM outbox",
        }
        for name, query in queries.items():
            try:
                parts.append(f"{name} {self.hive_rows(query)}")
            except Failure as e:
                parts.append(str(e))
        try:
            status, _ = call(str(self.engine_sock), "status", {"session": OWNER_SESSION})
            parts.append(f"owner session {status}")
        except (Failure, OSError) as e:
            parts.append(f"owner session status failed: {e}")
        return "; ".join(parts)

    def dump_logs(self) -> None:
        for name, path in self.logs.items():
            lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
            print(f"::group::{name}: last {LOG_LINES} of {len(lines)} lines", flush=True)
            print("\n".join(lines[-LOG_LINES:]), flush=True)
            print("::endgroup::", flush=True)

    def stop(self) -> None:
        for proc in self.procs.values():
            stop(proc)
        self.api.shutdown()
        self.api.server_close()


def secret(path: Path, text: str) -> None:
    path.touch(mode=0o600)
    path.write_text(text, encoding="ascii")


def base_env(home: Path) -> dict[str, str]:
    return {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "HOME": str(home), "LANG": "C.UTF-8"}


def ms(start: float, end: float) -> int:
    return round((end - start) * 1000)


def progress(text: str) -> None:
    print(f"answer_latency: {text}", flush=True)


def summary(figures: dict[str, int]) -> str:
    return (
        f"detached turn's end to the secretary's answer sent: {figures[FIGURE]} ms "
        f"(limit {LIMIT_S * 1000:.0f} ms): turn end to the hive's end notice "
        f"{figures['end_to_notice_ms']} ms, notice to task_result published "
        f"{figures['notice_to_publish_ms']} ms, published to the inbox turn's model request "
        f"{figures['publish_to_inbox_turn_ms']} ms, that request to the Bot API's receipt of "
        f"the answer {figures['inbox_turn_to_send_ms']} ms; poll_s and daemon --interval "
        f"{POLL_S} s, engine.detach_after {DETACH_AFTER_S} s"
    )


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(prog="answer_latency.py")
    parser.add_argument("release")
    parser.add_argument("workdir")
    args = parser.parse_args(argv)
    root = Path(tempfile.mkdtemp(prefix="lat-", dir=args.workdir))
    harness = Harness(Path(args.release).resolve(), root)
    try:
        figures = harness.run()
    except (Failure, Exited, OSError, ValueError) as e:
        annotate("error", TITLE, f"{e}; {harness.snapshot()}")
        harness.dump_logs()
        return 1
    finally:
        harness.stop()
    print(FIGURE, figures[FIGURE])
    text = summary(figures)
    annotate("notice", TITLE, text)
    step_summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if step_summary:
        with open(step_summary, "a", encoding="utf-8") as f:
            f.write(f"### Answer latency of a detached turn\n\n{text}\n")
    if figures[FIGURE] >= LIMIT_S * 1000:
        annotate("error", TITLE, f"{figures[FIGURE]} ms is {LIMIT_S:.0f} s or more")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
