"""A run lives while its process does: the probe on a fake cgroup tree, reaping, the break context, stuck, and the
wait on processes a head left running."""
import json
import os
import shutil
import signal
import subprocess
import sys
from pathlib import Path

import pytest
from test_fake_inbox import C1, violations
from test_hive import env, fake_time, mk, record_spawns, run_heads_inline, tick_until_terminal, workers  # noqa: F401
from hive import api, liveness, runner, store
from hive.dispatcher import Dispatcher

UNIT = 'hive-run-7'
RUNNER_PID = 4000
LEFTOVERS = {4001: b'sleep\x00600\x00', 4002: b'make\x00-j2\x00'}
# What a head's browser tool leaves behind: the browser and one of its helpers.
BROWSER = {4101: b'/tmp/ms-playwright/chromium-1/chrome-linux/chrome\x00--headless\x00',
           4102: b'/tmp/ms-playwright/chromium-1/chrome-linux/chrome\x00--type=renderer\x00'}
# A loop a head left polling a pull request: its shell and the sleep of the current pass.
LOOP = {4201: b'sh\x00poll.sh\x00', 4202: b'sleep\x00600\x00'}
# A head that hands a long step to a process it started writes no result line (the workspace rule).
HANDOFF = 'Started the build detached; it writes out.txt when it ends.'


APP = 'app.slice'
NESTED = 'parent.slice/parent-child.slice'  # a drop-in's `Slice=parent-child.slice`


def unit_dir(root, unit, slice_=APP):
    uid = os.getuid()
    return root / 'user.slice' / f'user-{uid}.slice' / f'user@{uid}.service' / slice_ / f'{unit}.service'


def manager(root):
    unit_dir(root, UNIT).parent.mkdir(parents=True)


def start_unit(root, unit, populated=1, slice_=APP):
    path = unit_dir(root, unit, slice_)
    path.mkdir(parents=True, exist_ok=True)
    (path / 'cgroup.events').write_text(f'populated {populated}\nfrozen 0\n')


@pytest.mark.parametrize('slice_', [APP, 'other.slice', NESTED])
@pytest.mark.parametrize('populated,expected', [(1, True), (0, False)])
def test_probe_reads_populated_of_the_unit_cgroup(tmp_path, populated, expected, slice_):
    manager(tmp_path)
    start_unit(tmp_path, UNIT, populated, slice_)
    assert liveness.alive({'unit': UNIT, 'pid': None}, tmp_path) is expected


def test_probe_finds_the_unit_only_in_a_slice(tmp_path):
    """A same-named directory under a service or a scope is no unit of the user manager."""
    manager(tmp_path)
    start_unit(tmp_path, UNIT, slice_='parent.slice/other.service')
    start_unit(tmp_path, UNIT, slice_='init.scope')
    assert liveness.unit_cgroup(tmp_path, UNIT) is None
    assert liveness.alive({'unit': UNIT, 'pid': None}, tmp_path) is False
    start_unit(tmp_path, UNIT, slice_=NESTED)
    assert liveness.unit_cgroup(tmp_path, UNIT) == unit_dir(tmp_path, UNIT, NESTED)


def test_probe_counts_a_missing_unit_cgroup_as_gone(tmp_path):
    manager(tmp_path)
    assert liveness.alive({'unit': UNIT, 'pid': os.getpid()}, tmp_path) is False


def test_probe_refuses_to_judge_without_the_user_manager_cgroup(tmp_path):
    with pytest.raises(FileNotFoundError, match='user manager'):
        liveness.alive({'unit': UNIT, 'pid': None}, tmp_path)


def hold(cgroup_root, proc_root, unit, pids, cmdlines, slice_=APP):
    """The unit cgroup lists `pids`; each pid of `cmdlines` has that /proc cmdline."""
    (unit_dir(cgroup_root, unit, slice_) / 'cgroup.procs').write_text(''.join(f'{pid}\n' for pid in pids))
    for pid, cmdline in cmdlines.items():
        (proc_root / str(pid)).mkdir(parents=True, exist_ok=True)
        (proc_root / str(pid) / 'cmdline').write_bytes(cmdline)


@pytest.mark.parametrize('slice_', [APP, NESTED])
def test_leftovers_are_the_unit_processes_other_than_the_runner(tmp_path, slice_):
    cgroup, proc = tmp_path / 'cgroup', tmp_path / 'proc'
    start_unit(cgroup, UNIT, slice_=slice_)
    hold(cgroup, proc, UNIT, [RUNNER_PID, 4001, 4002, 4003, 4004], {RUNNER_PID: b'python3\x00', **LEFTOVERS, 4003: b''},
         slice_)
    run = {'unit': UNIT, 'pid': RUNNER_PID}
    assert liveness.leftovers(run, cgroup, proc) == [{'pid': 4001, 'cmdline': 'sleep 600'},
                                                     {'pid': 4002, 'cmdline': 'make -j2'}]
    shutil.rmtree(unit_dir(cgroup, UNIT, slice_))
    assert liveness.leftovers(run, cgroup, proc) == []
    assert liveness.leftovers({'unit': None, 'pid': RUNNER_PID}, cgroup, proc) == []


class FakeStop:
    """The runner's stop event without sleeping: wait number `n` ends the leftovers when n == end_at and reports a
    stop when n == stop_at."""
    def __init__(self, end_leftovers, end_at=None, stop_at=None):
        self.end_leftovers, self.end_at, self.stop_at, self.waits = end_leftovers, end_at, stop_at, []

    def wait(self, timeout):
        self.waits.append(timeout)
        if len(self.waits) == self.end_at:
            self.end_leftovers()
        return len(self.waits) == self.stop_at


@pytest.mark.parametrize('leftovers,end_at,stop_at,waits', [
    ({}, None, None, 0), (LEFTOVERS, 2, None, 2), (LEFTOVERS, None, 1, 1)])
def test_runner_stays_in_its_unit_until_the_leftovers_end_or_a_stop(tmp_path, monkeypatch, leftovers, end_at, stop_at, waits):
    cgroup, proc = tmp_path / 'cgroup', tmp_path / 'proc'
    monkeypatch.setattr(liveness, 'CGROUP_ROOT', cgroup)
    monkeypatch.setattr(liveness, 'PROC_ROOT', proc)
    start_unit(cgroup, UNIT)
    hold(cgroup, proc, UNIT, [os.getpid(), *leftovers], leftovers)
    stopping = FakeStop(lambda: hold(cgroup, proc, UNIT, [os.getpid()], {}), end_at, stop_at)
    runner.outlive_leftovers(UNIT, stopping)
    assert stopping.waits == [runner.HEARTBEAT_S] * waits


def test_probe_of_a_popen_run_reads_its_pid(tmp_path):
    ended = subprocess.Popen([sys.executable, '-c', ''])
    ended.wait()
    assert liveness.alive({'unit': None, 'pid': os.getpid()}, tmp_path) is True
    assert liveness.alive({'unit': None, 'pid': ended.pid}, tmp_path) is False
    assert liveness.alive({'unit': None, 'pid': None}, tmp_path) is False


@pytest.fixture
def world(env, tmp_path, monkeypatch):  # noqa: F811
    """The env dispatcher on a fixed clock with recorded launches and a fake cgroup and /proc tree."""
    cfg, conn, d = env
    now = fake_time(monkeypatch, d)
    record_spawns(d)
    d.cgroup_root = tmp_path / 'cgroup'
    d.proc_root = tmp_path / 'proc'
    manager(d.cgroup_root)
    d.stopped = []
    d.stop_unit = lambda r: d.stopped.append(r['unit'])
    return cfg, conn, d, now


def latest(conn, cid):
    return conn.execute("SELECT * FROM runs WHERE card_id=? AND role='worker' ORDER BY id DESC LIMIT 1",
                        (cid,)).fetchone()


def claim(conn, d, cid, log_lines=0):
    """The runner of the latest worker run claims it in its unit, heartbeats once and writes `log_lines` to head.log."""
    run = latest(conn, cid)
    unit = f"hive-run-{run['id']}"
    conn.execute("UPDATE runs SET status='running', unit=?, heartbeat_at=? WHERE id=?", (unit, d.clock(), run['id']))
    start_unit(d.cgroup_root, unit)
    run_dir = Path(run['run_dir'])
    lines = [f'log line {i:03d}' for i in range(1, log_lines + 1)]
    if run['vendor'] == 'codex':
        (run_dir / 'last-message.txt').write_text('last words\n')
    else:  # the last message of a stream-json head is its result line
        lines.insert(0, json.dumps({'type': 'result', 'result': 'last words'}))
    (run_dir / 'head.log').write_text('\n'.join(lines) + '\n')
    return latest(conn, cid)


def gone(d, run):
    """The run's unit ended: the user manager removed its cgroup."""
    shutil.rmtree(unit_dir(d.cgroup_root, run['unit']))


def killed_units(d):
    """The units of the runs the dispatcher kills; a killed run's unit ends at once."""
    units = []

    def kill(run):
        units.append(run['unit'])
        gone(d, run)
    d.kill = kill
    return units


def exited_with_report(conn, run, report='RESULT: partial', code=0):
    with store.tx(conn):
        conn.execute("UPDATE runs SET status='exited', exit_code=?, ended_at=?, report=? WHERE id=?",
                     (code, run['started_at'], report, run['id']))
        store.event(conn, run['card_id'], 'run_report', {'run': run['id'], 'file': 'REPORT.md', 'source': 'file',
                                                         'inherited': None}, actor='runner')


def test_live_process_with_a_stale_heartbeat_stays_running(world):
    cfg, conn, d, now = world
    cid = mk(conn, '[ok] long quiet tool call')
    d.tick()
    run = claim(conn, d, cid)
    conn.execute('UPDATE runs SET heartbeat_at=? WHERE id=?', (now[0] - 100000, run['id']))
    now[0] += cfg['timeouts'][1]
    d.tick()
    assert latest(conn, cid)['status'] == 'running' and api.get(conn, cid)['state'] == 'running'
    assert 'run_reaped' not in [e['kind'] for e in api.get(conn, cid)['events']]


def test_starting_run_without_a_process_is_reaped_only_after_the_spawn_grace(world):
    cfg, conn, d, now = world
    cid = mk(conn, '[ok] runner slow to start')
    d.tick()
    conn.execute('UPDATE runs SET unit=? WHERE id=?', (UNIT, latest(conn, cid)['id']))
    now[0] += cfg['spawn_grace_s']
    assert d.reap() == 0
    now[0] += 1
    assert d.reap() == 1
    assert latest(conn, cid)['error'] == 'crashed: head never started'


def test_gone_process_without_a_result_starts_a_round_with_the_break_context(world):
    _, conn, d, now = world
    cid = mk(conn, '[ok] head killed mid-work')
    d.tick()
    first = claim(conn, d, cid, log_lines=60)
    gone(d, first)
    now[0] += 1
    d.tick()
    first = conn.execute('SELECT * FROM runs WHERE id=?', (first['id'],)).fetchone()
    assert (first['status'], first['error']) == ('crashed', 'crashed: process gone without a result')
    card = api.get(conn, cid)
    assert card['state'] == 'running' and card['round'] == 2
    assert [e['data']['reason'] for e in card['events'] if e['kind'] == 'retry'] == [
        'worker crashed: process gone without a result']
    prompt = latest(conn, cid)['prompt']
    assert f"Run {first['id']} (worker) ended without a result: crashed: process gone without a result." in prompt
    assert 'log line 060' in prompt and 'log line 041' in prompt and 'log line 040' not in prompt
    assert 'Last lines of its last message:\nlast words' in prompt


def test_second_round_in_a_row_without_a_result_is_stuck_with_one_secretary_event(world):
    cfg, conn, d, now = world
    cfg['max_rounds'] = 100
    cid = mk(conn, '[ok] head keeps dying')
    d.tick()
    first = claim(conn, d, cid, log_lines=3)
    gone(d, first)
    d.tick()
    run = claim(conn, d, cid, log_lines=3)
    gone(d, run)
    d.tick()
    d.tick()
    card = api.get(conn, cid)
    assert (card['state'], card['wait_reason']) == ('blocked', 'stuck')
    assert len(card['runs']) == 2 and len([e for e in card['events'] if e['kind'] == 'retry']) == 1
    [row] = conn.execute('SELECT * FROM outbox WHERE card_id=?', (cid,)).fetchall()
    assert row['kind'] == 'task_blocked' and row['published_at'] is not None
    packet = d.adapter().inbox.packets[row['event_id']]
    assert violations(packet, C1, C1) == []
    payload = json.loads(packet['payload'])
    reason = 'crashed: process gone without a result'
    assert payload['state'] == 'blocked'
    assert payload['reason'] == (f"stuck: 2 rounds in a row ended without a result (runs {first['id']}, {run['id']}); "
                                 f'last: worker {reason}')
    assert payload['stuck'] == [
        {'run': first['id'], 'role': 'worker', 'reason': 'crashed: process gone without a result'},
        {'run': run['id'], 'role': 'worker', 'reason': reason}]
    [(column, entry)] = [(name, e) for name, entries in api.board(conn, now[0])['columns'].items()
                         for e in entries if e['id'] == cid]
    assert (column, entry['badge'], entry['cause'], entry['reason']) == ('waiting', 'external', 'stuck', payload['reason'])


def test_round_with_a_result_resets_the_count(world):
    cfg, conn, d, _ = world
    cfg['max_rounds'] = 100
    cid = mk(conn, '[ok] one crash, one gate failure, one crash')
    d.tick()
    gone(d, claim(conn, d, cid))
    d.tick()
    exited_with_report(conn, claim(conn, d, cid))
    d.tick()
    gone(d, claim(conn, d, cid))
    d.tick()
    card = api.get(conn, cid)
    assert (card['state'], card['wait_reason'], card['round']) == ('running', None, 4)
    assert [e['data']['reason'] for e in card['events'] if e['kind'] == 'retry'] == [
        'worker crashed: process gone without a result', 'gate exit 1', 'worker crashed: process gone without a result']
    assert conn.execute('SELECT count(*) FROM outbox WHERE card_id=?', (cid,)).fetchone()[0] == 0


def leave(conn, d, run, leftovers, report=HANDOFF, code=0):
    """The run's runner (RUNNER_PID) recorded an exit with `report` while its unit holds `leftovers` besides it."""
    conn.execute('UPDATE runs SET pid=? WHERE id=?', (RUNNER_PID, run['id']))
    hold(d.cgroup_root, d.proc_root, run['unit'], [RUNNER_PID, *leftovers], leftovers)
    exited_with_report(conn, run, report, code)
    return conn.execute('SELECT * FROM runs WHERE id=?', (run['id'],)).fetchone()


def placed(conn, now, cid):
    [(column, entry)] = [(name, e) for name, entries in api.board(conn, now)['columns'].items()
                         for e in entries if e['id'] == cid]
    return column, entry


def test_exited_worker_with_leftovers_waits_on_them_untouched_by_its_timeout(world):
    cfg, conn, d, now = world
    killed = []
    d.kill = lambda r: killed.append(r['id'])
    cid = mk(conn, '[ok] head starts a long build and exits')
    d.tick()
    run = leave(conn, d, claim(conn, d, cid), LEFTOVERS)
    d.tick()
    now[0] += cfg['timeouts'][1] + 10000
    d.tick()
    card = api.get(conn, cid)
    assert (card['state'], card['wait_reason'], len(card['runs']), card['gates']) == ('blocked', 'process', 1, [])
    assert [e['data'] for e in card['events'] if e['kind'] == 'process_wait'] == [
        {'run': run['id'], 'round': 1, 'processes': [{'pid': 4001, 'cmdline': 'sleep 600'}, {'pid': 4002, 'cmdline': 'make -j2'}]}]
    column, entry = placed(conn, now[0], cid)
    assert (column, entry['badge'], entry['cause'], entry['reason']) == (
        'waiting', 'external', 'process', f"run {run['id']} left 2 process(es) running: 4001 sleep 600; 4002 make -j2")
    assert killed == [] and conn.execute('SELECT count(*) FROM outbox WHERE card_id=?', (cid,)).fetchone()[0] == 0


def test_ended_leftovers_give_a_new_round_with_their_context_and_no_failure(world):
    cfg, conn, d, now = world
    cfg['retry_backoff'] = {'base_s': 600, 'max_s': 3600}
    cid = mk(conn, '[ok] head waits for its build')
    d.tick()
    first = leave(conn, d, claim(conn, d, cid), LEFTOVERS)
    d.tick()
    now[0] += 600
    d.tick()
    assert api.get(conn, cid)['state'] == 'blocked'
    hold(d.cgroup_root, d.proc_root, first['unit'], [RUNNER_PID], {})
    d.tick()
    card = api.get(conn, cid)
    assert (card['state'], card['round'], card['retry_streak'], card['wait_reason']) == ('running', 2, 0, None)
    assert [e for e in card['events'] if e['kind'] == 'retry'] == []
    assert [e['data'] for e in card['events'] if e['kind'] == 'process_ended'] == [
        {'run': first['id'], 'round': 1, 'at': now[0]}]
    prompt = latest(conn, cid)['prompt']
    assert '## The processes round 1 left running have ended\n' in prompt and 'Previous round failed' not in prompt
    assert (f"Run {first['id']} (worker) exited at 1970-01-01T00:16:40Z and left 2 process(es) running; "
            'all of them had ended by 1970-01-01T00:26:40Z:\n- pid 4001: sleep 600\n- pid 4002: make -j2\n\n'
            'Last lines of its last message:\nlast words') in prompt


def test_a_polling_loop_ended_by_hand_wakes_the_card_and_stops_the_sleep_it_forked_since(world):
    """The wait names the loop's shell and the sleep of its pass when the card parked; a later pass forks a sleep the
    wait never named, which outlives the shell when that is killed."""
    _, conn, d, now = world
    cid = mk(conn, '[ok] head leaves a loop polling a pull request')
    d.tick()
    run = leave(conn, d, claim(conn, d, cid), LOOP)
    d.tick()
    hold(d.cgroup_root, d.proc_root, run['unit'], [RUNNER_PID, 4201, 4203], {4203: LOOP[4202]})
    now[0] += 600
    d.tick()
    assert (api.get(conn, cid)['state'], d.stopped) == ('blocked', [])
    hold(d.cgroup_root, d.proc_root, run['unit'], [RUNNER_PID, 4203], {})
    d.tick()
    card = api.get(conn, cid)
    assert (card['state'], card['round'], card['wait_reason'], card['retry_streak']) == ('running', 2, None, 0)
    assert [e['run'] for e in kinds_of(card, 'process_ended')] == [run['id']]
    assert d.stopped == [run['unit']]
    assert kinds_of(card, 'process_stopped') == [
        {'run': run['id'], 'round': 1, 'gate_passed': None, 'processes': [{'pid': 4203, 'cmdline': 'sleep 600'}]}]


def test_the_first_pass_of_a_new_dispatcher_stops_what_the_waited_processes_left(world):
    cfg, conn, d, _ = world
    cid = mk(conn, '[ok] head leaves a loop polling a pull request')
    d.tick()
    run = leave(conn, d, claim(conn, d, cid), LOOP)
    d.tick()
    hold(d.cgroup_root, d.proc_root, run['unit'], [RUNNER_PID, 4203], {4203: LOOP[4202]})
    fresh = Dispatcher(cfg, conn, limits_fetcher=lambda c: {}, clock=d.clock, cgroup_root=d.cgroup_root,
                       proc_root=d.proc_root)
    fresh.stop_unit = d.stop_unit
    assert fresh.advance() == 1
    assert (api.get(conn, cid)['state'], d.stopped) == ('queued', [run['unit']])


def test_a_steer_to_a_card_waiting_on_live_processes_stops_them_and_reaches_the_next_round(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] head leaves a loop polling a pull request')
    d.tick()
    run = leave(conn, d, claim(conn, d, cid), LOOP)
    d.tick()
    text = 'The pull request is merged; go on.'
    steer = api.steer(conn, cid, text, 'owner')
    d.tick()
    card = api.get(conn, cid)
    worker = latest(conn, cid)
    assert (card['state'], card['round'], card['wait_reason']) == ('running', 2, None)
    assert d.stopped == [run['unit']]
    assert kinds_of(card, 'process_stopped') == [
        {'run': run['id'], 'round': 1, 'gate_passed': None,
         'processes': [{'pid': 4201, 'cmdline': 'sh poll.sh'}, {'pid': 4202, 'cmdline': 'sleep 600'}]}]
    assert kinds_of(card, 'steer_round') == [{'round': 1, 'steers': [steer]}]
    assert kinds_of(card, 'process_ended') == [] and kinds_of(card, 'retry') == []
    assert f'(from owner)\n{text}' in worker['prompt']
    assert [(s['id'], s['delivery'], s['run']) for s in api.steer_deliveries(conn, cid)] == [
        (steer, 'handed_off', worker['id'])]


def test_a_failed_stop_keeps_the_card_waiting_until_a_later_stop_is_queued(world):
    _, conn, d, _ = world
    error = ['systemctl exit 1: bus gone']
    d.stop_unit = lambda r: d.stopped.append(r['unit']) or error[0]
    cid = mk(conn, '[ok] head leaves a loop polling a pull request')
    d.tick()
    run = leave(conn, d, claim(conn, d, cid), LOOP)
    d.tick()
    api.steer(conn, cid, 'The pull request is merged; go on.', 'owner')
    d.tick()
    card = api.get(conn, cid)
    assert (card['state'], card['wait_reason']) == ('blocked', 'process')
    # Both advance passes of a tick see the card; the stop is tried, and its failure journalled, once per tick.
    assert kinds_of(card, 'process_stop_failed') == [{'run': run['id'], 'round': 1, 'error': error[0]}]
    assert d.stopped == [run['unit']] and kinds_of(card, 'steer_round') == []
    d.tick()
    assert len(kinds_of(api.get(conn, cid), 'process_stop_failed')) == 2 and len(d.stopped) == 2
    error[0] = None
    d.tick()
    card = api.get(conn, cid)
    assert (card['state'], card['round'], card['wait_reason']) == ('running', 2, None)
    assert len(kinds_of(card, 'steer_round')) == 1 and len(kinds_of(card, 'process_stopped')) == 1


def test_a_stop_queued_before_a_concurrent_change_of_the_card_is_journalled(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] head leaves a loop polling a pull request')
    d.tick()
    run = leave(conn, d, claim(conn, d, cid), LOOP)
    d.tick()
    api.steer(conn, cid, 'The pull request is merged; go on.', 'owner')

    def stop_then_cancel(r):
        d.stopped.append(r['unit'])
        conn.execute("UPDATE cards SET state='cancelled', wait_reason=NULL, version=version+1 WHERE id=?", (cid,))
    d.stop_unit = stop_then_cancel
    assert d.wake_after_processes() == 0
    card = api.get(conn, cid)
    assert d.stopped == [run['unit']] and card['state'] == 'cancelled' and kinds_of(card, 'steer_round') == []
    assert kinds_of(card, 'process_stopped') == [
        {'run': run['id'], 'round': 1, 'gate_passed': None,
         'processes': [{'pid': 4201, 'cmdline': 'sh poll.sh'}, {'pid': 4202, 'cmdline': 'sleep 600'}]}]


def test_waited_round_leaves_the_stuck_count_unchanged(world):
    cfg, conn, d, _ = world
    cfg['max_rounds'] = 100
    cid = mk(conn, '[ok] crash, wait on a build, crash')
    d.tick()
    first = claim(conn, d, cid)
    gone(d, first)
    d.tick()
    waited = leave(conn, d, claim(conn, d, cid), LEFTOVERS)
    d.tick()
    gone(d, waited)
    d.tick()
    third = claim(conn, d, cid)
    gone(d, third)
    d.tick()
    card = api.get(conn, cid)
    assert (card['state'], card['wait_reason']) == ('blocked', 'stuck')
    assert card['block_reason'].startswith(f"stuck: 2 rounds in a row ended without a result (runs {first['id']}, {third['id']})")


def test_cancel_of_a_card_waiting_on_leftovers_stops_its_unit(world):
    _, conn, d, _ = world
    stopped = killed_units(d)
    cid = mk(conn, '[ok] head leaves a server running')
    d.tick()
    run = leave(conn, d, claim(conn, d, cid), LEFTOVERS)
    d.tick()
    assert stopped == []
    assert d.cancel(cid, 'not needed') is True
    assert stopped == [run['unit']] and api.get(conn, cid)['state'] == 'cancelled'


def test_two_runner_timeouts_in_a_row_are_stuck(world):
    cfg, conn, d, now = world
    cfg['max_rounds'] = 100
    cid = mk(conn, '[ok] head hangs every round')
    d.tick()
    for _ in range(2):
        run = claim(conn, d, cid)
        conn.execute("""UPDATE runs SET status='timeout', ended_at=?, outcome='timeout', error=? WHERE id=?""",
                     (now[0], f"timeout after {cfg['timeouts'][1]}s", run['id']))
        gone(d, run)
        d.tick()
    card = api.get(conn, cid)
    assert (card['state'], card['wait_reason']) == ('blocked', 'stuck')
    assert [r['status'] for r in card['runs']] == ['timeout', 'timeout']
    assert len([e for e in card['events'] if e['kind'] == 'retry']) == 1


def test_exit_with_a_result_and_no_leftovers_goes_to_the_gate(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] head exits alone')
    d.tick()
    leave(conn, d, claim(conn, d, cid), {})
    d.tick()
    card = api.get(conn, cid)
    assert (card['state'], card['round']) == ('running', 2)
    assert [e['data']['reason'] for e in card['events'] if e['kind'] == 'retry'] == ['gate exit 1']
    assert [e for e in card['events'] if e['kind'] == 'process_wait'] == []


def kinds_of(card, kind):
    return [e['data'] for e in card['events'] if e['kind'] == kind]


def browser_processes():
    return [{'pid': pid, 'cmdline': cmdline.rstrip(b'\0').replace(b'\0', b' ').decode()} for pid, cmdline in BROWSER.items()]


def wrote_result(conn, cid):
    """The head's result file, which the acceptance `test -s out.txt` reads."""
    (Path(api.get(conn, cid)['workdir']) / 'out.txt').write_text('done\n')


def test_head_with_a_result_gets_its_browser_stopped_and_the_card_closed_by_its_gate(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] head looks something up in a browser')
    d.tick()
    run = claim(conn, d, cid)
    wrote_result(conn, cid)
    leave(conn, d, run, BROWSER, report='RESULT: done — found it.')
    d.tick()
    card = api.get(conn, cid)
    assert d.stopped == [run['unit']]
    assert kinds_of(card, 'process_stopped') == [
        {'run': run['id'], 'round': 1, 'gate_passed': None, 'processes': browser_processes()}]
    assert kinds_of(card, 'process_wait') == [] and card['wait_reason'] is None
    assert [(g['exit_code'], g['passed']) for g in card['gates']] == [(0, 1)]
    assert card['state'] == 'done' and kinds_of(card, 'retry') == []
    assert [o['event_id'] for o in card['outbox']] == [f'hive:{cid}:done']  # the result goes out


def test_handed_off_head_whose_gate_passes_gets_its_leftovers_stopped(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] head hands off, but the result is already there')
    d.tick()
    run = claim(conn, d, cid)
    wrote_result(conn, cid)
    leave(conn, d, run, BROWSER)
    d.tick()
    card = api.get(conn, cid)
    assert d.stopped == [run['unit']]
    assert kinds_of(card, 'process_stopped') == [
        {'run': run['id'], 'round': 1, 'gate_passed': True, 'processes': browser_processes()}]
    assert kinds_of(card, 'process_wait') == [] and card['state'] == 'done'


def test_head_with_a_result_whose_gate_fails_retries_without_waiting(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] head reports, gate disagrees')
    d.tick()
    run = leave(conn, d, claim(conn, d, cid), BROWSER, report='RESULT: done')
    d.tick()
    card = api.get(conn, cid)
    assert d.stopped == [run['unit']] and kinds_of(card, 'process_wait') == []
    assert (card['state'], card['round']) == ('running', 2)
    assert [e['reason'] for e in kinds_of(card, 'retry')] == ['gate exit 1']


def test_handed_off_head_whose_gate_fails_waits_untouched(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] head hands its build off')
    d.tick()
    run = leave(conn, d, claim(conn, d, cid), LEFTOVERS)
    d.tick()
    card = api.get(conn, cid)
    assert d.stopped == [] and (card['state'], card['wait_reason']) == ('blocked', 'process')
    assert [p['passed'] for p in kinds_of(card, 'gate')] == [False] and card['gates'] == []
    assert kinds_of(card, 'process_wait')[0]['run'] == run['id']


@pytest.mark.parametrize('report,waits', [(HANDOFF, True), ('RESULT: partial — the build broke', False)])
def test_failed_exit_waits_only_when_the_head_handed_off(world, report, waits):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] head exits non-zero')
    d.tick()
    run = leave(conn, d, claim(conn, d, cid), LEFTOVERS, report=report, code=1)
    d.tick()
    card = api.get(conn, cid)
    assert (card['wait_reason'] == 'process') is waits
    assert d.stopped == ([] if waits else [run['unit']])
    assert len(kinds_of(card, 'process_stopped')) == (0 if waits else 1)


@pytest.mark.parametrize('token,failure', [('[poisoned]', 'session_poisoned'), ('[errorend]', None)])
def test_a_head_that_died_on_a_vendor_error_is_no_hand_off_and_its_leftovers_are_stopped(env, tmp_path, token, failure):
    cfg, conn, d = env
    cfg['vendors']['codex']['disabled'] = True
    run_heads_inline(cfg, d)
    inline = d.spawn
    d.cgroup_root = tmp_path / 'cgroup'
    manager(d.cgroup_root)
    left, stopped = [], []

    def spawn(run_id, workdir):
        """The fake head's child stays in the unit the popen launcher does not give it."""
        inline(run_id, workdir)
        pidfile = Path(workdir) / 'leftover.pid'
        if pidfile.is_file():
            left.append(int(pidfile.read_text()))
            pidfile.unlink()
            unit = f'hive-run-{run_id}'
            conn.execute('UPDATE runs SET unit=? WHERE id=?', (unit, run_id))
            start_unit(d.cgroup_root, unit)
            hold(d.cgroup_root, d.proc_root, unit, left, {})

    def stop(r):
        stopped.append(r['unit'])
        os.kill(left[0], signal.SIGKILL)
    d.spawn, d.stop_unit = spawn, stop
    cid = mk(conn, f'[ok] {token} [leftover] head dies with a child running')
    try:
        assert tick_until_terminal(d, conn, cid) == 'done'
    finally:
        if not stopped and left:
            os.kill(left[0], signal.SIGKILL)
    card = api.get(conn, cid)
    first, second = workers(card)
    assert (first['provider_failure'], first['exit_code'], first['report'].startswith('RESULT')) == (failure, 1, False)
    assert stopped == [f"hive-run-{first['id']}"] and kinds_of(card, 'process_wait') == []
    [event] = kinds_of(card, 'process_stopped')
    assert (event['run'], event['gate_passed'], [p['pid'] for p in event['processes']]) == (first['id'], None, left)
    assert len(kinds_of(card, 'retry')) == 1
    assert f"Run {first['id']} (worker) ended without a result: " in second['prompt']
    assert 'Last lines of its head.log:' in second['prompt']


@pytest.mark.parametrize('report,handed_off', [
    ('RESULT: done — found it.', False), ('**RESULT: done**', False), ('﻿result: partial', False),
    ('# RESULT: needs-owner', False), (HANDOFF, True), ('', True), ('RESULT: running in the background', True),
    ('RESULT: In progress: the build runs', True), ('**RESULT:** waiting for the export', True),
    ('RESULT: done — Example Domain (the browser is left running)', False),
    ('RESULT: X running on its own', False)])
def test_a_report_hands_off_unless_it_starts_with_a_finished_result_line(report, handed_off):
    assert Dispatcher.handed_off({'report': report}) is handed_off


def test_handed_off_leftovers_stop_when_the_card_skips_its_gate(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] head hands off, then its send outcome is unknown')
    d.tick()
    run = leave(conn, d, claim(conn, d, cid), LEFTOVERS)
    conn.execute("UPDATE runs SET outcome='send_unknown', error='send unknown' WHERE id=?", (run['id'],))
    d.tick()
    card = api.get(conn, cid)
    assert card['state'] == 'blocked' and card['wait_reason'] is None
    assert d.stopped == [run['unit']]
    assert [e['gate_passed'] for e in kinds_of(card, 'process_stopped')] == [None]


def test_leftovers_that_end_during_the_acceptance_still_give_a_free_round(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] the build ends while the gate runs')
    d.tick()
    run = leave(conn, d, claim(conn, d, cid), LEFTOVERS)
    acceptance = d.acceptance

    def ends_meanwhile(c):
        hold(d.cgroup_root, d.proc_root, run['unit'], [RUNNER_PID], {})
        return acceptance(c)
    d.acceptance = ends_meanwhile
    d.tick()
    d.tick()
    card = api.get(conn, cid)
    assert [e['run'] for e in kinds_of(card, 'process_wait')] == [run['id']]
    assert (card['state'], card['round'], card['gates']) == ('running', 2, [])
    assert kinds_of(card, 'retry') == [] and len(kinds_of(card, 'process_ended')) == 1 and d.stopped == []


def test_a_failed_stop_is_recorded_and_the_gate_stops_again(world):
    _, conn, d, _ = world
    errors = ['systemctl exit 1: bus gone', None]

    def stop(r):
        d.stopped.append(r['unit'])
        return errors.pop(0)
    d.stop_unit = stop
    cid = mk(conn, '[ok] the first stop fails')
    d.tick()
    run = claim(conn, d, cid)
    wrote_result(conn, cid)
    leave(conn, d, run, BROWSER, report='RESULT: done')
    d.tick()
    card = api.get(conn, cid)
    assert d.stopped == [run['unit'], run['unit']] and card['state'] == 'done'
    assert kinds_of(card, 'process_stop_failed') == [{'run': run['id'], 'round': 1, 'error': 'systemctl exit 1: bus gone'}]
    assert [e['gate_passed'] for e in kinds_of(card, 'process_stopped')] == [True]


def test_cancel_before_the_gate_stops_the_leftovers_of_the_last_worker(world):
    _, conn, d, _ = world
    stopped = killed_units(d)
    d.schedule_gate = lambda c, mode: 0
    cid = mk(conn, '[ok] cancelled while its gate waits for room')
    d.tick()
    run = leave(conn, d, claim(conn, d, cid), LEFTOVERS)
    d.tick()
    assert api.get(conn, cid)['state'] == 'check' and stopped == []
    assert d.cancel(cid, 'not needed') is True
    assert stopped == [run['unit']]


def parked(world, title, leftovers=LOOP):
    """(card, run) of a card that waits on the `leftovers` its head left running."""
    _, conn, d, _ = world
    cid = mk(conn, title)
    d.tick()
    run = leave(conn, d, claim(conn, d, cid), leftovers)
    d.tick()
    assert api.get(conn, cid)['wait_reason'] == 'process'
    return cid, run


def processes_ended(d, run):
    hold(d.cgroup_root, d.proc_root, run['unit'], [RUNNER_PID], {})


def states(conn, *cards):
    return [api.get(conn, cid)['state'] for cid in cards]


def test_every_card_whose_processes_ended_wakes_and_counts_past_one_that_still_waits(world):
    _, conn, d, _ = world
    (held, _), (first, run), (second, other) = (parked(world, f'[ok] waits {n}') for n in range(3))
    processes_ended(d, run)
    processes_ended(d, other)
    assert d.wake_after_processes() == 2
    assert states(conn, held, first, second) == ['blocked', 'queued', 'queued']


def test_a_stop_that_fails_keeps_only_its_own_card_waiting_in_both_passes_of_a_tick(world):
    _, conn, d, _ = world
    d.stop_unit = lambda r: 'systemctl exit 1: bus gone'
    (failing, _), (first, run), (second, other) = (parked(world, f'[ok] waits {n}') for n in range(3))
    api.steer(conn, failing, 'The pull request is merged; go on.', 'owner')
    processes_ended(d, run)
    assert d.wake_after_processes() == 1
    assert states(conn, failing, first, second) == ['blocked', 'queued', 'blocked']
    processes_ended(d, other)
    assert d.wake_after_processes() == 1
    assert states(conn, failing, first, second) == ['blocked', 'queued', 'queued']


def test_a_steer_that_wakes_a_card_clears_its_wait_and_the_feedback_of_an_earlier_round(world):
    _, conn, d, _ = world
    cid, _ = parked(world, '[ok] waits')
    conn.execute("UPDATE cards SET feedback='the gate of an earlier round failed' WHERE id=?", (cid,))
    api.steer(conn, cid, 'The pull request is merged; go on.', 'owner')
    assert d.wake_after_processes() == 1
    card = api.card_row(conn, cid)
    assert (card['state'], card['wait_reason'], card['block_reason'], card['feedback']) == ('queued', None, None, None)


@pytest.mark.parametrize('count,more', [(20, []), (22, ['- and 2 more'])])
def test_the_round_after_a_wait_reads_which_processes_ended_20_of_them_by_name(world, count, more):
    _, conn, d, _ = world
    cid, run = parked(world, '[ok] waits', {5000 + n: f'sleep\0{n}\0'.encode() for n in range(count)})
    processes_ended(d, run)
    assert d.wake_after_processes() == 1
    card = api.card_row(conn, cid)
    assert (card['state'], card['wait_reason'], card['block_reason']) == ('queued', None, None)
    assert card['feedback'].splitlines() == [
        f"Run {run['id']} (worker) exited at 1970-01-01T00:16:40Z and left {count} process(es) running; "
        'all of them had ended by 1970-01-01T00:16:40Z:',
        *(f'- pid {5000 + n}: sleep {n}' for n in range(20)), *more,
        '', 'Last lines of its last message:', 'last words']


def test_cancel_after_an_ended_wait_stops_what_the_later_round_left(world):
    _, conn, d, _ = world
    stopped = killed_units(d)
    cid, waited = parked(world, '[ok] waits, then leaves another build')
    gone(d, waited)
    d.tick()
    d.schedule_gate = lambda c, mode: 0
    later = leave(conn, d, claim(conn, d, cid), LEFTOVERS)
    d.tick()
    assert (api.get(conn, cid)['state'], later['round']) == ('check', 2)
    assert d.cancel(cid, 'not needed') is True
    assert stopped == [later['unit']]


def test_cancel_after_a_steer_ended_the_wait_stops_what_the_later_round_left(world):
    _, conn, d, _ = world
    stopped = killed_units(d)
    cid, waited = parked(world, '[ok] waits, is steered, then leaves another build')
    text = 'The pull request is merged; go on.'
    api.steer(conn, cid, text, 'owner')
    d.tick()
    gone(d, waited)
    d.schedule_gate = lambda c, mode: 0
    later = leave(conn, d, claim(conn, d, cid), LEFTOVERS, report=f'{HANDOFF}\n> {text}')
    d.tick()
    card = api.get(conn, cid)
    assert (card['state'], later['round'], kinds_of(card, 'process_ended')) == ('check', 2, [])
    assert d.cancel(cid, 'not needed') is True
    assert stopped == [later['unit']]
