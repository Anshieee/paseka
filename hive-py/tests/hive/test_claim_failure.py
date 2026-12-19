"""A claim whose run row cannot be written: a constraint is a `claim_conflict`, any other database error a
`claim_failed` with its type, so the journal does not call every failure a conflict (audit 2026-12-15, 5.7)."""
import json

import pytest
from test_hive import env, mk  # noqa: F401
from hive import api, heads


@pytest.mark.parametrize('body,kind,error', [
    ("SELECT RAISE(ABORT, 'taken');", 'claim_conflict', 'taken'),
    ('INSERT INTO gone(x) VALUES(1);', 'claim_failed', 'OperationalError: no such table: main.gone'),
])
def test_a_failed_claim_names_what_failed(env, body, kind, error):
    cfg, conn, d = env
    d.spawn = lambda *args: None
    cid = mk(conn, '[ok] claimed', executors=heads.executors(cfg))
    conn.execute(f'CREATE TRIGGER refuse BEFORE INSERT ON runs BEGIN {body} END')
    d.tick()
    assert api.get(conn, cid)['runs'] == []
    events = [(r['kind'], json.loads(r['data'])) for r in conn.execute(
        "SELECT kind, data FROM events WHERE card_id=? AND kind LIKE 'claim_%' ORDER BY id", (cid,))]
    assert events and events[0] == (kind, {'error': error})
