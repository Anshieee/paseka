"""Worktree rotation: clean, pushed checkouts (nested too), untracked build output and the workspaces of quiet
series runs of old final cards go away, in bounded batches from a cursor; everything else stays."""
from datetime import datetime
import importlib.util
import json
from pathlib import Path
import re
import subprocess
from zoneinfo import ZoneInfo

import pytest
from hive import store

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location('rotation', ROOT / 'scripts' / 'hive_worktree_rotation.py')
rotation = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rotation)

TZ = 'UTC'
NOON = datetime(2026, 11, 16, 12, 0, tzinfo=ZoneInfo(TZ)).timestamp()
OLD = NOON - 7 * 3600
DAY_OLD = NOON - 30 * 3600


def run(*args, cwd=None):
    subprocess.run(['git', *args], cwd=cwd, check=True, capture_output=True,
                   env={'GIT_AUTHOR_NAME': 't', 'GIT_AUTHOR_EMAIL': 't@t', 'GIT_COMMITTER_NAME': 't',
                        'GIT_COMMITTER_EMAIL': 't@t', 'HOME': str(cwd or '/tmp'), 'PATH': '/usr/bin:/bin'})


@pytest.fixture
def world(tmp_path):
    remote = tmp_path / 'remote.git'
    run('init', '-q', '--bare', '-b', 'main', str(remote))
    seed = tmp_path / 'seed'
    run('clone', '-q', str(remote), str(seed))
    (seed / 'a').write_text('a')
    run('add', 'a', cwd=seed)
    run('commit', '-qm', 'a', cwd=seed)
    run('push', '-q', 'origin', 'HEAD:main', cwd=seed)
    cards = tmp_path / 'cards'
    cards.mkdir()
    db = tmp_path / 'hive.db'
    conn = store.connect(db)

    def card(cid, state='done', finished=OLD, wait=None, cls='system', visible=0, result=None, report=None,
             mkdir=True):
        final = state in ('done', 'cancelled') or (state == 'blocked' and wait is None)
        conn.execute("""INSERT INTO cards(id,title,goal,acceptance,step,source,created_by,state,wait_reason,created_at,
                        updated_at,finished_at,card_class,owner_visible,result) VALUES(?,?,'g','true',1,'test','test',
                        ?,?,?,?,?,?,?,?)""",
                     (cid, cid, state, wait, finished - 60, finished, finished if final else None, cls, visible, result))
        if report is not None:
            conn.execute("""INSERT INTO runs(card_id,round,role,vendor,model,effort,step,prompt,status,started_at,
                            report) VALUES(?,1,'worker','script','m','e',1,'','exited',?,?)""", (cid, finished - 60, report))
        if mkdir:
            (cards / cid).mkdir()
            (cards / cid / 'CLAUDE.md').write_text('context')
        return cards / cid

    def clone(cid, name='repo', **kw):
        base = cards / cid if (cards / cid).exists() else card(cid, **kw)
        path = base / name
        path.parent.mkdir(parents=True, exist_ok=True)
        run('clone', '-q', str(remote), str(path))
        return path

    def worktree(cid, branch, name='repo', **kw):
        base = cards / cid if (cards / cid).exists() else card(cid, **kw)
        path = base / name
        path.parent.mkdir(parents=True, exist_ok=True)
        run('worktree', 'add', '-q', '-b', branch, str(path), 'origin/main', cwd=seed)
        return path

    yield {'tmp': tmp_path, 'db': db, 'conn': conn, 'cards': cards, 'seed': seed, 'card': card, 'clone': clone,
           'worktree': worktree, 'log': tmp_path / 'reports' / 'rot.jsonl'}
    conn.close()


def rotate(w, apply=True, now=NOON, **kw):
    return rotation.rotate(w['db'], w['cards'], w['log'], TZ, apply=apply, now=now, **kw)


def paths(items):
    return {Path(i['path']) for i in items}


def test_removes_clean_pushed_checkouts_and_keeps_the_rest(world):
    w = world
    pushed_wt = w['worktree']('h_wt', 'b1')
    dirty_wt = w['worktree']('h_dirty', 'b2')
    (dirty_wt / 'a').write_text('changed')
    unpushed_wt = w['worktree']('h_unpushed', 'b3')
    (unpushed_wt / 'b').write_text('b')
    run('add', 'b', cwd=unpushed_wt)
    run('commit', '-qm', 'b', cwd=unpushed_wt)
    untracked = w['clone']('h_untracked')
    (untracked / 'new').write_text('x')
    clean = w['clone']('h_clone')
    young = w['clone']('h_young', finished=NOON - 3600)
    running = w['clone']('h_running', state='running')
    waiting = w['clone']('h_waiting', state='blocked', wait=json.dumps('dependency'))
    final_blocked = w['clone']('h_failed', state='blocked')

    res = rotate(w)

    gone = paths(res['removed'])
    assert gone == {pushed_wt, clean, final_blocked}
    for p in gone:
        assert not p.exists()
    for p in (dirty_wt, unpushed_wt, untracked, young, running, waiting):
        assert p.exists()
    listed = subprocess.run(['git', 'worktree', 'list'], cwd=w['seed'], capture_output=True, text=True).stdout
    assert str(pushed_wt) not in listed and str(dirty_wt) in listed
    reasons = {Path(i['path']).parent.name: i['reason'] for i in res['skipped']}
    assert 'dirty' in reasons['h_dirty'] and 'not on any remote' in reasons['h_unpushed']
    assert 'dirty' in reasons['h_untracked']
    log = [json.loads(l) for l in w['log'].read_text().splitlines()]
    assert {l['action'] for l in log} == {'removed', 'skipped'} and len(log) == 6


def test_clone_with_unpushed_branch_stash_or_lent_objects_is_kept(world):
    w = world
    branchy = w['clone']('h_branch')
    run('checkout', '-qb', 'side', cwd=branchy)
    (branchy / 'c').write_text('c')
    run('add', 'c', cwd=branchy)
    run('commit', '-qm', 'c', cwd=branchy)
    run('checkout', '-q', 'main', cwd=branchy)
    stashed = w['clone']('h_stash')
    (stashed / 'a').write_text('stash me')
    run('stash', '-q', cwd=stashed)
    lender = w['clone']('h_lender')
    borrower = w['card']('h_borrower', state='running') / 'work' / 'repo'
    run('clone', '-q', '--reference', str(lender), str(w['tmp'] / 'remote.git'), str(borrower))

    res = rotate(w)

    assert not res['removed']
    reasons = {Path(i['path']).parent.name: i['reason'] for i in res['skipped']}
    assert 'local branch' in reasons['h_branch']
    assert 'stash' in reasons['h_stash']
    assert 'alternates' in reasons['h_lender']
    assert lender.exists() and borrower.exists()


def test_a_clone_whose_alternates_name_a_missing_dir_is_skipped_with_its_own_reason(tmp_path):
    """Its lender is gone (removed by hand or before lenders were kept): git cannot read its objects, so it is
    neither verified as pushed nor removed, and the reason says why."""
    clone = tmp_path / 'cards' / 'h_borrower' / 'repo'
    run('init', '-q', '-b', 'main', str(clone))
    (clone / 'a').write_text('a')
    run('add', 'a', cwd=clone)
    run('commit', '-qm', 'a', cwd=clone)
    run('remote', 'add', 'origin', str(tmp_path / 'remote.git'), cwd=clone)
    gone = tmp_path / 'cards' / 'h_lender' / 'repo' / '.git' / 'objects'
    (clone / '.git' / 'objects' / 'info' / 'alternates').write_text(f'{gone}\n')
    with pytest.raises(rotation.Skip, match=f'^dangling alternates: {re.escape(str(gone))}$'):
        rotation.inspect(clone)


def test_clone_hosting_a_worktree_goes_only_after_the_worktree(world):
    w = world
    host = w['clone']('h_host')
    guest = w['card']('h_guest') / 'repo'
    run('worktree', 'add', '-q', '-b', 'g', str(guest), 'origin/main', cwd=host)
    keep = w['card']('h_keep') / 'repo'
    host2 = w['clone']('h_host2')
    run('worktree', 'add', '-q', '-b', 'k', str(keep), 'origin/main', cwd=host2)
    (keep / 'a').write_text('dirty')

    res = rotate(w)

    assert paths(res['removed']) == {guest, host}
    assert host2.exists() and keep.exists()
    assert 'other worktree' in next(i['reason'] for i in res['skipped'] if Path(i['path']) == host2)


def test_dry_run_and_backup_window_touch_nothing(world):
    w = world
    clean = w['clone']('h_clone')
    (w['cards'] / 'h_clone' / 'node_modules').mkdir()
    res = rotate(w, apply=False)
    assert [i['action'] for i in res['removed']] == ['would-remove'] and clean.exists()
    assert [i['action'] for i in res['build_removed']] == ['would-remove']
    assert (w['cards'] / 'h_clone' / 'node_modules').exists()
    assert not rotation.state_path(w['log']).exists()
    night = datetime(2026, 11, 17, 3, 30, tzinfo=ZoneInfo(TZ)).timestamp()
    res = rotate(w, now=night)
    assert res['skipped_window'] and clean.exists()
    assert not rotation.state_path(w['log']).exists()
    assert rotation.in_window(datetime(2026, 11, 17, 4, 59, tzinfo=ZoneInfo(TZ)).timestamp(), TZ)
    assert not rotation.in_window(datetime(2026, 11, 17, 5, 0, tzinfo=ZoneInfo(TZ)).timestamp(), TZ)


def test_quiet_series_runs_lose_their_workspace_and_keep_their_report(world):
    w = world
    run_kw = dict(cls='series_run', finished=DAY_OLD)
    quiet = w['card']('h_quiet', report='RESULT: done nothing new', **run_kw)
    (quiet / '.hive' / 'script-1').mkdir(parents=True)
    (quiet / '.hive' / 'script-1' / 'stdout.log').write_text('out')
    cancelled = w['card']('h_cancelled', state='cancelled', **run_kw)
    news = w['card']('h_news', report='RESULT: done [NEWS] a new release', **run_kw)
    news_result = w['card']('h_news_result', result='done [NEWS] found one', **run_kw)
    stopped = w['card']('h_stopped', report='RESULT: done [SERIES-STOPPED] the source is gone', **run_kw)
    young = w['card']('h_young', cls='series_run', finished=NOON - 10 * 3600, report='RESULT: done')
    visible = w['card']('h_visible', visible=1, report='RESULT: done', **run_kw)
    failed = w['card']('h_failed', state='blocked', **run_kw)
    owner = w['card']('h_owner', cls='owner_task', finished=DAY_OLD, report='RESULT: done')
    with_repo = w['card']('h_repo', report='RESULT: done', **run_kw)
    w['clone']('h_repo', name='work/repo')
    (with_repo / 'work' / 'repo' / 'a').write_text('dirty')

    res = rotate(w)

    assert paths(res['workspaces_removed']) == {quiet, cancelled}
    assert not quiet.exists() and not cancelled.exists()
    for kept in (news, news_result, stopped, young, visible, failed, owner, with_repo):
        assert kept.exists(), kept
    reasons = {Path(i['path']).name: i['reason'] for i in res['workspaces_skipped']}
    assert reasons['h_news'] == 'not a quiet run: [NEWS] in a report'
    assert reasons['h_news_result'] == 'not a quiet run: [NEWS] in its result'
    assert reasons['h_stopped'] == 'not a quiet run: [SERIES-STOPPED] in a report'
    assert reasons['h_repo'].startswith('holds a git checkout')
    assert set(reasons) == {'h_news', 'h_news_result', 'h_stopped', 'h_repo'}
    report = w['conn'].execute("SELECT report FROM runs WHERE card_id='h_quiet'").fetchone()[0]
    assert report == 'RESULT: done nothing new'
    log = [json.loads(l) for l in w['log'].read_text().splitlines()]
    assert {(l['card'], l['action']) for l in log if l['what'] == 'workspace'} >= {('h_quiet', 'removed'),
                                                                                    ('h_news', 'skipped')}


def test_series_age_is_a_knob(world):
    w = world
    young = w['card']('h_young', cls='series_run', finished=NOON - 10 * 3600, report='RESULT: done')
    res = rotate(w, series_age_hours=8)
    assert paths(res['workspaces_removed']) == {young} and not young.exists()


def test_nested_checkouts_and_build_output(world):
    w = world
    nested = w['clone']('h_nested', name='work/repo')
    member = w['worktree']('h_nested', 'm1', name='members/r1/alpha/repo')
    (w['cards'] / 'h_nested' / 'node_modules' / 'pkg').mkdir(parents=True)
    (w['cards'] / 'h_nested' / 'members' / 'r1' / 'alpha' / '.venv').mkdir()
    dirty = w['clone']('h_dirty', name='work/repo')
    (dirty / 'a').write_text('changed')
    (dirty / 'target' / 'debug').mkdir(parents=True)
    (dirty / 'target' / 'debug' / 'bin').write_text('build output')
    (dirty / 'venv').mkdir()
    (dirty / 'venv' / 'kept.txt').write_text('tracked')
    run('add', 'venv/kept.txt', cwd=dirty)
    too_deep = w['clone']('h_deep', name='a/b/c/d/e/repo')

    res = rotate(w)

    assert paths(res['removed']) == {nested, member}
    assert not nested.exists() and not member.exists()
    assert paths(res['build_removed']) == {w['cards'] / 'h_nested' / 'node_modules', dirty / 'target',
                                           w['cards'] / 'h_nested' / 'members' / 'r1' / 'alpha' / '.venv'}
    assert not (dirty / 'target').exists() and dirty.exists() and (dirty / 'a').read_text() == 'changed'
    assert (dirty / 'venv' / 'kept.txt').exists()
    assert {Path(i['path']): i['reason'] for i in res['build_skipped']} == {dirty / 'venv': 'git tracks files in it'}
    assert 'dirty' in next(i['reason'] for i in res['skipped'] if Path(i['path']) == dirty)
    assert too_deep.exists() and too_deep not in paths(res['skipped'])


def test_a_symlink_is_never_followed(world):
    w = world
    outside = w['tmp'] / 'outside'
    run('clone', '-q', str(w['tmp'] / 'remote.git'), str(outside / 'repo'))
    (outside / 'target').mkdir()
    (outside / 'node_modules').mkdir()
    linked = w['card']('h_links', cls='series_run', finished=DAY_OLD, report='RESULT: done')
    (linked / 'work').symlink_to(outside)
    (linked / 'target').symlink_to(outside / 'target')
    w['card']('h_ws_link', cls='series_run', finished=DAY_OLD, report='RESULT: done', mkdir=False)
    (w['cards'] / 'h_ws_link').symlink_to(outside)

    res = rotate(w)

    assert (outside / 'repo' / '.git').exists() and (outside / 'target').is_dir()
    assert (outside / 'node_modules').is_dir() and outside.is_dir()
    assert not res['removed'] and not res['build_removed']
    # The workspace with links in it goes; its links go with it, never what they point at.
    assert paths(res['workspaces_removed']) == {linked}
    assert (w['cards'] / 'h_ws_link').is_symlink()
    assert {i['reason'] for i in res['items'] if i['card'] == 'h_ws_link'} == {'workspace is a symlink'}


def test_the_cursor_makes_the_next_run_skip_processed_cards(world):
    w = world
    for n in range(5):
        w['card'](f'h_run{n}', cls='series_run', finished=DAY_OLD + n, report='RESULT: done')
    first = w['card']('h_first', finished=DAY_OLD - 10)
    (first / 'target').mkdir()

    res = rotate(w, batch_size=3)
    assert res['cards'] == 3 and res['series_runs'] == 3 and res['more'] is True
    assert {Path(i['path']).name for i in res['workspaces_removed']} == {'h_run0', 'h_run1', 'h_run2'}
    state = json.loads(rotation.state_path(w['log']).read_text())
    assert state['series_runs'] == [DAY_OLD + 2, 'h_run2'] and state['cards'] == [DAY_OLD + 1, 'h_run1']

    (first / 'target').mkdir()  # made again after its card was processed: not looked at again
    res = rotate(w, batch_size=3)
    assert {Path(i['path']).name for i in res['workspaces_removed']} == {'h_run3', 'h_run4'}
    assert not res['build_removed'] and (first / 'target').exists()
    res = rotate(w, batch_size=3)
    assert res['cards'] == 0 and res['series_runs'] == 0 and not res['items'] and res['more'] is False

    res = rotate(w, batch_size=3, reset_cursor=True)
    assert paths(res['build_removed']) == {first / 'target'}


def test_a_run_past_its_time_takes_no_card_and_keeps_the_cursor(world):
    w = world
    quiet = w['card']('h_quiet', cls='series_run', finished=DAY_OLD, report='RESULT: done')
    res = rotate(w, max_seconds=0)
    assert res['deadline_hit'] and quiet.exists() and not res['items']
    assert json.loads(rotation.state_path(w['log']).read_text()) == {'cards': rotation.START,
                                                                      'series_runs': rotation.START}
    res = rotate(w)
    assert paths(res['workspaces_removed']) == {quiet}


def test_batches_are_index_ranges(world):
    conn = world['conn']
    for sql in (rotation.CARDS_SQL, rotation.SERIES_SQL):
        plan = ' | '.join(r[3] for r in conn.execute('EXPLAIN QUERY PLAN ' + sql, (0, 1, 0, '', 10)))
        assert 'cards_finished' in plan and not re.search(r'SCAN cards( \||$)', plan) and 'TEMP B-TREE' not in plan, plan


def test_cli_prints_the_summary(world, capsys, monkeypatch):
    w = world
    monkeypatch.setattr(rotation.time, 'time', lambda: NOON)
    w['card']('h_quiet', cls='series_run', finished=NOON - 2 * 86400, report='RESULT: done')
    argv = ['--db', str(w['db']), '--cards', str(w['cards']), '--log', str(w['log']), '--tz', TZ, '--batch', '5']
    assert rotation.main(argv) == 0
    out = json.loads(capsys.readouterr().out)
    assert out['apply'] is False and out['workspaces_removed'] == 1 and (w['cards'] / 'h_quiet').exists()
    assert {'cards', 'series_runs', 'removed', 'skipped', 'build_removed', 'build_skipped', 'workspaces_skipped',
            'more', 'deadline_hit', 'freed_bytes', 'elapsed_s', 'cursor', 'skip_reasons'} <= set(out)
    assert rotation.main(argv + ['--apply']) == 0
    out = json.loads(capsys.readouterr().out)
    assert out['apply'] is True and out['workspaces_removed'] == 1 and not (w['cards'] / 'h_quiet').exists()
