"""A systemd head unit sees only its own card's workspace under the workspaces root ([head_isolation])."""
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest
from test_hive import env, hive_cli, mk, panel_card  # noqa: F401
from hive import api, dispatcher, store

FAKE_SOURCE = Path(__file__).resolve().parent / 'fake_source.py'
NAMESPACE = ('TemporaryFileSystem=', 'BindPaths=')


def fake_systemd_run(tmp_path, monkeypatch, exit_code=0, output=None):
    """Put a `systemd-run` first on PATH that records each argv in <dir>/calls.jsonl and exits with exit_code."""
    root = tmp_path / 'systemd-run'
    (root / 'bin').mkdir(parents=True)
    wrapper = root / 'bin' / 'systemd-run'
    wrapper.write_text(f'#!/bin/sh\nexec {sys.executable} {FAKE_SOURCE} {root} "$@"\n')
    wrapper.chmod(0o755)
    (root / 'exit').write_text(str(exit_code))
    if output is not None:
        (root / 'stdout').write_text(output)
    monkeypatch.setenv('PATH', f"{root / 'bin'}:{os.environ['PATH']}")
    return root


def calls(root):
    path = root / 'calls.jsonl'
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


def namespace(argv):
    return [a for a in argv[:argv.index('--')] if a.startswith(NAMESPACE)]


def systemd_config(cfg, tmp_path, monkeypatch, extra=''):
    """The test config with the systemd launcher (and `extra` appended), as HIVE_CONFIG."""
    path = tmp_path / 'systemd.toml'
    path.write_text(Path(cfg['_path']).read_text().replace('launcher = "popen"', 'launcher = "systemd"') + extra)
    monkeypatch.setenv('HIVE_CONFIG', str(path))
    return path


def test_systemd_head_masks_the_workspaces_root_and_binds_only_its_card(env, tmp_path, monkeypatch):
    cfg, conn, d = env
    fake = fake_systemd_run(tmp_path, monkeypatch)
    d.launcher = 'systemd'
    cid = mk(conn, '[ok] isolated head')
    d.tick()
    [argv] = calls(fake)
    root = Path(cfg['workspaces'])
    assert namespace(argv) == [f'TemporaryFileSystem={root}', f'BindPaths={root / cid}']
    assert all(argv[argv.index(a) - 1] == '-p' for a in namespace(argv))
    assert api.get(conn, cid)['state'] == 'running'


def test_panel_member_run_binds_the_card_directory_holding_members(env, tmp_path, monkeypatch):
    cfg, conn, d = env
    fake = fake_systemd_run(tmp_path, monkeypatch)
    d.launcher = 'systemd'
    cid = panel_card(conn, cfg)
    d.tick()
    launched = calls(fake)
    assert launched
    root = Path(cfg['workspaces'])
    for argv in launched:
        cwd = next(a for a in argv if a.startswith('--working-directory='))
        assert Path(cwd.split('=', 1)[1]).parent.parent == root / cid / 'members'
        assert namespace(argv) == [f'TemporaryFileSystem={root}', f'BindPaths={root / cid}']


def test_card_workdir_under_the_root_elsewhere_is_bound_too(env):
    cfg, _, d = env
    root = Path(cfg['workspaces'])
    own = [f'TemporaryFileSystem={root}', f'BindPaths={root / "h_0a"}']
    assert d.head_isolation('h_0a', str(root / 'moved' / 'h_0a'))[1::2] == own + [f'BindPaths=-{root / "moved" / "h_0a"}']
    for same in (None, str(root / 'h_0a'), str(root / 'h_0a' / 'sub'), str(root.parent / 'elsewhere')):
        assert d.head_isolation('h_0a', same)[1::2] == own


def test_disabled_isolation_adds_no_namespace_property_and_no_probe(env, tmp_path, monkeypatch):
    cfg, conn, _ = env
    fake = fake_systemd_run(tmp_path, monkeypatch)
    systemd_config(cfg, tmp_path, monkeypatch, '\n[head_isolation]\nenabled = false\n')
    mk(conn, '[ok] open head')
    assert hive_cli(monkeypatch, cfg, 'tick') == 0
    [argv] = calls(fake)
    assert '--wait' not in argv and namespace(argv) == []


def test_tick_probes_isolation_once_before_the_first_launch(env, tmp_path, monkeypatch):
    cfg, conn, _ = env
    fake = fake_systemd_run(tmp_path, monkeypatch)
    systemd_config(cfg, tmp_path, monkeypatch)
    cid = mk(conn, '[ok] probed head')
    assert hive_cli(monkeypatch, cfg, 'tick') == 0
    probe, head = calls(fake)
    root = Path(cfg['workspaces'])
    assert '--wait' in probe and namespace(probe)[0] == f'TemporaryFileSystem={root}'
    assert namespace(head) == [f'TemporaryFileSystem={root}', f'BindPaths={root / cid}']
    assert sorted(p.name for p in root.iterdir()) == [cid]


def test_refused_properties_stop_the_dispatcher_before_any_claim(env, tmp_path, monkeypatch, capsys):
    cfg, conn, _ = env
    refusal = 'Failed to start transient service unit: Cannot set property TemporaryFileSystem, or unknown property.\n'
    fake = fake_systemd_run(tmp_path, monkeypatch, exit_code=1, output=refusal)
    systemd_config(cfg, tmp_path, monkeypatch)
    cid = mk(conn, '[ok] never claimed')
    before = api.get(conn, cid)
    assert hive_cli(monkeypatch, cfg, 'daemon', '--interval', '0') == 1
    [line] = capsys.readouterr().err.splitlines()
    assert 'TemporaryFileSystem=' in line and '[head_isolation] enabled' in line and 'unknown property' in line
    [probe] = calls(fake)
    assert namespace(probe)
    card = api.get(conn, cid)
    assert (card['state'], card['version'], card['runs']) == (before['state'], before['version'], [])


@pytest.mark.parametrize('extra, match', [
    ('[head_isolation]\nenabled = "yes"\n', 'head_isolation.enabled must be true or false'),
    ('[head_isolation]\nenabled = true\nroots = []\n', 'head_isolation: unknown keys roots'),
])
def test_head_isolation_section_is_checked_at_load(env, tmp_path, monkeypatch, extra, match):
    cfg, _, _ = env
    with pytest.raises(ValueError, match=match):
        store.load_config(systemd_config(cfg, tmp_path, monkeypatch, '\n' + extra))


def test_isolation_needs_a_workspaces_root_systemd_can_name(env, tmp_path, monkeypatch):
    cfg, _, _ = env
    text = Path(cfg['_path']).read_text()
    bad = tmp_path / 'bad.toml'
    bad.write_text(text.replace(f'workspaces = "{cfg["workspaces"]}"', 'workspaces = "cards:all"'))
    with pytest.raises(ValueError, match='workspaces must be an absolute path'):
        store.load_config(bad)
    bad.write_text(bad.read_text() + '\n[head_isolation]\nenabled = false\n')
    assert store.load_config(bad)['head_isolation'] == {'enabled': False}
    assert store.load_config(cfg['_path'])['head_isolation'] == {'enabled': True}


def user_manager_skip():
    """Why this host cannot run a transient user unit, else None."""
    if shutil.which('systemd-run') is None:
        return 'no systemd-run on PATH'
    try:
        r = subprocess.run(['systemd-run', '--user', '--quiet', '--collect', '--wait', 'true'],
                           capture_output=True, text=True, timeout=60)
    except subprocess.TimeoutExpired:
        return 'systemd-run --user timed out'
    return None if r.returncode == 0 else f'systemd-run --user fails here: {r.stderr.strip()}'


def test_isolated_unit_writes_its_card_and_cannot_list_a_sibling(env):
    reason = user_manager_skip()
    if reason:
        pytest.skip(reason)
    cfg, _, d = env
    root = Path(cfg['workspaces'])
    own, sibling = root / 'h_00a1', root / 'h_00b2'
    for card in (own, sibling):
        card.mkdir(parents=True)
        (card / 'REPORT.md').write_text('x')
    script = f'ls {own} >/dev/null && echo written > {own}/out.txt && ! ls {sibling}'
    r = subprocess.run(['systemd-run', '--user', '--quiet', '--collect', '--wait', *d.head_isolation(own.name, None),
                        '--', 'sh', '-c', script], capture_output=True, text=True, timeout=60)
    assert r.returncode == 0, r.stderr
    assert (own / 'out.txt').read_text() == 'written\n'
