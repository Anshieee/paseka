"""A detached owner turn registered as a `turn` card: its run on the `engine` executor holds an urgent-lane slot, the
dispatcher only polls, stops, reruns and cancels it through the engine client, and never sends it or starts a head."""
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path

import pytest
from fake_delivery import FakeAdapter
from fake_gateway import answer
from test_hive import (ROOT, Clock, before_next_lock, dots_card, env, events_of, hive_cli, mk,  # noqa: F401
                       ticks_before)
from test_resources import enable
from hive import api, delivery, dispatcher, inspect, store, wake

FAKE_ENGINE = Path(__file__).with_name('fake_engine.py')
ENGINE_SECTION = """
[executors.engine]
command = ["{python}", "{fake}", "{state}"]
poll_s = 60
call_timeout_s = 30
timeout_s = 86400
cooldown_s = 300
"""


@pytest.fixture
def turns(env):
    """(cfg, conn, dispatcher on a test clock, clock) with [executors.engine] run by the fake engine client."""
    cfg, conn, _ = env
    path = Path(cfg['_path'])
    path.write_text(path.read_text() + ENGINE_SECTION.format(python=sys.executable, fake=FAKE_ENGINE,
                                                             state=engine_state(cfg)))
    cfg = store.load_config(path)
    cfg['budget']['limits_command'] = None
    clock = Clock()
    return cfg, conn, dispatcher.Dispatcher(cfg, conn, limits_fetcher=lambda c: {}, clock=clock), clock


def engine_state(cfg):
    return Path(cfg['db']).parent / 'engine'


def calls(cfg):
    path = engine_state(cfg) / 'calls.jsonl'
    return [(c['cmd'], c['args']) for c in map(json.loads, path.read_text().splitlines())] if path.exists() else []


def reply(cfg, job, text, failed=False):
    engine_state(cfg).mkdir(exist_ok=True)
    (engine_state(cfg) / f'reply-{job}.json').write_text(json.dumps({'text': text, 'files': [], 'failed': failed}))


def register(monkeypatch, capsys, cfg, turn, title='first words', description='first words of the owner'):
    assert hive_cli(monkeypatch, cfg, 'register-turn', '--json', f'--turn={turn}', f'--title={title}',
                    '--goal=  find the cheapest flight to Lisbon  ', f'--description={description}',
                    f'--details=owner session s-1, turn {turn}', '--created-by=secretary') == 0
    return json.loads(capsys.readouterr().out)


def worker_runs(conn, cid):
    return conn.execute("SELECT * FROM runs WHERE card_id=? ORDER BY id", (cid,)).fetchall()


def test_registration_creates_a_running_turn_card_whose_engine_run_holds_an_urgent_slot(turns, monkeypatch, capsys):
    cfg, conn, d, _ = turns
    out = register(monkeypatch, capsys, cfg, 'turn-7')
    card = api.card_row(conn, out['id'])
    assert (out['created'], out['state'], out['card_class'], out['owner_visible']) == (True, 'running', 'turn', True)
    assert card['goal'] == '  find the cheapest flight to Lisbon  '
    assert (card['executor'], card['acceptance_kind'], card['judge_criteria'], card['review']) == ('engine', 'command',
                                                                                                    None, 0)
    [run] = worker_runs(conn, out['id'])
    assert (run['vendor'], run['job'], run['status'], run['role'], run['round']) == ('engine', 'turn-7', 'running',
                                                                                    'worker', 1)
    [claim] = [e['data'] for e in api.get(conn, out['id'])['events'] if e['kind'] == 'claimed']
    assert claim['admission_class'] == 'urgent'
    assert d.active_runs('task') == 1 and calls(cfg) == []


def test_registration_is_never_refused_for_lack_of_room(turns, monkeypatch, capsys):
    cfg, conn, d, _ = turns
    limit = cfg['concurrency'] + api.URGENT_HEADROOM
    for n in range(limit + 2):
        assert register(monkeypatch, capsys, cfg, f'turn-{n}')['state'] == 'running'
    assert d.active_runs('task') == limit + 2


def test_registration_before_the_dispatchers_first_tick_with_resources_on_records_the_urgent_claim(
        turns, monkeypatch, capsys, tmp_path):
    """Only a dispatcher tick writes the resource_gate meta row; a turn registered before the first one still
    registers and keeps its urgent claim there."""
    cfg, conn, _, _ = turns
    path = Path(cfg['_path'])
    path.write_text(path.read_text() + f'\n[resources]\nenabled = true\ndisk = "{tmp_path}"\npsi_cgroups = []\n')
    assert store.meta_get(conn, 'resource_gate')[0] is None
    out = register(monkeypatch, capsys, cfg, 'turn-7')
    [run] = worker_runs(conn, out['id'])
    last = store.meta_get(conn, 'resource_gate')[0]['last_urgent']
    assert (last['card'], last['run'], last['bypass'], last['bypassed']) == (out['id'], run['id'], None, None)


def test_a_registration_with_a_free_slot_records_no_reason_of_a_closed_host_gate(turns, monkeypatch):
    cfg, conn, d, _ = turns
    enable(cfg, conn, monkeypatch, some=90)
    d.tick()
    cid, _ = d.register_turn('turn-7', 'first words', 'find the cheapest flight', 'first words of the owner',
                             'owner session s-1', 'secretary')
    [run] = worker_runs(conn, cid)
    gate = store.meta_get(conn, 'resource_gate')[0]
    assert gate['reason'] == 'io PSI some'
    assert {k: v for k, v in gate['last_urgent'].items() if k != 'at'} == {
        'card': cid, 'run': run['id'], 'bypass': None, 'bypassed': None}


def test_a_registration_is_journaled_whole_and_bypasses_only_a_full_pool(turns, monkeypatch):
    cfg, conn, d, _ = turns
    enable(cfg, conn, monkeypatch)
    d.clock = lambda: 1000.0
    bypassed = []
    for turn in ('turn-1', 'turn-2', 'turn-3'):
        cid, created = d.register_turn(turn, 'first words', 'find the cheapest flight', 'first words of the owner',
                                       '  owner session s-1  ', 'secretary')
        [run] = worker_runs(conn, cid)
        [registered, claimed] = [e for e in api.get(conn, cid)['events'] if e['kind'] in ('turn_registered', 'claimed')]
        bypassed.append(claimed['data'].pop('bypass'))
        assert created and re.fullmatch('h_[0-9a-f]{8}', cid)
        assert Path(run['run_dir']).parent == Path(cfg['workspaces'], cid, '.hive')
        assert (registered['kind'], registered['actor'], registered['data']) == (
            'turn_registered', 'secretary', {'run': run['id'], 'job': turn, 'details': 'owner session s-1'})
        assert claimed['data'] == {'run': run['id'], 'role': 'worker', 'round': 1, 'executor': 'engine',
                                   'admission_class': 'urgent'}
    assert bypassed == [None, None, 'cap']  # concurrency 2
    assert store.meta_get(conn, 'resource_gate')[0]['last_urgent'] == {
        'card': cid, 'run': run['id'], 'bypass': 'cap', 'bypassed': None, 'at': 1000.0}


def test_no_tick_runs_while_a_turn_is_registered(turns, monkeypatch):
    _, _, d, _ = turns
    ticks = ticks_before(monkeypatch, d, 'cas_card')
    d.register_turn('turn-7', 'first words', 'find the cheapest flight', 'first words of the owner',
                    'owner session s-1', 'secretary')
    assert ticks == [{'skipped': 'another dispatcher holds the lock'}]


def test_a_config_without_executors_refuses_a_turn(env):
    cfg, conn, d = env
    del cfg['executors']
    with pytest.raises(api.CardError) as refused:
        d.register_turn('turn-7', 'first words', 'find the cheapest flight', 'first words of the owner',
                        'owner session s-1', 'secretary')
    assert str(refused.value) == 'no [executors.engine] in the config: the hive cannot reach a turn'


def test_queued_turns_run_again_up_to_the_urgent_limit(turns, monkeypatch, capsys):
    cfg, conn, d, _ = turns
    cfg['concurrency'] = 1
    ids = [register(monkeypatch, capsys, cfg, f'turn-{n}')['id'] for n in range(4)]
    conn.execute("UPDATE runs SET status='interrupted', handled=1")
    conn.execute("UPDATE cards SET state='queued'")
    launched = d.launch()
    assert [worker_runs(conn, cid)[-1]['id'] for cid in ids[:3]] == launched
    assert api.card_row(conn, ids[3])['state'] == 'queued'
    assert calls(cfg) == [('rerun', [f'turn-{n}']) for n in range(3)]


def test_a_second_registration_changes_only_the_title_and_the_description(turns, monkeypatch, capsys):
    cfg, conn, _, _ = turns
    first = register(monkeypatch, capsys, cfg, 'turn-7')
    again = register(monkeypatch, capsys, cfg, 'turn-7', title='Lisbon flights', description='Compare fares')
    card = api.card_row(conn, first['id'])
    assert (again['id'], again['created']) == (first['id'], False)
    assert card['title'] == 'Lisbon flights'
    assert card['body'] == 'Compare fares\n\nowner session s-1, turn turn-7'
    assert card['goal'] == '  find the cheapest flight to Lisbon  '
    assert len(worker_runs(conn, first['id'])) == 1
    other = register(monkeypatch, capsys, cfg, 'turn-8')
    assert other['created'] and other['id'] != first['id']


def test_the_dispatcher_only_polls_a_turn_and_ends_the_card_with_its_answer(turns, monkeypatch, capsys):
    cfg, conn, d, clock = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    d.tick()
    clock.offset = 61
    d.tick()
    assert api.card_row(conn, cid)['state'] == 'running'
    reply(cfg, 'turn-7', 'The cheapest is 84 EUR on Tuesday.')
    clock.offset = 122
    d.tick()
    card = api.card_row(conn, cid)
    assert (card['state'], card['result']) == ('done', 'The cheapest is 84 EUR on Tuesday.')
    assert calls(cfg) == [('get', ['turn-7', '--json'])] * 2
    assert len(worker_runs(conn, cid)) == 1


def test_an_overload_stop_requeues_the_turn_and_a_free_slot_reruns_it_with_the_same_job(turns, monkeypatch, capsys):
    cfg, conn, d, clock = turns
    cfg['concurrency'] = 1
    ids = [register(monkeypatch, capsys, cfg, f'turn-{n}')['id'] for n in range(1, 5)]
    d.tick()
    assert calls(cfg) == [('cancel', ['turn-4'])]
    d.tick()
    assert api.card_row(conn, ids[3])['state'] == 'queued'
    assert [r['status'] for r in worker_runs(conn, ids[3])] == ['interrupted']
    reply(cfg, 'turn-1', 'done')
    clock.offset = 61
    d.tick()
    assert api.card_row(conn, ids[0])['state'] == 'done'
    assert calls(cfg)[-1] == ('rerun', ['turn-4'])
    runs = worker_runs(conn, ids[3])
    assert [(r['status'], r['job'], r['round']) for r in runs] == [('interrupted', 'turn-4', 1), ('running', 'turn-4', 1)]
    assert api.card_row(conn, ids[3])['state'] == 'running'
    assert d.active_runs('task') == 3
    assert not any(cmd == 'send' for cmd, _ in calls(cfg))


def test_a_turn_that_answered_before_its_overload_stop_took_effect_is_done_not_rerun(turns, monkeypatch, capsys):
    cfg, conn, d, clock = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    store.event(conn, cid, 'overload_stop', {'run': worker_runs(conn, cid)[0]['id']})
    reply(cfg, 'turn-7', 'the cheapest flight leaves on Tuesday')
    clock.offset = 61
    d.tick()
    assert api.card_row(conn, cid)['state'] == 'done'
    assert [r['status'] for r in worker_runs(conn, cid)] == ['exited']


def test_inspect_shows_the_turns_state_step_elapsed_time_and_last_tool(turns, monkeypatch, capsys):
    cfg, _, _, _ = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    engine_state(cfg).mkdir(exist_ok=True)
    (engine_state(cfg) / 'status.json').write_text(json.dumps({'state': 'running', 'step': 4, 'elapsed_s': 95.5,
                                                               'last_tool': 'web_search', 'model': 'm'}))
    assert hive_cli(monkeypatch, cfg, 'inspect', '--json', '--no-github', cid) == 0
    snap = json.loads(capsys.readouterr().out)
    assert snap['turn'] == {'job': 'turn-7', 'state': 'running', 'step': 4, 'elapsed_s': 95.5, 'last_tool': 'web_search'}
    assert calls(cfg) == [('status', ['turn-7', '--json'])]


def test_cancel_stops_the_turn_through_the_engine_client(turns, monkeypatch, capsys):
    cfg, conn, d, _ = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    assert hive_cli(monkeypatch, cfg, 'cancel', '--reason=owner changed plans', cid) == 0
    assert calls(cfg) == [('cancel', ['turn-7'])]
    assert api.card_row(conn, cid)['state'] == 'cancelled'
    assert [r['status'] for r in worker_runs(conn, cid)] == ['interrupted']
    assert d.active_runs('task') == 0


def test_accept_review_gives_a_registered_turn_a_judge(turns, monkeypatch, capsys, gateway):
    cfg, conn, d, clock = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    assert hive_cli(monkeypatch, cfg, 'accept-review', cid, 'names the fare and the day') == 0
    capsys.readouterr()
    reply(cfg, 'turn-7', 'The cheapest is 84 EUR on Tuesday.')
    clock.offset = 61
    d.tick()
    [request] = gateway.requests
    assert 'names the fare and the day' in request['messages'][0]['content'][0]['text']
    assert api.card_row(conn, cid)['state'] == 'done'


def test_a_judges_rework_blocks_a_turn_with_its_reason_as_feedback(turns, monkeypatch, capsys, gateway):
    cfg, conn, d, clock = turns
    gateway.script = [answer('VERDICT: rework\nName the day.')]
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    assert hive_cli(monkeypatch, cfg, 'accept-review', cid, 'names the fare and the day') == 0
    reply(cfg, 'turn-7', 'The cheapest is 84 EUR.')
    clock.offset = 61
    d.tick()
    card = api.card_row(conn, cid)
    assert (card['state'], card['block_reason'], card['feedback']) == ('blocked', 'judge rework: Name the day.',
                                                                       'Name the day.')


def client_calls(cfg, verb):
    """The fake client's calls of `verb` as (args, stdin)."""
    path = engine_state(cfg) / 'calls.jsonl'
    return [(c['args'], c.get('stdin')) for c in map(json.loads, path.read_text().splitlines()) if c['cmd'] == verb]


def fail_verb(cfg, verb, failing=True, how='fail'):
    """Make the fake client's `verb` exit 1: `fail` a plain refusal, `gone` the engine's 404 not_found of the turn."""
    engine_state(cfg).mkdir(exist_ok=True)
    mode = engine_state(cfg) / f'{verb}-mode'
    if failing:
        mode.write_text(how)
    else:
        mode.unlink()


def kinds_of(conn, cid, kind):
    return [e['data'] for e in api.get(conn, cid)['events'] if e['kind'] == kind]


def test_a_steer_reaches_the_running_turn_once_through_the_engine_client_and_never_stops_it(turns, monkeypatch,
                                                                                               capsys):
    cfg, conn, d, clock = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    assert hive_cli(monkeypatch, cfg, 'steer', cid, 'only direct flights, please', '--by', 'owner') == 0
    assert 'through the engine client' in capsys.readouterr().out
    d.tick()
    assert client_calls(cfg, 'steer') == [(['turn-7'], 'only direct flights, please')]
    [run] = worker_runs(conn, cid)
    [steer] = api.steer_deliveries(conn, cid)
    assert (steer['delivery'], steer['run']) == ('queued-live', run['id'])
    assert kinds_of(conn, cid, 'steer_queued') == [{'run': run['id'], 'steer': steer['id'], 'vendor': 'engine',
                                                     'session': 'turn-7'}]
    clock.offset = 600  # past live_steer_grace_s: a turn is never stopped for a steer
    d.tick()
    assert len(client_calls(cfg, 'steer')) == 1
    assert [c for c, _ in calls(cfg) if c != 'get'] == ['steer']
    assert [(r['status'], r['job']) for r in worker_runs(conn, cid)] == [('running', 'turn-7')]
    assert api.card_row(conn, cid)['state'] == 'running'
    assert kinds_of(conn, cid, 'steer_stop') == [] and kinds_of(conn, cid, 'steer_restart') == []
    reply(cfg, 'turn-7', 'Direct only: 120 EUR on Wednesday.')
    clock.offset = 700
    d.tick()
    assert api.card_row(conn, cid)['state'] == 'done'
    assert [c for c, _ in calls(cfg) if c != 'get'] == ['steer']
    assert len(worker_runs(conn, cid)) == 1


def test_a_failed_steer_call_stays_pending_without_a_stop_and_the_next_tick_delivers_it(turns, monkeypatch, capsys):
    cfg, conn, d, _ = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    api.steer(conn, cid, 'return trip too', actor='owner')
    fail_verb(cfg, 'steer')
    d.tick()
    assert client_calls(cfg, 'steer') and all(c == (['turn-7'], 'return trip too') for c in client_calls(cfg, 'steer'))
    assert [s['delivery'] for s in api.steer_deliveries(conn, cid)] == ['pending-live']
    assert kinds_of(conn, cid, 'turn_steer_failed')[0]['error'].startswith('exit 1')
    assert [r['status'] for r in worker_runs(conn, cid)] == ['running']
    assert (api.card_row(conn, cid)['state'], api.card_row(conn, cid)['round']) == ('running', 1)
    failed = len(client_calls(cfg, 'steer'))
    fail_verb(cfg, 'steer', failing=False)
    d.tick()
    assert client_calls(cfg, 'steer')[failed:] == [(['turn-7'], 'return trip too')]
    assert [s['delivery'] for s in api.steer_deliveries(conn, cid)] == ['queued-live']
    assert len(kinds_of(conn, cid, 'steer_queued')) == 1
    assert not any(cmd in ('cancel', 'rerun') for cmd, _ in calls(cfg))


def test_a_turn_card_that_is_not_running_refuses_a_steer(turns, monkeypatch, capsys):
    cfg, conn, _, _ = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    assert hive_cli(monkeypatch, cfg, 'cancel', '--reason=owner changed plans', cid) == 0
    with pytest.raises(api.CardError, match='only its running turn'):
        api.steer(conn, cid, 'too late', actor='owner')
    assert kinds_of(conn, cid, 'steer') == []


def test_the_wait_nudge_of_a_long_turn_is_one_engine_client_steer(turns, monkeypatch, capsys):
    cfg, conn, d, clock = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    clock.offset = cfg['head_wait_nudge']['interval_s'] + 5
    d.tick()
    [nudge] = kinds_of(conn, cid, 'wait_nudge')
    [run] = worker_runs(conn, cid)
    assert (nudge['run'], nudge['count'], nudge['live'], nudge['pid']) == (run['id'], 1, True, None)
    assert client_calls(cfg, 'steer') == [(['turn-7'], nudge['text'])]
    [live] = kinds_of(conn, cid, 'wait_nudge_live')
    assert (live['run'], live['vendor'], live['session']) == (run['id'], 'engine', 'turn-7')
    clock.offset += 120
    d.tick()
    assert len(client_calls(cfg, 'steer')) == 1
    assert [r['status'] for r in worker_runs(conn, cid)] == ['running']


def test_the_board_places_a_running_turn_in_progress(turns, monkeypatch, capsys):
    cfg, _, _, _ = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    assert hive_cli(monkeypatch, cfg, 'board', '--json') == 0
    columns = json.loads(capsys.readouterr().out)['columns']
    assert [e['id'] for e in columns['in_progress']] == [cid]
    assert columns['waiting'] == []


def test_a_turn_past_its_timeout_is_cancelled_through_the_engine_client_before_its_run_ends(turns, monkeypatch,
                                                                                            capsys):
    cfg, conn, d, clock = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    cfg['head_wait_nudge']['interval_s'] = 0
    fail_verb(cfg, 'cancel')
    clock.offset = cfg['executors']['engine']['timeout_s'] + 1
    d.tick()
    assert client_calls(cfg, 'cancel')
    assert [r['status'] for r in worker_runs(conn, cid)] == ['running']
    assert api.card_row(conn, cid)['state'] == 'running'
    refused = len(client_calls(cfg, 'cancel'))
    fail_verb(cfg, 'cancel', failing=False)
    d.tick()
    assert client_calls(cfg, 'cancel')[refused:] == [(['turn-7'], None)]
    [run] = worker_runs(conn, cid)
    assert (run['status'], run['outcome']) == ('timeout', 'timeout')
    assert run['error'] == 'engine job turn-7 unanswered after 86400s'
    d.tick()
    assert len(client_calls(cfg, 'cancel')) == refused + 1
    assert not any(cmd == 'rerun' for cmd, _ in calls(cfg))


def head_slot_runs(conn):
    """The run ids `hive health` lists under slots.heads."""
    heads, _, _ = inspect.slot_holders(conn)
    return [h['run_id'] for h in heads]


def test_a_cancel_the_engine_answers_with_no_such_turn_ends_the_run_and_frees_its_slot(turns, monkeypatch, capsys):
    cfg, conn, d, _ = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    fail_verb(cfg, 'cancel', how='gone')
    assert d.cancel(cid, 'owner changed plans') is True
    assert client_calls(cfg, 'cancel') == [(['turn-7'], None)]
    [run] = worker_runs(conn, cid)
    assert (run['status'], run['outcome']) == ('interrupted', 'interrupted')
    assert run['error'] == 'stopped for cancellation; the engine has no turn turn-7'
    assert kinds_of(conn, cid, 'turn_stop_failed') == []
    assert d.active_runs('task') == 0 and head_slot_runs(conn) == []
    d.tick()
    assert len(client_calls(cfg, 'cancel')) == 1


def test_a_get_the_engine_answers_with_no_such_turn_ends_the_run_and_blocks_the_card(turns, monkeypatch, capsys):
    cfg, conn, d, clock = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    fail_verb(cfg, 'get', how='gone')
    clock.offset = 61
    d.tick()
    [run] = worker_runs(conn, cid)
    assert (run['status'], run['outcome']) == ('crashed', 'error')
    assert run['error'].startswith('engine has no turn turn-7: ') and '404 not_found' in run['error']
    assert api.card_row(conn, cid)['state'] == 'blocked'
    assert d.active_runs('task') == 0 and head_slot_runs(conn) == []
    assert not any(cmd in ('rerun', 'send') for cmd, _ in calls(cfg))


def test_the_run_of_a_cancelled_turn_the_engine_does_not_stop_holds_no_slot_and_is_reaped_once_stale(
        turns, monkeypatch, capsys):
    cfg, conn, d, clock = turns
    cfg['head_wait_nudge']['interval_s'] = 0
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    clock.offset = 61
    d.tick()  # the poll that sets the run's heartbeat
    [run] = worker_runs(conn, cid)
    assert run['heartbeat_at'] is not None and head_slot_runs(conn) == [run['id']]
    fail_verb(cfg, 'cancel')
    with pytest.raises(api.CardError, match='retry cancel'):
        d.cancel(cid, 'owner changed plans')
    assert api.card_row(conn, cid)['state'] == 'cancelled'
    assert [r['status'] for r in worker_runs(conn, cid)] == ['running']
    assert d.active_runs('task') == 0 and head_slot_runs(conn) == []
    margin = max(120, cfg.get('heartbeat_stale_s', 120))
    clock.offset = 61 + cfg['executors']['engine']['poll_s'] + margin - 5
    d.tick()
    assert [r['status'] for r in worker_runs(conn, cid)] == ['running']
    clock.offset += 10
    d.tick()
    [run] = worker_runs(conn, cid)
    assert (run['status'], run['outcome']) == ('interrupted', 'interrupted')
    assert run['error'] == (f'card {cid} is cancelled; the engine did not confirm the stop of turn turn-7')
    assert [e['run'] for e in kinds_of(conn, cid, 'run_reaped')] == [run['id']]
    assert not any(cmd == 'get' for cmd, _ in calls(cfg)[1:])


def test_a_turn_whose_cancel_the_engine_refuses_is_reaped_past_its_timeout(turns, monkeypatch, capsys):
    cfg, conn, d, clock = turns
    cfg['head_wait_nudge']['interval_s'] = 0
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    fail_verb(cfg, 'cancel')
    timeout = cfg['executors']['engine']['timeout_s']
    margin = max(120, cfg.get('heartbeat_stale_s', 120))
    clock.offset = timeout + margin - 5
    d.tick()
    assert [r['status'] for r in worker_runs(conn, cid)] == ['running']
    clock.offset = timeout + margin + 5
    d.tick()
    [run] = worker_runs(conn, cid)
    assert (run['status'], run['outcome']) == ('timeout', 'timeout')
    assert run['error'] == (f'engine job turn-7 unanswered after {timeout}s; '
                            'the engine did not confirm the stop of turn turn-7')
    assert [e['run'] for e in kinds_of(conn, cid, 'run_reaped')] == [run['id']]
    assert api.card_row(conn, cid)['state'] == 'blocked'
    assert d.active_runs('task') == 0


STOPPED_TEXT = 'The task was stopped before it finished.'
LOST_TEXT = ('The engine restarted while this task ran in the background, so it stopped before it finished. It will '
             'not run again by itself; ask again if it is still needed.')
NO_ANSWER_TEXT = ("The task ended without an answer (failed): The model gave no answer to the owner's message twice, "
                  'in its run and in one run again.')


@pytest.fixture
def inbox(turns, monkeypatch):
    """The delivery adapter of the `turns` dispatcher: it keeps every event handed to the owner inbox."""
    adapter = FakeAdapter()
    monkeypatch.setitem(delivery.ADAPTERS, 'fake', lambda c: adapter)
    monkeypatch.setitem(turns[0], 'delivery', 'fake')
    return adapter


def outbox(conn):
    return conn.execute('SELECT * FROM outbox ORDER BY created_at').fetchall()


def answer_turn(cfg, d, clock, text, failed=False):
    """The engine client's `get` answers `text`, marked `failed` or not, for turn-7 and the next poll takes it."""
    reply(cfg, 'turn-7', text, failed)
    clock.offset += 61
    d.tick()


def assert_one_result(conn, adapter, cid, text):
    """The card's one outbox row is its `done` task_result, published once to the owner inbox with `text`."""
    [row] = outbox(conn)
    assert (row['event_id'], row['card_id'], row['kind']) == (f'hive:{cid}:done', cid, 'task_result')
    assert row['published_at'] is not None and row['error'] is None
    payload = json.loads(row['payload'])
    assert (payload['state'], payload['card_class'], payload['report_excerpt']) == ('done', 'turn', text)
    [event] = adapter.events
    assert (event.kind, event.id) == ('task_result', row['event_id'])
    assert json.loads(event.payload)['text'] == text
    assert kinds_of(conn, cid, 'secretary_event') == [{'event_id': row['event_id'], 'kind': 'task_result'}]
    assert kinds_of(conn, cid, 'result_delivered') == []


@pytest.mark.parametrize('text', ['The cheapest is 84 EUR on Tuesday.', LOST_TEXT], ids=['answer', 'lost'])
def test_a_turns_answer_is_the_cards_result_and_one_task_result_published_once(turns, inbox, monkeypatch, capsys,
                                                                               text):
    cfg, conn, d, clock = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    answer_turn(cfg, d, clock, text)
    card = api.card_row(conn, cid)
    assert (card['state'], card['result']) == ('done', text)
    assert_one_result(conn, inbox, cid, text)


@pytest.mark.parametrize('text', [NO_ANSWER_TEXT, STOPPED_TEXT,
                                  'The task ended without an answer (failed): synthetic gateway error'],
                         ids=['no_answer_twice', 'interrupted', 'failed'])
def test_a_turn_that_ended_without_an_answer_blocks_its_card_and_publishes_one_failure_result(
        turns, inbox, monkeypatch, capsys, text):
    cfg, conn, d, clock = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    answer_turn(cfg, d, clock, text, failed=True)
    reason = ("The owner's background request got no answer, and the owner has had no reply: answer the owner "
              'now, doing the request or saying plainly that it failed. Do not settle this event silently. '
              f'Last engine text: {text}')
    [run] = worker_runs(conn, cid)
    assert (run['status'], run['outcome'], run['error'], run['report']) == ('exited', 'unanswered', reason, text)
    card = api.card_row(conn, cid)
    assert (card['state'], card['result'], card['block_reason']) == ('blocked', reason, reason)
    [row] = outbox(conn)
    assert (row['event_id'], row['kind']) == (f'hive:{cid}:blocked', 'task_blocked')
    assert row['published_at'] is not None and row['error'] is None
    payload = json.loads(row['payload'])
    assert (payload['state'], payload['reason'], payload['report_excerpt'], payload['next_actor']) == (
        'blocked', reason, text, 'secretary')
    [event] = inbox.events
    assert (event.kind, event.id) == ('task_blocked', row['event_id'])
    assert d.active_runs('task') == 0


def test_a_turn_cards_end_handled_twice_leaves_one_row_and_one_publication(turns, inbox, monkeypatch, capsys):
    cfg, conn, d, clock = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    running = api.card_row(conn, cid)
    answer_turn(cfg, d, clock, 'The cheapest is 84 EUR on Tuesday.')
    with store.tx(conn):
        assert not d.finish(running, 'done', 'gate passed')
        d.finish(api.card_row(conn, cid), 'done', 'gate passed')
    assert d.publish() == 0
    clock.offset += 61
    d.tick()
    assert api.card_row(conn, cid)['result'] == 'The cheapest is 84 EUR on Tuesday.'
    assert_one_result(conn, inbox, cid, 'The cheapest is 84 EUR on Tuesday.')


def test_nothing_of_a_running_turn_but_its_final_answer_makes_an_outbox_row(turns, inbox, monkeypatch, capsys):
    cfg, conn, d, clock = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    api.steer(conn, cid, 'only direct flights, please', actor='owner')
    d.tick()
    fail_verb(cfg, 'get')
    clock.offset = 61
    d.tick()
    fail_verb(cfg, 'get', failing=False)
    clock.offset = cfg['head_wait_nudge']['interval_s'] + 5
    d.tick()
    assert [len(kinds_of(conn, cid, k)) for k in ('steer_queued', 'external_poll_failed', 'wait_nudge')] == [1, 1, 1]
    assert [c for c, _ in calls(cfg)].count('get') == 2
    assert api.card_row(conn, cid)['state'] == 'running'
    assert outbox(conn) == [] and inbox.events == []
    answer_turn(cfg, d, clock, 'Direct only: 120 EUR on Wednesday.')
    assert_one_result(conn, inbox, cid, 'Direct only: 120 EUR on Wednesday.')


def turn_ended(monkeypatch, capsys, cfg, job):
    """`hive.py turn-ended JOB` as (exit code, stdout, stderr)."""
    code = hive_cli(monkeypatch, cfg, 'turn-ended', job)
    out, err = capsys.readouterr()
    return code, out, err


def test_a_turn_end_notice_has_the_next_pass_poll_the_run_before_poll_s_and_publish_its_result(turns, inbox,
                                                                                               monkeypatch, capsys):
    cfg, conn, d, _ = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    d.tick()
    assert calls(cfg) == []
    reply(cfg, 'turn-7', 'The cheapest is 84 EUR on Tuesday.')
    [run] = worker_runs(conn, cid)
    assert turn_ended(monkeypatch, capsys, cfg, 'turn-7') == (
        0, f"{cid} run {run['id']}: end noted, no dispatcher listens: its next pass polls it\n", '')
    assert kinds_of(conn, cid, 'turn_end_notice') == [{'run': run['id'], 'job': 'turn-7'}]
    d.tick()
    assert calls(cfg) == [('get', ['turn-7', '--json'])]
    assert api.card_row(conn, cid)['state'] == 'done'
    assert_one_result(conn, inbox, cid, 'The cheapest is 84 EUR on Tuesday.')
    code, out, err = turn_ended(monkeypatch, capsys, cfg, 'turn-7')
    assert (code, out, err) == (3, '', f"hive: turn-ended: run {run['id']} of turn card {cid} has already ended "
                                       '(exited)\n')
    assert len(kinds_of(conn, cid, 'turn_end_notice')) == 1


def test_a_repeated_notice_changes_nothing_and_a_taken_one_leaves_the_run_to_poll_s(turns, monkeypatch, capsys):
    cfg, conn, d, clock = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    [run] = worker_runs(conn, cid)
    assert turn_ended(monkeypatch, capsys, cfg, 'turn-7')[0] == 0
    before = (dict(worker_runs(conn, cid)[0]), len(api.get(conn, cid)['events']))
    assert turn_ended(monkeypatch, capsys, cfg, 'turn-7') == (
        0, f"{cid} run {run['id']}: end already noted, no dispatcher listens: its next pass polls it\n", '')
    assert (dict(worker_runs(conn, cid)[0]), len(api.get(conn, cid)['events'])) == before
    assert api.turn_end_due(conn)
    d.tick()  # the engine has no answer yet: the poll takes the notice and the run stays running
    assert calls(cfg) == [('get', ['turn-7', '--json'])] and not api.turn_end_due(conn)
    before = (dict(worker_runs(conn, cid)[0]), len(api.get(conn, cid)['events']))
    assert turn_ended(monkeypatch, capsys, cfg, 'turn-7') == (0, f"{cid} run {run['id']}: end already noted and "
                                                                 'polled\n', '')
    assert (dict(worker_runs(conn, cid)[0]), len(api.get(conn, cid)['events'])) == before
    d.tick()
    assert len(calls(cfg)) == 1
    reply(cfg, 'turn-7', 'Direct only: 120 EUR on Wednesday.')
    clock.offset = cfg['executors']['engine']['poll_s'] + 1
    d.tick()
    assert len(calls(cfg)) == 2 and api.card_row(conn, cid)['state'] == 'done'


def test_a_notice_for_an_unknown_job_or_a_job_of_another_card_is_refused_and_changes_nothing(turns, monkeypatch,
                                                                                            capsys):
    cfg, conn, d, _ = turns
    register(monkeypatch, capsys, cfg, 'turn-7')
    other = dots_card(conn, cfg)
    d.tick()
    [dots_run] = worker_runs(conn, other)

    def board():
        return [tuple(r) for r in conn.execute('SELECT * FROM runs ORDER BY id')], \
            conn.execute('SELECT max(id) FROM events').fetchone()[0]
    before = board()
    assert turn_ended(monkeypatch, capsys, cfg, 'turn-8') == (
        2, '', 'hive: turn-ended refused: no card has a run whose job is turn-8\n')
    assert turn_ended(monkeypatch, capsys, cfg, dots_run['job']) == (
        2, '', f"hive: turn-ended refused: job {dots_run['job']} is a run of card {other} of class "
               f"{api.card_row(conn, other)['card_class']}, not a turn card\n")
    assert board() == before


def test_a_wake_sent_while_the_daemon_is_not_waiting_ends_its_next_wait_at_once(turns):
    cfg = turns[0]
    assert wake.send(cfg) is False
    with wake.Listener(cfg) as listener:
        assert wake.send(cfg) and wake.send(cfg)
        started = time.monotonic()
        assert listener.wait(3600) is True
        assert time.monotonic() - started < 1
        assert listener.wait(0) is False
    assert wake.send(cfg) is False


def published_result(conn, cid):
    return conn.execute("SELECT published_at FROM outbox WHERE card_id=? AND kind='task_result'",
                        (cid,)).fetchone()


def test_the_daemon_woken_by_a_notice_publishes_the_turns_result_within_two_seconds(turns, monkeypatch, capsys,
                                                                                    tmp_path):
    cfg, conn, _, _ = turns
    config = Path(cfg['_path'])
    engine = 'poll_s = 60\ncall_timeout_s = 30\ntimeout_s = 86400'
    assert config.read_text().count(engine) == 1
    config.write_text(config.read_text().replace(engine, engine.replace('poll_s = 60', 'poll_s = 3600'))
                      + '\n[head_isolation]\nenabled = false\n')
    cfg = store.load_config(config)
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    with (tmp_path / 'daemon.log').open('w') as log:
        daemon = subprocess.Popen([sys.executable, str(ROOT / 'scripts' / 'hive.py'), '--config', str(config), 'daemon',
                                   '--interval', '3600'], env=dict(os.environ, HIVE_DB=cfg['db']), stdout=log,
                                  stderr=subprocess.STDOUT)
    try:
        deadline = time.monotonic() + 60
        while store.meta_get(conn, 'dispatcher_tick')[0] is None:  # the daemon's first pass, then its wait
            assert daemon.poll() is None and time.monotonic() < deadline, (tmp_path / 'daemon.log').read_text()
            time.sleep(0.05)
        reply(cfg, 'turn-7', 'The cheapest is 84 EUR on Tuesday.')
        noticed = time.monotonic()
        code, out, _ = turn_ended(monkeypatch, capsys, cfg, 'turn-7')
        assert code == 0 and out.endswith('end noted, the dispatcher is woken\n')
        while (row := published_result(conn, cid)) is None or row['published_at'] is None:
            assert daemon.poll() is None and time.monotonic() < noticed + 30, (tmp_path / 'daemon.log').read_text()
            time.sleep(0.01)
        latency = time.monotonic() - noticed
    finally:
        daemon.terminate()
        daemon.wait(timeout=30)
    with capsys.disabled():
        print(f'\nturn-ended to the published task_result: {latency:.3f} s (poll_s 3600, daemon --interval 3600)')
    assert latency < 2
    assert calls(cfg) == [('get', ['turn-7', '--json'])]
    assert api.card_row(conn, cid)['state'] == 'done'
    assert [e['kind'] for e in kinds_of(conn, cid, 'secretary_event')] == ['task_result']


# ── one pass over the steers, the nudges or the overload of turns ────────

def running_turns(turns, monkeypatch, capsys, count):
    """[(card, run)] of `count` running turns, jobs turn-1 and on."""
    cfg, conn, _, _ = turns
    cards = [register(monkeypatch, capsys, cfg, f'turn-{n}')['id'] for n in range(1, count + 1)]
    return [(cid, worker_runs(conn, cid)[0]['id']) for cid in cards]


def test_the_steers_of_turns_and_the_stops_of_heads_count_together(turns, monkeypatch, capsys):
    cfg, conn, d, _ = turns
    cfg['concurrency'] = 3
    d.spawn, d.kill = lambda *args: None, lambda run: None
    steered = [cid for cid, _ in running_turns(turns, monkeypatch, capsys, 2)] + [mk(conn, '[ok] a head without input')]
    d.tick()
    for cid in steered:
        api.steer(conn, cid, 'only direct flights', actor='owner')
    assert d.stop_for_steers() == 3
    assert sorted(args for args, _ in client_calls(cfg, 'steer')) == [['turn-1'], ['turn-2']]
    assert len(kinds_of(conn, steered[2], 'steer_stop')) == 1


def test_a_turn_gets_every_new_steer_once_in_order(turns, monkeypatch, capsys):
    cfg, conn, d, _ = turns
    [(cid, _)] = running_turns(turns, monkeypatch, capsys, 1)
    assert d.stop_for_steers() == 0
    for text in ('only direct flights', 'return trip too'):
        api.steer(conn, cid, text, actor='owner')
    assert d.stop_for_steers() == 2
    api.steer(conn, cid, 'in May', actor='owner')
    assert d.stop_for_steers() == 1
    assert [text for _, text in client_calls(cfg, 'steer')] == ['only direct flights', 'return trip too', 'in May']


def test_a_turn_that_is_not_running_yet_gets_no_steer(turns, monkeypatch, capsys):
    cfg, conn, d, _ = turns
    [(cid, rid)] = running_turns(turns, monkeypatch, capsys, 1)
    api.steer(conn, cid, 'only direct flights', actor='owner')
    conn.execute("UPDATE runs SET status='starting' WHERE id=?", (rid,))
    assert (d.stop_for_steers(), calls(cfg)) == (0, [])


def test_a_failed_steer_call_is_journaled_whole_and_not_counted(turns, monkeypatch, capsys):
    cfg, conn, d, _ = turns
    [(cid, rid)] = running_turns(turns, monkeypatch, capsys, 1)
    sid = api.steer(conn, cid, 'only direct flights', actor='owner')
    fail_verb(cfg, 'steer')
    assert d.stop_for_steers() == 0
    assert kinds_of(conn, cid, 'turn_steer_failed') == [
        {'run': rid, 'job': 'turn-1', 'steer': sid, 'error': 'exit 1: steer refused\n'}]


NUMBERS = ''.join(map(str, range(300)))  # 790 characters


@pytest.mark.parametrize('command,error', [
    (['/nonexistent/engine'], "FileNotFoundError: [Errno 2] No such file or directory: '/nonexistent/engine'"),
    ([sys.executable, '-c', "import sys; print(''.join(map(str, range(300)))); sys.exit(3)"],
     'exit 3: ' + f'{NUMBERS}\n'[-500:])], ids=['no-client', 'stdout-only'])
def test_the_error_of_a_steer_call_names_what_went_wrong(turns, monkeypatch, capsys, command, error):
    """A client silent on stderr is quoted by the last 500 characters of its stdout."""
    cfg, conn, d, _ = turns
    [(cid, _)] = running_turns(turns, monkeypatch, capsys, 1)
    api.steer(conn, cid, 'only direct flights', actor='owner')
    cfg['executors']['engine']['command'] = command
    assert d.stop_for_steers() == 0
    assert [e['error'] for e in kinds_of(conn, cid, 'turn_steer_failed')] == [error]


def test_each_turn_is_nudged_once_it_has_run_an_interval(turns, monkeypatch, capsys):
    cfg, conn, d, _ = turns
    assert cfg['head_wait_nudge']['interval_s'] == 1200
    cards = running_turns(turns, monkeypatch, capsys, 3)
    for (_, rid), started_at in zip(cards, (8000, 8000, 9000)):
        conn.execute('UPDATE runs SET started_at=? WHERE id=?', (started_at, rid))

    def waited():
        return [[e['waited_s'] for e in kinds_of(conn, cid, 'wait_nudge')] for cid, _ in cards]
    d.clock = lambda: 10000
    assert (d.nudge_waits(), waited()) == (2, [[2000], [2000], []])
    d.clock = lambda: 10200
    assert (d.nudge_waits(), waited()) == (1, [[2000], [2000], [1200]])


def test_a_turn_that_ends_before_its_nudge_is_written_does_not_keep_the_next_one_from_its_own(turns, monkeypatch,
                                                                                               capsys):
    """The query's order is open, so an ended turn stands on each side of the running one."""
    cfg, conn, d, clock = turns
    (_, first), (cid, _), (_, last) = running_turns(turns, monkeypatch, capsys, 3)
    clock.offset = cfg['head_wait_nudge']['interval_s'] + 5
    before_next_lock(monkeypatch, lambda: conn.execute("UPDATE runs SET status='exited' WHERE id IN (?,?)", (first, last)))
    assert d.nudge_waits() == 1
    assert [args for args, _ in client_calls(cfg, 'steer')] == [['turn-2']]
    assert len(kinds_of(conn, cid, 'wait_nudge')) == 1


@pytest.mark.parametrize('failing,kind,outcome', [
    (False, 'wait_nudge_live', {'vendor': 'engine', 'session': 'turn-1'}),
    (True, 'wait_nudge_failed', {'error': 'exit 1: steer refused\n'})], ids=['taken', 'refused'])
def test_the_outcome_of_a_nudge_is_journaled_whole(turns, monkeypatch, capsys, failing, kind, outcome):
    cfg, conn, d, clock = turns
    [(cid, rid)] = running_turns(turns, monkeypatch, capsys, 1)
    if failing:
        fail_verb(cfg, 'steer')
    clock.offset = cfg['head_wait_nudge']['interval_s'] + 5
    assert d.nudge_waits() == 1
    [nudge] = events_of(conn, cid, 'wait_nudge')
    assert [e['data'] for e in events_of(conn, cid, kind)] == [{'run': rid, 'nudge': nudge['id'], **outcome}]


def shed(d):
    d.shed_overload(dispatcher.lanes(d.cfg)[0])


def test_the_newest_turns_over_the_limit_are_stopped_and_journaled_whole(turns, monkeypatch, capsys):
    cfg, conn, d, _ = turns
    cfg['concurrency'] = 1
    cards = running_turns(turns, monkeypatch, capsys, 5)
    shed(d)
    assert [kinds_of(conn, cid, 'overload_stop') for cid, _ in cards] == [[], [], [], *(
        [{'run': rid, 'round': 1, 'role': 'worker', 'count': count, 'limit': 3}]
        for (_, rid), count in zip(cards[3:], (4, 5)))]
    assert [(r['status'], r['error']) for cid, _ in cards for r in worker_runs(conn, cid)] == (
        [('running', None)] * 3 + [('interrupted', 'stopped for overload')] * 2)


def test_a_turn_that_ends_before_its_overload_stop_does_not_keep_the_next_one_running(turns, monkeypatch, capsys):
    cfg, conn, d, _ = turns
    cfg['concurrency'] = 1
    cards = running_turns(turns, monkeypatch, capsys, 5)
    before_next_lock(monkeypatch, lambda: conn.execute("UPDATE runs SET status='exited' WHERE id=?", (cards[4][1],)))
    shed(d)
    assert client_calls(cfg, 'cancel') == [(['turn-4'], None)]


def test_a_turn_whose_overload_stop_failed_is_asked_again_and_no_other_is_stopped_for_it(turns, monkeypatch, capsys):
    cfg, conn, d, _ = turns
    cfg['concurrency'] = 1
    cards = running_turns(turns, monkeypatch, capsys, 4)
    fail_verb(cfg, 'cancel')
    shed(d)
    shed(d)
    assert [r['status'] for cid, _ in cards for r in worker_runs(conn, cid)] == ['running'] * 4
    fail_verb(cfg, 'cancel', failing=False)
    shed(d)
    assert client_calls(cfg, 'cancel') == [(['turn-4'], None)] * 3
    [stopped] = worker_runs(conn, cards[3][0])
    assert (stopped['status'], stopped['error']) == ('interrupted', 'stopped for overload')
    assert len(kinds_of(conn, cards[3][0], 'overload_stop')) == 1
