"""The runs an outside client works on, on a clock the test sets: a turn run again or stopped through the engine client,
each poll of a job, the end of a job past its time or of a final card, and the wait of a card for its executor. The
whole run row, the whole events and the number a pass counts."""
import hashlib
import json
import subprocess
from pathlib import Path

import pytest
from test_cancel import running_card
from test_hive import dots_card, env, mk  # noqa: F401
from test_launching import LINES, answered, client_answers, launch, newest_run
from test_queue_admission import live_runs
from test_resources import enable
from test_run_handling import journaled
from test_turn_card import running_turns, turns  # noqa: F401
from hive import api, dispatcher, store

NO_CLIENT = PermissionError(13, 'Permission denied')
NO_CLIENT_TEXT = 'PermissionError: [Errno 13] Permission denied'


def ending(run):
    return run['status'], run['exit_code'], run['outcome'], run['error']


# ── a turn run again ─────────────────────────────────────────────────────

def queued_turn(turns, monkeypatch, capsys, running=0):  # noqa: F811
    """The card of an interrupted turn that waits to run again, registered after `running` turns that still run."""
    conn = turns[1]
    cid, rid = running_turns(turns, monkeypatch, capsys, running + 1)[-1]
    conn.execute("UPDATE runs SET status='interrupted', handled=1 WHERE id=?", (rid,))
    conn.execute("UPDATE cards SET state='queued', retry_at=1 WHERE id=?", (cid,))
    return cid


@pytest.mark.parametrize('concurrency,bypass', [(1, 'cap'), (2, None)], ids=['full-pool', 'free-slot'])
def test_a_turn_run_again_is_claimed_whole_and_kept_as_the_last_urgent_admission(turns, monkeypatch, capsys,  # noqa: F811
                                                                                 concurrency, bypass):
    cfg, conn, d, _ = turns
    cid = queued_turn(turns, monkeypatch, capsys, running=1)
    enable(cfg, conn, monkeypatch)
    cfg['concurrency'] = concurrency
    d.clock = lambda: 1000.0
    calls = client_answers(monkeypatch, answered(0))
    summary, events = journaled(conn, cid, d.tick)
    card, run = api.card_row(conn, cid), newest_run(conn, cid)
    assert (summary['launched'], calls) == ([run['id']], [('engine', 'rerun', 'turn-2')])
    assert (card['state'], card['round'], card['retry_at']) == ('running', 1, None)
    assert (run['status'], run['job'], run['started_at']) == ('running', 'turn-2', 1000.0)
    assert events == [
        ('claimed', {'run': run['id'], 'role': 'worker', 'round': 1, 'executor': 'engine', 'admission_class': 'urgent',
                     'bypass': bypass}),
        ('turn_rerun', {'run': run['id'], 'job': 'turn-2'})]
    assert store.meta_get(conn, 'resource_gate')[0]['last_urgent'] == {
        'card': cid, 'run': run['id'], 'bypass': bypass, 'bypassed': None, 'at': 1000.0}


def test_a_turn_the_owner_answered_is_journaled_as_answered(turns, monkeypatch, capsys):  # noqa: F811
    _, conn, d, _ = turns
    cid = queued_turn(turns, monkeypatch, capsys)
    store.event(conn, cid, 'owner_answered', {'delivery': 'round', 'text': 'in May'})
    calls = client_answers(monkeypatch, answered(0))
    launched, events = journaled(conn, cid, d.launch)
    assert calls == [('engine', 'answer', 'turn-1', 'in May')]
    assert events[1:] == [('turn_answered', {'run': launched[0], 'job': 'turn-1'})]


def test_a_turn_card_that_changed_since_it_was_read_is_not_run_again(turns, monkeypatch, capsys):  # noqa: F811
    _, conn, d, _ = turns
    cid = queued_turn(turns, monkeypatch, capsys)
    read = api.card_row(conn, cid)
    conn.execute('UPDATE cards SET version=version+1 WHERE id=?', (cid,))
    calls = client_answers(monkeypatch)
    assert d.rerun_turn(read) is None
    assert (calls, len(api.get(conn, cid)['runs']), api.card_row(conn, cid)['state']) == ([], 1, 'queued')


@pytest.mark.parametrize('answer,end', [
    (subprocess.TimeoutExpired('engine', 30),
     ('crashed', None, dispatcher.SEND_UNKNOWN, 'rerun outcome unknown: engine rerun of turn-1 timed out')),
    (NO_CLIENT, ('failed_launch', None, 'failed_launch', NO_CLIENT_TEXT)),
    (answered(3, stderr=LINES), ('failed_launch', 3, 'failed_launch', f'engine rerun exit 3: {LINES[-500:]}')),
    (answered(3, stdout=LINES), ('failed_launch', 3, 'failed_launch', f'engine rerun exit 3: {LINES[-500:]}')),
], ids=['timeout', 'no-client', 'stderr', 'stdout'])
def test_a_turn_the_client_did_not_run_again_ends_its_run_saying_what_is_known(turns, monkeypatch, capsys,  # noqa: F811
                                                                               answer, end):
    _, conn, d, _ = turns
    cid = queued_turn(turns, monkeypatch, capsys)
    d.clock = lambda: 1000.0
    client_answers(monkeypatch, answer)
    launched, events = journaled(conn, cid, d.launch)
    run = newest_run(conn, cid)
    assert (launched, [kind for kind, _ in events]) == ([run['id']], ['claimed'])
    assert (ending(run), run['ended_at']) == (end, 1000.0)


# ── the stop of a turn ───────────────────────────────────────────────────

def cancelled_turn(turns, monkeypatch, capsys):  # noqa: F811
    """(card, run) of a cancelled turn card whose turn, started at 1000, still runs."""
    conn = turns[1]
    [(cid, rid)] = running_turns(turns, monkeypatch, capsys, 1)
    conn.execute("UPDATE cards SET state='cancelled', version=version+1 WHERE id=?", (cid,))
    conn.execute('UPDATE runs SET started_at=1000 WHERE id=?', (rid,))
    return cid, rid


def test_a_stopped_turn_ends_at_the_time_of_the_dispatchers_clock(turns, monkeypatch, capsys):  # noqa: F811
    _, conn, d, _ = turns
    cid, _ = cancelled_turn(turns, monkeypatch, capsys)
    d.clock = lambda: 1061.04
    client_answers(monkeypatch, answered(0))
    assert journaled(conn, cid, d.stop_cancelled_runs) == (1, [])
    run = newest_run(conn, cid)
    assert ending(run) == ('interrupted', None, 'interrupted', 'stopped for cancellation')
    assert (run['ended_at'], run['duration_s']) == (1061.04, 61.0)


@pytest.mark.parametrize('answer,error', [
    (NO_CLIENT, NO_CLIENT_TEXT),
    (answered(3, stderr=LINES), f'exit 3: {LINES[-500:]}'),
    (answered(3, stdout=LINES), f'exit 3: {LINES[-500:]}')], ids=['no-client', 'stderr', 'stdout'])
def test_a_turn_the_client_did_not_stop_runs_on_and_the_failure_is_journaled_whole(turns, monkeypatch, capsys,  # noqa: F811
                                                                                   answer, error):
    _, conn, d, _ = turns
    cid, rid = cancelled_turn(turns, monkeypatch, capsys)
    client_answers(monkeypatch, answer)
    assert journaled(conn, cid, d.stop_cancelled_runs) == (1, [
        ('turn_stop_failed', {'run': rid, 'job': 'turn-1', 'error': error})])
    assert newest_run(conn, cid)['status'] == 'running'


def test_one_pass_stops_every_turn_and_head_of_the_cancelled_cards(turns, monkeypatch, capsys):  # noqa: F811
    """The order in which a pass reads the runs is open: with two turns, one always has a run to stop after it."""
    _, conn, d, _ = turns
    live, killed = live_runs(d, monkeypatch)
    cards = running_turns(turns, monkeypatch, capsys, 2) + [running_card(conn, '[ok] head')]
    head = cards[2][1]
    live.add(head)
    conn.execute("UPDATE cards SET state='cancelled', version=version+1")
    calls = client_answers(monkeypatch, answered(0), answered(0))
    assert d.stop_cancelled_runs() == 3
    assert (sorted(calls), killed) == ([('engine', 'cancel', 'turn-1'), ('engine', 'cancel', 'turn-2')], [head])
    assert [newest_run(conn, cid)['status'] for cid, _ in cards] == ['interrupted'] * 3


# ── the poll of a job ────────────────────────────────────────────────────

def sent(turns, monkeypatch, count=1):  # noqa: F811
    """`count` cards sent to dots at 1000, in the order of their runs; their jobs are job-1 and on."""
    cfg, conn, d, _ = turns
    cfg['executors']['dots']['max_parallel'] = count
    d.clock = lambda: 1000.0
    client_answers(monkeypatch, *(answered(0, f'job-{n}\n') for n in range(1, count + 1)))
    for n in range(count):
        dots_card(conn, cfg, title=f'dots {n}')
    return launch(conn, d)


def test_an_answer_ends_its_run_whole(turns, monkeypatch, tmp_path):  # noqa: F811
    _, conn, d, _ = turns
    [cid] = sent(turns, monkeypatch)
    text = LINES * 6
    files = [tmp_path / 'totals.csv', tmp_path / 'notes.txt']
    for path in files:
        path.write_text(path.name)
    client_answers(monkeypatch, answered(0, json.dumps({'text': text, 'files': list(map(str, files))})))
    d.clock = lambda: 1061.04
    run = newest_run(conn, cid)
    assert journaled(conn, cid, lambda: d.poll_external(1061.04)) == (1, [
        ('run_report', {'run': run['id'], 'file': 'REPORT.md', 'source': 'file',
                        'files': ['totals.csv', 'notes.txt']})])
    run = newest_run(conn, cid)
    assert ending(run) == ('exited', 0, 'ok', None)
    assert (run['ended_at'], run['duration_s']) == (1061.04, 61.0)
    assert (run['report'], run['report_sha256'], run['report_tail']) == (
        text, hashlib.sha256(text.encode()).hexdigest(), text[-dispatcher.EXCERPT:])
    workdir = Path(api.card_row(conn, cid)['workdir'])
    assert [(workdir / path.name).read_text() for path in files] == ['totals.csv', 'notes.txt']


def test_a_job_is_polled_once_poll_s_has_passed_since_its_last_poll(turns, monkeypatch):  # noqa: F811
    cfg, _, d, _ = turns
    assert cfg['executors']['dots']['poll_s'] == 60
    sent(turns, monkeypatch)
    calls = client_answers(monkeypatch, answered(2), answered(2))
    assert [d.poll_external(now) for now in (1059.5, 1060.0, 1119.5, 1120.0)] == [0, 1, 0, 1]
    assert calls == [('dots', 'get', 'job-1', '--json')] * 2


@pytest.mark.parametrize('answer,cls,error', [
    (NO_CLIENT, 'error', f'dots get: {NO_CLIENT_TEXT}'),
    (answered(1, stderr=LINES), 'error', f'dots get exit 1: {LINES[-500:]}'),
    (answered(1, stdout=LINES), 'error', f'dots get exit 1: {LINES[-500:]}'),
    (answered(0, '{}'), 'error', "dots answer unusable: KeyError: 'files'"),
    (answered(3, stderr='invalid_auth'), 'auth', 'dots get exit 3: invalid_auth'),
], ids=['no-client', 'stderr', 'stdout', 'unusable', 'auth'])
def test_a_failed_poll_is_journaled_whole_and_only_an_auth_failure_opens_a_cooldown(turns, monkeypatch,  # noqa: F811
                                                                                   answer, cls, error):
    _, conn, d, _ = turns
    [cid] = sent(turns, monkeypatch)
    rid = newest_run(conn, cid)['id']
    client_answers(monkeypatch, answer)
    events = [('external_poll_failed', {'run': rid, 'executor': 'dots', 'job': 'job-1', 'class': cls, 'error': error})]
    if cls == 'auth':
        events.append(('executor_cooldown', {'executor': 'dots', 'run': rid, 'reason': 'auth', 'until': 1300.0}))
    assert journaled(conn, cid, lambda: d.poll_external(1060.0)) == (1, events)
    run = newest_run(conn, cid)
    assert (ending(run), run['heartbeat_at']) == (('running', None, cls, error), 1060.0)


def test_a_turn_its_engine_no_longer_holds_ends_with_the_last_500_characters_of_the_answer(turns, monkeypatch,  # noqa: F811
                                                                                          capsys):
    _, conn, d, _ = turns
    [(cid, rid)] = running_turns(turns, monkeypatch, capsys, 1)
    conn.execute('UPDATE runs SET started_at=1000 WHERE id=?', (rid,))
    said = f'{LINES}detached_turn:{api.TURN_GONE}no such turn'
    client_answers(monkeypatch, answered(1, stderr=f'{said}\n'))
    assert journaled(conn, cid, lambda: d.poll_external(1060.0)) == (1, [])
    assert ending(newest_run(conn, cid)) == ('crashed', 1, 'error', f'engine has no turn turn-1: {said[-500:]}')


def test_one_pass_takes_every_job_whatever_became_of_those_before_it_and_counts_each(turns, monkeypatch,  # noqa: F811
                                                                                    capsys):
    _, conn, d, _ = turns
    [(turn, _)] = running_turns(turns, monkeypatch, capsys, 1)
    cards = [turn, *sent(turns, monkeypatch, 9)]
    runs = [newest_run(conn, cid)['id'] for cid in cards]
    assert runs == sorted(runs)
    conn.execute('UPDATE runs SET started_at=1000 WHERE id=?', (runs[0],))
    conn.execute("UPDATE runs SET status='starting', job=NULL WHERE id=?", (runs[1],))
    conn.execute('UPDATE runs SET started_at=100 WHERE id IN (?,?)', (runs[5], runs[6]))
    conn.execute('UPDATE runs SET heartbeat_at=1030 WHERE id=?', (runs[7],))
    calls = client_answers(monkeypatch, answered(1, stderr=api.TURN_GONE), NO_CLIENT, answered(0, '{}'), answered(2),
                           answered(1, stderr='busy'), answered(0, '{"text": "done", "files": []}'))
    assert d.poll_external(1060.0) == 9  # job-7 is not due
    assert calls == [('engine', 'get', 'turn-1', '--json'),
                     *(('dots', 'get', f'job-{n}', '--json') for n in (2, 3, 4, 8, 9))]
    assert [newest_run(conn, cid)['status'] for cid in cards] == [
        'crashed', 'crashed', 'running', 'running', 'running', 'timeout', 'timeout', 'running', 'running', 'exited']


# ── a job past its time or of a final card ───────────────────────────────

def test_a_job_is_polled_at_its_timeout_and_ended_past_it(turns, monkeypatch):  # noqa: F811
    cfg, conn, d, _ = turns
    assert cfg['executors']['dots']['timeout_s'] == 600
    [cid] = sent(turns, monkeypatch)
    calls = client_answers(monkeypatch, answered(2))
    assert journaled(conn, cid, lambda: d.poll_external(1600.0)) == (1, [])
    assert (len(calls), newest_run(conn, cid)['status']) == (1, 'running')
    assert journaled(conn, cid, lambda: d.poll_external(1600.5)) == (1, [])
    assert ending(newest_run(conn, cid)) == ('timeout', None, 'timeout', 'dots job job-1 unanswered after 600s')


@pytest.mark.parametrize('now,status', [(1600.0, 'interrupted'), (1600.5, 'timeout')])
def test_the_job_of_a_cancelled_card_ends_unpolled_and_as_a_timeout_only_past_its_time(turns, monkeypatch,  # noqa: F811
                                                                                      now, status):
    _, conn, d, _ = turns
    [cid] = sent(turns, monkeypatch)
    conn.execute("UPDATE cards SET state='cancelled', version=version+1 WHERE id=?", (cid,))
    error = f'card {cid} is cancelled' if status == 'interrupted' else 'dots job job-1 unanswered after 600s'
    calls = client_answers(monkeypatch)
    assert (d.poll_external(now), calls) == (1, [])
    assert ending(newest_run(conn, cid)) == (status, None, status, error)


UNCONFIRMED = 'the engine did not confirm the stop of turn turn-1'


@pytest.mark.parametrize('stale,margin', [(None, 120), (2, 120), (300, 300)])
def test_a_cancelled_turn_is_reaped_once_its_last_poll_is_older_than_poll_s_and_the_margin(turns, monkeypatch,  # noqa: F811
                                                                                          capsys, stale, margin):
    """Its stop is stop_cancelled_runs' to ask for: this pass calls no client."""
    cfg, conn, d, _ = turns
    del cfg['heartbeat_stale_s']
    if stale is not None:
        cfg['heartbeat_stale_s'] = stale
    cid, rid = cancelled_turn(turns, monkeypatch, capsys)
    conn.execute('UPDATE runs SET heartbeat_at=2000 WHERE id=?', (rid,))
    calls = client_answers(monkeypatch)
    due = 2000.0 + cfg['executors']['engine']['poll_s'] + margin
    assert journaled(conn, cid, lambda: d.poll_external(due)) == (1, [])
    assert newest_run(conn, cid)['status'] == 'running'
    reason = f'card {cid} is cancelled; {UNCONFIRMED}'
    assert journaled(conn, cid, lambda: d.poll_external(due + 0.5)) == (1, [
        ('run_reaped', {'run': rid, 'role': 'worker', 'reason': reason})])
    run = newest_run(conn, cid)
    assert ending(run) == ('interrupted', None, 'interrupted', reason)
    assert (run['ended_at'], calls) == (due + 0.5, [])


def test_a_turn_past_its_timeout_is_asked_to_stop_and_reaped_unstopped_past_the_margin(turns, monkeypatch,  # noqa: F811
                                                                                      capsys):
    cfg, conn, d, _ = turns
    [(cid, rid)] = running_turns(turns, monkeypatch, capsys, 1)
    conn.execute('UPDATE runs SET started_at=1000 WHERE id=?', (rid,))
    timeout = cfg['executors']['engine']['timeout_s']
    calls = client_answers(monkeypatch, *[answered(3, stderr='busy')] * 2)
    failed = ('turn_stop_failed', {'run': rid, 'job': 'turn-1', 'error': 'exit 3: busy'})
    assert journaled(conn, cid, lambda: d.poll_external(1000.0 + timeout + 120)) == (1, [failed])
    assert newest_run(conn, cid)['status'] == 'running'
    reason = f'engine job turn-1 unanswered after {timeout}s; {UNCONFIRMED}'
    assert journaled(conn, cid, lambda: d.poll_external(1000.0 + timeout + 120.5)) == (1, [
        failed, ('run_reaped', {'run': rid, 'role': 'worker', 'reason': reason})])
    assert ending(newest_run(conn, cid)) == ('timeout', None, 'timeout', reason)
    assert calls == [('engine', 'cancel', 'turn-1')] * 2


def test_a_turn_stopped_past_its_timeout_counts_once(turns, monkeypatch, capsys):  # noqa: F811
    cfg, conn, d, _ = turns
    [(cid, rid)] = running_turns(turns, monkeypatch, capsys, 1)
    conn.execute('UPDATE runs SET started_at=1000 WHERE id=?', (rid,))
    timeout = cfg['executors']['engine']['timeout_s']
    client_answers(monkeypatch, answered(0))
    assert journaled(conn, cid, lambda: d.poll_external(1000.5 + timeout)) == (1, [])
    error = f'engine job turn-1 unanswered after {timeout}s'
    assert ending(newest_run(conn, cid)) == ('timeout', None, 'timeout', error)


# ── a card that waits for its executor ───────────────────────────────────

def test_the_wait_for_an_executor_is_stored_as_readable_text(turns):  # noqa: F811
    cfg, conn, d, _ = turns
    cfg['executors']['café'] = {**cfg['executors']['dots'], 'max_parallel': 0}
    cid = mk(conn, 'waits', executor='café', cfg=cfg)
    assert launch(conn, d) == []
    assert api.card_row(conn, cid)['executor_wait'] == '{"executor": "café", "reason": "café max_parallel 0 reached"}'
