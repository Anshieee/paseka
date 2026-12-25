"""Mid-turn driver of the `paseka-engine` budgets in ``ci/budgets.sh`` (ADR-0010 section 4).

``python3 ci/engine_turn.py PASEKA_ENGINE WORKDIR`` runs ``PASEKA_ENGINE serve`` against a fake
gateway, fills one session through C6 `submit_turn` with a conversation of ``FILL_BYTES``, then
submits a turn with a photo of ``PHOTO_BYTES`` and a turn context. The gateway answers that turn's
first step `context_too_long`, so the engine compacts the conversation, and then the retried step
with a text. The driver samples the engine while each of the two steps waits for its answer, and
its private memory once the turn ended and the engine is idle. It prints one ``<name> <value>``
line per measurement. A step that does not carry the conversation, the photo and the context, or
a retry that is not compacted, is a failure.
"""

from __future__ import annotations

import base64
import os
import random
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

from engine_idle import (
    SETTLE_SECONDS,
    exited,
    quiesce,
    read_turn,
    ready,
    scrubbed_env,
    serve_config,
    skills,
    text_of,
    turn_stream,
    write_config,
)
from inbox_load import Failure, call, proc_field

FILL_BYTES = 1 << 20
FILL_TURNS = 8
# A turn holds a prompt and an answer of the same size.
TEXT_BYTES = FILL_BYTES // FILL_TURNS // 2
PHOTO_BYTES = 2 << 20
WAIT_SECONDS = 0.5
TURN_SECONDS = 60.0
PROMPT_TOKENS = 1000
KEY = "budget"
SUMMARY_ROUTE = "budget-summary"
PHOTO_PROMPT = "Budget photo turn."
CONTEXT = "Synthetic context of the budget photo turn."
SUMMARY = "## Goal\nMeasure the engine.\n\n## Completed Actions\n1. The session was filled."


def filler(n: int, size: int) -> str:
    """``size`` ASCII characters of synthetic words, distinct for each ``n``."""
    line = f"Synthetic line of part {n}, kept to fill the session of the budget run. "
    return (line * (size // len(line) + 1))[:size]


def sample(pid: int, state: str) -> dict[str, int]:
    """The peak, resident and private written memory of process ``pid`` now, in kB."""
    return {
        f"{state}_vmhwm_kb": proc_field(pid, "status", "VmHWM"),
        f"{state}_rss_kb": proc_field(pid, "smaps_rollup", "Rss"),
        f"{state}_private_kb": proc_field(pid, "smaps_rollup", "Private_Dirty"),
    }


class Gateway:
    """The fake C4G gateway: it answers a fill prompt with a text of ``TEXT_BYTES``, the first
    step of the photo turn with `context_too_long`, a summary request with ``SUMMARY`` and the
    retried step with a short text; ``samples`` holds the engine's memory in both steps."""

    def __init__(self, path: Path, photo: str) -> None:
        self.photo = photo
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.bind(str(path))
        self.listener.listen(8)
        self.pid = 0
        self.filled = 0
        self.steps: list[int] = []
        self.summaries = 0
        self.samples: dict[str, int] = {}
        self.errors: list[str] = []
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self) -> None:
        while True:
            try:
                conn, _ = self.listener.accept()
            except OSError:
                return
            with conn:
                try:
                    self.answer(conn)
                except (Failure, OSError, ValueError, KeyError, IndexError, TypeError) as e:
                    self.errors.append(f"fake gateway: {e!r}")

    def answer(self, conn: socket.socket) -> None:
        request = read_turn(conn)
        if request is None:
            return
        if request["route"] == SUMMARY_ROUTE:
            self.summaries += 1
            conn.sendall(self.text(SUMMARY))
        elif any(PHOTO_PROMPT in text_of(m) for m in request["messages"]):
            conn.sendall(self.photo_step(request))
        else:
            conn.sendall(self.text(filler(1000 + self.filled, TEXT_BYTES)))
            self.filled += 1

    def text(self, text: str) -> bytes:
        return turn_stream({"type": "text_delta", "text": text}, "end", PROMPT_TOKENS)

    def photo_step(self, request: dict) -> bytes:
        *_, photo, context = request["messages"]
        images = [b["base64"] for b in photo["content"] if b["type"] == "image"]
        if images != [self.photo] or CONTEXT not in text_of(context):
            raise Failure("a step of the photo turn without its photo or its context")
        self.steps.append(sum(len(text_of(m)) for m in request["messages"]))
        del request, photo, images
        time.sleep(WAIT_SECONDS)
        if len(self.steps) > 1:
            self.samples |= sample(self.pid, "retry")
            return self.text("A synthetic photo.")
        self.samples |= sample(self.pid, "turn")
        return turn_stream(
            {"type": "error", "error": {"class": "context_too_long", "retryable": False}},
            "end", PROMPT_TOKENS,
        )

    def check(self) -> None:
        if self.errors:
            raise Failure("; ".join(self.errors))

    def close(self) -> None:
        self.listener.close()


def photo(path: Path) -> str:
    """Writes a file of ``PHOTO_BYTES`` with a PNG signature to ``path``; its base64."""
    data = b"\x89PNG\r\n\x1a\n" + random.Random(870).randbytes(PHOTO_BYTES - 8)
    path.write_bytes(data)
    return base64.b64encode(data).decode("ascii")


def submit(path: str, gateway: Gateway, engine: subprocess.Popen, request: dict) -> None:
    """Submits ``request`` to the session and waits until its turn ended."""
    answer, _ = call(path, "submit_turn", {"session": KEY, **request})
    if not answer["accepted"]:
        raise Failure(f"submit_turn refused: {answer}")
    quiesce(path, KEY, TURN_SECONDS)
    gateway.check()
    if engine.poll() is not None:
        raise exited(engine, "during a turn")


def measure(engine_bin: str, work: Path) -> dict[str, int]:
    gateway_path = work / "gateway.sock"
    config = write_config(work, gateway_path, skills(work))
    c6 = work / "c6"
    c6.mkdir(mode=0o700)
    path = str(c6 / "engine.sock")
    serve_config(config, Path(path), KEY)
    with config.open("a", encoding="utf-8") as f:
        f.write(f'\n[engine.compression]\nroute = "{SUMMARY_ROUTE}"\n\n'
                f"[engine.routes.{KEY}]\ncontext_length = 1000000\n")
    image = work / "photo.png"
    gateway = Gateway(gateway_path, photo(image))
    engine = subprocess.Popen(
        [engine_bin, "serve", "--config", str(config)],
        cwd=work, env=scrubbed_env(), stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
    )
    try:
        gateway.pid = engine.pid
        ready(engine)
        for n in range(FILL_TURNS):
            submit(path, gateway, engine, {"prompt": filler(n, TEXT_BYTES)})
        time.sleep(SETTLE_SECONDS)
        filled = sample(engine.pid, "filled")
        submit(path, gateway, engine,
               {"prompt": PHOTO_PROMPT, "images": [str(image)], "context": CONTEXT})
        time.sleep(SETTLE_SECONDS)
        after = sample(engine.pid, "after")
    finally:
        if engine.returncode is None:
            engine.kill()
            engine.communicate()
        gateway.close()
    if gateway.filled != FILL_TURNS or gateway.summaries != 1 or len(gateway.steps) != 2:
        raise Failure(f"{gateway.filled} fill turns, {gateway.summaries} summaries and "
                      f"{len(gateway.steps)} photo steps, expected {FILL_TURNS}, 1 and 2")
    full, compacted = gateway.steps
    if full < FILL_BYTES or compacted >= full:
        raise Failure(f"the photo turn sent {full} characters of text, then {compacted}")
    return {
        "conversation_bytes": full,
        "compacted_bytes": compacted,
        "photo_bytes": PHOTO_BYTES,
        **filled,
        **gateway.samples,
        **after,
    }


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("usage: engine_turn.py PASEKA_ENGINE WORKDIR", file=sys.stderr)
        return 2
    try:
        with tempfile.TemporaryDirectory(prefix="engine-turn-", dir=argv[1]) as work:
            results = measure(os.path.abspath(argv[0]), Path(work))
    except (Failure, OSError, ValueError, KeyError) as e:
        print(f"engine_turn: {e}", file=sys.stderr)
        return 1
    for name, value in results.items():
        print(name, value)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
