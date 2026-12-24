"""What the dispatcher makes of a finished run: the card's next state, its whole events and feedback, the cooldown and
outage records and the number `tick` adds to `advanced`; and what an acceptance command runs with and leaves."""
import contextlib
import hashlib
import os
from pathlib import Path

import pytest
from fake_head import UNCLASSIFIED, WORK_401, head_stream
from test_audit345 import report_run
from test_hive import (EXECUTORS, Clock, InProcessRunners, dots_card, env, events_of, fake_time, mk,  # noqa: F401
                       panel_card)
from test_judge import in_check
from test_liveness import HANDOFF
from test_script_executor import create as script_card
from test_turn_card import register, reply, turns  # noqa: F401
from test_via import VIA, install_via
from hive import api, dispatcher, heads, liveness, store

BACKOFF = {'base_s': 600, 'max_s': 3600}
LEFT = [{'pid': 4001, 'cmdline': 'sleep 600'}]
DELAY = {'delay_s': 600, 'retry_at': 1600.0, 'retry_streak': 1}  # BACKOFF's first delay on a clock that reads 1000


@pytest.fixture
def world(env, monkeypatch):  # noqa: F811
    """(cfg, conn, dispatcher, runners): a launched head starts no process and a card in check starts no gate."""
    cfg, conn, d = env
    d.schedule_gate = lambda card, mode: 0
    return cfg, conn, d, InProcessRunners(conn, d, monkeypatch)


def started(world, cid):
    """A tick launches the card's next run and its runner claims it; returns the run's id."""
    _, conn, d, runs = world
    d.tick()
    rid = api.get(conn, cid)['runs'][-1]['id']
    runs.claim(rid)
    return rid


def ended(world, rid, code=0, report='RESULT: done', error=None, **fields):
    """The runner of run `rid` records its end, then the run's `fields` are set to the given values."""
    _, conn, _, runs = world
    runs.end(rid, code, error, report, 'none' if report is None else 'file')
    for name, value in fields.items():
        conn.execute(f'UPDATE runs SET {name}=? WHERE id=?', (value, rid))


def journaled(conn, cid, step):
    """(what `step` returns, the events it writes on the card)."""
    before = len(api.get(conn, cid)['events'])
    count = step()
    return count, [(e['kind'], e['data']) for e in api.get(conn, cid)['events'][before:]]


def handled(conn, d, cid):
    """(what one `advance` counts, the events it writes on the card after the run's `run_finished`)."""
    count, (first, *rest) = journaled(conn, cid, d.advance)
    assert first[0] == 'run_finished'
    return count, rest


def without_result(rid, role, why):
    """The feedback the next worker gets after a run that left neither a head.log nor a last message."""
    return (f'Run {rid} ({role}) ended without a result: {why}.\n\n'
            'Its head.log is empty.\n\nIts last message is empty.')


def cool_down(conn, d, *keys):
    for key in keys:
        store.meta_set(conn, key, {'failures': 1, 'until': d.clock() + 3600})


def cooling(conn):
    return {r['key'] for r in conn.execute("SELECT key FROM meta WHERE key LIKE 'provider_cooldown:%'")}


# ── any run ──────────────────────────────────────────────────────────────

def test_a_finished_run_is_journaled_whole_and_handled_once(world):
    cfg, conn, d, runs = world
    cid = mk(conn, '[ok] one run')
    rid = started(world, cid)
    ended(world, rid, duration_s=12.5)
    run = runs.run(rid)
    assert [d.handle_run(run), d.handle_run(run)] == [1, 0]
    assert [e['data'] for e in events_of(conn, cid, 'run_finished')] == [
        {'run': rid, 'role': 'worker', 'status': 'exited', 'exit': 0, 'duration_s': 12.5, 'verdict': None,
         'model': cfg['ladder'][1][run['vendor']]['model']}]
    assert api.card_row(conn, cid)['state'] == 'check'


def test_a_run_whose_card_moved_on_is_ignored(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] moved on')
    rid = started(world, cid)
    ended(world, rid)
    conn.execute("UPDATE cards SET state='queued', version=version+1 WHERE id=?", (cid,))
    assert handled(conn, d, cid) == (1, [('run_ignored', {'run': rid, 'card_state': 'queued'})])
    assert api.card_row(conn, cid)['state'] == 'queued'


def test_a_refused_tag_blocks_the_card(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] tagged', tag='ledger')
    refusal = 'no_login_for_tag for tag ledger: no login'
    ended(world, started(world, cid), 77, None, refusal, outcome=heads.TAG_REFUSED)
    assert handled(conn, d, cid) == (1, [('blocked', {'reason': f'launcher {refusal}', 'round': 1})])
    assert api.card_row(conn, cid)['wait_reason'] == api.WAIT_TAG


def test_a_head_that_exited_on_its_overload_stop_is_requeued_in_its_round(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] shed')
    rid = started(world, cid)
    store.event(conn, cid, 'overload_stop', {'run': rid})
    ended(world, rid, -15, None, 'stopped by SIGTERM')
    assert handled(conn, d, cid) == (1, [('overload_requeue', {'run': rid, 'round': 1, 'role': 'worker'})])
    assert api.card_row(conn, cid)['state'] == 'queued'


def test_a_report_that_quotes_no_clarification_gets_all_of_them_back_with_their_authors(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] clarified')
    steers = [api.steer(conn, cid, text, actor=by) for text, by in (('use metres', 'owner'), ('round up', 'secretary'))]
    rid = started(world, cid)
    ended(world, rid)
    assert handled(conn, d, cid) == (1, [
        ('steer_check', {'run': rid, 'round': 1, 'fresh_report': True, 'missing': steers, 'acknowledged': []}),
        ('retry', {'round': 1, 'reason': f'round 1 report does not quote clarification(s) {steers}'})])
    assert api.card_row(conn, cid)['feedback'] == (
        'REPORT.md did not quote these owner clarifications. Apply each one and quote it verbatim in REPORT.md:\n\n'
        'From owner:\nuse metres\n\nFrom secretary:\nround up')


def test_a_failed_script_names_its_outcome_when_it_left_no_error(world, tmp_path):
    _, conn, d, _ = world
    cid = script_card(conn, tmp_path)
    ended(world, started(world, cid), 3, 'diagnostic')
    assert handled(conn, d, cid) == (1, [('blocked', {'reason': 'script exited exit=3: exit 3', 'round': 1})])


def test_the_dispatcher_signs_the_end_of_a_card_it_finishes(world, tmp_path):
    _, conn, d, _ = world
    cid = script_card(conn, tmp_path)
    ended(world, started(world, cid), 3)
    d.advance()
    assert [e['actor'] for e in events_of(conn, cid, 'blocked')] == ['dispatcher']


def deferring_script(world, rid, stderr):
    """The script of run `rid` wrote `stderr` and exited asking to be run again later."""
    _, _, _, runs = world
    Path(runs.run(rid)['run_dir'], 'stderr.log').write_bytes(stderr)
    ended(world, rid, dispatcher.SCRIPT_DEFER_EXIT)


def test_an_unconfigured_deferral_waits_15_minutes_and_the_seventh_blocks(world, tmp_path, monkeypatch):
    _, conn, d, _ = world
    now = fake_time(monkeypatch, d)
    cid = script_card(conn, tmp_path)
    for n in range(1, 7):
        rid = started(world, cid)
        deferring_script(world, rid, b'busy')
        assert handled(conn, d, cid) == (1, [('deferred', {'run': rid, 'round': n, 'retry_at': now[0] + 900,
                                                           'deferrals': n, 'stderr': 'busy'})])
        now[0] += 900
    deferring_script(world, started(world, cid), b'busy')
    assert handled(conn, d, cid) == (1, [('blocked', {'reason': 'script exit=75 after 6 deferrals', 'round': 7})])


def test_a_deferral_waits_the_configured_time_and_keeps_the_last_500_characters_of_any_stderr(world, tmp_path,
                                                                                              monkeypatch):
    cfg, conn, d, _ = world
    cfg['script_defer_s'] = 300
    fake_time(monkeypatch, d)
    cid = script_card(conn, tmp_path)
    rid = started(world, cid)
    lines = ''.join(f'{n}\n' for n in range(300))
    deferring_script(world, rid, lines.encode() + b'\xff')
    assert handled(conn, d, cid) == (1, [('deferred', {'run': rid, 'round': 1, 'retry_at': 1300.0, 'deferrals': 1,
                                                       'stderr': (lines + '\ufffd')[-500:]})])


# ── a worker run ─────────────────────────────────────────────────────────

def leave(monkeypatch, *reads):
    """Each read of a run's unit finds the next of `reads`; the last one stays."""
    reads = list(reads)
    monkeypatch.setattr(liveness, 'leftovers',
                        lambda run, cgroup_root, proc_root: reads.pop(0) if len(reads) > 1 else reads[0])


def test_a_worker_that_handed_off_to_a_process_waits_on_it(world, monkeypatch):
    _, conn, d, _ = world
    leave(monkeypatch, LEFT)
    cid = mk(conn, '[ok] long build')
    rid = started(world, cid)
    ended(world, rid, 1, HANDOFF)
    assert handled(conn, d, cid) == (1, [('process_wait', {'run': rid, 'round': 1, 'processes': LEFT})])
    card = api.card_row(conn, cid)
    assert (card['state'], card['wait_reason']) == ('blocked', api.WAIT_PROCESS)


@pytest.mark.parametrize('count,more', [(3, ''), (5, '; 2 more')])
def test_a_wait_names_three_processes_and_counts_the_others(world, monkeypatch, count, more):
    _, conn, d, _ = world
    leave(monkeypatch, [{'pid': 4001 + n, 'cmdline': f'job {n}'} for n in range(count)])
    cid = mk(conn, '[ok] many jobs')
    rid = started(world, cid)
    ended(world, rid, 1, HANDOFF)
    d.advance()
    assert api.card_row(conn, cid)['block_reason'] == (
        f'run {rid} left {count} process(es) running: 4001 job 0; 4002 job 1; 4003 job 2{more}')


def test_a_failed_worker_whose_processes_just_ended_is_retried(world, monkeypatch):
    _, conn, d, _ = world
    leave(monkeypatch, LEFT, [])
    cid = mk(conn, '[ok] short build')
    ended(world, started(world, cid), 1, HANDOFF)
    assert handled(conn, d, cid) == (1, [('retry', {'round': 1, 'reason': 'worker exited: exit 1'})])
    assert api.card_row(conn, cid)['state'] == 'queued'


def test_a_hand_off_that_exited_0_keeps_its_processes_for_the_gate_even_after_a_vendor_error(world, monkeypatch):
    _, conn, d, runs = world
    leave(monkeypatch, LEFT)
    stopped = []
    d.stop_unit = lambda r: stopped.append(r['id'])
    cid = mk(conn, '[ok] error in the stream')
    rid = started(world, cid)
    run = runs.run(rid)
    Path(run['run_dir'], 'head.log').write_text('\n'.join(head_stream(run['vendor'], WORK_401, UNCLASSIFIED)))
    ended(world, rid, 0, HANDOFF)
    assert handled(conn, d, cid) == (1, [])
    assert (api.card_row(conn, cid)['state'], stopped) == ('check', [])


@pytest.mark.parametrize('end,error,stop', [
    ({}, None, ('process_stopped', {'gate_passed': None, 'processes': LEFT})),
    ({}, 'bus gone', ('process_stop_failed', {'error': 'bus gone'})),
    ({'code': 1}, None, None),
    ({'role': 'reviewer'}, None, None),
    ({'report': 'RESULT: done'}, None, None),
], ids=['handed-off', 'stop-fails', 'failed', 'reviewer', 'result'])
def test_a_card_that_moved_on_has_only_the_processes_of_a_clean_hand_off_stopped(world, monkeypatch, end, error, stop):
    _, conn, d, _ = world
    leave(monkeypatch, LEFT)
    d.stop_unit = lambda r: error
    cid = mk(conn, '[ok] moved on')
    rid = started(world, cid)
    ended(world, rid, **{'report': HANDOFF, **end})
    conn.execute("UPDATE cards SET state='queued', version=version+1 WHERE id=?", (cid,))
    events = [('run_ignored', {'run': rid, 'card_state': 'queued'})]
    if stop is not None:
        kind, data = stop
        events.append((kind, {'run': rid, 'round': 1, **data}))
    assert handled(conn, d, cid) == (1, events)


def test_without_max_rounds_the_second_failure_blocks(world):
    cfg, conn, d, _ = world
    del cfg['max_rounds']
    cid = mk(conn, '[ok] two failures')
    for rnd, outcome in ((1, 'retry'), (2, 'blocked')):
        ended(world, started(world, cid), 1)
        assert handled(conn, d, cid) == (1, [(outcome, {'round': rnd, 'reason': 'worker exited: exit 1'})])


def test_a_break_context_quotes_the_lines_of_a_log_that_is_not_all_utf8(world):
    _, conn, d, runs = world
    cid = mk(conn, '[ok] crashed')
    rid = started(world, cid)
    Path(runs.run(rid)['run_dir'], 'head.log').write_bytes(b'first\nsecond \xff\n')
    error = 'crashed: process gone without a result'
    ended(world, rid, 1, None, error, status='crashed')
    assert handled(conn, d, cid) == (1, [('retry', {'round': 1, 'reason': f'worker {error}'})])
    assert api.card_row(conn, cid)['feedback'] == (
        f'Run {rid} (worker) ended without a result: {error}.\n\n'
        'Last lines of its head.log:\nfirst\nsecond \ufffd\n\nIts last message is empty.')


def test_an_external_run_left_without_a_job_id_blocks_its_card(world):
    cfg, conn, d, _ = world
    cid = dots_card(conn, cfg)
    d.tick()
    [run] = api.get(conn, cid)['runs']
    conn.execute("UPDATE runs SET status='starting', job=NULL WHERE id=?", (run['id'],))
    reason = f"send outcome unknown: run {run['id']} has no dots job id after a restart"
    assert handled(conn, d, cid) == (2, [('blocked', {'reason': reason, 'round': 1})])  # its poll and its handling


def test_a_turn_that_ended_without_an_answer_blocks_its_card_and_counts_once(turns, monkeypatch, capsys):  # noqa: F811
    cfg, conn, d, clock = turns
    cid = register(monkeypatch, capsys, cfg, 'turn-7')['id']
    reply(cfg, 'turn-7', 'gateway error', failed=True)
    clock.offset = 61
    d.poll_external(d.clock())
    reason = f'{dispatcher.UNANSWERED_REASON}gateway error'
    assert handled(conn, d, cid) == (1, [('blocked', {'reason': reason, 'round': 1})])
    assert api.card_row(conn, cid)['state'] == 'blocked'


def test_a_head_stopped_for_a_steer_hands_its_round_off_and_counts_once(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] stopped for a steer')
    rid = started(world, cid)
    sid = api.steer(conn, cid, 'use metres', actor='owner')
    d.stop_for_steers()
    assert handled(conn, d, cid) == (1, [
        ('steer_handoff', {'run': rid, 'round': 1, 'run_status': 'exited', 'steers': [sid]})])
    assert api.card_row(conn, cid)['state'] == 'queued'


def test_a_steer_a_broken_live_channel_missed_restarts_the_round_with_its_feedback(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] live channel')
    rid = started(world, cid)
    conn.execute("UPDATE cards SET feedback='keep the draft' WHERE id=?", (cid,))
    store.event(conn, cid, 'steer_live_failed', {'run': rid, 'error': 'input closed'}, actor='runner')
    sid = api.steer(conn, cid, 'use metres', actor='owner')
    ended(world, rid)
    assert handled(conn, d, cid) == (1, [
        ('steer_restart', {'run': rid, 'steers': [sid], 'reason': 'input closed'}),
        ('steer_handoff', {'run': rid, 'round': 1, 'run_status': 'exited', 'steers': [sid]})])
    card = api.card_row(conn, cid)
    assert (card['state'], card['feedback']) == ('queued', 'keep the draft')


def test_a_poisoned_session_counts_as_one_handled_run(world):
    cfg, conn, d, _ = world
    cfg['retry_backoff'] = BACKOFF
    cid = mk(conn, '[ok] poisoned')
    ended(world, started(world, cid), 1, None, provider_failure=heads.SESSION_POISONED)
    assert handled(conn, d, cid) == (1, [('retry', {'round': 1, 'reason': 'worker provider session_poisoned'})])


def test_a_head_that_exited_on_a_vendor_error_gets_a_round_with_its_last_lines(world):
    _, conn, d, runs = world
    cid = mk(conn, '[ok] vendor error')
    rid = started(world, cid)
    run = runs.run(rid)
    Path(run['run_dir'], 'head.log').write_text('\n'.join(head_stream(run['vendor'], WORK_401, UNCLASSIFIED)))
    ended(world, rid, 1)
    assert handled(conn, d, cid) == (1, [('retry', {'round': 1, 'reason': 'worker exited: exit 1'})])
    feedback = api.card_row(conn, cid)['feedback']
    assert feedback.startswith(f'Run {rid} (worker) ended without a result: exit 1.\n')
    assert UNCLASSIFIED in feedback


def test_a_question_to_the_owner_counts_as_one_handled_run(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] asks')
    rid = started(world, cid)
    ended(world, rid, report='RESULT: needs-owner which ledger?')
    assert handled(conn, d, cid) == (1, [
        ('owner_question', {'round': 1, 'run': rid, 'by': 'worker', 'question': 'which ledger?'}),
        ('blocked', {'reason': "waiting for the owner's answer: which ledger?", 'round': 1})])


@pytest.mark.parametrize('report,asked', [('RESULT: **needs-owner** which ledger?', ['which ledger?']),
                                          ('RESULT: X needs-owner was my first guess', [])], ids=['bold', 'other-status'])
def test_only_the_status_itself_bold_or_not_asks_the_owner(world, report, asked):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] asks')
    ended(world, started(world, cid), report=report)
    d.advance()
    assert [e['data']['question'] for e in events_of(conn, cid, 'owner_question')] == asked
    assert api.card_row(conn, cid)['state'] == ('blocked' if asked else 'check')


def test_a_repeated_report_stops_the_loop_naming_why(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] loop')
    for rnd in (1, 2):
        run = report_run(conn, cid, rnd, 'RESULT: partial, no access')
        conn.execute('UPDATE runs SET exit_code=0, handled=? WHERE id=?', (rnd == 1, run['id']))
    conn.execute("UPDATE cards SET state='running', round=2 WHERE id=?", (cid,))
    reason = 'two consecutive identical worker reports'
    assert handled(conn, d, cid) == (1, [('loop_stopped', {'round': 2, 'reason': reason}),
                                         ('blocked', {'reason': reason, 'round': 2})])
    assert api.card_row(conn, cid)['block_reason'] == reason


def test_an_identical_report_goes_on_when_the_owner_steered_since_the_earlier_run_started(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] steered loop')
    report = 'RESULT: partial, no access\nuse metres'
    repeated = {'report': report, 'report_sha256': hashlib.sha256(report.encode()).hexdigest()}
    first = started(world, cid)
    sid = api.steer(conn, cid, 'use metres', actor='owner')
    store.event(conn, cid, 'steer_live', {'run': first, 'steer': sid}, actor='runner')
    ended(world, first, **repeated)
    d.advance()
    conn.execute("UPDATE cards SET state='queued', version=version+1 WHERE id=?", (cid,))
    ended(world, started(world, cid), **repeated)
    assert handled(conn, d, cid) == (1, [])
    assert api.card_row(conn, cid)['state'] == 'check'


# ── a worker run its provider failed ─────────────────────────────────────

def test_a_successful_via_run_ends_only_the_cooldown_of_its_via(world, tmp_path):
    cfg, conn, d, _ = world
    install_via(cfg, tmp_path)
    cid = mk(conn, '[ok] via', via=VIA, cfg=cfg)
    rid = started(world, cid)
    plain = heads.cooldown_key('claude')
    cool_down(conn, d, plain, heads.cooldown_key('claude', VIA))
    ended(world, rid)
    assert handled(conn, d, cid) == (1, [])
    assert cooling(conn) == {plain}


def test_a_failed_run_leaves_its_vendors_cooldown_in_place(world):
    _, conn, d, runs = world
    cid = mk(conn, '[ok] own failure')
    rid = started(world, cid)
    key = heads.cooldown_key(runs.run(rid)['vendor'])
    cool_down(conn, d, key)
    ended(world, rid, 1)
    assert handled(conn, d, cid) == (1, [('retry', {'round': 1, 'reason': 'worker exited: exit 1'})])
    assert cooling(conn) == {key}


@pytest.mark.parametrize('failures,record', [(0, {'failures': 1, 'until': 1060.0}),
                                             (6, {'failures': 7, 'until': 4600.0})], ids=['first', 'capped'])
def test_an_unconfigured_cooldown_starts_at_a_minute_and_ends_at_an_hour(world, failures, record):
    _, conn, d, runs = world
    d.clock = lambda: 1000.0
    cid = mk(conn, '[ok] cooldown')
    rid = started(world, cid)
    key = heads.cooldown_key(runs.run(rid)['vendor'])
    if failures:
        store.meta_set(conn, key, {'failures': failures, 'until': 0})
    ended(world, rid, 1, None, 'HTTP 429', provider_failure='http_429')
    assert handled(conn, d, cid)[0] == 1
    assert store.meta_get(conn, key)[0] == record


def test_a_provider_failure_of_an_assigned_head_waits_for_that_vendor(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] assigned', assignee='claude', executors=EXECUTORS)
    rid = started(world, cid)
    ended(world, rid, 1, None, 'HTTP 429', provider_failure='http_429')
    assert handled(conn, d, cid) == (1, [('assignee_provider_wait', {'run': rid, 'round': 1, 'executor': 'claude'})])
    assert api.card_row(conn, cid)['state'] == 'queued'


def test_failover_takes_the_other_vendor_once_its_cooldown_ended_on_the_dispatchers_clock(world):
    _, conn, d, runs = world
    clock = d.clock = Clock()
    cid = mk(conn, '[ok] failover')
    rid = started(world, cid)
    vendor = runs.run(rid)['vendor']
    other = heads.OTHER[vendor]
    cool_down(conn, d, heads.cooldown_key(other))
    clock.offset = 3601
    ended(world, rid, 1, None, 'HTTP 429', provider_failure='http_429')
    assert handled(conn, d, cid) == (1, [
        ('provider_failover', {'run': rid, 'round': 1, 'from': vendor, 'to': other, 'reason': 'http_429'})])
    assert api.card_row(conn, cid)['state'] == 'queued'


def test_a_provider_failure_retries_when_the_other_vendor_has_no_binary(world, tmp_path):
    cfg, conn, d, runs = world
    cid = mk(conn, '[ok] one binary')
    rid = started(world, cid)
    cfg['vendors'][heads.OTHER[runs.run(rid)['vendor']]]['binary'] = [str(tmp_path / 'missing')]
    ended(world, rid, 1, None, 'HTTP 429', provider_failure='http_429')
    assert handled(conn, d, cid) == (1, [('retry', {'round': 1, 'reason': 'worker provider http_429'})])


def test_a_provider_failure_is_weighed_by_the_limits_current_on_the_dispatchers_clock(world):
    """The other vendor fell below the weekly floor after the launch, so there is no failover and no outage."""
    cfg, conn, d, runs = world
    cfg['retry_backoff'] = BACKOFF
    clock = d.clock = Clock()
    cid = mk(conn, '[ok] limits', step=3)
    rid = started(world, cid)
    vendor = runs.run(rid)['vendor']
    d.limits_fetcher = lambda cfg: {vendor: 100.0, heads.OTHER[vendor]: 1.0}
    clock.offset = cfg['budget']['limits_ttl_s'] + 1
    ended(world, rid, 1, None, 'HTTP 429', provider_failure='http_429')
    assert handled(conn, d, cid) == (1, [('retry', {'round': 1, 'reason': 'worker provider http_429'})])
    card = api.card_row(conn, cid)
    assert (card['state'], card['feedback']) == ('queued', without_result(rid, 'worker', 'HTTP 429'))


@pytest.mark.parametrize('kw,cooled', [({'tag': 'ledger'}, ['codex']), ({'via': VIA}, ['claude', 'codex'])],
                         ids=['tag', 'via'])
def test_cooldowns_of_heads_a_card_cannot_use_make_no_outage(world, tmp_path, kw, cooled):
    cfg, conn, d, _ = world
    install_via(cfg, tmp_path)
    cid = mk(conn, '[ok] bound card', cfg=cfg, **kw)
    rid = started(world, cid)
    cool_down(conn, d, *map(heads.cooldown_key, cooled))
    ended(world, rid, 1, None, 'HTTP 429', provider_failure='http_429')
    assert handled(conn, d, cid) == (1, [('retry', {'round': 1, 'reason': 'worker provider http_429'})])


def test_cards_that_meet_one_outage_wait_in_one_episode(world):
    cfg, conn, d, runs = world
    cids = [mk(conn, f'[ok] outage {i}') for i in range(2)]
    d.tick()
    # A disabled vendor and one with no [vendors] section take no part in the outage.
    cfg['ladder'][1].update(retired={'model': 'old', 'effort': 'low'}, unlisted={'model': 'new', 'effort': 'low'})
    cfg['vendors']['retired'] = {'disabled': True}
    cool_down(conn, d, *map(heads.cooldown_key, heads.VENDORS))
    failed = {}
    for cid in cids:
        [run] = api.get(conn, cid)['runs']
        failed[cid] = run['id']
        runs.claim(run['id'])
        ended(world, run['id'], 1, None, 'HTTP 429', provider_failure='http_429')
    assert d.advance() == 2
    for cid, rid in failed.items():
        assert [e['data'] for e in events_of(conn, cid, 'provider_outage_wait')] == [
            {'run': rid, 'round': 1, 'vendors': ['claude', 'codex']}]
        assert api.card_row(conn, cid)['state'] == 'queued'
    [row] = conn.execute("SELECT card_id, payload FROM outbox WHERE kind='provider_outage'").fetchall()
    episode = store.meta_get(conn, 'provider_outage_episode')[0]
    assert row['card_id'] in cids
    assert row['payload'] == (f'{{"card_id": "{row["card_id"]}", "episode": "{episode}", "source": "hive", '
                              '"transition": "outage", "vendors": ["claude", "codex"]}')


# ── a reviewer run ───────────────────────────────────────────────────────

@pytest.mark.parametrize('verdict,state', [('PASS', 'queued'), ('FAIL', 'check')])
def test_a_late_steer_reopens_a_head_round_only_after_a_passed_review(world, verdict, state):
    _, conn, d, _ = world
    cid = in_check(conn, review=(verdict, 'Read every total.'))
    sid = api.steer(conn, cid, 'use metres', actor='owner')
    steered = [('steer_round', {'round': 1, 'steers': [sid]})]
    assert handled(conn, d, cid) == (1, steered if verdict == 'PASS' else [])
    assert api.card_row(conn, cid)['state'] == state


def test_a_late_steer_after_a_passed_review_drops_the_feedback_of_an_earlier_round(world):
    _, conn, d, _ = world
    cid = in_check(conn, review=('PASS', 'Every total is right.'))
    conn.execute("UPDATE cards SET feedback='the gate of an earlier round failed' WHERE id=?", (cid,))
    api.steer(conn, cid, 'use metres', actor='owner')
    d.advance()
    card = api.card_row(conn, cid)
    assert (card['state'], card['feedback']) == ('queued', None)


def external_round(conn, cid):
    """The card's round-1 worker run becomes a job of the card's external executor."""
    conn.execute("UPDATE cards SET executor='fake' WHERE id=?", (cid,))


def test_a_passed_review_of_an_executors_round_finishes_the_card(world):
    _, conn, d, _ = world
    cid = in_check(conn, review=('PASS', 'Every total is right.'))
    external_round(conn, cid)
    assert handled(conn, d, cid) == (1, [('done', {'reason': 'review PASS by fake', 'round': 1})])


def test_a_crashed_reviewer_starts_a_round_with_its_break_context(world, tmp_path):
    _, conn, d, _ = world
    cid = in_check(conn, review=(None, None))
    rid = api.get(conn, cid)['runs'][-1]['id']
    error = 'crashed: process gone without a result'
    conn.execute("UPDATE runs SET status='crashed', exit_code=NULL, error=?, run_dir=? WHERE id=?",
                 (error, str(tmp_path), rid))
    assert handled(conn, d, cid) == (1, [('retry', {'round': 1, 'reason': f'reviewer {error}'})])
    card = api.card_row(conn, cid)
    assert (card['state'], card['feedback']) == ('queued', without_result(rid, 'reviewer', error))


@pytest.mark.parametrize('verdict,report,status,reason,feedback', [
    ('FAIL', 'The totals are wrong.\nNotes:\nrename the column', 'exited', 'review FAIL by fake', 'The totals are wrong.'),
    (None, 'I could not decide.', 'exited', 'review no verdict by fake', 'I could not decide.'),
    (None, 'Notes: rename the column', 'exited', 'review no verdict by fake', 'Notes: rename the column'),
    (None, 'x' * 4000 + 'y', 'exited', 'review no verdict by fake', 'x' * 4000),
    (None, None, 'exited', 'review no verdict by fake', 'review no verdict by fake'),
    (None, None, 'failed_launch', 'reviewer failed_launch', 'reviewer failed_launch'),
], ids=['fail', 'no-verdict', 'only-notes', 'long', 'no-report', 'not-launched'])
def test_a_review_that_does_not_pass_names_why_and_hands_its_text_to_the_next_round(world, verdict, report, status,
                                                                                    reason, feedback):
    _, conn, d, _ = world
    cid = in_check(conn, review=(verdict, report))
    external_round(conn, cid)
    conn.execute("UPDATE runs SET status=? WHERE card_id=? AND role='reviewer'", (status, cid))
    assert handled(conn, d, cid) == (1, [('retry', {'round': 1, 'reason': reason})])
    assert api.card_row(conn, cid)['feedback'] == feedback


# ── a panel run ──────────────────────────────────────────────────────────

def reported_members(world, cid):
    """A tick launches both members of the panel card and each reports; their runs are not handled yet."""
    _, conn, d, runs = world
    d.tick()
    for run in api.get(conn, cid)['runs']:
        runs.claim(run['id'])
        ended(world, run['id'], report=f"answer of {run['member']}")


def started_synthesis(world, cid):
    """Both members of the panel card report, then its synthesis is launched and claimed; returns the synthesis' id."""
    reported_members(world, cid)
    rid = started(world, cid)
    assert world[-1].run(rid)['member'] == store.SYNTHESIS
    return rid


def test_a_members_report_is_kept_and_ends_only_its_vendors_cooldown(world):
    cfg, conn, d, runs = world
    cid = panel_card(conn, cfg)
    rid = started(world, cid)
    run = runs.run(rid)
    cool_down(conn, d, *map(heads.cooldown_key, heads.VENDORS))
    ended(world, rid, report='the answer')
    assert handled(conn, d, cid) == (1, [
        ('panel_report', {'run': rid, 'round': 1, 'member': run['member'], 'file': f"REPORT-{run['member']}.md"})])
    assert Path(api.card_row(conn, cid)['workdir'], f"REPORT-{run['member']}.md").read_text() == 'the answer'
    assert cooling(conn) == {heads.cooldown_key(heads.OTHER[run['vendor']])}


@pytest.mark.parametrize('end,why,delay', [
    ({'code': 1, 'error': 'HTTP 429', 'provider_failure': 'http_429'}, 'http_429', {}),
    ({'code': 1, 'error': 'boom'}, 'boom', DELAY),
    ({'code': 1}, 'exit 1', DELAY),
    ({'code': 1, 'outcome': None, 'status': 'interrupted'}, 'interrupted', DELAY),
    ({'code': 0}, 'missing report', DELAY),
], ids=['provider', 'error', 'outcome', 'status', 'no-report'])
def test_a_failed_member_is_retried_naming_why_and_backs_off_unless_its_provider_failed(world, end, why, delay):
    cfg, conn, d, runs = world
    cfg['retry_backoff'] = BACKOFF
    d.clock = lambda: 1000.0
    cid = panel_card(conn, cfg)
    rid = started(world, cid)
    ended(world, rid, report=None, **end)
    reason = f"panel {runs.run(rid)['member']} {why}"
    assert handled(conn, d, cid) == (1, [('retry', {'round': 1, 'reason': reason, **delay})])
    assert api.card_row(conn, cid)['state'] == 'running'


def test_a_failed_member_leaves_the_cards_feedback_to_the_other_members(world):
    cfg, conn, d, _ = world
    cid = panel_card(conn, cfg)
    rid = started(world, cid)
    conn.execute("UPDATE cards SET feedback='keep the draft' WHERE id=?", (cid,))
    ended(world, rid, 1, None)
    d.advance()
    card = api.card_row(conn, cid)
    assert (card['state'], card['feedback']) == ('running', 'keep the draft')


def test_a_synthesis_that_names_every_member_goes_to_the_gate(world):
    cfg, conn, d, _ = world
    cid = panel_card(conn, cfg)
    rid = started_synthesis(world, cid)
    ended(world, rid, report='Agreements: sonnet, luna')
    assert handled(conn, d, cid) == (1, [('panel_synthesized', {'run': rid, 'round': 1})])
    assert api.card_row(conn, cid)['state'] == 'check'


def test_a_synthesis_that_omits_members_is_retried_naming_them(world):
    cfg, conn, d, runs = world
    cid = panel_card(conn, cfg)
    rid = started_synthesis(world, cid)
    ended(world, rid, report='Agreements: none')
    reason = 'panel synthesis omitted members: sonnet, luna'
    assert handled(conn, d, cid) == (1, [('retry', {'round': 1, 'reason': reason})])
    assert runs.run(rid)['error'] == reason


# ── the acceptance command ───────────────────────────────────────────────

def gate_row(conn, d, acceptance, workdir=None):
    """The gates row of a card in check whose gate ran the command `acceptance`."""
    cid = in_check(conn, acceptance=acceptance)
    conn.execute('UPDATE cards SET workdir=? WHERE id=?', (workdir, cid))
    d.gate(api.card_row(conn, cid))
    [row] = api.get(conn, cid)['gates']
    return row


@contextlib.contextmanager
def dispatcher_stdin(tmp_path):
    """The stdin of the test process, which a child would inherit, is a file with a text."""
    source = tmp_path / 'stdin.txt'
    source.write_text('for the dispatcher')
    saved = os.dup(0)
    try:
        with source.open() as f:
            os.dup2(f.fileno(), 0)
        yield
    finally:
        os.dup2(saved, 0)
        os.close(saved)


def test_acceptance_runs_in_the_cards_workdir_or_else_in_its_workspace(env, tmp_path):
    cfg, conn, d = env
    elsewhere = tmp_path / 'elsewhere'
    elsewhere.mkdir()
    assert gate_row(conn, d, 'pwd -P', str(elsewhere))['output'] == f'{elsewhere.resolve()}\n'
    row = gate_row(conn, d, 'pwd -P')
    assert row['output'] == f"{Path(cfg['workspaces'], row['card_id']).resolve()}\n"


@pytest.mark.parametrize('lang,seen', [('C', 'C'), (None, 'C.UTF-8')])
def test_acceptance_gets_the_dispatchers_locale_or_utf8(env, monkeypatch, lang, seen):
    _, conn, d = env
    if lang is None:
        monkeypatch.delenv('LANG', raising=False)
    else:
        monkeypatch.setenv('LANG', lang)
    assert gate_row(conn, d, 'printf %s "$LANG"')['output'] == seen


def test_acceptance_reads_nothing_from_the_dispatchers_stdin(env, tmp_path):
    _, conn, d = env
    with dispatcher_stdin(tmp_path):
        row = gate_row(conn, d, 'cat')
    assert (row['exit_code'], row['output']) == (0, '')


def test_acceptance_leads_its_own_session(env):
    _, conn, d = env
    pid, session = gate_row(conn, d, "echo $$ $(cut -d' ' -f6 /proc/$$/stat)")['output'].split()
    assert pid == session


def test_acceptance_output_over_4000_characters_keeps_its_digest_and_tail(env):
    _, conn, d = env
    tail = "head -c 4000 /dev/zero | tr '\\0' a"
    assert gate_row(conn, d, tail)['output'] == 'a' * 4000
    digest = hashlib.sha256(b'b' + b'a' * 4000).hexdigest()
    assert gate_row(conn, d, f'printf b; {tail}')['output'] == f'[sha256:{digest}]\n' + 'a' * 4000


def test_acceptance_past_its_timeout_exits_124(env):
    cfg, conn, d = env
    cfg['gate_timeout_s'] = 0.05
    row = gate_row(conn, d, 'sleep 60')
    assert (row['exit_code'], row['output']) == (124, 'gate timeout')
