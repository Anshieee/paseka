"""A head is stopped only when it is dead, never because a clock ran out: a head with a command in flight is waiting,
and one with no command is dead after `quiet_s` without activity and `quiet_s` more after its `head_quiet` event.
The behaviour is described in RESULTS_AND_GATES.md, the dead-head stop."""
from pathlib import Path

from . import store, wait_nudge

DEFAULTS = {'quiet_s': 1200}
CHECK_S = 60
KEY = 'head_activity:'
TEXT = ('The hive has seen no activity from this head for {minutes} minutes: no output, no CPU time, no I/O. If you '
        'are still working, go on. With no activity for another {window} minutes the hive stops this head and '
        'retries the card.')

ACTIVE_HEADS = """SELECT r.* FROM runs r JOIN cards c ON c.id=r.card_id
                  WHERE r.status='running' AND r.unit IS NOT NULL AND r.vendor IS NOT c.executor AND c.script IS NULL
                  ORDER BY r.id"""


def config(cfg):
    """The [head_liveness] section with its defaults; refuses a negative or non-numeric quiet_s."""
    section = {**DEFAULTS, **cfg.get('head_liveness', {})}
    quiet = section['quiet_s']
    if isinstance(quiet, bool) or not isinstance(quiet, (int, float)) or quiet < 0:
        raise ValueError(f'config: head_liveness.quiet_s must be a non-negative number, got {quiet!r}')
    return section


def sample(probe, run):
    """{log, cpu, io, command} of the run: head.log bytes (0 until the runner has opened it), the CPU ticks and I/O
    bytes summed over its unit's processes but its runner, whose heartbeat is no work of the head, and the command in
    flight as `wait_nudge.longest` reports it ({pid, cmdline, cpu}, None when there is none)."""
    cpu = io = 0
    _, pids = probe.unit_pids(run['unit'])
    for pid in pids:
        if pid == run['pid']:
            continue
        used = probe.usage(pid)
        if used is not None:
            cpu, io = cpu + used[0], io + used[1]
    log = Path(run['run_dir']) / 'head.log'
    command = wait_nudge.longest(probe, run)
    return {'log': log.stat().st_size if log.is_file() else 0, 'cpu': cpu, 'io': io,
            'command': None if command is None else {k: command[k] for k in ('pid', 'cmdline', 'cpu')}}


def state(conn, run_id):
    """The run's record {sample, active_at, quiet_at, busy_at, checked_at}, None before its first check or for a record
    of another shape. `busy_at`: the last check at which the command in flight used CPU time or head.log grew, None
    while neither did since a check first saw that command."""
    record = store.meta_get(conn, f'{KEY}{run_id}')[0]
    return record if record is not None and isinstance(record['sample'], dict) else None


def forget_ended(conn):
    """Drop the state of every run that no longer runs; writes only when there is such a state."""
    stale = f"""FROM meta WHERE key>=? AND key<? AND CAST(substr(key, {len(KEY) + 1}) AS INTEGER) NOT IN
                (SELECT id FROM runs WHERE status='running')"""
    bounds = (KEY, KEY[:-1] + ';')
    if conn.execute(f'SELECT 1 {stale} LIMIT 1', bounds).fetchone():
        with store.tx(conn):
            conn.execute(f'DELETE {stale}', bounds)


def step(conn, section, run, current, now):
    """Inside a tx: record the run's sample `current` taken at `now`; a command in flight is activity. Returns 'quiet'
    when this check journaled its `head_quiet` event, 'stop' when the run stayed quiet `quiet_s` past that event, else
    None."""
    prior = state(conn, run['id'])
    quiet_s = section['quiet_s']
    if prior is None or current['command'] is not None or prior['sample'] != current:
        new = {'sample': current, 'active_at': now, 'quiet_at': None, 'busy_at': busy_at(prior, current, now)}
        verdict = None
    elif prior['quiet_at'] is None and now - prior['active_at'] >= quiet_s:
        minutes = int((now - prior['active_at']) // 60)
        store.event(conn, run['card_id'], 'head_quiet', {
            'run': run['id'], 'round': run['round'], 'role': run['role'], 'quiet_s': round(now - prior['active_at'], 1),
            'live': store.run_live_input(run), 'text': TEXT.format(minutes=minutes, window=int(quiet_s // 60))}, at=now)
        new, verdict = dict(prior, quiet_at=now), 'quiet'
    else:
        new = prior
        verdict = 'stop' if prior['quiet_at'] is not None and now - prior['quiet_at'] >= quiet_s else None
    store.meta_set(conn, f"{KEY}{run['id']}", dict(new, checked_at=now))
    return verdict


def busy_at(prior, current, now):
    """The `busy_at` of the sample `current` after the record `prior`."""
    command = current['command']
    before = prior['sample']['command'] if prior is not None else None
    if command is None or before is None or (before['pid'], before['cmdline']) != (command['pid'], command['cmdline']):
        return None
    if before['cpu'] != command['cpu'] or prior['sample']['log'] != current['log']:
        return now
    return prior['busy_at']


def silent(conn, run_id, command, since):
    """Whether `command` used no CPU time and the run's head.log did not grow at any check after `since`; None when
    the run's last check saw another command or there is none (a turn, `quiet_s = 0`)."""
    prior = state(conn, run_id)
    seen = prior['sample']['command'] if prior is not None else None
    if seen is None or (seen['pid'], seen['cmdline']) != (command['pid'], command['cmdline']):
        return None
    return prior['busy_at'] is None or prior['busy_at'] <= since


def quiet(conn, run_id):
    """Whether the run's last check found its head quiet `quiet_s`: no activity and no command in flight."""
    prior = state(conn, run_id)
    return prior is not None and prior['quiet_at'] is not None


def due(conn, run_id, now):
    """Whether the run's last check is CHECK_S or more old, or it has none."""
    prior = state(conn, run_id)
    return prior is None or now - prior['checked_at'] >= CHECK_S
