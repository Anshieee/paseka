"""A nudge to a head that has waited on one command for long: the dispatcher's insurance against a head stuck in a
wait (a loop that never ends, a command that hung), whatever the command is. It never stops, restarts or fails a head.
The behaviour is described in LIVE_STEER.md, Wait nudge."""
import json

from . import head_liveness, inspect, store

DEFAULT_TEXT = ('You have been waiting for a command for {minutes} minutes: {command}\n'
                '{silence}'
                'Are you sure it has not hung and all is well? Check its state and its result; stop it if needed '
                'and go on with the card.')
DEFAULTS = {'interval_s': 1200, 'text': DEFAULT_TEXT}
PLACEHOLDERS = {'minutes': 0, 'command': '', 'silence': ''}
# None: the hive keeps no activity record of the command (a turn, or [head_liveness] off).
SILENCE = {True: 'In the last {minutes} minutes it was silent: it used no CPU time and your log did not grow.\n',
           False: 'In the last {minutes} minutes it was not silent: it used CPU time or your log grew.\n',
           None: ''}
COMMAND_CHARS = 300   # the command line in a nudge, redacted by the probe
CHECK_S = 60          # the dispatcher probes the heads' processes at most this often
HELPER_S = 30         # a child started this close to its head process is the vendor CLI's own helper

# Every head head_liveness exempts while it waits: a worker or panel member of a running card, a card's reviewer.
NUDGE_RUNS = """SELECT r.* FROM runs r JOIN cards c ON c.id=r.card_id
                WHERE ((c.state='running' AND r.role='worker') OR (c.state='review' AND r.role='reviewer'))
                AND r.round=c.round AND r.status='running' AND r.unit IS NOT NULL AND r.vendor IS NOT c.executor
                AND r.started_at<=?"""

# A turn card's running turn: the engine runs it, so it has no unit to probe; the turn is the command it waits on.
ACTIVE_TURNS = """SELECT r.* FROM runs r JOIN cards c ON c.id=r.card_id
                  WHERE c.state='running' AND c.card_class='turn' AND r.role='worker' AND r.round=c.round
                  AND r.status='running' AND r.vendor = c.executor AND r.started_at<=?"""


def config(cfg):
    """The [head_wait_nudge] section with its defaults; refuses a negative or non-numeric interval and a text that is
    blank or names a placeholder other than {minutes}, {command} and {silence}."""
    section = {**DEFAULTS, **cfg.get('head_wait_nudge', {})}
    interval = section['interval_s']
    if isinstance(interval, bool) or not isinstance(interval, (int, float)) or interval < 0:
        raise ValueError(f'config: head_wait_nudge.interval_s must be a non-negative number, got {interval!r}')
    text = section['text']
    if not isinstance(text, str) or not text.strip():
        raise ValueError('config: head_wait_nudge.text must be a non-blank string')
    try:
        text.format(**PLACEHOLDERS)
    except (KeyError, IndexError, ValueError) as e:
        raise ValueError(f'config: head_wait_nudge.text may name only {{minutes}}, {{command}} and {{silence}}: '
                         f'{e!r}') from e
    return section


def longest(probe, run):
    """{pid, cmdline, age_s, cpu} of the command the run's head runs longest, `cpu` the CPU ticks of its live process
    tree; None when it runs none. Neither the runner nor a child the vendor CLI started with itself (within HELPER_S of
    the head process: a local tool server of its session) is a command the head waits on."""
    view, procs = inspect.unit_view(probe, run['unit'], run['pid'])
    by_pid = {p['pid']: p for p in procs}

    def own_helper(c):
        head = by_pid.get(by_pid[c['pid']]['ppid']) if c['pid'] in by_pid else None
        return head is not None and head['age_s'] is not None and head['age_s'] - c['age_s'] < HELPER_S
    cmds = [c for c in view['commands'] if c['age_s'] is not None and c['pid'] != run['pid'] and not own_helper(c)]
    if not cmds:
        return None
    c = max(cmds, key=lambda c: c['age_s'])
    return {'pid': c['pid'], 'cmdline': inspect.cut(c['cmdline'], COMMAND_CHARS), 'age_s': c['age_s'],
            'cpu': tree_cpu(probe, by_pid, c['pid'])}


def tree_cpu(probe, by_pid, root):
    """CPU ticks of process `root` and its live descendants among `by_pid`."""
    def under(pid):
        for _ in range(32):
            if pid == root:
                return True
            if pid not in by_pid:
                return False
            pid = by_pid[pid]['ppid']
        return False
    used = (probe.usage(pid) for pid in by_pid if under(pid))
    return sum(u[0] for u in used if u is not None)


def last(conn, run_id, card_id):
    """(data, at) of the run's latest nudge, (None, None) when it has none."""
    row = conn.execute("""SELECT data, at FROM events WHERE card_id=? AND kind='wait_nudge'
                          AND json_extract(data, '$.run')=? ORDER BY id DESC LIMIT 1""", (card_id, run_id)).fetchone()
    return (json.loads(row['data']), row['at']) if row else (None, None)


def nudge(conn, section, run, command, now, live):
    """Inside a tx: journal the run's next nudge for `command` when one is due, `live` whether the run has a channel to
    hand it over; returns the event's data with its event id or None."""
    interval = section['interval_s']
    if not interval or command is None or command['age_s'] < interval:
        return None
    prior, at = last(conn, run['id'], run['card_id'])
    same = prior is not None and prior['pid'] == command['pid'] and prior['command'] == command['cmdline']
    if same and now - at < interval:
        return None
    minutes = int(command['age_s'] // 60)
    silent = head_liveness.silent(conn, run['id'], command, now - interval)
    silence = SILENCE[silent].format(minutes=int(interval // 60))
    data = {'run': run['id'], 'round': run['round'], 'pid': command['pid'], 'command': command['cmdline'],
            'waited_s': round(command['age_s'], 1), 'count': prior['count'] + 1 if same else 1,
            'live': live, 'silent': silent,
            'text': section['text'].format(minutes=minutes, command=command['cmdline'], silence=silence)}
    store.event(conn, run['card_id'], 'wait_nudge', data, at=now)
    return dict(data, id=conn.execute('SELECT last_insert_rowid()').fetchone()[0])


def after(conn, run_id, card_id, mark=0):
    """[(event id, text)] of the run's nudges journaled after event `mark`, oldest first: its wait nudges and its
    `head_quiet` events (hive/head_liveness.py)."""
    rows = conn.execute("""SELECT id, data FROM events WHERE card_id=? AND id>? AND kind IN ('wait_nudge', 'head_quiet')
                           AND json_extract(data, '$.run')=? ORDER BY id""", (card_id, mark, run_id)).fetchall()
    return [(r['id'], json.loads(r['data'])['text']) for r in rows]
