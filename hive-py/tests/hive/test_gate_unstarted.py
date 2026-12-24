"""An acceptance that cannot be started is a recorded failure, not a check that every tick starts again."""
import contextlib

import pytest
from test_gate_latency import detached, gated
from test_gate_unknown import in_check, mk, outbox
from test_hive import completed_scheduled_card, env, fake_time, kinds, mk_epic  # noqa: F401
from test_resources import enable, healthy
from hive import api, dispatcher, gate, resources


def run_detached(calls):
    """Run the gate workers the dispatcher detached; like their processes, one that raises tells nobody."""
    for argv, _ in calls:
        with pytest.MonkeyPatch.context() as m, contextlib.suppress(Exception):
            m.setattr(gate.sys, 'argv', argv[argv.index('hive.gate'):])
            gate.main()
    calls.clear()


def test_a_recheck_without_its_workspace_is_one_failed_attempt(env, monkeypatch, tmp_path):
    _, conn, d = env
    now = fake_time(monkeypatch, d)
    monkeypatch.setattr(dispatcher, '_now', d.clock)
    calls = detached(monkeypatch)
    cid = completed_scheduled_card(conn, tmp_path / 'gone', recheck_every=60, recheck_max=5)

    now[0] = 1060
    assert d.advance() == 1 and len(calls) == 1
    run_detached(calls)
    card = api.get(conn, cid)
    assert card['state'] == 'blocked' and card['block_reason'] == 'recheck exit 126'
    assert card['recheck_state'] == {'due': None, 'attempts': 1}
    [event] = [e for e in card['events'] if e['kind'] == 'gate']
    assert event['data']['exit'] == 126 and event['data']['recheck_attempt'] == 1
    assert event['data']['output'].startswith('acceptance not started: FileNotFoundError: ')
    assert str(tmp_path / 'gone') in event['data']['output']
    assert outbox(conn, cid) == ['task_blocked']

    now[0] = 1070
    assert d.advance() == 0 and calls == [] and gated(conn) == set()


@pytest.mark.parametrize('kind', ['epic', 'task'])
def test_a_gate_without_its_workspace_fails_the_round(env, monkeypatch, tmp_path, kind):
    _, conn, d = env
    fake_time(monkeypatch, d)
    monkeypatch.setattr(dispatcher, '_now', d.clock)
    calls = detached(monkeypatch)
    cid = mk_epic(conn, 'gone', acceptance='true') if kind == 'epic' else mk(conn, 'gone', acceptance='true')
    in_check(conn, cid, tmp_path / 'gone')

    d.schedule_checks()
    assert len(calls) == 1
    run_detached(calls)
    card = api.get(conn, cid)
    assert card['state'] == ('blocked' if kind == 'epic' else 'queued')
    [recorded] = card['gates']
    assert recorded['exit_code'] == 126 and recorded['output'].startswith('acceptance not started: ')
    assert kinds(conn, cid).count('gate') == 1

    d.schedule_checks()
    assert calls == [] and gated(conn) == set()


def test_a_recheck_that_cannot_start_leaves_the_slot_to_a_waiting_reviewer(env, monkeypatch, tmp_path):
    cfg, conn, d = env
    now = fake_time(monkeypatch, d)
    monkeypatch.setattr(dispatcher, '_now', d.clock)
    enable(cfg, conn, monkeypatch)
    monkeypatch.setattr(resources, 'sample', lambda **_: healthy(cpu=[now[0], 0, 0, now[0], 0, 0, 0, 0]))
    calls = detached(monkeypatch)
    busy = mk(conn, 'busy', acceptance='true')
    conn.execute("UPDATE cards SET state='running', round=1 WHERE id=?", (busy,))
    conn.execute("""INSERT INTO runs(card_id,round,role,vendor,model,effort,step,prompt,status,started_at)
                    VALUES(?,1,'reviewer','claude','m','low',1,'p','running',1000)""", (busy,))
    monkeypatch.setattr(d, 'reap', lambda: 0)
    review = mk(conn, 'waits for its reviewer', acceptance='true', review=True)
    conn.execute("UPDATE cards SET state='review', round=1, workdir=? WHERE id=?", (str(tmp_path), review))
    completed_scheduled_card(conn, tmp_path / 'gone', recheck_every=60, recheck_max=5)
    started = []
    monkeypatch.setattr(d, 'start_run', lambda c, *a, **kw: started.append(c['id']) if d.launch_room(c) else None)

    for at in (1060, 1070):
        now[0] = at
        d.tick()
        run_detached(calls)
    assert started == [review]


def test_an_acceptance_output_that_is_not_utf_8_is_a_result(env, tmp_path):
    _, conn, d = env
    cid = mk_epic(conn, 'binary output', acceptance=r"printf 'a\377b'; exit 3")
    assert d.gate(in_check(conn, cid, tmp_path)) == 1
    [recorded] = api.get(conn, cid)['gates']
    assert recorded['exit_code'] == 3 and recorded['output'] == 'a�b'
