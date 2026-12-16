"""Heads run with no_new_privs under a Landlock ruleset that refuses listing other cards ([head_isolation]); a
privileged card's heads run without either."""
import json
import shutil
from pathlib import Path

import pytest
from test_hive import env, hive_cli, mk, run_until  # noqa: F401
from hive import api, heads, isolate, store

SIBLING = 'h_00005b1b'


def probe_head(cfg, tmp_path):
    """Make both vendors run a head that records in probe.json what it may list, read and gain, then finishes its
    card; a sibling card directory holds a report for it to find."""
    root = Path(cfg['workspaces'])
    sibling = root / SIBLING
    sibling.mkdir(parents=True)
    (sibling / 'REPORT.md').write_text('sibling report\n')
    script = tmp_path / 'bin' / 'probehead'
    script.write_text(f"""#!/bin/sh
cat >/dev/null
status() {{ "$@" >/dev/null 2>&1; echo $?; }}
sudo_err=$(command -v sudo >/dev/null && sudo -n true 2>&1)
cat > probe.json <<EOF
{{"nnp": "$(awk '/^NoNewPrivs:/ {{print $2}}' /proc/self/status)",
 "own": $(status ls .), "sibling": $(status ls {sibling}), "grep": $(status grep -rq sibling {root}),
 "read": "$(cat {sibling}/REPORT.md)", "sudo": "$(echo $sudo_err | tr -d '"')"}}
EOF
echo 42 > out.txt
echo done > REPORT.md
""")
    script.chmod(0o755)
    for vendor in heads.VENDORS:
        cfg['vendors'][vendor]['binary'] = [str(script)]


def probed(cfg, cid):
    return json.loads((Path(cfg['workspaces']) / cid / 'probe.json').read_text())


def test_an_isolated_head_lists_its_own_card_but_neither_a_sibling_nor_the_root(env, tmp_path):
    cfg, conn, d = env
    probe_head(cfg, tmp_path)
    cid = mk(conn, 'isolated head')
    assert run_until(d, conn, cid) == 'done'
    seen = probed(cfg, cid)
    assert (seen['own'], seen['sibling'], seen['grep']) == (0, 2, 2)
    assert seen['read'] == 'sibling report'
    [run] = api.get(conn, cid)['runs']
    assert run['prompt'].endswith(heads.NO_ROOT_NOTE)
    assert 'privileged_head' not in [e['kind'] for e in api.get(conn, cid)['events']]


def test_an_isolated_heads_sudo_fails_for_no_new_privileges(env, tmp_path):
    cfg, conn, d = env
    probe_head(cfg, tmp_path)
    cid = mk(conn, 'no root')
    assert run_until(d, conn, cid) == 'done'
    seen = probed(cfg, cid)
    assert seen['nnp'] == '1'
    if shutil.which('sudo', path='/usr/local/bin:/usr/bin:/bin'):
        assert 'no new privileges' in seen['sudo']


def test_a_privileged_cards_head_runs_without_no_new_privs_and_lists_a_sibling(env, tmp_path):
    cfg, conn, d = env
    probe_head(cfg, tmp_path)
    cid = mk(conn, 'needs root', privileged=True)
    assert run_until(d, conn, cid) == 'done'
    seen = probed(cfg, cid)
    assert (seen['nnp'], seen['own'], seen['sibling'], seen['grep']) == ('0', 0, 0, 0)
    card = api.get(conn, cid)
    [run] = card['runs']
    assert heads.NO_ROOT_NOTE not in run['prompt']
    assert [e['data'] for e in card['events'] if e['kind'] == 'privileged_head'] == [{'run': run['id']}]


def test_isolation_off_runs_heads_like_a_privileged_card_without_the_journal(env, tmp_path):
    cfg, conn, d = env
    cfg['head_isolation']['enabled'] = False
    probe_head(cfg, tmp_path)
    cid = mk(conn, 'open head')
    assert run_until(d, conn, cid) == 'done'
    assert (probed(cfg, cid)['nnp'], probed(cfg, cid)['sibling']) == ('0', 0)
    card = api.get(conn, cid)
    assert heads.NO_ROOT_NOTE not in card['runs'][0]['prompt']
    assert 'privileged_head' not in [e['kind'] for e in card['events']]


@pytest.mark.parametrize('creator', ['owner', 'secretary'])
def test_the_owner_or_the_secretary_creates_a_privileged_card_the_board_shows(env, creator):
    cfg, conn, _ = env
    cid, _ = api.create(conn, title='root work', goal='g', acceptance='true', step=1, source='system:test',
                        created_by=creator, privileged=True, cfg=cfg)
    plain = mk(conn, 'plain')
    board = {e['id']: e for column in api.board(conn, 2_000_000_000.0)['columns'].values() for e in column}
    assert (board[cid]['privileged'], board[plain]['privileged']) == (1, 0)


@pytest.mark.parametrize('creator', ['cron:backup', 'watch:prs', 'system', 'steward'])
def test_another_creator_cannot_set_privileged(env, creator):
    cfg, conn, _ = env
    with pytest.raises(api.CardError, match="privileged is set only by the secretary or owner, not '"):
        api.create(conn, title='root work', goal='g', acceptance='true', step=1, source='system:test',
                   created_by=creator, privileged=True, cfg=cfg)
    assert conn.execute('SELECT count(*) FROM cards').fetchone()[0] == 0


def test_create_cli_passes_privileged_and_refuses_it_from_a_cron(env, monkeypatch, capsys):
    cfg, conn, _ = env
    argv = ['create', '--title', 'root work', '--goal', 'g', '--acceptance', 'true', '--step', '1',
            '--source', 'system:test', '--privileged']
    assert hive_cli(monkeypatch, cfg, *argv, '--created-by', 'cron:nightly') == 2
    assert 'card rejected: privileged is set only by the secretary or owner' in capsys.readouterr().err
    assert hive_cli(monkeypatch, cfg, *argv, '--created-by', 'secretary') == 0
    cid = capsys.readouterr().out.split()[0]
    assert api.get(conn, cid)['privileged'] == 1


def test_privileged_needs_a_card_run_by_heads(env):
    cfg, conn, _ = env
    with pytest.raises(api.CardError, match='privileged applies only to a card run by heads'):
        api.create(conn, title='r', goal='g', step=1, source='system:test', created_by='secretary', privileged=True,
                   reminder='stretch', not_before=2_000_000_000.0, cfg=cfg)
    with pytest.raises(api.CardError, match='privileged must be a boolean'):
        api.create(conn, title='r', goal='g', acceptance='true', step=1, source='system:test', created_by='secretary',
                   privileged='yes', cfg=cfg)


def isolation_config(cfg, tmp_path, monkeypatch, extra=''):
    """The test config with `extra` appended, as HIVE_CONFIG."""
    path = tmp_path / 'isolation.toml'
    path.write_text(Path(cfg['_path']).read_text() + extra)
    monkeypatch.setenv('HIVE_CONFIG', str(path))
    return path


def no_landlock():
    raise isolate.Unavailable('the kernel has no Landlock (synthetic)')


@pytest.mark.parametrize('command', [('tick',), ('daemon', '--interval', '0')])
def test_without_landlock_the_dispatcher_exits_before_any_claim(env, tmp_path, monkeypatch, capsys, command):
    cfg, conn, _ = env
    isolation_config(cfg, tmp_path, monkeypatch)
    monkeypatch.setattr(isolate, 'probe', no_landlock)
    cid = mk(conn, '[ok] never claimed')
    before = api.get(conn, cid)
    assert hive_cli(monkeypatch, cfg, *command) == 1
    [line] = capsys.readouterr().err.splitlines()
    assert 'the kernel has no Landlock (synthetic)' in line and '[head_isolation] enabled = false' in line
    card = api.get(conn, cid)
    assert (card['state'], card['version'], card['runs']) == (before['state'], before['version'], [])


def test_with_isolation_off_tick_starts_without_the_probe(env, tmp_path, monkeypatch):
    cfg, _, _ = env
    isolation_config(cfg, tmp_path, monkeypatch, '\n[head_isolation]\nenabled = false\n')
    monkeypatch.setattr(isolate, 'probe', no_landlock)
    assert hive_cli(monkeypatch, cfg, 'tick') == 0


def test_this_host_has_landlock():
    """The heads of every other test here run isolated; a host without Landlock fails here, never skips."""
    assert isolate.probe() >= 1


@pytest.mark.parametrize('extra, match', [
    ('[head_isolation]\nenabled = "yes"\n', 'head_isolation.enabled must be true or false'),
    ('[head_isolation]\nenabled = true\nroots = []\n', 'head_isolation: unknown keys roots'),
])
def test_head_isolation_section_is_checked_at_load(env, tmp_path, monkeypatch, extra, match):
    cfg, _, _ = env
    with pytest.raises(ValueError, match=match):
        store.load_config(isolation_config(cfg, tmp_path, monkeypatch, '\n' + extra))


def test_head_isolation_is_on_by_default(env):
    cfg, _, _ = env
    assert store.load_config(cfg['_path'])['head_isolation'] == {'enabled': True}
