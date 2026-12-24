"""What the dispatcher makes of an answer of the gate, the recheck or the judge: the number the pass counts, the whole
events and the gate row it writes, and the card it leaves; and the stop of the processes a passed round left."""
import sqlite3
import subprocess
from contextlib import closing

import pytest
from fake_gateway import answer, fixture, rejected
from test_audit345 import report_run
from test_dispatcher_tick import fake_program
from test_hive import completed_scheduled_card, env, fake_time, mk, mk_epic  # noqa: F401
from test_judge import in_check
from test_liveness import HANDOFF, wrote_result
from test_run_handling import LEFT, ended, external_round, journaled, leave, started, world  # noqa: F401
from test_script_executor import create as script_card
from hive import api, dispatcher

# Over 2000 characters, under the 4000 an acceptance keeps, and no two stretches of it alike.
LONG = ''.join(f'{n}\n' for n in range(1, 1001))
MODES = ('gate', 'recheck')


def accepted(conn, d, cid, mode='gate'):
    """(what the gate, the recheck or the judge of the card counts, the events it writes on the card)."""
    card = api.card_row(conn, cid)
    return journaled(conn, cid, lambda: getattr(d, mode)(card))


def gate_event(code, output='', **more):
    return 'gate', {'round': 1, 'exit': code, 'passed': code == 0, 'output': output, **more}


def after_acceptance(d, action):
    """`action` runs once an acceptance has ended, before its answer is weighed."""
    acceptance = d.acceptance

    def then(c):
        outcome = acceptance(c)
        action()
        return outcome
    d.acceptance = then


def due(conn, tmp_path, mode, acceptance='true', **schedule):
    """A head card in check, or a done card whose recheck is due."""
    if mode == 'gate':
        return in_check(conn, acceptance=acceptance)
    return completed_scheduled_card(conn, tmp_path, acceptance=acceptance, recheck_every=60,
                                    **(schedule or {'recheck_max': 2}))


# ── the gate and the recheck ─────────────────────────────────────────────

@pytest.mark.parametrize('mode', MODES)
def test_the_gate_row_holds_the_seconds_its_acceptance_took_in_hundredths(env, monkeypatch, tmp_path, mode):
    _, conn, d = env
    now = fake_time(monkeypatch, d)
    cid = due(conn, tmp_path, mode)

    def passes():
        now[0] += 1.23456
    after_acceptance(d, passes)
    assert accepted(conn, d, cid, mode)[0] == 1
    assert [g['duration_s'] for g in api.get(conn, cid)['gates']] == [1.23]


@pytest.mark.parametrize('mode', MODES)
def test_an_answer_for_a_card_that_changed_meanwhile_is_dropped(env, tmp_path, mode):
    _, conn, d = env
    cid = due(conn, tmp_path, mode)
    after_acceptance(d, lambda: conn.execute('UPDATE cards SET version=version+1 WHERE id=?', (cid,)))
    assert accepted(conn, d, cid, mode) == (0, [])
    assert api.get(conn, cid)['gates'] == []


def test_the_second_identical_failure_in_a_row_stops_the_card(env):
    _, conn, d = env
    cid = in_check(conn, acceptance='exit 3')
    accepted(conn, d, cid)
    report_run(conn, cid, 2, 'RESULT: done, second try')
    conn.execute("UPDATE cards SET state='check', round=2, version=version+1 WHERE id=?", (cid,))
    reason = 'two consecutive identical gate failures'
    assert accepted(conn, d, cid) == (1, [
        ('gate', {'round': 2, 'exit': 3, 'passed': False, 'output': ''}),
        ('loop_stopped', {'round': 2, 'reason': reason}), ('blocked', {'reason': reason, 'round': 2})])
    assert api.card_row(conn, cid)['block_reason'] == reason


def test_a_passed_gate_hands_the_steers_the_round_did_not_see_to_another_round(env):
    _, conn, d = env
    cid = in_check(conn, acceptance='true')
    sid = api.steer(conn, cid, 'use metres', actor='owner')
    assert accepted(conn, d, cid) == (1, [gate_event(0), ('steer_round', {'round': 1, 'steers': [sid]})])
    assert api.card_row(conn, cid)['state'] == 'queued'


def test_a_failed_gate_journals_the_end_of_its_output_and_hands_more_of_it_to_the_next_round(env):
    _, conn, d = env
    cid = in_check(conn, acceptance='seq 1000; exit 3')
    assert accepted(conn, d, cid) == (1, [gate_event(3, LONG[-500:]),
                                          ('retry', {'round': 1, 'reason': 'gate exit 3'})])
    assert api.card_row(conn, cid)['feedback'] == f'Acceptance `seq 1000; exit 3` exited 3:\n{LONG[-2000:]}'


def test_an_unknown_gate_journals_the_end_of_its_output(env, monkeypatch):
    _, conn, d = env
    fake_time(monkeypatch, d)
    cid = in_check(conn, acceptance='seq 1000; exit 75')
    assert accepted(conn, d, cid) == (1, [
        ('gate_unknown', {'round': 1, 'exit': 75, 'unknowns': 1, 'retry_at': 1000.0 + dispatcher.UNKNOWN_RETRY_S,
                          'output': LONG[-500:]})])


@pytest.mark.parametrize('code,state,reason', [(0, 'done', 'gate passed'), (3, 'blocked', 'gate exit 3')])
@pytest.mark.parametrize('kind', ['epic', 'script'])
def test_the_gate_of_an_epic_or_a_script_ends_its_card(world, tmp_path, kind, code, state, reason):  # noqa: F811
    _, conn, d, _ = world
    acceptance = f'echo checked; exit {code}'
    if kind == 'epic':
        cid = mk_epic(conn, 'parts', acceptance=acceptance)
        conn.execute("UPDATE cards SET state='check', round=1, version=version+1 WHERE id=?", (cid,))
    else:
        cid = script_card(conn, tmp_path, acceptance=acceptance)
        ended(world, started(world, cid))
        d.advance()
    assert accepted(conn, d, cid) == (1, [gate_event(code, 'checked\n'), (state, {'reason': reason, 'round': 1})])
    card = api.card_row(conn, cid)
    assert (card['state'], card['feedback']) == (
        state, None if code == 0 else f'Acceptance `{acceptance}` exited {code}:\nchecked\n')


def test_a_passed_gate_of_an_executors_round_finishes_the_card_without_a_judge(env):
    _, conn, d = env
    cid = in_check(conn, acceptance_kind='judge', judge_criteria='names its evidence')
    external_round(conn, cid)
    assert accepted(conn, d, cid) == (1, [gate_event(0, 'gate-says-ok\n'),
                                          ('done', {'reason': 'gate passed', 'round': 1})])


def test_a_passed_gate_of_a_head_ends_its_backoff_and_leaves_the_card_to_the_judge(env):
    _, conn, d = env
    cid = in_check(conn)
    conn.execute('UPDATE cards SET retry_streak=2 WHERE id=?', (cid,))
    assert accepted(conn, d, cid) == (1, [
        gate_event(0, 'gate-says-ok\n'), ('backoff_reset', {'round': 1, 'streak': 2, 'progress': 'gate passed'})])
    card = api.card_row(conn, cid)
    assert (card['state'], card['retry_streak']) == ('check', 0)


def test_a_passed_gate_of_a_reviewed_card_asks_for_the_review(env):
    _, conn, d = env
    cid = in_check(conn)
    conn.execute('UPDATE cards SET review=1 WHERE id=?', (cid,))
    assert accepted(conn, d, cid) == (1, [gate_event(0, 'gate-says-ok\n'), ('review_requested', {'round': 1})])
    assert api.card_row(conn, cid)['state'] == 'review'


def test_an_identical_gate_failure_after_a_steer_is_no_loop(env, monkeypatch):
    cfg, conn, d = env
    cfg['max_rounds'] = 3
    now = fake_time(monkeypatch, d)
    cid = in_check(conn, acceptance='false')
    accepted(conn, d, cid)
    now[0] += 1
    api.steer(conn, cid, 'use metres', actor='owner')
    conn.execute("UPDATE cards SET state='check', round=2, version=version+1 WHERE id=?", (cid,))
    _, [_, outcome] = accepted(conn, d, cid)
    assert outcome == ('retry', {'round': 2, 'reason': 'gate exit 1'})


def test_a_recheck_that_ends_at_the_deadline_is_dropped(env, monkeypatch, tmp_path):
    _, conn, d = env
    now = fake_time(monkeypatch, d)
    cid = due(conn, tmp_path, 'recheck', recheck_until=1120)
    now[0] = 1060

    def reaches_the_deadline():
        now[0] = 1120
    after_acceptance(d, reaches_the_deadline)
    assert accepted(conn, d, cid, 'recheck') == (0, [])
    assert api.get(conn, cid)['gates'] == []


def test_a_failed_recheck_journals_its_attempt_and_blocks_with_the_end_of_its_output(env, tmp_path):
    _, conn, d = env
    cid = due(conn, tmp_path, 'recheck', acceptance='seq 1000; exit 3')
    assert accepted(conn, d, cid, 'recheck') == (1, [
        gate_event(3, LONG[-500:], round=2, recheck_attempt=1),
        ('recheck', {'attempt': 1, 'exit': 3, 'passed': False}),
        ('blocked', {'reason': 'recheck exit 3', 'round': 1})])
    assert api.card_row(conn, cid)['feedback'] == f'Acceptance `seq 1000; exit 3` exited 3:\n{LONG[-2000:]}'


def test_the_last_recheck_journals_its_attempt_and_ends_the_schedule(env, tmp_path):
    _, conn, d = env
    cid = due(conn, tmp_path, 'recheck', recheck_max=1)
    assert accepted(conn, d, cid, 'recheck') == (1, [
        gate_event(0, round=2, recheck_attempt=1),
        ('recheck', {'attempt': 1, 'exit': 0, 'passed': True}),
        ('done', {'reason': 'recheck passed', 'round': 1})])


# ── the processes a round left ───────────────────────────────────────────

def handed_off(world, monkeypatch):  # noqa: F811
    """(card, run) of a card in check whose head handed its work to a process that still runs in its unit."""
    _, conn, d, _ = world
    leave(monkeypatch, LEFT)
    cid = mk(conn, '[ok] hands off')
    rid = started(world, cid)
    conn.execute("UPDATE runs SET unit='hive-run-7' WHERE id=?", (rid,))
    ended(world, rid, report=HANDOFF)
    d.advance()
    return cid, rid


def test_a_failed_gate_of_a_hand_off_counts_the_wait_it_starts(world, monkeypatch):  # noqa: F811
    _, conn, d, _ = world
    cid, rid = handed_off(world, monkeypatch)
    assert accepted(conn, d, cid) == (1, [gate_event(1), ('process_wait', {'run': rid, 'round': 1, 'processes': LEFT})])


def test_a_passed_gate_of_a_hand_off_queues_the_stop_of_its_unit(world, tmp_path, monkeypatch):  # noqa: F811
    _, conn, d, _ = world
    fake_program(tmp_path, monkeypatch, 'systemctl', 'exit 0')
    cid, rid = handed_off(world, monkeypatch)
    wrote_result(conn, cid)
    assert accepted(conn, d, cid) == (1, [
        ('process_stopped', {'run': rid, 'round': 1, 'gate_passed': True, 'processes': LEFT}), gate_event(0)])
    assert (tmp_path / 'argv').read_text() == '--user stop --no-block hive-run-7\n'


def test_a_refused_stop_is_journaled_with_the_end_of_what_systemctl_said(world, tmp_path, monkeypatch):  # noqa: F811
    _, conn, d, _ = world
    fake_program(tmp_path, monkeypatch, 'systemctl', 'seq 1000 >&2; exit 1')
    cid, rid = handed_off(world, monkeypatch)
    wrote_result(conn, cid)
    error = f'systemctl exit 1: {LONG.strip()[-300:]}'
    assert accepted(conn, d, cid) == (1, [('process_stop_failed', {'run': rid, 'round': 1, 'error': error}),
                                          gate_event(0)])


def test_a_stop_that_systemctl_does_not_answer_in_time_is_journaled(world, monkeypatch):  # noqa: F811
    _, conn, d, _ = world
    cid, rid = handed_off(world, monkeypatch)
    wrote_result(conn, cid)

    def hangs(argv, **kw):
        raise subprocess.TimeoutExpired(argv, kw['timeout'])
    monkeypatch.setattr(dispatcher.subprocess, 'run', hangs)
    argv = ['systemctl', '--user', 'stop', '--no-block', 'hive-run-7']
    error = f"TimeoutExpired: Command '{argv}' timed out after {dispatcher.STOP_UNIT_TIMEOUT_S} seconds"
    assert accepted(conn, d, cid) == (1, [('process_stop_failed', {'run': rid, 'round': 1, 'error': error}),
                                          gate_event(0)])


# ── the judge ────────────────────────────────────────────────────────────

def to_judge(conn, d):
    """A head card whose gate passed, waiting for its judge."""
    cid = in_check(conn)
    d.gate(api.card_row(conn, cid))
    return cid


def test_a_card_whose_gate_has_not_passed_is_not_judged(env, gateway):
    _, conn, d = env
    cid = in_check(conn)
    assert accepted(conn, d, cid, 'judge') == (0, [])
    assert gateway.requests == []


def test_a_verdict_for_a_card_that_changed_meanwhile_is_dropped(env, gateway):
    cfg, conn, d = env
    cid = to_judge(conn, d)

    def changes(request):
        with closing(sqlite3.connect(cfg['db'])) as other, other:
            other.execute('UPDATE cards SET version=version+1 WHERE id=?', (cid,))
        return answer('VERDICT: done')
    gateway.script = changes
    assert accepted(conn, d, cid, 'judge') == (0, [])
    assert len(gateway.requests) == 1


@pytest.mark.parametrize('reply,data,blocked', [
    (answer(LONG), {'failure': 'unparseable', 'stop': 'end', 'answer': LONG[-500:]},
     'judge unparseable: no verdict in the answer (stop end)'),
    (rejected(429, {'class': 'overloaded', 'retryable': True, 'retry_after': 30, 'message': 'turn cap reached'}),
     {'failure': 'overloaded', 'retryable': True, 'message': 'turn cap reached', 'retry_at': 1030.0}, None),
    (rejected(404, fixture('Error.no_route')),
     {'failure': 'no_route', 'retryable': False, 'message': 'no candidate for route chat'},
     'judge no_route: no candidate for route chat'),
], ids=['unparseable', 'retryable', 'refused'])
def test_a_turn_without_a_verdict_is_journaled_whole(env, gateway, reply, data, blocked):
    _, conn, d = env
    d.clock = lambda: 1000.0
    gateway.script = [reply]
    cid = to_judge(conn, d)
    events = [('judge', {'round': 1, 'route': 'judge-s1', **data})]
    if blocked is not None:
        events.append(('blocked', {'reason': blocked, 'round': 1}))
    assert accepted(conn, d, cid, 'judge') == (1, events)


def test_a_rework_names_the_first_200_characters_of_its_reason(env, gateway):
    _, conn, d = env
    gateway.script = [answer('VERDICT: rework\n' + 'x' * 250)]
    cid = to_judge(conn, d)
    _, [_, outcome] = accepted(conn, d, cid, 'judge')
    assert outcome == ('retry', {'round': 1, 'reason': 'judge rework: ' + 'x' * 200})
    assert api.card_row(conn, cid)['feedback'] == 'x' * 250
