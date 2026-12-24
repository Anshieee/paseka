"""No head ends because its step's timeout passed. A head with a unit that shows no activity and runs no command for
`quiet_s` gets one `head_quiet` event; one still quiet `quiet_s` after it is stopped as crashed. A head waiting on a
command is never quiet (hive/head_liveness.py)."""
import os
import shutil
import time
from pathlib import Path

import pytest
from test_hive import env, fake_time, live, mk, record_spawns, run_of, events_of, tick_until_terminal  # noqa: F401
from test_inspect import proc, unit, UPTIME
from test_live_steer import enable, wait_for
from test_liveness import exited_with_report, gone, wrote_result
from test_wait_nudge import head, uptime
from hive import api, head_liveness, heads, store

UNIT = 'hive-run-9'
RUNNER, HEAD, COMMAND = 500, 501, 502


@pytest.fixture
def hive(env, tmp_path, monkeypatch):  # noqa: F811
    """The env dispatcher on a fake clock with recorded launches, stops and kills, over a fake cgroup and /proc tree."""
    cfg, conn, d = env
    now = fake_time(monkeypatch, d)
    record_spawns(d)
    d.cgroup_root, d.proc_root = tmp_path / 'cg', tmp_path / 'proc'
    d.stopped, d.killed = [], []
    d.stop_unit = lambda r: d.stopped.append(r['unit'])
    d.kill = lambda r: d.killed.append(r['id'])
    return cfg, conn, d, now


def claim(conn, d, cid):
    """The runner of the card's newest worker run claims it in UNIT and opens its empty head.log."""
    run = conn.execute("SELECT * FROM runs WHERE card_id=? AND role='worker' ORDER BY id DESC LIMIT 1", (cid,)).fetchone()
    conn.execute("UPDATE runs SET status='running', unit=?, pid=?, heartbeat_at=? WHERE id=?",
                 (UNIT, RUNNER, d.clock(), run['id']))
    (Path(run['run_dir']) / 'head.log').write_text('')
    return conn.execute('SELECT * FROM runs WHERE id=?', (run['id'],)).fetchone()


def started(conn, d, tmp_path, title, step=2, argv=('make', '-j2')):
    """A Claude head card launched and claimed, its unit holding the runner, the head and the command `argv` just
    started, or no command when `argv` is None."""
    cid = mk(conn, title, step=step, assignee='claude', executors=heads.executors(d.cfg))
    d.tick()
    if argv is None:
        head(tmp_path, age=0)
        shutil.rmtree(tmp_path / 'proc' / str(COMMAND))
        unit(tmp_path, UNIT, [RUNNER, HEAD])
    else:
        head(tmp_path, age=0, argv=argv)
    return cid, claim(conn, d, cid)


def two_heads(conn, d, tmp_path):
    """Two quiet Claude heads claimed in UNIT, which holds only their runner; [(card id, run)] in run order."""
    proc(tmp_path, RUNNER, 1, ['python', '-m', 'hive.runner'], 0)
    unit(tmp_path, UNIT, [RUNNER])
    cards = [mk(conn, f'[ok] quiet head {i}', step=2, assignee='claude', executors=heads.executors(d.cfg)) for i in range(2)]
    d.tick()
    return sorted(((cid, claim(conn, d, cid)) for cid in cards), key=lambda pair: pair[1]['id'])


def tick_at(d, now, tmp_path, at):
    """Tick the dispatcher `at` seconds after the fake clock's start."""
    now[0] = 1000.0 + at
    uptime(tmp_path, UPTIME + at)
    d.tick()


def append(run, line):
    with (Path(run['run_dir']) / 'head.log').open('a') as f:
        f.write(line + '\n')


def finish(conn, d, cid, run):
    """The head writes its result and exits 0; its unit ends; the runner recorded the exit and the report."""
    wrote_result(conn, cid)
    exited_with_report(conn, run, 'RESULT: done, out.txt written')
    gone(d, run)
    return tick_until_terminal(d, conn, cid)


def reaped(conn, cid):
    return [e['data'] for e in events_of(conn, cid, 'run_reaped')]


def quiet(conn, cid):
    return [e['data'] for e in events_of(conn, cid, 'head_quiet')]


def test_a_head_running_one_command_past_the_old_step_timeout_is_not_killed_and_finishes_with_its_own_exit(hive, tmp_path):
    cfg, conn, d, now = hive
    assert cfg['timeouts'][2] == 1800
    cid, run = started(conn, d, tmp_path, '[ok] one long build')
    assert run['vendor'] == 'claude'
    for at in range(60, 2701, 60):
        proc(tmp_path, COMMAND, HEAD, ['make', '-j2'], at, cpu=at * 50)   # the build works and burns CPU
        tick_at(d, now, tmp_path, at)
    r = run_of(conn, cid, 1)
    assert (r['status'], api.get(conn, cid)['state']) == ('running', 'running')
    assert (d.stopped, d.killed, reaped(conn, cid), quiet(conn, cid)) == ([], [], [], [])
    assert finish(conn, d, cid, r) == 'done'
    card = api.get(conn, cid)
    r = run_of(conn, cid, 1)
    assert (r['status'], r['exit_code'], r['report']) == ('exited', 0, 'RESULT: done, out.txt written')
    assert len(card['runs']) == 1 and d.stopped == [] and d.killed == []


def test_a_head_running_many_short_commands_past_the_old_step_timeout_finishes_done(hive, tmp_path):
    cfg, conn, d, now = hive
    cid, run = started(conn, d, tmp_path, '[ok] many short commands')
    pid = COMMAND
    for at in range(60, 2701, 60):
        shutil.rmtree(tmp_path / 'proc' / str(pid))       # the last command ended; the head starts the next one
        pid += 1
        proc(tmp_path, pid, HEAD, ['ls', '-la'], 1)
        unit(tmp_path, UNIT, [RUNNER, HEAD, pid])
        append(run, f'{{"type": "assistant", "command": {pid}}}')
        tick_at(d, now, tmp_path, at)
    assert run_of(conn, cid, 1)['status'] == 'running'
    assert (d.stopped, d.killed, reaped(conn, cid), quiet(conn, cid)) == ([], [], [], [])
    assert finish(conn, d, cid, run) == 'done'
    assert len(api.get(conn, cid)['runs']) == 1


def test_a_quiet_head_gets_one_head_quiet_then_is_stopped_as_crashed_and_retried_then_stuck(hive, tmp_path):
    cfg, conn, d, now = hive
    cfg['max_rounds'] = 100
    assert cfg['head_liveness']['quiet_s'] == 1200
    cid, first = started(conn, d, tmp_path, '[ok] head hangs on a dead stream', argv=None)
    append(first, 'working')
    for at in range(0, 1200, 300):                         # the first sample, then no change
        tick_at(d, now, tmp_path, at)
    assert quiet(conn, cid) == []
    tick_at(d, now, tmp_path, 1200)
    [q] = quiet(conn, cid)
    assert (q['run'], q['round'], q['role'], q['quiet_s'], q['live']) == (first['id'], 1, 'worker', 1200, False)
    assert q['text'].startswith('The hive has seen no activity from this head for 20 minutes')
    for at in range(1500, 2400, 300):
        tick_at(d, now, tmp_path, at)
    assert (len(quiet(conn, cid)), d.stopped, run_of(conn, cid, 1)['status']) == (1, [], 'running')
    tick_at(d, now, tmp_path, 2400)
    reason = 'crashed: no activity for 2400s, 1200s of it after a head_quiet nudge'
    r = run_of(conn, cid, 1)
    assert d.stopped == [UNIT] and d.killed == []
    assert (r['status'], r['outcome'], r['error'], r['provider_failure']) == ('crashed', 'crashed', reason, None)
    assert reaped(conn, cid) == [{'run': first['id'], 'role': 'worker', 'reason': reason}]
    card = api.get(conn, cid)
    assert (card['state'], card['round']) == ('running', 2)
    assert [e['data']['reason'] for e in card['events'] if e['kind'] == 'retry'] == [f'worker {reason}']
    assert f"Run {first['id']} (worker) ended without a result: {reason}." in run_of(conn, cid, 2)['prompt']
    second = claim(conn, d, cid)
    for at in range(2700, 5101, 300):
        tick_at(d, now, tmp_path, at)
    card = api.get(conn, cid)
    assert (card['state'], card['wait_reason']) == ('blocked', 'stuck')
    assert card['block_reason'].startswith(
        f"stuck: 2 rounds in a row ended without a result (runs {first['id']}, {second['id']})")
    assert d.stopped == [UNIT, UNIT] and len(quiet(conn, cid)) == 2


def test_a_head_blocked_on_a_silent_command_is_nudged_every_interval_and_never_stopped(hive, tmp_path):
    cfg, conn, d, now = hive
    assert (cfg['head_liveness']['quiet_s'], cfg['head_wait_nudge']['interval_s']) == (1200, 1200)
    cid, run = started(conn, d, tmp_path, '[ok] head waits on a sleep', argv=('sleep', '3600'))
    for at in range(60, 3901, 60):                         # more than three quiet windows, no output, no CPU
        tick_at(d, now, tmp_path, at)
    nudges = [e['data'] for e in events_of(conn, cid, 'wait_nudge')]
    assert [(n['pid'], n['count'], n['silent']) for n in nudges] == [(COMMAND, 1, True), (COMMAND, 2, True),
                                                                      (COMMAND, 3, True)]
    assert 'it was silent: it used no CPU time and your log did not grow' in nudges[-1]['text']
    assert (quiet(conn, cid), reaped(conn, cid), d.stopped, d.killed) == ([], [], [], [])
    assert (run_of(conn, cid, 1)['status'], api.get(conn, cid)['state']) == ('running', 'running')
    shutil.rmtree(tmp_path / 'proc' / str(COMMAND))       # the sleep ends; the quiet count starts there
    unit(tmp_path, UNIT, [RUNNER, HEAD])
    for at in range(3960, 3960 + 1200, 60):
        tick_at(d, now, tmp_path, at)
    assert quiet(conn, cid) == []
    tick_at(d, now, tmp_path, 3960 + 1200)
    assert [q['quiet_s'] for q in quiet(conn, cid)] == [1200]


@pytest.mark.parametrize('signal', ['log', 'cpu', 'io'])
def test_activity_after_the_head_quiet_starts_the_count_again(hive, tmp_path, signal):
    cfg, conn, d, now = hive
    cid, run = started(conn, d, tmp_path, '[ok] head wakes after the nudge', argv=None)
    for at in range(0, 1201, 300):
        tick_at(d, now, tmp_path, at)
    assert len(quiet(conn, cid)) == 1
    if signal == 'log':
        append(run, 'back at work')
    else:
        proc(tmp_path, HEAD, RUNNER, ['vendor-cli', '--print'], 2990, **{signal: 7})
    for at in range(1500, 2701, 300):
        tick_at(d, now, tmp_path, at)
    assert (d.stopped, run_of(conn, cid, 1)['status'], len(quiet(conn, cid))) == ([], 'running', 2)
    assert quiet(conn, cid)[-1]['quiet_s'] == 1200


@pytest.mark.parametrize('pids', [[RUNNER, HEAD], [RUNNER]])
def test_the_runner_of_a_head_is_neither_activity_nor_a_command_of_its_head(hive, tmp_path, pids):
    cfg, conn, d, now = hive
    cid, run = started(conn, d, tmp_path, '[ok] only the runner heartbeats', argv=None)
    unit(tmp_path, UNIT, pids)
    for at in range(0, 1201, 300):
        proc(tmp_path, RUNNER, 1, ['python', '-m', 'hive.runner'], 3000 + at, cpu=at, io=at * 10)
        tick_at(d, now, tmp_path, at)
    assert len(quiet(conn, cid)) == 1


def test_a_stop_that_cannot_be_queued_is_journaled_and_tried_at_the_next_check(hive, tmp_path):
    cfg, conn, d, now = hive
    errors = ['systemctl exit 1: bus gone', None]
    d.stop_unit = lambda r: d.stopped.append(r['unit']) or errors[len(d.stopped) - 1]
    cid, run = started(conn, d, tmp_path, '[ok] head hangs, bus gone', argv=None)
    for at in range(0, 2401, 300):
        tick_at(d, now, tmp_path, at)
    assert run_of(conn, cid, 1)['status'] == 'running'
    assert [e['data'] for e in events_of(conn, cid, 'head_quiet_stop_failed')] == [
        {'run': run['id'], 'error': 'systemctl exit 1: bus gone'}]
    tick_at(d, now, tmp_path, 2430)                        # inside the check period: no second try yet
    assert d.stopped == [UNIT]
    tick_at(d, now, tmp_path, 2460)
    assert d.stopped == [UNIT, UNIT] and run_of(conn, cid, 1)['status'] == 'crashed'


def test_one_tick_stops_every_quiet_head_and_counts_it_as_reaped(hive, tmp_path):
    _, conn, d, now = hive
    cards = [cid for cid, _ in two_heads(conn, d, tmp_path)]
    for at in (0, 1200, 2400.54):
        tick_at(d, now, tmp_path, at)
    assert store.meta_get(conn, 'dispatcher_tick')[0]['reaped'] == 2
    for cid in cards:
        r = run_of(conn, cid, 1)
        assert (r['status'], r['ended_at'], r['duration_s']) == ('crashed', now[0], 2400.5)


def test_a_failed_stop_of_one_quiet_head_does_not_hold_back_the_stop_of_the_next(hive, tmp_path):
    _, conn, d, now = hive
    (kept, first), (stopped, _) = two_heads(conn, d, tmp_path)
    d.stop_unit = lambda r: 'systemctl exit 1: bus gone' if r['id'] == first['id'] else None
    for at in (0, 1200, 2400):
        tick_at(d, now, tmp_path, at)
    assert [run_of(conn, cid, 1)['status'] for cid in (kept, stopped)] == ['running', 'crashed']


def test_a_head_whose_check_is_not_due_does_not_hold_back_the_check_of_the_next(hive, tmp_path):
    _, conn, d, now = hive
    (_, first), (_, second) = two_heads(conn, d, tmp_path)
    conn.execute("UPDATE runs SET status='starting' WHERE id=?", (first['id'],))
    tick_at(d, now, tmp_path, 0)
    conn.execute("UPDATE runs SET status='running' WHERE id=?", (first['id'],))
    tick_at(d, now, tmp_path, 30)
    tick_at(d, now, tmp_path, 60)
    assert [head_liveness.state(conn, r['id'])['checked_at'] for r in (first, second)] == [1030.0, 1060.0]


def test_a_head_that_exits_during_its_check_does_not_hold_back_the_check_of_the_next(hive, tmp_path, monkeypatch):
    _, conn, d, now = hive
    (_, first), (_, second) = two_heads(conn, d, tmp_path)
    sample = head_liveness.sample

    def exits(probe, run):
        if run['id'] == first['id']:
            exited_with_report(conn, first)
        return sample(probe, run)
    monkeypatch.setattr(head_liveness, 'sample', exits)
    tick_at(d, now, tmp_path, 0)
    assert head_liveness.state(conn, first['id']) is None
    assert head_liveness.state(conn, second['id'])['checked_at'] == 1000.0


def test_quiet_s_zero_and_a_run_without_a_unit_are_never_stopped_for_quiet(hive, tmp_path):
    cfg, conn, d, now = hive
    cfg['head_liveness'] = {'quiet_s': 0}
    cid, run = started(conn, d, tmp_path, '[ok] quiet, the stop is off', argv=None)
    for at in range(0, 3601, 600):
        tick_at(d, now, tmp_path, at)
    assert (quiet(conn, cid), d.stopped, run_of(conn, cid, 1)['status']) == ([], [], 'running')
    assert store.meta_get(conn, 'dispatcher_tick')[0]['reaped'] == 0
    cfg['head_liveness'] = {'quiet_s': 1200}
    conn.execute('UPDATE runs SET unit=NULL, pid=? WHERE id=?', (os.getpid(), run['id']))   # a popen run that lives
    for at in range(4200, 9001, 600):
        tick_at(d, now, tmp_path, at)
    assert (quiet(conn, cid), d.stopped, d.killed, run_of(conn, cid, 1)['status']) == ([], [], [], 'running')


def test_the_state_of_an_ended_run_is_dropped(hive, tmp_path):
    cfg, conn, d, now = hive
    cid, run = started(conn, d, tmp_path, '[ok] head exits')
    tick_at(d, now, tmp_path, 0)
    assert head_liveness.state(conn, run['id'])['active_at'] == 1000.0
    assert finish(conn, d, cid, run) == 'done'
    assert head_liveness.state(conn, run['id']) is None


def test_config_defaults_and_refusals():
    assert head_liveness.config({}) == {'quiet_s': 1200}
    assert head_liveness.config({'head_liveness': {'quiet_s': 0}})['quiet_s'] == 0
    for bad in (-1, True, '20m'):
        with pytest.raises(ValueError, match='head_liveness.quiet_s'):
            head_liveness.config({'head_liveness': {'quiet_s': bad}})


@pytest.mark.parametrize('vendor', ['codex', 'claude'])
def test_a_live_head_outlives_its_step_timeout_and_gets_its_head_quiet(env, live, vendor):  # noqa: F811
    cfg, conn, d = env
    enable(cfg, vendor)
    cfg['timeouts'][1] = 1
    cid = mk(conn, '[ok] [hold-live] [noquote-live] quiet head', assignee=vendor, executors=heads.executors(cfg))
    d.tick()
    ws = live.ws(cid)
    wait_for(lambda: (ws / 'live-ready.json').exists())
    rid = run_of(conn, cid, 1)['id']
    time.sleep(1.5)                                        # past the one-second step timeout
    d.tick()
    assert run_of(conn, cid, 1)['status'] == 'running' and not events_of(conn, cid, 'run_reaped')
    text = head_liveness.TEXT.format(minutes=20, window=20)
    with store.tx(conn):
        store.event(conn, cid, 'head_quiet', {'run': rid, 'round': 1, 'role': 'worker', 'quiet_s': 1200, 'live': True,
                                              'text': text})
    [ack] = wait_for(lambda: events_of(conn, cid, 'wait_nudge_live'))
    assert ack['data']['run'] == rid and ack['data']['nudge'] == events_of(conn, cid, 'head_quiet')[0]['id']
    wait_for(lambda: (ws / 'live-received.txt').exists())
    assert (ws / 'live-received.txt').read_text() == text
    (ws / 'finish-live').touch()
    live.finish(rid)
    assert tick_until_terminal(d, conn, cid) == 'done'
    r = run_of(conn, cid, 1)
    assert (r['status'], r['exit_code'], r['error']) == ('exited', 0, None)


def test_the_runner_does_not_end_a_one_shot_head_that_outlives_its_step_timeout(env, live):  # noqa: F811
    cfg, conn, d = env
    cfg['timeouts'][1] = 1
    cid = mk(conn, '[ok] slow one-shot head')
    live.hold(cid, 1)
    d.tick()
    live.ready(cid, 1)
    rid = run_of(conn, cid, 1)['id']
    time.sleep(1.5)                                        # past the one-second step timeout
    d.tick()
    assert run_of(conn, cid, 1)['status'] == 'running' and not events_of(conn, cid, 'run_reaped')
    live.release(cid, 1)
    live.finish(rid)
    assert tick_until_terminal(d, conn, cid) == 'done'
    r = run_of(conn, cid, 1)
    assert (r['status'], r['exit_code'], r['error']) == ('exited', 0, None)
