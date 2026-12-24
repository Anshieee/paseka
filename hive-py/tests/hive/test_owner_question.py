"""A head asks the owner a question on its card: the card waits blocked for the owner's answer, the question reaches the
owner inbox once, and the answer goes back to the head that asked, as a steer while it runs and as the instructions of
the next round once it ended; a `turn` card's ended turn gets it through the engine client's `answer JOB`."""
import json
import time

import pytest
from fake_gateway import answer
from test_gate_latency import unpublished
from test_hive import env, hive_cli, mk, run_of, events_of  # noqa: F401
from test_judge import in_check, settle, waiting
from test_turn_card import (turns, register, reply, engine_state, worker_runs, client_calls,  # noqa: F401
                            calls)
from hive import api, store

QUESTION = 'Which of the two synthetic ledgers should the totals use?'
ANSWER = 'Use the ledger named alpha.'
WAITS = f"waiting for the owner's answer: {QUESTION}"


def running_head(cfg, conn, d, title='[ok] sum the ledgers'):
    """A card whose round-1 worker is running with a live input channel; its head is never spawned and the probe
    finds it alive."""
    for vendor in cfg['vendors'].values():
        vendor['live_input'] = True
    d.spawn = lambda run_id, workdir: None
    d.alive = lambda r: True
    cid = mk(conn, title)
    d.tick()
    rid = run_of(conn, cid, 1)['id']
    conn.execute("UPDATE runs SET status='running' WHERE id=?", (rid,))
    return cid, rid


def inbox_events(d, cid):
    """{event id: (kind, payload)} of the owner inbox's packets about card `cid`."""
    packets = {eid: (p['kind'], json.loads(p['payload'])) for eid, p in d.adapter().inbox.packets.items()}
    return {eid: packet for eid, packet in packets.items() if packet[1].get('card_id') == cid}


def end_run(conn, rid, report):
    conn.execute("UPDATE runs SET status='exited', exit_code=0, ended_at=?, duration_s=1, report=? WHERE id=?",
                 (time.time(), report, rid))


def test_a_running_head_asks_and_its_card_waits_for_the_owner_with_one_inbox_event(env, monkeypatch, capsys):
    cfg, conn, d = env
    cid, rid = running_head(cfg, conn, d)
    assert hive_cli(monkeypatch, cfg, 'ask', '--by=worker', cid, QUESTION) == 0
    assert "waiting for the owner's answer" in capsys.readouterr().out
    card = api.card_row(conn, cid)
    assert (card['state'], card['wait_reason'], card['block_reason'], card['round']) == ('blocked', 'owner', WAITS, 1)
    assert waiting(conn, cid, time.time()) == {'badge': 'external', 'cause': 'owner', 'reason': WAITS, 'until': None}
    [asked] = [e['data'] for e in events_of(conn, cid, 'owner_question')]
    assert asked == {'round': 1, 'run': rid, 'by': 'worker', 'question': QUESTION}
    [(event_id, (kind, payload))] = inbox_events(d, cid).items()
    assert event_id.startswith(f'hive:{cid}:owner_question:') and kind == 'task_blocked'
    assert payload['owner_question'] == {'round': 1, 'by': 'worker', 'question': QUESTION, 'author': 'secretary'}
    assert 'answer' in payload['note'] and payload['state'] == 'blocked'
    d.tick()
    assert run_of(conn, cid, 1)['status'] == 'running'  # the head that asked goes on
    assert api.card_row(conn, cid)['state'] == 'blocked'
    # A second publication of the same outbox row changes nothing in the inbox: the event id is the question's.
    conn.execute('UPDATE outbox SET published_at=NULL WHERE event_id=?', (event_id,))
    assert d.publish() == 1
    assert list(inbox_events(d, cid)) == [event_id]


def test_a_needs_owner_report_asks_with_its_question_and_the_answer_is_the_next_rounds_instructions(env, monkeypatch):
    cfg, conn, d = env
    cid, rid = running_head(cfg, conn, d)
    end_run(conn, rid, f'RESULT: needs-owner: {QUESTION}\nThe totals differ between the two ledgers.')
    d.tick()
    card = api.card_row(conn, cid)
    assert (card['state'], card['wait_reason'], card['block_reason']) == ('blocked', 'owner', WAITS)
    assert waiting(conn, cid, time.time())['cause'] == 'owner'
    assert [e['data'] for e in events_of(conn, cid, 'owner_question')] == [
        {'round': 1, 'run': rid, 'by': 'worker', 'question': QUESTION}]
    assert conn.execute('SELECT count(*) FROM gates WHERE card_id=?', (cid,)).fetchone()[0] == 0
    [(kind, payload)] = inbox_events(d, cid).values()
    assert kind == 'task_blocked' and payload['owner_question']['question'] == QUESTION
    assert hive_cli(monkeypatch, cfg, 'answer', cid, ANSWER) == 0
    card = api.card_row(conn, cid)
    assert (card['state'], card['wait_reason'], card['block_reason'], card['finished_at']) == ('queued', None, None, None)
    d.tick()
    second = run_of(conn, cid, 2)
    assert second is not None and ANSWER in second['prompt'] and QUESTION in second['prompt']
    assert events_of(conn, cid, 'steer') == []
    assert [e['data']['delivery'] for e in events_of(conn, cid, 'owner_answered')] == ['round']


def test_a_head_still_running_gets_the_answer_as_one_steer_in_the_same_round(env, monkeypatch):
    cfg, conn, d = env
    cid, rid = running_head(cfg, conn, d)
    assert hive_cli(monkeypatch, cfg, 'ask', cid, QUESTION) == 0
    assert hive_cli(monkeypatch, cfg, 'answer', '--by=owner', cid, ANSWER) == 0
    card = api.card_row(conn, cid)
    assert (card['state'], card['wait_reason'], card['block_reason'], card['round']) == ('running', None, None, 1)
    d.tick()
    [steer] = events_of(conn, cid, 'steer')
    assert steer['data'] == {'text': f"The owner's answer to your question: {ANSWER}", 'by': 'owner'}
    assert [(r['id'], r['status']) for r in api.get(conn, cid)['runs']] == [(rid, 'running')]
    assert api.card_row(conn, cid)['state'] == 'running' and events_of(conn, cid, 'steer_stop') == []
    assert [e['data']['delivery'] for e in events_of(conn, cid, 'owner_answered')] == ['steer']


def test_a_running_turn_gets_the_answer_through_the_engine_clients_steer(turns, monkeypatch, capsys):
    cfg, conn, d, _ = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    assert hive_cli(monkeypatch, cfg, 'ask', '--by=engine', cid, QUESTION) == 0
    assert api.card_row(conn, cid)['wait_reason'] == 'owner'
    assert hive_cli(monkeypatch, cfg, 'answer', cid, ANSWER) == 0
    d.tick()
    assert client_calls(cfg, 'steer') == [(['turn-7'], f"The owner's answer to your question: {ANSWER}")]
    assert client_calls(cfg, 'answer') == []
    assert [(r['status'], r['job']) for r in worker_runs(conn, cid)] == [('running', 'turn-7')]


def test_an_ended_turn_gets_the_answer_through_one_answer_call(turns, monkeypatch, capsys):
    cfg, conn, d, clock = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    assert hive_cli(monkeypatch, cfg, 'ask', '--by=engine', cid, QUESTION) == 0
    reply(cfg, 'turn-7', 'Asked the owner which ledger to use.')
    clock.offset = 61
    d.tick()
    assert [r['status'] for r in worker_runs(conn, cid)] == ['exited']
    assert (api.card_row(conn, cid)['state'], api.card_row(conn, cid)['wait_reason']) == ('blocked', 'owner')
    assert hive_cli(monkeypatch, cfg, 'answer', cid, ANSWER) == 0
    assert api.card_row(conn, cid)['state'] == 'queued'
    (engine_state(cfg) / 'reply-turn-7.json').unlink()
    d.tick()
    assert client_calls(cfg, 'answer') == [(['turn-7'], ANSWER)]
    assert [(r['status'], r['job']) for r in worker_runs(conn, cid)] == [('exited', 'turn-7'), ('running', 'turn-7')]
    assert api.card_row(conn, cid)['state'] == 'running'
    clock.offset = 122
    d.tick()
    assert len(client_calls(cfg, 'answer')) == 1
    assert not any(cmd in ('rerun', 'steer') for cmd, _ in calls(cfg))


def test_an_answer_to_a_card_not_waiting_for_the_owner_and_a_question_without_a_running_head_are_refused(
        env, monkeypatch, capsys):
    cfg, conn, d = env
    cid, _ = running_head(cfg, conn, d)
    assert hive_cli(monkeypatch, cfg, 'answer', cid, ANSWER) == 2
    assert "is not waiting for the owner's answer" in capsys.readouterr().err
    with pytest.raises(api.CardError, match="not waiting for the owner's answer"):
        d.answer(cid, ANSWER)
    queued = mk(conn, '[ok] not started')
    assert hive_cli(monkeypatch, cfg, 'ask', queued, QUESTION) == 2
    assert 'has no running head' in capsys.readouterr().err
    assert hive_cli(monkeypatch, cfg, 'ask', cid, QUESTION) == 0
    with pytest.raises(api.CardError, match="card's author"):
        d.answer(cid, ANSWER, actor='someone-else')
    with pytest.raises(api.CardError, match='answer'):
        api.release(conn, cid)
    assert (api.card_row(conn, cid)['state'], api.card_row(conn, cid)['wait_reason']) == ('blocked', 'owner')
    assert events_of(conn, cid, 'owner_answered') == [] and events_of(conn, cid, 'steer') == []


def refusal(call, *args):
    """The message of the CardError that `call` raises."""
    with pytest.raises(api.CardError) as refused:
        call(*args)
    return str(refused.value)


def test_a_blank_question_and_a_blank_answer_are_refused(env):
    cfg, conn, d = env
    cid, _ = running_head(cfg, conn, d)
    assert refusal(d.ask, cid, '', 'worker') == 'the question is required'
    d.ask(cid, QUESTION, 'worker')
    assert refusal(d.answer, cid, '') == "the owner's answer is required"
    assert api.card_row(conn, cid)['wait_reason'] == 'owner'


def test_a_head_whose_question_waits_cannot_ask_another(env):
    cfg, conn, d = env
    cid, _ = running_head(cfg, conn, d)
    d.ask(cid, QUESTION, 'worker')
    assert refusal(d.ask, cid, 'And which currency?', 'worker') == (
        f'card {cid} has no running head (state blocked); a head asks while it runs or ends its round with '
        '`RESULT: needs-owner`')
    assert [e['data']['question'] for e in events_of(conn, cid, 'owner_question')] == [QUESTION]


def test_a_card_blocked_for_another_reason_takes_neither_an_answer_nor_a_decision(env, gateway):
    cfg, conn, d = env
    gateway.script = [answer('VERDICT: disputed\nartifact not needed')]
    disputed = in_check(conn)
    settle(d)
    asking, _ = running_head(cfg, conn, d)
    d.ask(asking, QUESTION, 'worker')
    assert refusal(d.answer, disputed, ANSWER) == (
        f"card {disputed} is not waiting for the owner's answer (state blocked, wait disputed)")
    assert refusal(d.resolve, asking, 'accept') == f'card {asking} is not disputed (state blocked, wait owner)'


def test_a_question_is_published_alone(env):
    cfg, conn, d = env
    cid, _ = running_head(cfg, conn, d)
    other = mk(conn, 'other')
    d.finish(api.card_row(conn, other), 'done', 'gate passed')
    d.ask(cid, QUESTION, 'worker')
    assert unpublished(conn) == [other]


def assert_answered(conn, cid, delivery):
    """The card's one question and the secretary's answer, given by `delivery`, are journaled whole."""
    [asked] = events_of(conn, cid, 'owner_question')
    [event] = events_of(conn, cid, 'owner_answered')
    assert (asked['actor'], event['actor']) == ('worker', 'secretary')
    assert event['data'] == {'round': 1, 'question': asked['id'], 'text': ANSWER, 'by': 'secretary',
                             'delivery': delivery}


def test_the_secretary_answers_a_running_head_of_another_authors_card(env):
    cfg, conn, d = env
    cid, _ = running_head(cfg, conn, d)
    conn.execute("UPDATE cards SET created_by='planner' WHERE id=?", (cid,))
    d.ask(cid, QUESTION, 'worker')
    assert d.answer(cid, ANSWER) == 'running'
    assert_answered(conn, cid, 'steer')


def test_a_long_question_is_cut_to_200_characters_in_the_block_reason_and_in_the_next_rounds_instructions(env):
    cfg, conn, d = env
    cid, rid = running_head(cfg, conn, d)
    end_run(conn, rid, 'RESULT: needs-owner ' + 'x' * 250)
    d.tick()
    assert api.card_row(conn, cid)['block_reason'] == "waiting for the owner's answer: " + 'x' * 200
    assert d.answer(cid, ANSWER) == 'queued'
    assert_answered(conn, cid, 'round')
    assert api.card_row(conn, cid)['feedback'] == (
        f"The owner answered your question of round 1 ({'x' * 200}). Follow the answer:\n{ANSWER}")


def test_an_answer_to_an_ended_turn_goes_to_its_engine_and_not_into_the_feedback(turns, monkeypatch, capsys):
    cfg, conn, d, clock = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    d.ask(cid, QUESTION, 'engine')
    reply(cfg, 'turn-7', 'Asked the owner which ledger to use.')
    clock.offset = 61
    d.tick()
    assert d.answer(cid, ANSWER) == 'queued'
    assert api.card_row(conn, cid)['feedback'] is None


def test_no_tick_runs_while_a_question_an_answer_or_a_decision_moves_its_card(env, gateway, monkeypatch):
    cfg, conn, d = env
    gateway.script = [answer('VERDICT: disputed\nartifact not needed')]
    disputed = in_check(conn)
    settle(d)
    asking, _ = running_head(cfg, conn, d)
    ticks, move = [], store.cas_card

    def tick_meanwhile(*args, **fields):
        ticks.append(d.tick())
        return move(*args, **fields)
    monkeypatch.setattr(store, 'cas_card', tick_meanwhile)
    d.ask(asking, QUESTION, 'worker')
    d.answer(asking, ANSWER)
    d.resolve(disputed, 'accept')
    assert ticks == [{'skipped': 'another dispatcher holds the lock'}] * 3
