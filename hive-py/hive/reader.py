"""The hive read only for one long-lived client (`hive.py reader`; the dashboard's paseka-api keeps it while somebody
looks at the board): one JSON request per line on stdin, one JSON answer per line on stdout, so a read costs no process
start, no import and no opening of the store, and the store's pages stay warm in the connections.

Request  {"id": N, "op": "board"}                      -> {"id": N, "ok": <api.board>}
         {"id": N, "op": "card", "card": ID,             -> {"id": N, "ok": {"inspect": <inspect.card, view dashboard>,
          "report_limit": CHARS}                                       "report": <REPORT.md as `file` gives it>|null}}
                                                          or {"id": N, "none": true} for a card the hive does not know
         {"id": N, "op": "ping"}                        -> {"id": N, "ok": {"version": inspect.VERSION}}
Any failure is {"id": N, "error": LINE}. Requests run on a few threads, each with its own read-only connection
(`store.connect_readonly`), so a slow board does not hold a card back; answers come in the order they end, matched
by `id`. Nothing is written, no `gh` is asked and the owner inbox is not read. The reader ends at the end of stdin:
its client is gone."""
import json
import re
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor

from . import api, inspect, liveness, store

WORKERS = 3
CARD_ID = re.compile(r'h_[0-9a-f]{4,32}')
ERROR_CHARS = 300


class Reader:
    def __init__(self, cfg, connect=store.connect_readonly, cgroup_root=liveness.CGROUP_ROOT, clock=time.time):
        self.cfg, self.connect, self.cgroup_root, self.clock = cfg, connect, cgroup_root, clock
        self.local = threading.local()

    def conn(self):
        conn = getattr(self.local, 'conn', None)
        if conn is None:
            conn = self.local.conn = self.connect(self.cfg['db'])
        return conn

    def answer(self, request):
        op = request.get('op')
        if op == 'ping':
            return {'ok': {'version': inspect.VERSION}}
        if op == 'board':
            return {'ok': api.board(self.conn(), self.clock(), alive=liveness.alive, cgroup_root=self.cgroup_root)}
        if op == 'card':
            card_id = request.get('card')
            if not isinstance(card_id, str) or not CARD_ID.fullmatch(card_id):
                return {'none': True}
            conn = self.conn()
            probe = inspect.Probe(cgroup_root=self.cgroup_root, gh=None)
            snap = inspect.card(conn, self.cfg, card_id, self.clock(), probe, None, view='dashboard')
            if snap is None:
                return {'none': True}
            limit = request.get('report_limit')
            limit = limit if isinstance(limit, int) and 0 < limit <= inspect.FILE_CHARS else inspect.FILE_CHARS
            row = conn.execute('SELECT * FROM cards WHERE id=?', (card_id,)).fetchone()
            return {'ok': {'inspect': snap, 'report': inspect.report(self.cfg, row, limit) if row else None}}
        return {'error': f'unknown op {op!r}'[:ERROR_CHARS]}


def serve(cfg, stdin=None, stdout=None, workers=WORKERS, reader=None):
    """Answers the requests of `stdin` on `stdout` until stdin ends; 0."""
    stdin = stdin if stdin is not None else sys.stdin.buffer
    stdout = stdout if stdout is not None else sys.stdout.buffer
    reader = reader or Reader(cfg)
    lock = threading.Lock()

    def one(line):
        rid = None
        try:
            request = json.loads(line)
            if not isinstance(request, dict):
                raise ValueError('a request is a JSON object')
            rid = request.get('id')
            out = reader.answer(request)
        except Exception as e:  # noqa: BLE001 - the client gets the failure as an answer, the reader goes on
            out = {'error': f'{e.__class__.__name__}: {e}'[:ERROR_CHARS]}
        out['id'] = rid
        data = (json.dumps(out, ensure_ascii=False, default=str) + '\n').encode()
        with lock:
            try:
                stdout.write(data)
                stdout.flush()
            except (BrokenPipeError, ValueError, OSError):
                pass  # the client is gone; stdin ends next

    with ThreadPoolExecutor(max_workers=workers, thread_name_prefix='hive-reader') as pool:
        for line in stdin:
            if line.strip():
                pool.submit(one, line)
    return 0
