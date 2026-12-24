"""What a launch pass of the dispatcher starts: which cards in which order and how many, the run, prompt and job each
head or script gets, and what the store says when a card cannot start."""
import json
import subprocess
from pathlib import Path

import pytest
from test_hive import (EXECUTORS, Clock, before_next_lock, dots_card, env, events_of, mk,  # noqa: F401
                       panel_card)
from test_inspect import running
from test_judge import REPORT, in_check
from test_queue_admission import WATCHDOG, claim, gate_state, make_pool_card, shared_pool
from test_run_handling import (cool_down, ended, handled, journaled, reported_members, started,  # noqa: F401
                               started_synthesis, world)
from test_script_executor import create as script_card
from test_tag_launch import TAG
from test_via import VIA, install_via
from hive import api, dispatcher, heads, store

NO_ROOT = f'\n\n{heads.NO_ROOT_NOTE}'


def launch(conn, d):
    """The cards of the runs one launch pass returns, in its order, once every new card is queued."""
    conn.execute("UPDATE cards SET state='queued' WHERE state='created'")
    return [conn.execute('SELECT card_id FROM runs WHERE id=?', (rid,)).fetchone()['card_id'] for rid in d.launch()]


def newest_run(conn, cid):
    return api.get(conn, cid)['runs'][-1]


def in_review(conn, **kw):
    """A card in review whose worker run and gate are recorded and whose reviewer is not launched yet."""
    cid = in_check(conn, review=(None, None), **kw)
    conn.execute("DELETE FROM runs WHERE card_id=? AND role='reviewer'", (cid,))
    return cid


def ready_panel(world, cid):
    """Both members' reports are handled: the panel waits for its synthesis."""
    reported_members(world, cid)
    world[2].advance()
    return cid


def disable(cfg, *vendors):
    for vendor in vendors:
        cfg['vendors'][vendor]['disabled'] = True


# ── which cards a pass launches ──────────────────────────────────────────

def test_an_external_card_that_waits_for_its_executor_does_not_keep_a_head_card_waiting(world):
    cfg, conn, d, _ = world
    cfg['executors']['dots']['max_parallel'] = 0
    external = dots_card(conn, cfg, priority=5)
    head = mk(conn, '[ok] head')
    assert launch(conn, d) == [head]
    assert api.card_row(conn, external)['state'] == 'queued'


def test_a_card_that_changed_since_the_pass_read_it_waits_for_the_next_pass(world):
    _, conn, d, _ = world
    first, second = mk(conn, '[ok] first'), mk(conn, '[ok] second')
    d.spawn = lambda rid, workdir: conn.execute("UPDATE cards SET body='more', version=version+1 WHERE id=?", (second,))
    assert launch(conn, d) == [first]
    assert launch(conn, d) == [second]


def test_a_panel_card_that_ends_while_its_members_launch_starts_no_other_member(world):
    cfg, conn, d, _ = world
    cfg['concurrency'] = 3
    panel, head = panel_card(conn, cfg), mk(conn, '[ok] head')
    d.spawn = lambda rid, workdir: conn.execute(
        "UPDATE cards SET state='cancelled', version=version+1 WHERE id=? AND state='running'", (panel,))
    assert launch(conn, d) == [panel, head]


def test_a_panel_member_is_looked_at_only_while_a_head_slot_is_free(world):
    cfg, conn, d, _ = world
    cfg['concurrency'] = 1
    cid = panel_card(conn, cfg)
    second = api.get(conn, cid)['panel'][1]
    disable(cfg, second['vendor'])
    cards, events = journaled(conn, cid, lambda: launch(conn, d))
    assert (cards, [kind for kind, _ in events]) == ([cid], ['claimed'])
    cfg['concurrency'] = 2
    assert journaled(conn, cid, d.launch) == ([], [('panel_wait', {'member': second['label'], 'reason': 'disabled'})])


def test_a_synthesis_takes_one_head_slot(world):
    cfg, conn, d, _ = world
    cfg['concurrency'] = 3
    panel = ready_panel(world, panel_card(conn, cfg))
    plain = [mk(conn, f'[ok] plain {n}') for n in range(3)]
    assert launch(conn, d) == [panel, *plain[:2]]
    assert newest_run(conn, panel)['member'] == store.SYNTHESIS


@pytest.mark.parametrize('running_part', [started, started_synthesis], ids=['members', 'synthesis'])
def test_a_panel_whose_heads_still_run_asks_for_no_synthesis(world, running_part):
    cfg, conn, d, _ = world
    cfg['concurrency'] = 3
    cid = panel_card(conn, cfg)
    running_part(world, cid)
    disable(cfg, *heads.VENDORS)
    assert journaled(conn, cid, d.launch) == ([], [])


def test_a_config_without_script_concurrency_runs_four_scripts(world, tmp_path):
    cfg, conn, d, _ = world
    cfg.pop('script_concurrency', None)
    scripts = [script_card(conn, tmp_path) for _ in range(5)]
    assert launch(conn, d) == scripts[:4]


# ── a script ─────────────────────────────────────────────────────────────

def test_a_launched_script_gets_a_private_run_directory_and_its_whole_job(world, tmp_path):
    cfg, conn, d, _ = world
    cid = script_card(conn, tmp_path, script_timeout=40)
    conn.execute('UPDATE cards SET retry_at=1 WHERE id=?', (cid,))
    assert launch(conn, d) == [cid]
    card, run = api.card_row(conn, cid), newest_run(conn, cid)
    workspace, run_dir = Path(cfg['workspaces'], cid), Path(run['run_dir'])
    assert run_dir.parent == workspace / '.hive'
    assert (run_dir.stat().st_mode & 0o777, (run_dir / 'job.json').stat().st_mode & 0o777) == (0o700, 0o600)
    assert json.loads((run_dir / 'job.json').read_text()) == {
        'script': True, 'argv': ['bash', card['script']], 'cwd': str(workspace), 'prompt': '', 'timeout': 40,
        'vendor': 'script', 'role': 'worker', 'report_file': 'REPORT.md'}
    assert (card['state'], card['round'], card['workdir'], card['retry_at']) == ('running', 1, str(workspace), None)
    assert claim(conn, cid) == {'run': run['id'], 'role': 'worker', 'script': card['script'],
                                'admission_class': 'background', 'bypass': None}


def test_a_script_card_that_changed_since_it_was_read_is_not_started(world, tmp_path):
    _, conn, d, _ = world
    cid = script_card(conn, tmp_path)
    conn.execute("UPDATE cards SET state='queued' WHERE id=?", (cid,))
    read = api.card_row(conn, cid)
    conn.execute('UPDATE cards SET version=version+1 WHERE id=?', (cid,))
    assert d.start_script(read) is None
    assert (api.card_row(conn, cid)['state'], api.get(conn, cid)['runs']) == ('queued', [])


def test_only_an_urgent_script_bypasses_a_full_pool_of_four(world, tmp_path):
    cfg, conn, d, _ = world
    cfg.pop('script_concurrency', None)
    bypassed = []
    sources = {'plain': {'source': 'system:test'}, 'urgent': WATCHDOG}
    for kind in ('plain', 'plain', 'plain', 'urgent', 'plain', 'urgent', 'plain'):
        cid = make_pool_card('script', cfg, conn, tmp_path, kind, sources[kind])
        conn.execute("UPDATE cards SET state='queued' WHERE id=?", (cid,))
        assert d.start_script(api.card_row(conn, cid)) is not None
        bypassed.append((kind, claim(conn, cid)['bypass']))
    assert bypassed == [('plain', None)] * 3 + [('urgent', None), ('plain', None), ('urgent', 'cap'), ('plain', None)]


def test_an_urgent_script_is_kept_as_the_last_urgent_admission(env, tmp_path, monkeypatch):
    cfg, conn, d = shared_pool(env, monkeypatch)
    d.clock = lambda: 1000
    cid = make_pool_card('script', cfg, conn, tmp_path, 'watchdog', WATCHDOG)
    d.tick()
    assert gate_state(conn)['last_urgent'] == {'card': cid, 'run': newest_run(conn, cid)['id'], 'bypass': None,
                                               'bypassed': None, 'at': 1000}


@pytest.mark.parametrize('script', [True, False], ids=['script', 'head'])
def test_a_runner_that_cannot_be_spawned_ends_its_run_with_the_error(world, tmp_path, script):
    _, conn, d, _ = world
    d.clock = lambda: 1000.0
    message = 'no such bus ' * 100

    def refuse(rid, workdir):
        raise RuntimeError(message)
    d.spawn = refuse
    cid = script_card(conn, tmp_path) if script else mk(conn, '[ok] head')
    assert launch(conn, d) == [cid]
    run = newest_run(conn, cid)
    assert (run['status'], run['outcome'], run['ended_at']) == ('failed_launch', 'failed_launch', 1000.0)
    error = f'RuntimeError: {message}'
    assert run['error'] == (f'script launch failed: {error}'[:1000] if script else error)


# ── the vendor of a head ─────────────────────────────────────────────────

def ran(conn, *vendors):
    """Ended worker runs of `vendors`, the oldest first, on a card that is over."""
    cid = mk(conn, '[ok] history')
    for rnd, vendor in enumerate(vendors, 1):
        conn.execute("""INSERT INTO runs(card_id,round,role,vendor,model,effort,step,prompt,status,handled,started_at)
                        VALUES(?,?,'worker',?,'m','e',1,'p','exited',1,1)""", (cid, rnd, vendor))
    conn.execute("UPDATE cards SET state='cancelled' WHERE id=?", (cid,))


@pytest.mark.parametrize('head', ['worker', 'reviewer', 'synthesis'])
@pytest.mark.parametrize('window,codex_weight,vendor', [
    (None, 1.0, 'claude'), (13, 1.0, 'codex'), (12, 3.0, 'codex'), (12, None, 'claude')],
    ids=['window-of-12', 'configured-window', 'configured-weight', 'weight-of-1'])
def test_the_pick_weighs_the_last_worker_runs(world, head, window, codex_weight, vendor):
    """The last 12 runs are shared equally and codex ran last, so claude is next; the 13th before them was claude's."""
    cfg, conn, d, _ = world
    cid = (mk(conn, '[ok] picked') if head == 'worker' else in_review(conn) if head == 'reviewer' else
           ready_panel(world, panel_card(conn, cfg)))
    ran(conn, 'claude', *['claude', 'codex'] * 6)
    del cfg['pick_window'], cfg['vendors']['codex']['weight']
    if window is not None:
        cfg['pick_window'] = window
    if codex_weight is not None:
        cfg['vendors']['codex']['weight'] = codex_weight
    assert launch(conn, d) == [cid]
    run = newest_run(conn, cid)
    assert (run['role'], run['member'], run['vendor']) == (
        'reviewer' if head == 'reviewer' else 'worker', store.SYNTHESIS if head == 'synthesis' else None, vendor)


@pytest.mark.parametrize('past_ttl,vendor', [(-0.5, 'claude'), (0, 'codex')], ids=['cached', 'read-again'])
def test_the_weekly_limits_that_choose_the_vendor_age_on_the_dispatchers_clock(world, past_ttl, vendor):
    cfg, conn, d, _ = world
    store.meta_set(conn, 'limits', {'claude': 90.0, 'codex': 30.0})
    conn.execute("UPDATE meta SET at=1000 WHERE key='limits'")
    d.limits_fetcher = lambda cfg: {'claude': 30.0, 'codex': 90.0}
    d.clock = lambda: 1000.0 + cfg['budget']['limits_ttl_s'] + past_ttl
    cid = mk(conn, '[ok] limits')
    assert launch(conn, d) == [cid]
    assert newest_run(conn, cid)['vendor'] == vendor


def test_a_failover_round_waits_when_the_other_vendor_was_disabled_meanwhile(world):
    cfg, conn, d, runs = world
    cid = mk(conn, '[ok] failover')
    rid = started(world, cid)
    ended(world, rid, 1, None, 'HTTP 429', provider_failure='http_429')
    [(kind, data)] = handled(conn, d, cid)[1]
    assert (kind, data['from']) == ('provider_failover', runs.run(rid)['vendor'])
    disable(cfg, data['to'])
    allowed, why = heads.allowed_vendors(conn, cfg, 1, {}, d.clock(), tag=None)
    assert allowed == []
    assert journaled(conn, cid, d.launch) == ([], [('budget_wait', {'role': 'worker', 'why': why})])


def test_a_synthesis_without_a_vendor_names_what_keeps_each_from_it(world):
    cfg, conn, d, _ = world
    cid = ready_panel(world, panel_card(conn, cfg))
    disable(cfg, 'claude')
    del cfg['ladder'][1]['codex']
    assert journaled(conn, cid, d.launch) == ([], [('budget_wait', {
        'role': 'worker', 'why': {'claude': 'disabled', 'codex': 'no ladder head at this step'},
        'member': store.SYNTHESIS})])


def test_a_reviewer_of_the_vendor_a_card_is_pinned_to_runs_on_the_ladders_model(world):
    cfg, conn, d, _ = world
    cfg['review_same_vendor_fallback'] = True
    disable(cfg, 'codex')
    pinned = cfg['ladder'][5]['claude']['model']
    cid = in_review(conn, model=pinned, effort='high', cfg=cfg)
    conn.execute("UPDATE runs SET vendor='claude' WHERE card_id=?", (cid,))
    assert launch(conn, d) == [cid]
    run, ladder = newest_run(conn, cid), cfg['ladder'][1]['claude']
    assert (run['role'], run['vendor'], run['model'], run['effort']) == ('reviewer', 'claude', ladder['model'],
                                                                         ladder['effort'])
    assert run['model'] != pinned


# ── a tagged card: only claude has the tag-aware launcher ─────────────────

def test_a_tagged_panel_blocks_naming_the_vendor_of_the_member_without_the_launcher(world):
    cfg, conn, d, _ = world
    cid = panel_card(conn, cfg, tag=TAG)
    assert launch(conn, d) == [cid]
    card = api.card_row(conn, cid)
    assert (card['state'], card['wait_reason'], card['block_reason']) == (
        'blocked', api.WAIT_TAG, f'{heads.no_tag_launcher(TAG)} among worker vendors codex')


def test_a_tagged_card_bound_to_a_vendor_without_the_launcher_blocks_naming_only_it(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] tagged', tag=TAG, assignee='codex', executors=EXECUTORS)
    assert launch(conn, d) == []
    card = api.card_row(conn, cid)
    assert (card['state'], card['block_reason']) == (
        'blocked', f'{heads.no_tag_launcher(TAG)} among worker vendors codex')


def test_a_tagged_review_of_an_executors_work_runs_on_the_vendor_with_the_launcher(world):
    _, conn, d, _ = world
    cid = in_review(conn, tag=TAG)
    assert launch(conn, d) == [cid]
    run = newest_run(conn, cid)
    assert (run['role'], run['vendor']) == ('reviewer', 'claude')


# ── the job and the claim of a head ──────────────────────────────────────

def test_a_vendor_without_a_live_input_setting_gets_a_live_channel(world):
    cfg, conn, d, runs = world
    disable(cfg, 'codex')
    del cfg['vendors']['claude']['live_input']
    cid = mk(conn, '[ok] live')
    launch(conn, d)
    job = runs.job(newest_run(conn, cid)['id'])
    assert job['live_input'] is True
    assert 'stream-json' in job['argv']


def test_a_codex_head_gets_its_workspace_and_a_private_job_in_its_run_directory(world):
    cfg, conn, d, runs = world
    disable(cfg, 'claude')
    cid = mk(conn, '[ok] codex')
    assert launch(conn, d) == [cid]
    run, head = newest_run(conn, cid), cfg['ladder'][1]['codex']
    workspace, run_dir = Path(cfg['workspaces'], cid), Path(run['run_dir'])
    assert run_dir.parent == workspace / '.hive'
    assert (run_dir / 'job.json').stat().st_mode & 0o777 == 0o600
    assert runs.job(run['id'])['argv'] == heads.command(cfg, 'codex', head['model'], head['effort'], workspace,
                                                        run_dir, [])


def test_a_via_head_is_launched_with_the_model_its_via_maps(world, tmp_path):
    cfg, conn, d, runs = world
    install_via(cfg, tmp_path)
    cfg['via'][VIA]['models'][cfg['ladder'][1]['claude']['model']] = 'key-ladder'
    cid = mk(conn, '[ok] via', via=VIA, cfg=cfg)
    launch(conn, d)
    argv = runs.job(newest_run(conn, cid)['id'])['argv']
    assert argv[argv.index('--model') + 1] == 'key-ladder'


def test_a_head_is_isolated_to_its_own_card_under_the_workspaces_root(world):
    cfg, conn, d, runs = world
    cid = mk(conn, '[ok] isolated')
    launch(conn, d)
    assert runs.job(newest_run(conn, cid)['id'])['isolation'] == {
        'root': cfg['workspaces'], 'own': str(Path(cfg['workspaces'], cid))}


def test_a_systemd_head_has_its_unit_stored_before_it_is_spawned(world):
    _, conn, d, runs = world
    d.launcher = 'systemd'
    units = []
    d.spawn = lambda rid, workdir: units.append((rid, runs.run(rid)['unit']))
    cid = mk(conn, '[ok] unit')
    launch(conn, d)
    rid = newest_run(conn, cid)['id']
    assert units == [(rid, f'hive-run-{rid}')]


def test_an_ordinary_head_is_claimed_whole_and_never_as_a_bypass(world):
    cfg, conn, d, _ = world
    disable(cfg, 'codex')
    cid = mk(conn, '[ok] ordinary')
    conn.execute("UPDATE cards SET state='queued' WHERE id=?", (cid,))
    cfg['concurrency'] = 0  # the pool is full before the claim
    rid = d.start_run(api.card_row(conn, cid), {})
    assert claim(conn, cid) == {'run': rid, 'role': 'worker', 'round': 1, 'vendor': 'claude',
                                **cfg['ladder'][1]['claude'], 'admission_class': 'background', 'bypass': None}


@pytest.mark.parametrize('panel', [False, True], ids=['head', 'member'])
def test_a_head_without_a_binary_is_journaled_with_the_missing_paths(world, tmp_path, panel):
    cfg, conn, d, _ = world
    missing = str(tmp_path / 'missing')
    cfg['vendors']['codex']['binary'] = [missing]
    error = f'no head binary among {[missing]}'
    if panel:
        cid = panel_card(conn, cfg)
        [label] = [m['label'] for m in api.get(conn, cid)['panel'] if m['vendor'] == 'codex']
        wait = ('panel_wait', {'member': label, 'reason': error})
    else:
        disable(cfg, 'claude')
        cid = mk(conn, '[ok] no binary')
        wait = ('launch_error', {'vendor': 'codex', 'error': error})
    cards, events = journaled(conn, cid, lambda: launch(conn, d))
    assert cards == [cid] * panel
    assert [e for e in events if e[0] != 'claimed'] == [wait]


# ── the prompt of a reviewer ─────────────────────────────────────────────

def test_a_reviewer_reads_the_workers_report_and_the_gate(world):
    _, conn, d, _ = world
    cid = in_review(conn)
    [gate] = api.get(conn, cid)['gates']
    launch(conn, d)
    assert newest_run(conn, cid)['prompt'] == heads.reviewer_prompt(api.card_row(conn, cid), 1, REPORT, gate) + NO_ROOT


def test_a_reviewer_of_a_round_without_a_worker_or_a_gate_reads_that_there_are_none(world):
    _, conn, d, _ = world
    cid = mk(conn, '[ok] only a review')
    conn.execute("UPDATE cards SET state='review', round=1 WHERE id=?", (cid,))
    launch(conn, d)
    nothing = {'exit_code': None, 'output': ''}
    assert newest_run(conn, cid)['prompt'] == heads.reviewer_prompt(api.card_row(conn, cid), 1, '', nothing) + NO_ROOT


# ── the heads of a panel ─────────────────────────────────────────────────

@pytest.mark.parametrize('feedback,end,why', [
    ('keep the draft', {'error': 'boom'}, 'boom'),
    (None, {}, 'exit 1'),
    (None, {'outcome': None, 'status': 'interrupted'}, 'interrupted'),
], ids=['error', 'outcome', 'status'])
@pytest.mark.parametrize('part', ['member', 'synthesis'])
def test_a_panel_head_run_again_reads_why_the_last_one_failed(world, part, feedback, end, why):
    cfg, conn, d, runs = world
    cid = panel_card(conn, cfg)
    failed = (started if part == 'member' else started_synthesis)(world, cid)
    ended(world, failed, 1, None, **end, handled=1)
    conn.execute('UPDATE cards SET feedback=? WHERE id=?', (feedback, cid))
    card, member = api.card_row(conn, cid), runs.run(failed)['member']
    told = '' if feedback is None else f'{feedback}\n'
    if part == 'member':
        expected = heads.worker_prompt(card, 1, f'{told}Your previous attempt failed: {why}', [],
                                       report_file=f'REPORT-{member}.md')
        expected += f'\n\nPanel member {member}. Work independently; do not read other member directories or reports.'
    else:
        expected = heads.synthesis_prompt(card, 1, d.panel_runs(card, 1),
                                          f'{told}Your previous synthesis failed: {why}')
    assert launch(conn, d) == [cid]
    again = newest_run(conn, cid)
    assert (again['id'] != failed, again['member'], again['round']) == (True, member, 1)
    assert again['prompt'] == expected + NO_ROOT


@pytest.mark.parametrize('meanwhile', ['no-report', 'full-pool', 'cooldown'])
def test_a_synthesis_whose_report_slot_or_vendor_is_gone_at_the_claim_is_not_started(world, monkeypatch, meanwhile):
    cfg, conn, d, _ = world
    cid = ready_panel(world, panel_card(conn, cfg))
    other = mk(conn, '[ok] other')
    cfg['concurrency'] = 1

    def change():
        if meanwhile == 'no-report':
            conn.execute('UPDATE runs SET handled=0 WHERE id=?', (newest_run(conn, cid)['id'],))
        elif meanwhile == 'full-pool':
            running(conn, other, None, None)
        else:
            cool_down(conn, d, *map(heads.cooldown_key, heads.VENDORS))
    before_next_lock(monkeypatch, change)
    assert d.start_run(api.card_row(conn, cid), {}, synthesis=True) is None
    assert newest_run(conn, cid)['member'] != store.SYNTHESIS


def test_an_urgent_panel_runs_its_members_and_synthesis_above_a_full_pool(world):
    cfg, conn, d, _ = world
    cfg['concurrency'] = 1
    started(world, mk(conn, '[ok] ordinary'))
    cid = panel_card(conn, cfg)
    conn.execute('UPDATE cards SET source=? WHERE id=?', (WATCHDOG['source'], cid))
    ready_panel(world, cid)
    assert launch(conn, d) == [cid]
    assert newest_run(conn, cid)['member'] == store.SYNTHESIS


def test_a_panel_of_a_low_step_runs_under_low_weekly_limits(world):
    cfg, conn, d, runs = world
    d.limits_fetcher = lambda cfg: dict.fromkeys(heads.VENDORS, 1.0)
    rid = started_synthesis(world, panel_card(conn, cfg))
    assert runs.run(rid)['status'] == 'running'


@pytest.mark.parametrize('part,launches', [('member', 2), ('synthesis', 1)])
def test_a_cooldown_that_ended_on_the_dispatchers_clock_holds_no_panel_head(world, part, launches):
    cfg, conn, d, _ = world
    clock = d.clock = Clock()
    cid = panel_card(conn, cfg)
    if part == 'synthesis':
        ready_panel(world, cid)
    cool_down(conn, d, *map(heads.cooldown_key, heads.VENDORS))
    assert launch(conn, d) == []
    clock.offset = 3601
    assert launch(conn, d) == [cid] * launches


# ── a card of an external executor ───────────────────────────────────────

LINES = ''.join(f'{n}\n' for n in range(300))


def client_answers(monkeypatch, *answers):
    """The executor's client gives `answers` in turn, an exception by raising it; returns the arguments it is called
    with, a text on its stdin as the last one."""
    calls, answers = [], list(answers)

    def call(cfg, *args, stdin_text=None):
        calls.append(args if stdin_text is None else (*args, stdin_text))
        answer = answers.pop(0)
        if isinstance(answer, Exception):
            raise answer
        return answer
    monkeypatch.setattr(api, 'call_executor', call)
    return calls


def answered(code, stdout='', stderr=''):
    return subprocess.CompletedProcess('send', code, stdout, stderr)


def test_a_sent_card_is_claimed_whole_and_its_client_gets_the_whole_brief(world, monkeypatch):
    cfg, conn, d, _ = world
    cid = dots_card(conn, cfg)
    conn.execute("UPDATE cards SET feedback='the totals are wrong', retry_at=1 WHERE id=?", (cid,))
    calls = client_answers(monkeypatch, answered(0, 'job-1\n'))
    cards, events = journaled(conn, cid, lambda: launch(conn, d))
    card, run = api.card_row(conn, cid), newest_run(conn, cid)
    brief = (f"{heads.card_text(card)}\n\n## Previous round failed. Fix this:\nthe totals are wrong\n\n"
             f"{cfg['texts']['report_request']}")
    assert (calls, run['prompt']) == ([('dots', 'send', brief)], brief)
    assert Path(run['run_dir']).parent == Path(cfg['workspaces'], cid, '.hive')
    assert (cards, card['state'], card['round'], card['retry_at']) == ([cid], 'running', 1, None)
    assert (run['status'], run['job']) == ('running', 'job-1')
    assert events == [
        ('claimed', {'run': run['id'], 'role': 'worker', 'round': 1, 'executor': 'dots',
                     'admission_class': 'background'}),
        ('external_sent', {'run': run['id'], 'executor': 'dots', 'job': 'job-1'})]


def test_an_external_card_that_changed_since_it_was_read_is_not_sent(world, monkeypatch):
    cfg, conn, d, _ = world
    calls = client_answers(monkeypatch)
    cid = dots_card(conn, cfg)
    conn.execute("UPDATE cards SET state='queued' WHERE id=?", (cid,))
    read = api.card_row(conn, cid)
    conn.execute('UPDATE cards SET version=version+1 WHERE id=?', (cid,))
    assert d.send_external(read) is None
    assert (calls, api.get(conn, cid)['runs'], api.card_row(conn, cid)['state']) == ([], [], 'queued')


@pytest.mark.parametrize('answer,end', [
    (subprocess.TimeoutExpired('dots', 30),
     ('crashed', None, dispatcher.SEND_UNKNOWN, 'send outcome unknown: dots send timed out')),
    (PermissionError(13, 'Permission denied'),
     ('failed_launch', None, 'failed_launch', 'PermissionError: [Errno 13] Permission denied')),
    (answered(1, stderr=LINES), ('failed_launch', 1, 'failed_launch', f'dots send exit 1: {LINES[-500:]}')),
    (answered(1, stdout=LINES), ('failed_launch', 1, 'failed_launch', f'dots send exit 1: {LINES[-500:]}')),
    (answered(0), ('crashed', 0, dispatcher.SEND_UNKNOWN,
                   "send outcome unknown: dots send printed no job id: ''")),
    (answered(0, LINES), ('crashed', 0, dispatcher.SEND_UNKNOWN,
                          f'send outcome unknown: dots send printed no job id: {LINES[-200:]!r}')),
], ids=['timeout', 'no-client', 'stderr', 'stdout', 'no-job', 'many-words'])
def test_a_send_that_names_no_job_ends_its_run_saying_what_is_known(world, monkeypatch, answer, end):
    cfg, conn, d, _ = world
    d.clock = lambda: 1000.0
    client_answers(monkeypatch, answer)
    cid = dots_card(conn, cfg)
    assert launch(conn, d) == [cid]
    run = newest_run(conn, cid)
    assert (run['status'], run['exit_code'], run['outcome'], run['error']) == end
    assert (run['ended_at'], run['job']) == (1000.0, None)


def test_a_refused_send_at_the_end_of_a_cooldown_requeues_the_card_and_opens_the_next_one(world, monkeypatch):
    cfg, conn, d, _ = world
    d.clock = lambda: 1000.0
    store.meta_set(conn, 'executor_cooldown:dots', {'until': 1000.0, 'reason': 'auth'})
    client_answers(monkeypatch, answered(3, stderr=LINES))
    cid = dots_card(conn, cfg)
    cards, events = journaled(conn, cid, lambda: launch(conn, d))
    card, run = api.card_row(conn, cid), newest_run(conn, cid)
    error = f'dots send exit 3: {LINES[-500:]}'
    assert (cards, card['state'], card['round']) == ([cid], 'queued', 0)
    assert (run['status'], run['exit_code'], run['outcome'], run['error'], run['handled']) == (
        'failed_launch', 3, 'auth', error, 1)
    assert (run['ended_at'], run['duration_s']) == (1000.0, 0.0)
    assert events[1:] == [
        ('external_unsent', {'run': run['id'], 'executor': 'dots', 'error': error}),
        ('executor_cooldown', {'executor': 'dots', 'run': run['id'], 'reason': 'auth', 'until': 1300.0})]
    assert store.meta_get(conn, 'executor_cooldown:dots')[0] == {'until': 1300.0, 'reason': 'auth'}


def test_a_failed_send_is_tried_again_on_the_executor_and_not_on_a_head(world, monkeypatch):
    cfg, conn, d, _ = world
    client_answers(monkeypatch, answered(1, stderr='connection reset'), answered(0, 'job-2\n'))
    cid = dots_card(conn, cfg, on_unavailable='fallback')
    assert launch(conn, d) == [cid]
    d.advance()
    assert launch(conn, d) == [cid]
    assert [(r['round'], r['vendor'], r['job']) for r in api.get(conn, cid)['runs']] == [(1, 'dots', None),
                                                                                       (2, 'dots', 'job-2')]



def test_a_head_round_an_executors_refusal_started_stays_on_a_head_after_a_failover(world):
    cfg, conn, d, runs = world
    cfg['executors']['dots']['max_parallel'] = 0
    cid = dots_card(conn, cfg, on_unavailable='fallback')
    first = started(world, cid)
    ended(world, first, 1, None, 'HTTP 429', provider_failure='http_429')
    assert [kind for kind, _ in handled(conn, d, cid)[1]] == ['provider_failover']
    cfg['executors']['dots']['max_parallel'] = 2
    assert launch(conn, d) == [cid]
    run = newest_run(conn, cid)
    assert run['vendor'] == heads.OTHER[runs.run(first)['vendor']]
    assert events_of(conn, cid, 'executor_fallback')[-1]['data'] == {
        'run': run['id'], 'round': 1, 'executor': 'dots', 'vendor': run['vendor'], 'model': run['model'],
        'reason': 'head round 1 continues after provider failure http_429'}
