"""Cancellation tests: durable state, process exit, dependencies and inbox dedupe."""
import json
import signal
import subprocess
import sys
import time
from types import SimpleNamespace

import pytest
from test_hive import Clock, before_next_lock, env, events_of, mk, kinds, ticks_before  # noqa: F401
from test_inspect import running
from test_judge import in_check
from test_queue_admission import live_runs
from hive import api, dispatcher, store


@pytest.mark.parametrize('state,waiting', [('created',None),('queued',None),('running',None),
                                         ('check',None),('review',None),('blocked','dependency')])
def test_cancel_idempotent(env, state, waiting):
    _, conn, d = env
    cid = mk(conn, '[ok] cancel')
    conn.execute('UPDATE cards SET state=?, wait_reason=?, recheck_due=1 WHERE id=?', (state, waiting, cid))
    assert d.cancel(cid, 'owner changed plans', 'owner')
    assert not d.cancel(cid, 'different retry reason')
    c = api.get(conn, cid)
    assert c['state'] == 'cancelled' and store.is_final(c)
    assert c['finished_at'] and c['wait_reason'] is None and c['recheck_due'] is None
    assert c['result'] == 'owner changed plans'
    assert kinds(conn, cid).count('cancelled') == 1
    row = conn.execute("SELECT actor,data FROM events WHERE card_id=? AND kind='cancelled'", (cid,)).fetchone()
    assert row['actor'] == 'owner' and json.loads(row['data'])['reason'] == 'owner changed plans'
    eid = f'hive:{cid}:cancelled'
    assert json.loads(d.adapter().inbox.packets[eid]['payload'])['state'] == 'cancelled'
    d.tick()
    d.tick()
    assert api.get(conn, cid)['state'] == 'cancelled'
    assert not api.get(conn, cid)['runs']
    assert conn.execute('SELECT count(*) FROM outbox WHERE event_id=?', (eid,)).fetchone()[0] == 1
    assert kinds(conn, cid).count('secretary_event') == 1


@pytest.mark.parametrize('actor', ['owner', 'secretary'])
def test_cancel_failed_blocked_with_reason_and_audit(env, actor):
    _, conn, d = env
    cid = mk(conn, '[ok] failed')
    d.finish(api.card_row(conn, cid), 'blocked', 'worker failed twice')
    original_version = api.get(conn, cid)['version']
    for reason in ('', '   '):
        with pytest.raises(api.CardError, match='reason is required'):
            d.cancel(cid, reason, actor)
    assert api.get(conn, cid)['version'] == original_version
    assert d.cancel(cid, 'устарело, ревизия 09.11', actor)
    assert not d.cancel(cid, 'retry reason', actor)
    c = api.get(conn, cid)
    assert c['state'] == 'cancelled' and c['block_reason'] is None
    assert c['result'] == 'устарело, ревизия 09.11'
    events = conn.execute("SELECT actor,data FROM events WHERE card_id=? AND kind='cancelled'", (cid,)).fetchall()
    assert len(events) == 1 and events[0]['actor'] == actor
    data = json.loads(events[0]['data'])
    assert data['reason'] == c['result']
    assert data['previous_state'] == 'blocked'
    assert data['previous_block_reason'] == 'worker failed twice'
    assert 'blocked' in kinds(conn, cid)
    d.tick()
    assert api.get(conn, cid)['runs'] == []
    assert cid not in {r['id'] for r in api.listing(conn)}
    assert cid in {r['id'] for r in api.listing(conn, ['cancelled'])}


def test_cancel_final_done_and_failed_blocked(env):
    _, conn, d = env
    done = mk(conn, '[ok] done')
    conn.execute("UPDATE cards SET state='done' WHERE id=?", (done,))
    with pytest.raises(api.CardError, match='already final'):
        d.cancel(done, 'obsolete')
    cid = mk(conn, '[ok] failed')
    conn.execute("UPDATE cards SET state='blocked' WHERE id=?", (cid,))
    assert d.cancel(cid, 'owner cancellation', 'owner')
    with pytest.raises(api.CardError, match='unknown card'):
        d.cancel('h_missing')


def test_cancel_failed_blocked_cli(env, monkeypatch, capsys):
    cfg, conn, d = env
    from scripts import hive as cli
    monkeypatch.setenv('HIVE_DB', cfg['db'])
    cid = mk(conn, '[ok] failed cli')
    d.finish(api.card_row(conn, cid), 'blocked', 'gate failed')
    assert cli.main(['cancel', cid]) == 2
    assert 'reason is required' in capsys.readouterr().err
    assert cli.main(['cancel', cid, '--reason', 'obsolete', '--by', 'secretary']) == 0
    capsys.readouterr()
    assert cli.main(['list', '--json']) == 0
    assert cid not in {r['id'] for r in json.loads(capsys.readouterr().out)}
    assert cli.main(['list', '--state', 'cancelled', '--json']) == 0
    assert cid in {r['id'] for r in json.loads(capsys.readouterr().out)}


def test_cancel_dependencies_and_epic(env):
    _, conn, d = env
    blocker = mk(conn, '[ok] blocker')
    dependent = mk(conn, '[ok] dependent', blocked_by=[blocker])
    epic, _ = api.create(conn, title='cancel child epic', goal='g', acceptance='true', step=1,
                         source='system:test', created_by='secretary', kind='epic')
    child = mk(conn, '[ok] child', parent=epic)
    d.cancel(blocker)
    d.cancel(child)
    assert d.unblock_dependencies() == 1
    assert api.get(conn, dependent)['state'] == 'created'
    assert d.check_epics() == 1
    assert api.get(conn, epic)['state'] == 'check'
    late = mk(conn, '[ok] late dependency', blocked_by=[blocker])
    assert api.get(conn, late)['state'] == 'created'


def test_cancel_series(env):
    _, conn, d = env
    cid = mk(conn, '[ok] series', kind='recurring', every=60, max_runs=3)
    assert d.cancel(cid, 'cancel series')
    d.tick()
    c = api.get(conn, cid)
    assert c['state'] == 'cancelled' and c['schedule']['stopped']
    assert c['instances'] == []


@pytest.mark.parametrize('overlap', ['skip', 'queue'])
def test_cancel_failed_instance_keeps_series_running(env, overlap):
    _, conn, d = env
    series = mk(conn, '[ok] recurring', kind='recurring', every=60,
                max_runs=3, overlap=overlap, not_before=d.clock() - 1)
    now = d.clock()
    assert d.advance_series(now) == 1
    first = api.get(conn, series)['instances'][0]['id']
    d.finish(api.card_row(conn, first), 'blocked', 'worker failed twice', wait_reason=None)
    assert d.cancel(first, 'obsolete')
    d.advance_series(now + 60)
    s = api.get(conn, series)
    assert s['state'] == 'blocked' and s['schedule']['stopped'] is False
    assert len(s['instances']) == 2
    assert s['instances'][0]['state'] == 'cancelled'
    assert s['instances'][1]['state'] == 'created'
    assert api.get(conn, first)['runs'] == []


@pytest.mark.parametrize('role,state', [('worker', 'running'), ('reviewer', 'review'),
                                         ('worker', 'blocked'), ('reviewer', 'blocked')])
def test_cancel_waits_for_process_exit(env, role, state):
    _, conn, d = env
    cid = mk(conn, '[ok] live cancellation')
    proc = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(120)'], start_new_session=True)
    try:
        conn.execute("UPDATE cards SET state=?, round=1 WHERE id=?", (state, cid))
        conn.execute("""INSERT INTO runs(card_id,round,role,vendor,model,effort,step,prompt,status,pid,started_at)
                        VALUES(?,1,?,'codex','fake','low',1,'test','running',?,?)""", (cid, role, proc.pid, time.time()))
        assert d.cancel(cid, 'obsolete')
        assert proc.wait(timeout=1) == -signal.SIGTERM
        assert conn.execute('SELECT status FROM runs WHERE card_id=?', (cid,)).fetchone()[0] == 'interrupted'
        d.advance()
        assert api.get(conn, cid)['state'] == 'cancelled'
    finally:
        if proc.poll() is None:
            proc.kill()
        proc.wait()


def test_cancel_crash_recovery(env, monkeypatch):
    _, conn, d = env
    cid = mk(conn, '[ok] durable cancel')
    real_stop = d.stop_cancelled_runs
    def lost_stop(*args, **kwargs):
        raise RuntimeError('simulated crash')
    monkeypatch.setattr(d, 'stop_cancelled_runs', lost_stop)
    with pytest.raises(RuntimeError):
        d.cancel(cid, 'keep this reason')
    assert api.get(conn, cid)['state'] == 'cancelled'
    monkeypatch.setattr(d, 'stop_cancelled_runs', real_stop)
    assert not d.cancel(cid, 'retry')
    assert d.adapter().inbox.get(f'hive:{cid}:cancelled')
    assert kinds(conn, cid).count('cancelled') == 1


def test_cancel_cli(env, monkeypatch, capsys):
    cfg, conn, _ = env
    from scripts import hive as cli
    cid = mk(conn, '[ok] cli cancellation')
    monkeypatch.setenv('HIVE_DB', cfg['db'])
    assert cli.main(['cancel', cid, '--reason', 'test card no longer needed', '--by', 'owner']) == 0
    assert cli.main(['cancel', cid]) == 0
    assert 'already cancelled' in capsys.readouterr().out
    assert api.get(conn, cid)['state'] == 'cancelled'


def test_cancel_invalidates_unclaimed_runner(env):
    _, conn, d = env
    cid = mk(conn, '[ok] unclaimed')
    conn.execute("""INSERT INTO runs(card_id,round,role,vendor,model,effort,step,prompt,status,started_at)
                    VALUES(?,1,'worker','codex','fake','low',1,'test','starting',?)""", (cid,time.time()))
    assert d.cancel(cid)
    assert conn.execute('SELECT status FROM runs WHERE card_id=?', (cid,)).fetchone()[0] == 'interrupted'
    assert conn.execute("UPDATE runs SET status='running' WHERE card_id=? AND status='starting'", (cid,)).rowcount == 0


def test_cancel_uses_pid_of_runner_claimed_after_scan(env, monkeypatch):
    _, conn, d = env
    cid = mk(conn, '[ok] claim race')
    conn.execute("UPDATE cards SET state='cancelled' WHERE id=?", (cid,))
    conn.execute("""INSERT INTO runs(card_id,round,role,vendor,model,effort,step,prompt,status,started_at)
                    VALUES(?,1,'worker','codex','fake','low',1,'test','starting',?)""", (cid,time.time()))
    proc = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(120)'], start_new_session=True)
    before_next_lock(monkeypatch, lambda: conn.execute("UPDATE runs SET status='running',pid=? WHERE card_id=?",
                                                       (proc.pid, cid)))
    try:
        d.stop_cancelled_runs(cid, wait=True)
        assert proc.wait(timeout=1) == -signal.SIGTERM
    finally:
        if proc.poll() is None:
            proc.kill()
        proc.wait()


def test_a_cancel_without_a_reason_journals_the_whole_move_and_ends_the_wait_for_an_executor(env):
    _, conn, d = env
    cid = mk(conn, '[ok] waits for its executor')
    conn.execute("UPDATE cards SET state='queued', executor_wait=? WHERE id=?",
                 (json.dumps({'executor': 'claude', 'reason': 'disabled'}), cid))
    assert d.cancel(cid) is True
    assert d.cancel(cid) is False
    assert [e['data'] for e in events_of(conn, cid, 'cancelled')] == [
        {'reason': '', 'round': 0, 'previous_state': 'queued', 'previous_block_reason': None}]
    card = api.card_row(conn, cid)
    assert (card['result'], card['executor_wait']) == ('', None)


CHANGED = 'card changed since cancellation plan'
PROTECTED = 'steward cancellation is protected or missing version/reason'
KEEPER = 'steward keeper changed since cancellation plan'


@pytest.mark.parametrize('kw,message', [
    ({'actor': 'worker'}, 'cancel actor must be owner, secretary or steward'),
    ({'expected_version': 9}, CHANGED),
    ({'actor': 'steward'}, PROTECTED),
    ({'actor': 'steward', 'expected_version': 0, 'reason': ' '}, PROTECTED),
    ({'actor': 'steward', 'expected_version': 0, 'keep_card': 'itself', 'keep_version': 0}, KEEPER),
    ({'actor': 'steward', 'expected_version': 0, 'keep_card': 'cancelled', 'keep_version': 0}, KEEPER),
    ({'actor': 'steward', 'expected_version': 0, 'keep_card': 'live', 'keep_version': 9}, KEEPER),
    ({'steward_check': True}, 'steward reason no longer valid'),
], ids=['actor', 'version', 'steward-version', 'steward-reason', 'keeps-itself', 'keeper-cancelled', 'keeper-version',
        'steward-check'])
def test_a_refused_cancel_says_why_and_leaves_the_card(env, kw, message):
    _, conn, d = env
    cid, live, cancelled = (mk(conn, f'[ok] {title}') for title in ('doubted', 'live', 'cancelled'))
    conn.execute("UPDATE cards SET state='cancelled' WHERE id=?", (cancelled,))
    kw = {'reason': 'obsolete', **kw}
    if 'keep_card' in kw:
        kw['keep_card'] = {'itself': cid, 'live': live, 'cancelled': cancelled}[kw['keep_card']]
    with pytest.raises(api.CardError) as refused:
        d.cancel(cid, **kw)
    assert str(refused.value) == message
    assert (api.card_row(conn, cid)['state'], kinds(conn, cid)) == ('created', ['created'])


def test_a_failed_card_is_not_cancelled_without_a_reason(env):
    _, conn, d = env
    cid = mk(conn, '[ok] failed')
    d.finish(api.card_row(conn, cid), 'blocked', 'worker failed twice')
    with pytest.raises(api.CardError) as refused:
        d.cancel(cid)
    assert str(refused.value) == 'a reason is required to cancel a failed blocked card'


def test_a_steward_check_judges_the_recheck_deadline_on_the_dispatchers_clock(env):
    _, conn, d = env
    d.clock = Clock()
    cid = mk(conn, '[ok] rechecked', recheck_every=60, recheck_until=time.time() + 3600)
    reason = 'steward: obsolete recheck; deadline expired'
    with pytest.raises(api.CardError):
        d.cancel(cid, reason, steward_check=True)
    d.clock.offset = 7200
    assert d.cancel(cid, reason, steward_check=True) is True


def test_no_tick_runs_while_a_cancel_moves_its_card(env, monkeypatch):
    _, conn, d = env
    ticks = ticks_before(monkeypatch, d, 'cas_card')
    d.cancel(mk(conn, '[ok] cancelled'))
    assert ticks == [{'skipped': 'another dispatcher holds the lock'}]


def running_card(conn, title, state='running', **kw):
    """(card, run) of a card in `state` whose head runs."""
    cid = mk(conn, title, **kw)
    rid = running(conn, cid, None, None)
    conn.execute('UPDATE cards SET state=? WHERE id=?', (state, cid))
    return cid, rid


def test_a_cancel_stops_and_publishes_only_its_own_card(env, monkeypatch):
    _, conn, d = env
    live, killed = live_runs(d, monkeypatch)
    finished = mk(conn, '[ok] finished, not published yet')
    d.finish(api.card_row(conn, finished), 'blocked', 'gate exit 1')
    _, exiting = running_card(conn, '[ok] cancelled before, still exiting', 'cancelled')
    cid, rid = running_card(conn, '[ok] cancelled now')
    live.update((exiting, rid))
    d.cancel(cid)
    assert killed == [rid]
    assert [r['card_id'] for r in conn.execute('SELECT card_id FROM outbox WHERE published_at IS NOT NULL')] == [cid]


@pytest.mark.parametrize('at', range(3))
def test_a_head_that_exits_before_its_stop_does_not_keep_the_next_one_running(env, monkeypatch, at):
    """The query's order is open, so the live run stands at each place among the ended ones."""
    _, conn, d = env
    live, killed = live_runs(d, monkeypatch)
    runs = [running_card(conn, f'[ok] cancelled {n}', 'cancelled', card_id=f'h_{n:08x}')[1] for n in range(3)]
    live.update(runs)
    still_live = runs.pop(at)
    before_next_lock(monkeypatch, lambda: conn.execute("UPDATE runs SET status='exited' WHERE id IN (?,?)", runs))
    d.stop_cancelled_runs()
    assert killed == [still_live]


def test_a_cancel_waits_60_seconds_for_the_head_to_exit_looking_every_tenth_of_one(env, monkeypatch):
    _, conn, d = env
    cid, rid = running_card(conn, '[ok] ignores its stop')
    now, slept, looks = [1000.0], [], [1059.9, 1060.0]
    monkeypatch.setattr(dispatcher, 'time', SimpleNamespace(time=time.time, monotonic=lambda: now[0], sleep=slept.append))

    def alive(run):
        if looks:
            now[0] = looks.pop(0)
            return True
        return False
    d.alive, d.kill = alive, lambda run: None
    with pytest.raises(api.CardError) as gave_up:
        d.cancel(cid)
    assert str(gave_up.value) == f'cancelled {cid}; run {rid} has not exited; retry cancel'
    assert slept == [0.1]
    assert api.card_row(conn, cid)['state'] == 'cancelled'


def test_a_cancel_does_not_signal_the_pid_of_an_exited_run_without_a_unit(env, monkeypatch):
    """Without a unit nothing says that the pid still belongs to the runner."""
    _, conn, d = env
    live, killed = live_runs(d, monkeypatch)
    cid = in_check(conn)
    live.add(api.get(conn, cid)['runs'][0]['id'])
    d.cancel(cid)
    assert (api.card_row(conn, cid)['state'], killed) == ('cancelled', [])
