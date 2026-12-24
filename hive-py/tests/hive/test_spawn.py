"""How the runner of a claimed run starts: the systemd-run command of its unit and what becomes of a refused one, and
the process the popen launcher detaches from the dispatcher."""
import json
import os
import subprocess
import sys
from pathlib import Path

import pytest
from test_dispatcher_tick import fake_program
from test_hive import ROOT, env, mk  # noqa: F401
from test_launching import launch, newest_run
from test_resources import URGENT_OWNER, systemd_launches
from test_run_handling import dispatcher_stdin
from hive import api, dispatcher

LANES = pytest.mark.parametrize('urgent', [False, True], ids=['ordinary', 'urgent'])


def runner_args(cfg, run):
    return ['-m', 'hive.runner', '--db', cfg['db'], '--run-id', str(run['id']), '--config', cfg['_path']]


@LANES
def test_the_unit_of_a_run_is_started_with_its_whole_command(env, monkeypatch, urgent):
    cfg, conn, d = env
    cfg['resources'] = {'head_io_device': '/dev/vdz', 'head_io_read_iops': 40, 'head_io_write_iops': 20}
    [argv] = systemd_launches(cfg, conn, d, monkeypatch, [URGENT_OWNER if urgent else {}])
    run = conn.execute('SELECT * FROM runs').fetchone()
    lane = (['--slice=hive-urgent.slice', '-p', 'CPUWeight=1000', '-p', 'IOSchedulingClass=best-effort',
             '-p', 'IOSchedulingPriority=0'] if urgent else
            ['--slice=hive-heads.slice', '-p', 'Nice=10', '-p', 'IOSchedulingClass=idle'])
    assert argv == [
        'systemd-run', '--user', '--quiet', '--collect', f"--unit=hive-run-{run['id']}", *lane,
        f"--working-directory={api.card_row(conn, run['card_id'])['workdir']}", f'--setenv=PYTHONPATH={ROOT}',
        '-p', 'KillMode=control-group', '-p', 'MemoryHigh=768M', '-p', 'MemoryMax=1280M',
        '-p', 'IOReadIOPSMax=/dev/vdz 40', '-p', 'IOWriteIOPSMax=/dev/vdz 20',
        '--', sys.executable, *runner_args(cfg, run)]


def test_a_unit_systemd_refuses_ends_its_run_and_nothing_systemd_run_says_is_printed(env, tmp_path, monkeypatch, capfd):
    _, conn, d = env
    d.launcher = 'systemd'
    fake_program(tmp_path, monkeypatch, 'systemd-run', 'echo to stdout\necho to stderr >&2\nexit 1')
    cid = mk(conn, '[ok] refused')
    assert launch(conn, d) == [cid]
    run = newest_run(conn, cid)
    assert run['status'] == 'failed_launch'
    assert run['error'].startswith('CalledProcessError: ') and run['error'].endswith('non-zero exit status 1.')
    out, err = capfd.readouterr()
    assert 'to stdout' not in out and 'to stderr' not in err


def test_a_systemd_run_that_does_not_answer_ends_its_run_after_30_seconds(env, monkeypatch):
    _, conn, d = env
    d.launcher = 'systemd'
    cid = mk(conn, '[ok] hangs')

    def hangs(argv, **kw):
        raise subprocess.TimeoutExpired(argv, kw.get('timeout'))
    monkeypatch.setattr(dispatcher.subprocess, 'run', hangs)
    assert launch(conn, d) == [cid]
    run = newest_run(conn, cid)
    assert run['status'] == 'failed_launch'
    assert run['error'].startswith('TimeoutExpired: ') and run['error'].endswith('timed out after 30 seconds')


# What a runner finds when it starts, written to the pipe its first argument names.
PROBE = """import json, os, sys
seen = {'args': sys.argv[2:], 'cwd': os.getcwd(),
        'env': [os.environ.get(name) for name in ('OF_THE_DISPATCHER', 'PYTHONPATH')],
        'files': [os.readlink(f'/proc/self/fd/{n}') for n in range(3)], 'leads_session': os.getsid(0) == os.getpid(),
        'nice': os.nice(0)}
with open(sys.argv[1], 'w') as pipe:
    json.dump(seen, pipe)
"""


@LANES
def test_a_detached_runner_shares_only_the_environment_with_the_dispatcher(env, tmp_path, monkeypatch, urgent):
    """It works in the card's workdir, reads and writes none of the dispatcher's files and leads its own session, at the
    dispatcher's priority only when urgent."""
    cfg, conn, d = env
    probe, pipe, interpreter = tmp_path / 'probe.py', tmp_path / 'seen', tmp_path / 'bin' / 'interpreter'
    probe.write_text(PROBE)
    os.mkfifo(pipe)
    interpreter.write_text(f'#!/bin/sh\nexec {sys.executable} {probe} {pipe} "$@"\n')
    interpreter.chmod(0o755)
    monkeypatch.setattr(sys, 'executable', str(interpreter))
    monkeypatch.setenv('OF_THE_DISPATCHER', 'inherited')
    cid = mk(conn, '[ok] probed', **(URGENT_OWNER if urgent else {}))
    with dispatcher_stdin(tmp_path):
        assert launch(conn, d) == [cid]
    run = newest_run(conn, cid)
    assert run['status'] == 'starting'  # a runner that was not started would never open the pipe
    nice = os.nice(0)
    assert json.loads(pipe.read_text()) == {
        'args': runner_args(cfg, run), 'cwd': str(Path(api.card_row(conn, cid)['workdir']).resolve()),
        'env': ['inherited', str(ROOT)], 'files': ['/dev/null'] * 3, 'leads_session': True,
        'nice': nice if urgent else min(nice + 10, 19)}
