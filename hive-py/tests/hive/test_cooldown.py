"""`hive.py cooldown list|clear`: a provider or executor cooldown lifted by hand once its cause is fixed lets the next
tick start the waiting cards, journals one card-less `cooldown_cleared` with the reason and the actor, and a clear
without an active cooldown writes nothing."""
import json
import time

from test_hive import (env, mk, hive_cli, dots_card, dots_calls, dots_dispatcher, dots_state, Clock,  # noqa: F401
                       ticks_before)
from hive import api, dispatcher, heads, store


def cleared(conn):
    return [dict(r, data=json.loads(r['data'])) for r in conn.execute(
        "SELECT card_id, actor, data FROM events WHERE kind='cooldown_cleared' ORDER BY id")]


def test_clearing_a_provider_cooldown_lets_the_next_tick_claim_the_card(env, monkeypatch, capsys):
    cfg, conn, d = env
    d.spawn = lambda *args: None
    until = time.time() + 3600
    with store.tx(conn):
        store.meta_set(conn, 'provider_cooldown:claude', {'failures': 4, 'until': until})
        store.meta_set(conn, 'provider_cooldown:codex', {'failures': 1, 'until': time.time() - 1})  # expired
    cid = mk(conn, '[ok] waits for claude', assignee='claude', executors=heads.executors(cfg))
    d.tick()
    card = api.get(conn, cid)
    assert card['state'] == 'queued' and card['runs'] == []
    assert card['executor_wait']['reason'].startswith('provider cooldown until')

    assert hive_cli(monkeypatch, cfg, 'cooldown', 'list', '--json') == 0
    [active] = json.loads(capsys.readouterr().out)
    assert active == {'kind': 'provider', 'name': 'claude', 'key': 'provider_cooldown:claude', 'until': until,
                      'failures': 4, 'reason': None}
    assert hive_cli(monkeypatch, cfg, 'cooldown', 'list') == 0
    assert capsys.readouterr().out.startswith('provider claude until ')

    assert hive_cli(monkeypatch, cfg, 'cooldown', 'clear', 'claude', '--reason', '  ') == 2
    assert capsys.readouterr().err == 'hive: a reason is required to clear a cooldown\n'
    assert hive_cli(monkeypatch, cfg, 'cooldown', 'clear', 'claude', '--reason', 'login renewed') == 0
    out = capsys.readouterr().out
    assert out.startswith('cooldown of claude cleared (provider_cooldown, was until ') and out.endswith(
        ', by secretary)\n')
    assert store.meta_get(conn, 'provider_cooldown:claude') == (None, None)
    assert cleared(conn) == [{'card_id': None, 'actor': 'secretary', 'data': {
        'name': 'claude', 'keys': ['provider_cooldown:claude'], 'until': until, 'failures': 4,
        'reason': 'login renewed'}}]

    d.tick()
    [run] = api.get(conn, cid)['runs']
    assert run['vendor'] == 'claude' and run['role'] == 'worker'

    assert hive_cli(monkeypatch, cfg, 'cooldown', 'clear', 'claude', '--reason', 'again', '--by', 'owner') == 2
    assert capsys.readouterr().err == 'hive: no active cooldown of claude\n'
    assert hive_cli(monkeypatch, cfg, 'cooldown', 'clear', 'codex', '--reason', 'expired') == 2
    assert capsys.readouterr().err == 'hive: no active cooldown of codex\n'
    assert len(cleared(conn)) == 1


def test_clearing_an_executor_cooldown_lets_the_next_tick_send(env, monkeypatch, capsys):
    cfg, conn, _ = env
    clock = Clock()
    d = dots_dispatcher(cfg, conn, clock)
    dots_state(cfg).mkdir()
    until = clock() + 600
    with store.tx(conn):
        store.meta_set(conn, 'executor_cooldown:dots', {'until': until, 'reason': 'auth'})
    cid = dots_card(conn, cfg)
    d.tick()
    card = api.get(conn, cid)
    assert card['state'] == 'queued' and card['executor_wait']['reason'].startswith('dots cooldown until')
    assert dots_calls(cfg) == []
    assert hive_cli(monkeypatch, cfg, 'cooldown', 'list', '--json') == 0
    assert json.loads(capsys.readouterr().out) == [{'kind': 'executor', 'name': 'dots', 'key': 'executor_cooldown:dots',
                                                    'until': until, 'failures': None, 'reason': 'auth'}]
    assert hive_cli(monkeypatch, cfg, 'cooldown', 'clear', 'dots', '--reason', 'token renewed', '--by', 'owner') == 0
    assert capsys.readouterr().out.startswith('cooldown of dots cleared (executor_cooldown, ')
    assert cleared(conn) == [{'card_id': None, 'actor': 'owner', 'data': {
        'name': 'dots', 'keys': ['executor_cooldown:dots'], 'until': until, 'failures': None,
        'reason': 'token renewed'}}]
    d.tick()
    assert [c['cmd'] for c in dots_calls(cfg)] == ['send']
    assert api.get(conn, cid)['state'] == 'running'


def test_no_tick_runs_while_a_clear_that_names_no_actor_lifts_a_cooldown_as_the_secretary(env, monkeypatch):
    _, conn, d = env
    store.meta_set(conn, 'provider_cooldown:codex', {'failures': 1, 'until': time.time() + 3600})
    ticks = ticks_before(monkeypatch, d, 'meta_delete')
    d.clear_cooldown('codex', 'login renewed')
    assert ticks == [{'skipped': 'another dispatcher holds the lock'}]
    assert [e['actor'] for e in cleared(conn)] == ['secretary']


def test_a_cooldown_is_active_until_its_time_comes(env):
    _, conn, _ = env
    store.meta_set(conn, 'provider_cooldown:codex', {'failures': 1, 'until': 1000.0})
    assert [[c['name'] for c in dispatcher.cooldowns(conn, now)] for now in (999.5, 1000.0)] == [['codex'], []]
