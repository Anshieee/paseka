"""One pass of the dispatcher: the summary a tick returns and stores, the runs it reaps, what each step of `advance`
counts, and the cards, epics and interval series it moves on."""
import os
import re
import signal
import time

import pytest
from test_hive import (HELD, Clock, completed_scheduled_card, dots_card, env, events_of, fake_time, instance_ids,  # noqa: F401
                       mk, mk_epic, mk_series, record_spawns, settle)
from test_judge import in_check
from test_reminder import remind
from test_run_handling import ended, started, world  # noqa: F401
from test_script_executor import create as script_card
from hive import api, dispatcher, heads, liveness, store


# ── the dispatcher and its tick ──────────────────────────────────────────

def test_a_dispatcher_without_a_connection_opens_the_store_of_its_config(env):  # noqa: F811
    cfg, conn, _ = env
    cid = mk(conn, '[ok] own connection')
    d = dispatcher.Dispatcher(cfg, limits_fetcher=lambda c: {})
    spawned = record_spawns(d)
    d.tick()
    d.conn.close()
    assert [r['id'] for r in api.get(conn, cid)['runs']] == spawned != []


@pytest.mark.parametrize('argument,configured,in_a_unit', [
    ('systemd', 'popen', True), ('popen', 'systemd', False), (None, 'systemd', True), (None, 'popen', False),
    (None, None, True)])
def test_a_given_launcher_goes_before_the_configs_whose_default_is_systemd(env, argument, configured, in_a_unit):  # noqa: F811
    cfg, conn, _ = env
    del cfg['launcher']
    if configured is not None:
        cfg['launcher'] = configured
    d = dispatcher.Dispatcher(cfg, conn, limits_fetcher=lambda c: {}, launcher=argument)
    record_spawns(d)
    cid = mk(conn, '[ok] launched')
    d.tick()
    [run] = api.get(conn, cid)['runs']
    assert run['unit'] == (f"hive-run-{run['id']}" if in_a_unit else None)


@pytest.mark.parametrize('vendor', heads.VENDORS)
def test_a_launch_takes_the_vendor_with_most_left_of_the_given_limits(env, vendor):  # noqa: F811
    cfg, conn, _ = env
    d = dispatcher.Dispatcher(cfg, conn, limits_fetcher=lambda c: {vendor: 90.0, heads.OTHER[vendor]: 30.0})
    record_spawns(d)
    cid = mk(conn, '[ok] limits')
    d.tick()
    assert [r['vendor'] for r in api.get(conn, cid)['runs']] == [vendor]


def test_a_tick_returns_and_stores_what_it_did(env):  # noqa: F811
    """Its checks of owner-visible cards and both its passes over the cards count as advanced."""
    _, conn, d = env
    spawned = record_spawns(d)
    epic = mk_epic(conn, '[ok] owner-visible check', owner_visible=True)
    conn.execute("UPDATE cards SET state='check', wait_reason=NULL WHERE id=?", (epic,))
    mk(conn, '[ok] new card')
    summary = d.tick()
    assert len(spawned) == 1
    assert summary == {'reaped': 0, 'advanced': 2, 'launched': spawned, 'nudged': 0, 'published': 1}
    assert store.meta_get(conn, 'dispatcher_tick')[0] == summary


def test_what_only_the_second_pass_of_a_tick_moves_raises_its_count(world):  # noqa: F811
    """The first pass queues the card, the second handles the run that ended as soon as it was launched."""
    _, conn, d, runs = world
    mk(conn, '[ok] instant')
    launch = d.spawn

    def run_at_once(rid, workdir):
        launch(rid, workdir)
        runs.claim(rid)
        runs.end(rid, 0, None, 'RESULT: done', 'file')
    d.spawn = run_at_once
    assert d.tick()['advanced'] == 2


# ── reaping ──────────────────────────────────────────────────────────────

@pytest.mark.parametrize('configured,grace', [(None, 90), (30, 30)])
def test_every_run_that_never_started_is_reaped_past_the_spawn_grace(world, monkeypatch, configured, grace):  # noqa: F811
    cfg, conn, d, runs = world
    del cfg['spawn_grace_s']
    if configured is not None:
        cfg['spawn_grace_s'] = configured
    now = fake_time(monkeypatch, d)
    cards = [mk(conn, f'[ok] never started {i}') for i in range(2)]
    d.tick()
    runs.runners.clear()
    now[0] += grace
    assert d.reap() == 0
    now[0] += 0.5
    assert d.reap() == 2
    reason = 'crashed: head never started'
    for cid in cards:
        [run] = api.get(conn, cid)['runs']
        assert (run['status'], run['outcome'], run['error']) == ('crashed', 'crashed', reason)
        assert (run['ended_at'], run['duration_s']) == (now[0], grace + 0.5)
        assert [e['data'] for e in events_of(conn, cid, 'run_reaped')] == [
            {'run': run['id'], 'role': 'worker', 'reason': reason}]


@pytest.mark.parametrize('stale,margin', [(None, 120), (2, 120), (300, 300)])
def test_a_script_past_its_timeout_and_the_margin_is_stopped_and_ends_as_a_timeout(world, tmp_path, monkeypatch,  # noqa: F811
                                                                                 stale, margin):
    """Its runner catches the stop's SIGTERM and records an exit first; the timeout overrides that exit."""
    cfg, conn, d, runs = world
    del cfg['heartbeat_stale_s']
    if stale is not None:
        cfg['heartbeat_stale_s'] = stale
    now = fake_time(monkeypatch, d)
    cid = script_card(conn, tmp_path, script_timeout=42)
    rid = started(world, cid)
    now[0] += 42 + margin
    assert (d.reap(), runs.sent) == (0, [])
    now[0] += 0.54
    assert d.reap() == 1
    run = runs.run(rid)
    assert runs.sent == [(run['pid'], signal.SIGTERM)]
    reason = f'timeout: running {42 + margin}s > 42.0s'
    assert (run['status'], run['outcome'], run['error']) == ('timeout', 'timeout', reason)
    assert (run['ended_at'], run['duration_s']) == (now[0], 42 + margin + 0.5)
    assert [e['data'] for e in events_of(conn, cid, 'run_reaped')] == [{'run': rid, 'role': 'worker', 'reason': reason}]


def test_a_run_whose_runner_records_its_exit_while_the_tick_probes_it_keeps_that_exit(world, monkeypatch):  # noqa: F811
    _, conn, d, runs = world
    cid = mk(conn, '[ok] exits now')
    rid = started(world, cid)

    def exits(run, cgroup_root):
        ended(world, rid)
        return False
    monkeypatch.setattr(liveness, 'alive', exits)
    assert d.reap() == 0
    assert (runs.run(rid)['status'], events_of(conn, cid, 'run_reaped')) == ('exited', [])


def fake_program(tmp_path, monkeypatch, name, body):
    """The program `name` on PATH writes its arguments to `argv` in `tmp_path`, then runs the shell lines `body`."""
    program = tmp_path / 'bin' / name
    program.write_text(f'#!/bin/sh\necho "$@" > {tmp_path}/argv\n{body}\n')
    program.chmod(0o755)
    monkeypatch.setenv('PATH', f"{program.parent}:{os.environ['PATH']}")


def test_kill_stops_the_unit_of_the_run_and_prints_nothing_of_systemctl(env, tmp_path, monkeypatch, capfd):  # noqa: F811
    _, _, d = env
    fake_program(tmp_path, monkeypatch, 'systemctl', 'echo to stdout\necho to stderr >&2')
    d.kill({'unit': 'hive-run-7', 'pid': None})
    out, err = capfd.readouterr()
    assert ((tmp_path / 'argv').read_text(), out, err) == ('--user stop hive-run-7\n', '', '')


# ── what each step of a pass counts ──────────────────────────────────────
# Each function makes one step of the next `advance` due.

def script_past_its_window(world, tmp_path, monkeypatch):  # noqa: F811
    _, conn, _, _ = world
    cid = script_card(conn, tmp_path)
    conn.execute("""UPDATE cards SET state='queued', series_start_window='03:00-05:00', series_tz='UTC', eligible_from=1,
                    eligible_until=2 WHERE id=?""", (cid,))


def stopped_series(world, tmp_path, monkeypatch):  # noqa: F811
    _, conn, _, _ = world
    api.stop(conn, mk_series(conn, every=60, max_runs=2, not_before=time.time() + 3600))


def cleared_dependency(world, tmp_path, monkeypatch):  # noqa: F811
    _, conn, _, _ = world
    blocker = mk(conn, '[ok] blocker', **HELD)
    mk(conn, '[ok] dependent', blocked_by=[blocker], **HELD)
    settle(conn, blocker, 'done')


def finished_children(world, tmp_path, monkeypatch):  # noqa: F811
    _, conn, _, _ = world
    epic = mk_epic(conn, '[ok] epic')
    settle(conn, mk(conn, '[ok] part', parent=epic, **HELD), 'done')


def due_reminder_before_a_new_card(world, tmp_path, monkeypatch):  # noqa: F811
    _, conn, _, _ = world
    remind(conn)
    mk(conn, '[ok] new card')


def unclaimed_reminder(world, tmp_path, monkeypatch):  # noqa: F811
    cfg, conn, d, _ = world
    clock = d.clock = Clock()
    remind(conn)
    d.advance()
    clock.offset = cfg['reminders']['unclaimed_s'] + 1


def steered_head(world, tmp_path, monkeypatch):  # noqa: F811
    _, conn, _, _ = world
    cid = mk(conn, '[ok] steered')
    started(world, cid)
    api.steer(conn, cid, 'use metres', actor='owner')


def external_job_to_poll(world, tmp_path, monkeypatch):  # noqa: F811
    cfg, conn, d, _ = world
    clock = d.clock = Clock()
    dots_card(conn, cfg)
    d.tick()
    clock.offset = cfg['executors']['dots']['poll_s'] + 1


def ended_processes(world, tmp_path, monkeypatch):  # noqa: F811
    _, conn, d, _ = world
    left = [{'pid': 4001, 'cmdline': 'sleep 600'}]
    monkeypatch.setattr(liveness, 'leftovers', lambda run, cgroup_root, proc_root: left)
    cid = mk(conn, '[ok] long build')
    ended(world, started(world, cid), 1, 'Started the build detached.')
    d.advance()
    assert api.card_row(conn, cid)['wait_reason'] == api.WAIT_PROCESS
    monkeypatch.setattr(liveness, 'leftovers', lambda run, cgroup_root, proc_root: [])


def failed_run(world, tmp_path, monkeypatch):  # noqa: F811
    _, conn, _, _ = world
    ended(world, started(world, mk(conn, '[ok] fails')), 1)


def due_gate(world, tmp_path, monkeypatch):  # noqa: F811
    _, conn, d, _ = world
    in_check(conn)
    d.schedule_gate = lambda card, mode: int(mode == 'gate')


def due_judge(world, tmp_path, monkeypatch):  # noqa: F811
    _, conn, d, _ = world
    cid = in_check(conn)
    conn.execute("INSERT INTO gates(card_id,round,command,exit_code,passed,output,at) VALUES(?,1,'true',0,1,'',?)",
                 (cid, time.time()))
    d.schedule_gate = lambda card, mode: int(mode == 'judge')


def due_recheck(world, tmp_path, monkeypatch):  # noqa: F811
    _, conn, d, _ = world
    cid = completed_scheduled_card(conn, tmp_path, recheck_every=60, recheck_max=3)
    conn.execute('UPDATE cards SET recheck_due=1 WHERE id=?', (cid,))
    d.schedule_gate = lambda card, mode: int(mode == 'recheck')


@pytest.mark.parametrize('due,count', [
    (script_past_its_window, 1), (stopped_series, 1), (cleared_dependency, 1), (finished_children, 1),
    (due_reminder_before_a_new_card, 2), (unclaimed_reminder, 1), (steered_head, 1), (external_job_to_poll, 1),
    (ended_processes, 1), (failed_run, 1), (due_gate, 1), (due_judge, 1), (due_recheck, 1)])
def test_advance_adds_what_each_step_did_to_the_runs_it_stops(world, tmp_path, monkeypatch, due, count):  # noqa: F811
    """A cancelled card whose head has not exited yet is stopped again, and counted, in every pass."""
    _, conn, d, _ = world
    cancelled = mk(conn, '[ok] cancelled')
    started(world, cancelled)
    conn.execute("UPDATE cards SET state='cancelled', version=version+1 WHERE id=?", (cancelled,))
    d.kill = lambda run: None
    due(world, tmp_path, monkeypatch)
    assert d.advance() == 1 + count


@pytest.mark.parametrize('due', [due_gate, due_judge])
def test_one_pass_counts_every_check_it_starts(world, tmp_path, monkeypatch, due):  # noqa: F811
    _, _, d, _ = world
    due(world, tmp_path, monkeypatch)
    due(world, tmp_path, monkeypatch)
    assert d.schedule_checks() == 2


# ── dependencies and epics ───────────────────────────────────────────────

def test_every_card_whose_blockers_are_done_returns_to_created_naming_them(world):  # noqa: F811
    _, conn, d, _ = world
    blockers = [mk(conn, f'[ok] blocker {i}', **HELD) for i in range(2)]
    waited = [blockers[:1], blockers]
    cards = [mk(conn, '[ok] dependent', blocked_by=ids, **HELD) for ids in waited]
    for blocker in blockers:
        settle(conn, blocker, 'done')
    assert d.advance() == 2
    for cid, ids in zip(cards, waited):
        assert api.card_row(conn, cid)['state'] == 'created'
        assert [e['data'] for e in events_of(conn, cid, 'dependency_cleared')] == [{'blockers': ids}]


def test_every_epic_whose_required_children_are_done_goes_to_its_gate_naming_them(world):  # noqa: F811
    _, conn, d, _ = world
    required = {}
    for epic in [mk_epic(conn, f'[ok] epic {i}') for i in range(2)]:
        required[epic] = [mk(conn, f'[ok] part {i}', parent=epic, **HELD) for i in range(2)]
        mk(conn, '[ok] optional part', parent=epic, optional=True, **HELD)
        for child in required[epic]:
            settle(conn, child, 'done')
    assert d.advance() == 2
    for epic, children in required.items():
        assert api.card_row(conn, epic)['state'] == 'check'
        assert [e['data'] for e in events_of(conn, epic, 'children_done')] == [{'children': children}]


# ── interval series ──────────────────────────────────────────────────────

def test_every_due_series_creates_one_instance_and_journals_it(env, monkeypatch):  # noqa: F811
    _, conn, d = env
    now = fake_time(monkeypatch, d)
    series = [mk_series(conn, f'[ok] series {i}', every=60, max_runs=2) for i in range(2)]
    assert d.advance_series(now[0]) == 2
    for sid in series:
        [iid] = instance_ids(conn, sid)
        assert re.fullmatch(r'h_[0-9a-f]{8}', iid)
        assert api.card_row(conn, iid)['urgent'] == 0
        assert [e['data'] for e in events_of(conn, sid, 'instance_created')] == [
            {'card': iid, 'period': 1, 'not_before': 1000.0, 'blocked_by': []}]
    assert d.advance_series(now[0]) == 0


def test_every_series_finishes_at_its_until_once_its_last_instance_is_final(env, monkeypatch):  # noqa: F811
    """A next period that starts before `until` does not keep the series open."""
    _, conn, d = env
    fake_time(monkeypatch, d)
    series = [mk_series(conn, f'[ok] series {i}', every=60, until=1100.0) for i in range(2)]
    d.advance_series(1000.0)
    for sid in series:
        [iid] = instance_ids(conn, sid)
        settle(conn, iid, 'done')
    assert d.advance_series(1100.0) == 2
    for sid in series:
        card = api.card_row(conn, sid)
        assert (card['state'], card['result']) == ('done', 'series complete: 1 instance(s), 0 skipped')


def test_a_series_that_ends_during_the_pass_is_passed_over(env, monkeypatch):  # noqa: F811
    _, conn, d = env
    now = fake_time(monkeypatch, d)
    series = [mk_series(conn, f'[ok] series {i}', every=60, max_runs=2) for i in range(3)]
    run_period = d.run_period

    def cancelling(s, *args, **kwargs):
        if s['id'] == series[0]:
            d.finish(api.card_row(conn, series[1]), 'cancelled', 'not needed', wait_reason=None)
        return run_period(s, *args, **kwargs)
    monkeypatch.setattr(d, 'run_period', cancelling)
    assert d.advance_series(now[0]) == 2
    assert [len(instance_ids(conn, sid)) for sid in series] == [1, 0, 1]


def test_a_period_whose_key_another_card_holds_fails_naming_both(env, monkeypatch):  # noqa: F811
    _, conn, d = env
    now = fake_time(monkeypatch, d)
    sid = mk_series(conn, every=60, max_runs=2)
    other = mk(conn, '[ok] holds the key', idem_key=f'series:{sid}:1')
    with pytest.raises(RuntimeError) as error:
        d.advance_series(now[0])
    assert str(error.value) == f'idem_key of period 1 of series {sid} is held by card {other}'
    assert (instance_ids(conn, sid), api.card_row(conn, sid)['series_next']) == ([], 1)


def test_a_reminder_the_secretary_has_not_handled_is_not_superseded_by_the_next_period(env, monkeypatch):  # noqa: F811
    _, conn, d = env
    fake_time(monkeypatch, d)
    sid = mk_series(conn, every=60, max_runs=3, reminder='water the plants')
    d.advance()
    [first] = instance_ids(conn, sid)
    assert d.advance_series(1060.0) == 1
    card = api.card_row(conn, first)
    assert (card['state'], card['wait_reason']) == ('blocked', api.WAIT_REMINDER)
    assert instance_ids(conn, sid) == [first]
    assert [e['data'] for e in events_of(conn, sid, 'periods_skipped')] == [
        {'first': 2, 'last': 2, 'count': 1, 'reason': 'overlap', 'running': first}]


def test_a_waiting_instance_of_every_series_is_released_from_each_failed_one(env, monkeypatch):  # noqa: F811
    _, conn, d = env
    fake_time(monkeypatch, d)
    series = [mk_series(conn, f'[ok] series {i}', every=60, max_runs=5, overlap='queue') for i in range(2)]
    d.advance_series(1000.0)
    for sid in series:
        settle(conn, instance_ids(conn, sid)[0], 'blocked', 'gate exit 1')
    d.advance_series(1060.0)
    for sid in series:
        conn.execute("UPDATE cards SET state='running' WHERE id=?", (instance_ids(conn, sid)[1],))
    d.advance_series(1120.0)
    waiting = {}
    for sid in series:
        first, second, third = instance_ids(conn, sid)
        api.add_blocker(conn, third, first)
        settle(conn, second, 'blocked', 'gate exit 1')
        waiting[third] = [second, first]
    assert d.advance_series(1120.0) == 4
    for cid, failed in waiting.items():
        assert store.blockers(conn, cid) == []
        assert [e['data'] for e in events_of(conn, cid, 'dependency_removed')] == [
            {'blocker': blocker, 'reason': 'previous instance blocked'} for blocker in failed]


def test_a_waiting_instance_keeps_its_link_to_a_predecessor_that_is_done(env, monkeypatch):  # noqa: F811
    _, conn, d = env
    fake_time(monkeypatch, d)
    sid = mk_series(conn, every=60, max_runs=3, overlap='queue')
    d.advance_series(1000.0)
    [first] = instance_ids(conn, sid)
    conn.execute("UPDATE cards SET state='running' WHERE id=?", (first,))
    d.advance_series(1060.0)
    settle(conn, first, 'done')
    assert d.advance_series(1060.0) == 0
    assert store.blockers(conn, instance_ids(conn, sid)[1]) == [{'id': first, 'state': 'done'}]
