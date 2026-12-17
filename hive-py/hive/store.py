"""SQLite store: schema, connections, transactions, config.

Every card transition is a compare-and-swap (state + version) inside a
BEGIN IMMEDIATE transaction. Idempotency keys are UNIQUE in the schema, so a
race between two creators is decided by the database, not by a pre-check.
"""
import contextlib
import ctypes
import json
import os
import re
import sqlite3
import sys
import threading
import time
import tomllib
from pathlib import Path
from zoneinfo import ZoneInfo

from . import classification, delivery

BUSY_TIMEOUT_S = 30

STATES = ('created', 'queued', 'running', 'check', 'review', 'done', 'blocked', 'cancelled')
TERMINAL = ('done', 'blocked', 'cancelled')
ACTIVE_RUN = ('starting', 'running')
FINISHED_RUN = ('exited', 'timeout', 'crashed', 'failed_launch', 'interrupted')
SYNTHESIS = '@synthesis'
EXECUTOR_LIMITS = ('poll_s', 'call_timeout_s', 'timeout_s', 'cooldown_s')
EXECUTOR_COUNTS = ('max_parallel', 'daily_sends')
# The external executor of a turn card's run (hive/api.py TURN): no send, so no admission counts.
ENGINE = 'engine'
ADMISSION_DEFAULTS = {'urgent_floor_mb': 768}
# Keys the hive no longer reads: a config naming one is refused with the key and what replaced it.
REMOVED_KEYS = {('admission', 'urgent_reserve'): 'urgent cards take a head slot up to concurrency plus the urgent headroom',
                ('admission', 'urgent_max_step'): 'only a card created with --urgent is urgent, at any step',
                ('resources', 'head_io_read_max'): 'use resources.head_io_read_iops',
                ('resources', 'head_io_write_max'): 'use resources.head_io_write_iops'}
HEAD_IO_IOPS = ('head_io_read_iops', 'head_io_write_iops')
# Deployment values without a default: a config that lacks one is refused with the key's name.
REQUIRED_KEYS = ('owner_actor', 'owner_tz', 'delivery', 'results_dir', 'card_show_command',
                 'head_env', 'gate_env', 'script_env', 'script_env_file', 'steward_dir', 'rotation_log', 'texts',
                 'gateway_socket', 'judge', 'steward', 'reminders')
JUDGE_NUMBERS = ('max_tokens', 'timeout_s', 'retry_s')
STEWARD_NUMBERS = ('max_tokens', 'timeout_s')
ROUTE_ALIAS = re.compile(r'[a-z][a-z0-9_-]{0,63}')
TEXTS = ('workspace_context', 'report_request', 'series_news_note', 'result_note', 'missed_note',
         'steward_prompt', 'steward_alert')
ENV_TABLES = ('head_env', 'gate_env', 'script_env')

# The store's schema (ADR-0068). connect() writes it into a new file and opens a store that holds all of it: one made
# by OLDEST_STORE_RELEASE or a later release. It changes only additively: a new table, index or column, which connect()
# must then add to an existing store too, so a store of OLDEST_STORE_RELEASE keeps opening and the dispatcher of the
# previous release, still running until an upgrade restarts it, works on a newer one. A store older than OLDEST_STORE_RELEASE lacks part of it and is refused naming its
# file (OldStore).
OLDEST_STORE_RELEASE = 'v0.1.0-alpha.9'
TABLES = f"""
CREATE TABLE IF NOT EXISTS cards(
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL DEFAULT 'task',
  lane TEXT NOT NULL DEFAULT 'task',
  title TEXT NOT NULL, goal TEXT NOT NULL, acceptance TEXT NOT NULL,
  acceptance_kind TEXT NOT NULL DEFAULT 'command' CHECK(acceptance_kind IN ('command', 'judge')),
  judge_criteria TEXT,
  deny_tools TEXT NOT NULL DEFAULT '[]',
  body TEXT NOT NULL DEFAULT '',
  step INTEGER NOT NULL CHECK(step BETWEEN 1 AND 5),
  review INTEGER NOT NULL DEFAULT 0,
  task_type TEXT NOT NULL DEFAULT 'general',
  source TEXT NOT NULL, created_by TEXT NOT NULL,
  idem_key TEXT UNIQUE,
  priority INTEGER NOT NULL DEFAULT 0,
  not_before REAL,
  recheck_every REAL,
  recheck_until REAL,
  recheck_max INTEGER,
  recheck_due REAL,
  recheck_attempts INTEGER NOT NULL DEFAULT 0,
  assignee TEXT, executor TEXT,
  model TEXT, effort TEXT, panel TEXT,
  on_unavailable TEXT NOT NULL DEFAULT 'wait',
  executor_wait TEXT,
  series_every REAL, series_max INTEGER, series_until REAL, series_overlap TEXT, series_stopped REAL,
  series_next INTEGER, series_skipped INTEGER, series_period INTEGER,
  state TEXT NOT NULL, round INTEGER NOT NULL DEFAULT 0,
  version INTEGER NOT NULL DEFAULT 0,
  workdir TEXT, block_reason TEXT, wait_reason TEXT, result TEXT, feedback TEXT,
  created_at REAL NOT NULL, updated_at REAL NOT NULL, finished_at REAL, gate_timeout REAL, series_cron TEXT, \
series_tz TEXT, series_due REAL, series_misfire TEXT, series_start_window TEXT, eligible_from REAL, eligible_until REAL, \
script TEXT, script_timeout REAL, deliver TEXT NOT NULL DEFAULT 'owner-inbox', retry_at REAL, \
retry_streak INTEGER NOT NULL DEFAULT 0, card_class TEXT NOT NULL DEFAULT 'system' {classification.CHECK}, \
owner_visible INTEGER NOT NULL DEFAULT 0 CHECK(owner_visible IN (0,1)), tag TEXT, reminder TEXT, \
urgent INTEGER NOT NULL DEFAULT 0, via TEXT, privileged INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS cards_state ON cards(lane, state, priority, created_at);
CREATE TABLE IF NOT EXISTS gates(
  id INTEGER PRIMARY KEY AUTOINCREMENT, card_id TEXT NOT NULL, round INTEGER NOT NULL,
  command TEXT NOT NULL, exit_code INTEGER, passed INTEGER NOT NULL, output TEXT,
  at REAL NOT NULL, duration_s REAL, UNIQUE(card_id, round));
CREATE TABLE IF NOT EXISTS events(
  id INTEGER PRIMARY KEY AUTOINCREMENT, card_id TEXT, at REAL NOT NULL,
  kind TEXT NOT NULL, actor TEXT NOT NULL DEFAULT 'dispatcher', data TEXT);
CREATE INDEX IF NOT EXISTS events_card ON events(card_id, id);
CREATE TABLE IF NOT EXISTS outbox(
  event_id TEXT PRIMARY KEY, card_id TEXT NOT NULL, kind TEXT NOT NULL,
  payload TEXT NOT NULL, source_ts REAL NOT NULL, created_at REAL NOT NULL,
  published_at REAL, error TEXT);
CREATE TABLE IF NOT EXISTS links(
  card_id TEXT NOT NULL REFERENCES cards(id), kind TEXT NOT NULL, target_id TEXT NOT NULL REFERENCES cards(id),
  created_at REAL NOT NULL, optional INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(card_id, kind, target_id));
CREATE INDEX IF NOT EXISTS links_target ON links(target_id, kind);
CREATE UNIQUE INDEX IF NOT EXISTS links_one_parent ON links(card_id) WHERE kind='parent';
CREATE TABLE IF NOT EXISTS gate_jobs(
  card_id TEXT NOT NULL, version INTEGER NOT NULL, mode TEXT NOT NULL, started_at REAL NOT NULL,
  PRIMARY KEY(card_id, version, mode));
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT, at REAL);
CREATE TABLE IF NOT EXISTS runs(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  card_id TEXT NOT NULL REFERENCES cards(id),
  round INTEGER NOT NULL, role TEXT NOT NULL CHECK(role IN ('worker','reviewer')),
  vendor TEXT NOT NULL, model TEXT NOT NULL, effort TEXT NOT NULL,
  step INTEGER NOT NULL, task_type TEXT, prompt TEXT NOT NULL,
  status TEXT NOT NULL, handled INTEGER NOT NULL DEFAULT 0,
  pid INTEGER, unit TEXT, run_dir TEXT,
  started_at REAL NOT NULL, heartbeat_at REAL, ended_at REAL, duration_s REAL,
  exit_code INTEGER, outcome TEXT, verdict TEXT,
  tokens_in INTEGER, tokens_out INTEGER, tokens_json TEXT,
  report TEXT, report_sha256 TEXT, report_tail TEXT, error TEXT, provider_failure TEXT, member TEXT, report_file TEXT, job TEXT,
  end_notice INTEGER);
"""

# One active claim per card, round, role and panel member; one reviewer run per card and round.
CLAIM_INDEXES = """
CREATE UNIQUE INDEX IF NOT EXISTS runs_member_active_claim ON runs(card_id, round, role, COALESCE(member, ''))
                    WHERE status IN ('starting','running');
CREATE UNIQUE INDEX IF NOT EXISTS runs_reviewer_claim ON runs(card_id, round, role)
                    WHERE role='reviewer';
"""

# Every dispatcher tick (10 s) reads these. Without them each tick scanned runs, cards, outbox and the
# overflow pages of every series instance (~100 MB of page reads, ~1 s CPU).
TICK_INDEXES = """
CREATE INDEX IF NOT EXISTS cards_by_state ON cards(state, kind);
CREATE INDEX IF NOT EXISTS cards_recheck_due ON cards(state, recheck_due) WHERE recheck_due IS NOT NULL;
CREATE INDEX IF NOT EXISTS cards_series_member ON cards(id, series_period, state, wait_reason);
CREATE INDEX IF NOT EXISTS runs_by_card ON runs(card_id, role, round);
CREATE INDEX IF NOT EXISTS runs_by_status ON runs(status, vendor);
CREATE INDEX IF NOT EXISTS runs_unhandled ON runs(handled, status);
CREATE INDEX IF NOT EXISTS outbox_unpublished ON outbox(created_at) WHERE published_at IS NULL;
CREATE INDEX IF NOT EXISTS events_steer_stop ON events(id) WHERE kind='steer_stop';
"""

# The board (api.BOARD_CARDS) finds its cards through these, so a once-a-minute reader does not walk the overflow
# pages of every series run.
BOARD_INDEXES = """
CREATE INDEX IF NOT EXISTS cards_board ON cards(card_class, kind, id);
CREATE INDEX IF NOT EXISTS links_followup ON links(card_id) WHERE kind='followup';
"""

# The worktree rotation (scripts/hive_worktree_rotation.py) walks final cards in finish order from a cursor through this
# index, so each run reads its batch by key instead of the rows (and overflow pages) of every final card. The finish
# time is the board's: finished_at, else updated_at.
ROTATION_INDEXES = """
CREATE INDEX IF NOT EXISTS cards_finished ON cards(COALESCE(finished_at, updated_at), id, state, wait_reason, card_class, owner_visible);
"""

# A card's outbox rows (inspect.deliveries, Dispatcher's per-card lookups) by key: without it every `inspect` scanned
# the whole outbox (~37 MB of a 259 MB store, seconds under I/O load).
OUTBOX_INDEXES = """
CREATE INDEX IF NOT EXISTS outbox_card ON outbox(card_id, created_at);
"""

# One row per reminder card that fell due (ADR-0100); the dispatcher reads the open ones every tick.
REMINDERS = """
CREATE TABLE IF NOT EXISTS reminders(card_id TEXT PRIMARY KEY REFERENCES cards(id), state TEXT NOT NULL CHECK(state IN ('due', 'claimed', 'delivered', 'withdrawn', 'failed')), due_at REAL NOT NULL, claimed_at REAL, claimed_by TEXT, attempts INTEGER NOT NULL DEFAULT 0, retry_at REAL, error TEXT, sent_by TEXT, sent_text TEXT, receipt TEXT, sent_at REAL, reason TEXT, updated_at REAL NOT NULL);
CREATE INDEX IF NOT EXISTS reminders_open ON reminders(state) WHERE state IN ('due', 'claimed');
"""

SCHEMA = TABLES + CLAIM_INDEXES + TICK_INDEXES + BOARD_INDEXES + ROTATION_INDEXES + OUTBOX_INDEXES + REMINDERS
# The columns of SCHEMA a store of OLDEST_STORE_RELEASE lacks, as (table, column, definition): connect adds them.
ADDED_COLUMNS = (('cards', 'privileged', 'INTEGER NOT NULL DEFAULT 0'), ('runs', 'end_notice', 'INTEGER'))


def load_config(path=None):
    """The config at `path`, else at HIVE_CONFIG; texts named under [texts] are read relative to its directory.

    `_path` is the config's absolute path: the gate and script runs get it and start in a card's workdir."""
    path = path or os.environ.get('HIVE_CONFIG')
    if not path:
        raise ValueError('config: no path given and HIVE_CONFIG is not set')
    path = Path(path)
    with path.open('rb') as f:
        cfg = tomllib.load(f)
    if os.environ.get('HIVE_DB'):
        cfg['db'] = os.environ['HIVE_DB']
    cfg['ladder'] = {int(k): v for k, v in cfg['ladder'].items()}
    cfg['timeouts'] = {int(k): v for k, v in cfg.get('timeouts', {}).items()}
    for name, ec in cfg.get('executors', {}).items():
        check_executor(name, ec)
    if 'retry_backoff' in cfg:
        check_retry_backoff(cfg['retry_backoff'])
    refuse_removed(cfg, path)
    cfg['admission'] = {**ADMISSION_DEFAULTS, **cfg.get('admission', {})}
    check_admission(cfg['admission'])
    from . import head_liveness, wait_nudge, watchdog
    cfg['head_wait_nudge'] = wait_nudge.config(cfg)
    cfg['head_liveness'] = head_liveness.config(cfg)
    cfg['watchdog'] = watchdog.config(cfg)
    cfg['head_isolation'] = check_head_isolation(cfg)
    check_deployment(cfg)
    cfg['texts'] = {name: (path.parent / cfg['texts'][name]).read_text(encoding='utf-8') for name in TEXTS}
    cfg['_path'] = str(path.absolute())
    return cfg


def step_timeout(cfg, step):
    """The expected seconds of one head run of `step`: `[timeouts]` of the loaded config, 3600 for a step it does not
    name. It stops no head (hive/head_liveness.py)."""
    return cfg['timeouts'].get(step, 3600)


def gate_timeout(cfg, card=None):
    """The seconds an acceptance check of `card` may run: the card's own `gate_timeout`, else the config's
    `gate_timeout_s`, else 300."""
    if card is not None and card['gate_timeout']:
        return card['gate_timeout']
    return cfg.get('gate_timeout_s', 300)


def refuse_removed(cfg, path):
    """Refuse a config naming a key of REMOVED_KEYS, with the file, the key and what replaced it."""
    for (table, key), instead in REMOVED_KEYS.items():
        if key in cfg.get(table, {}):
            raise ValueError(f'config {path}: {table}.{key} is no longer read; remove it ({instead})')


def missing(key):
    return ValueError(f'config: missing key {key}')


def check_deployment(cfg):
    """Refuse a config without a deployment value: the keys of REQUIRED_KEYS and TEXTS, the keys the delivery adapter
    reads, the home and the boolean tag_launcher of each vendor that runs heads, a daily_runs that is not a non-negative
    integer, the disk and cgroups of enabled [resources], a head_io_device that is no /dev/ path, per-head IOPS that are
    not positive integers or lack the device, the home of a configured limits command and the [reminders] table
    (reminder.config)."""
    for key in REQUIRED_KEYS:
        if key not in cfg:
            raise missing(key)
    for key in ENV_TABLES:
        table = cfg[key]
        if not isinstance(table, dict) or not all(isinstance(v, str) for v in table.values()):
            raise ValueError(f'config: {key} must be a table of strings, got {table!r}')
    for name in TEXTS:
        if name not in cfg['texts']:
            raise missing(f'texts.{name}')
    ZoneInfo(cfg['owner_tz'])
    delivery.check(cfg)
    from .heads import VENDORS
    for name, vc in cfg.get('vendors', {}).items():
        if name not in VENDORS:
            continue
        for key in ('home', 'tag_launcher'):
            if key not in vc:
                raise missing(f'vendors.{name}.{key}')
        if not isinstance(vc['tag_launcher'], bool):
            raise ValueError(f"config: vendors.{name}.tag_launcher must be true or false, got {vc['tag_launcher']!r}")
        runs = vc.get('daily_runs', 0)
        if isinstance(runs, bool) or not isinstance(runs, int) or runs < 0:
            raise ValueError(f'config: vendors.{name}.daily_runs must be a non-negative integer, got {runs!r}')
    check_via(cfg)
    res = cfg.get('resources', {})
    if res.get('enabled', False):
        for key in ('disk', 'psi_cgroups'):
            if key not in res:
                raise missing(f'resources.{key}')
    device = res.get('head_io_device')
    if device is not None and (not isinstance(device, str) or ' ' in device or not device.startswith('/dev/')):
        raise ValueError(f'config: resources.head_io_device must be a path starting with /dev/ without spaces, '
                         f'got {device!r}')
    for key in HEAD_IO_IOPS:
        if key not in res:
            continue
        if device is None:
            raise missing('resources.head_io_device')
        value = res[key]
        if isinstance(value, bool) or not isinstance(value, int) or value <= 0:
            raise ValueError(f'config: resources.{key} must be a positive integer of IOPS, got {value!r}')
    if cfg.get('budget', {}).get('limits_command') and 'limits_home' not in cfg['budget']:
        raise missing('budget.limits_home')
    if not isinstance(cfg['gateway_socket'], str) or not cfg['gateway_socket']:
        raise ValueError(f"config: gateway_socket must be a path, got {cfg['gateway_socket']!r}")
    cfg['judge'] = check_judge(cfg['judge'])
    check_steward(cfg['steward'])
    from . import reminder
    cfg['reminders'] = reminder.config(cfg['reminders'])


VIA_NAME = re.compile(r'^[a-z][a-z0-9_]{0,31}$')


def check_via(cfg):
    """Refuse a [via.<name>] table (a card's own access path of its heads, `create --via NAME`) whose name is not
    ^[a-z][a-z0-9_]{0,31}$, whose `vendor` is not a configured vendor that runs heads, whose `env` and `env_files`
    are not tables of strings, whose `env_files` names no absolute path, or whose `models` is not a table of strings."""
    from .heads import VENDORS
    via = cfg.setdefault('via', {})
    if not isinstance(via, dict):
        raise ValueError(f'config: via must be a table of tables, got {via!r}')
    for name, vc in via.items():
        if not VIA_NAME.fullmatch(name):
            raise ValueError(f'config: via.{name}: the name must match ^[a-z][a-z0-9_]{{0,31}}$')
        if not isinstance(vc, dict):
            raise ValueError(f'config: via.{name} must be a table, got {vc!r}')
        unknown = set(vc) - {'vendor', 'env', 'env_files', 'models'}
        if unknown:
            raise ValueError(f"config: via.{name}: unknown keys {', '.join(sorted(unknown))}")
        if 'vendor' not in vc:
            raise missing(f'via.{name}.vendor')
        if vc['vendor'] not in VENDORS or vc['vendor'] not in cfg.get('vendors', {}):
            raise ValueError(f"config: via.{name}.vendor must be a configured head vendor, got {vc['vendor']!r}")
        for key in ('env', 'env_files', 'models'):
            table = vc.setdefault(key, {})
            if not isinstance(table, dict) or not all(isinstance(k, str) and isinstance(v, str) for k, v in table.items()):
                raise ValueError(f'config: via.{name}.{key} must be a table of strings, got {table!r}')
        for key, path in vc['env_files'].items():
            if not path.startswith('/'):
                raise ValueError(f'config: via.{name}.env_files.{key} must be an absolute path, got {path!r}')


def check_head_isolation(cfg):
    """The [head_isolation] section with `enabled` true by default; refuses an unknown key and a non-boolean
    `enabled`."""
    section = cfg.get('head_isolation', {})
    if not isinstance(section, dict):
        raise ValueError(f'config: head_isolation must be a table, got {section!r}')
    unknown = set(section) - {'enabled'}
    if unknown:
        raise ValueError(f"config: head_isolation: unknown keys {', '.join(sorted(unknown))}")
    enabled = section.get('enabled', True)
    if not isinstance(enabled, bool):
        raise ValueError(f'config: head_isolation.enabled must be true or false, got {enabled!r}')
    return {'enabled': enabled}


def check_numbers(table, name, keys):
    """Refuse `table` [name] without a positive integer max_tokens or a positive number for the other `keys`."""
    for key in keys:
        value = table.get(key)
        if value is None:
            raise missing(f'{name}.{key}')
        kinds = int if key == 'max_tokens' else (int, float)
        if isinstance(value, bool) or not isinstance(value, kinds) or value <= 0:
            raise ValueError(f'config: {name}.{key} must be a positive number, got {value!r}')


def check_route(alias, key):
    if not isinstance(alias, str) or not ROUTE_ALIAS.fullmatch(alias):
        raise ValueError(f'config: {key} must be a C4G route alias, got {alias!r}')


def check_judge(jc):
    """The [judge] table with `routes` keyed by step; refused without a positive integer max_tokens, positive
    timeout_s and retry_s, or a C4G route alias for every step 1..5."""
    check_numbers(jc, 'judge', JUDGE_NUMBERS)
    if 'routes' not in jc:
        raise missing('judge.routes')
    routes = {int(step): alias for step, alias in jc['routes'].items()}
    for step in range(1, 6):
        if step not in routes:
            raise missing(f'judge.routes.{step}')
        check_route(routes[step], f'judge.routes.{step}')
    return {**jc, 'routes': routes}


def check_steward(sc):
    """Refuse a [steward] table without a C4G route alias, a positive integer max_tokens or a positive timeout_s."""
    if 'route' not in sc:
        raise missing('steward.route')
    check_route(sc['route'], 'steward.route')
    check_numbers(sc, 'steward', STEWARD_NUMBERS)


def check_executor(name, ec):
    """Refuse an [executors.NAME] section without a client command, a positive time limit or, but for the engine's,
    a positive admission count, or with a refuse_task_types that is not a list of strings."""
    if not ec.get('command'):
        raise ValueError(f'executor {name}: command is required')
    for key in EXECUTOR_LIMITS + (() if name == ENGINE else EXECUTOR_COUNTS):
        value = ec.get(key)
        if value is None:
            raise ValueError(f'executor {name}: {key} is required')
        kinds = int if key in EXECUTOR_COUNTS else (int, float)
        if isinstance(value, bool) or not isinstance(value, kinds) or value <= 0:
            what = 'integer' if key in EXECUTOR_COUNTS else 'number'
            raise ValueError(f'executor {name}: {key} must be a positive {what}, got {value!r}')
    refused = ec.get('refuse_task_types', [])
    if not isinstance(refused, list) or not all(isinstance(t, str) for t in refused):
        raise ValueError(f'executor {name}: refuse_task_types must be a list of strings, got {refused!r}')


def check_retry_backoff(rb):
    """Refuse a [retry_backoff] section without positive base_s and max_s, or with max_s below base_s."""
    for key in ('base_s', 'max_s'):
        value = rb.get(key)
        if isinstance(value, bool) or not isinstance(value, (int, float)) or value <= 0:
            raise ValueError(f'retry_backoff: {key} must be a positive number, got {value!r}')
    if rb['max_s'] < rb['base_s']:
        raise ValueError(f"retry_backoff: max_s {rb['max_s']} is below base_s {rb['base_s']}")


def check_admission(adm):
    """Refuse an [admission] section whose urgent_sources is not a list of strings or whose urgent_floor_mb is not a
    non-negative number."""
    if 'urgent_sources' not in adm:
        raise missing('admission.urgent_sources')
    sources = adm['urgent_sources']
    if not isinstance(sources, list) or not all(isinstance(s, str) for s in sources):
        raise ValueError(f'admission: urgent_sources must be a list of strings, got {sources!r}')
    floor = adm['urgent_floor_mb']
    if isinstance(floor, bool) or not isinstance(floor, (int, float)) or not floor >= 0:
        raise ValueError(f'admission: urgent_floor_mb must be a non-negative number of MiB, got {floor!r}')


class Connection(sqlite3.Connection):
    begin_retries = 0


class OldStore(ValueError):
    """A store that lacks part of SCHEMA (check_schema)."""


def tables_and_indexes(conn):
    """{name: type} of the store's tables and indexes."""
    return dict(conn.execute("SELECT name, type FROM sqlite_master WHERE type IN ('table', 'index')").fetchall())


def columns(conn, table):
    return [r[1] for r in conn.execute(f'PRAGMA table_info({table})')]


_schema = None


def schema():
    """({table: [column]}, [index]) of a store made from SCHEMA, in the order SCHEMA makes them, but the indexes of
    UNIQUE and PRIMARY KEY constraints, which belong to their table; made once per process in memory."""
    global _schema
    if _schema is None:
        mem = sqlite3.connect(':memory:')
        mem.executescript(SCHEMA)
        objects = mem.execute('SELECT name, type FROM sqlite_master WHERE sql IS NOT NULL ORDER BY rowid').fetchall()
        _schema = ({name: columns(mem, name) for name, kind in objects if kind == 'table'},
                   [name for name, kind in objects if kind == 'index'])
        mem.close()
    return _schema


def lacking(conn):
    """The parts of SCHEMA the store lacks: tables, `table.column`s, indexes, and the card_class CHECK that takes every
    class of classification.CLASSES. Whatever the store holds beyond SCHEMA (a newer release's additions, the
    statistics of ANALYZE) is no lack."""
    have = tables_and_indexes(conn)
    tables, indexes = schema()
    lack = []
    for table, want in tables.items():
        if have.get(table) != 'table':
            lack.append(table)
            continue
        got = set(columns(conn, table))
        lack += [f'{table}.{column}' for column in want if column not in got]
    lack += [index for index in indexes if have.get(index) != 'index']
    if have.get('cards') == 'table':
        sql = conn.execute("SELECT sql FROM sqlite_master WHERE type='table' AND name='cards'").fetchone()[0]
        if classification.CHECK not in sql:
            lack.append(f'cards.card_class {classification.CHECK}')
    return lack


def added_columns():
    return {f'{table}.{column}' for table, column, _ in ADDED_COLUMNS}


def add_columns(conn):
    """Add the ADDED_COLUMNS the store lacks when they are all it lacks of SCHEMA; an older store stays as it is."""
    lack = lacking(conn)
    if not lack or not set(lack) <= added_columns():
        return
    with tx(conn):
        for table, column, definition in ADDED_COLUMNS:
            # Under the write lock: another opener of the same store may have added it first.
            if column not in columns(conn, table):
                conn.execute(f'ALTER TABLE {table} ADD COLUMN {column} {definition}')


def check_schema(conn, db_path):
    """Refuse, naming the file and what it lacks, a store that lacks part of SCHEMA (lacking): one that lacks only
    ADDED_COLUMNS until this release's migrate (connect) adds them, any other as older than OLDEST_STORE_RELEASE."""
    lack = lacking(conn)
    if lack and set(lack) <= added_columns():
        raise OldStore(f"store {db_path} lacks {', '.join(lack)} of this release: open it once with this release's "
                       f'paseka-hive migrate')
    lack = [part for part in lack if part not in added_columns()]
    if lack:
        shown = ', '.join(lack[:5]) + (f' and {len(lack) - 5} more' if len(lack) > 5 else '')
        raise OldStore(f'store {db_path} is older than {OLDEST_STORE_RELEASE} (it lacks {shown}): open it once with '
                       f"{OLDEST_STORE_RELEASE}'s paseka-hive migrate, which brings it up to that release, or remove "
                       f'the file, with its -wal and -shm files, and the hive makes a new store')


WAL_RETRY_S = 0.01


def journal_mode_wal(conn):
    """PRAGMA journal_mode=WAL, retried for BUSY_TIMEOUT_S. Switching a file that is not WAL yet (a new one) reads its
    header and then writes it, and SQLite does not run the busy handler for a write lock that a connection holding a read
    lock would wait for: while another connection writes the file (another opener switching it, or making the schema
    before it is WAL), the switch fails at once with "database is locked". A retry starts without the read lock, so it
    waits for that writer and then finds the file WAL or switches it itself."""
    deadline = time.monotonic() + BUSY_TIMEOUT_S
    while True:
        try:
            conn.execute('PRAGMA journal_mode=WAL')
            return
        except sqlite3.OperationalError as e:
            if 'locked' not in str(e) or time.monotonic() >= deadline:
                raise
        time.sleep(WAL_RETRY_S)


def connect(db_path, begin_retries=0):
    """WAL connection with a 30 s busy timeout. begin_retries: extra BEGIN IMMEDIATE attempts after a
    busy timeout (nothing is written when BEGIN fails, so a retry is safe). The CLI passes 2; the
    dispatcher keeps 0 and simply retries on its next tick. A new or empty file gets SCHEMA in one
    transaction; a store that lacks only ADDED_COLUMNS gets them (add_columns); any other store must hold all of
    SCHEMA, else OldStore (check_schema)."""
    Path(db_path).parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    conn = sqlite3.connect(db_path, timeout=BUSY_TIMEOUT_S, isolation_level=None, factory=Connection)
    conn.begin_retries = begin_retries
    conn.row_factory = sqlite3.Row
    journal_mode_wal(conn)
    conn.execute('PRAGMA synchronous=NORMAL')
    conn.execute('PRAGMA foreign_keys=ON')
    conn.execute(f'PRAGMA busy_timeout={BUSY_TIMEOUT_S * 1000}')
    if not tables_and_indexes(conn):
        with tx(conn):
            # Under the write lock: a second process that opened the same new file waits here, then finds the schema.
            if not tables_and_indexes(conn):
                for statement in SCHEMA.split(';'):
                    if statement.strip():
                        conn.execute(statement)
    add_columns(conn)
    check_schema(conn, db_path)
    return conn


def connect_readonly(db_path):
    """A read-only connection for a long-lived reader (`hive.py reader`, the dashboard's, the worktree rotation):
    nothing written; the store must exist and hold all of this release's schema (check_schema). One per thread."""
    uri = Path(db_path).resolve().as_uri() + '?mode=ro'
    conn = sqlite3.connect(uri, uri=True, timeout=BUSY_TIMEOUT_S, isolation_level=None, factory=Connection)
    conn.row_factory = sqlite3.Row
    conn.execute(f'PRAGMA busy_timeout={BUSY_TIMEOUT_S * 1000}')
    check_schema(conn, db_path)
    return conn


SLOW_TX_S = 5.0

_SYS_IOPRIO = {'x86_64': (251, 252), 'aarch64': (30, 31)}.get(os.uname().machine)
_IOPRIO_WHO_PROCESS, _IOPRIO_CLASS_SHIFT, _IOPRIO_CLASS_BE, _IOPRIO_CLASS_IDLE = 1, 13, 2, 3
try:
    _libc = ctypes.CDLL(None, use_errno=True)
except OSError:  # pragma: no cover
    _libc = None


def _ioprio(value=None):
    """Read or set this thread's I/O priority (Linux ioprio_get/ioprio_set on tid 0)."""
    if _libc is None or _SYS_IOPRIO is None:
        return None
    set_nr, get_nr = _SYS_IOPRIO
    if value is None:
        r = _libc.syscall(get_nr, _IOPRIO_WHO_PROCESS, 0)
        return None if r < 0 else r
    return _libc.syscall(set_nr, _IOPRIO_WHO_PROCESS, 0, value) == 0


@contextlib.contextmanager
def writer_io_priority():
    """Lift an idle-class thread to best-effort I/O while it holds the write lock.

    Head runners live in IOSchedulingClass=idle units. Under disk contention an idle-class reader can
    be starved for minutes; holding BEGIN IMMEDIATE meanwhile locks out the dispatcher and every CLI.
    Only this thread is lifted and only for the transaction; heads and other threads keep their class.
    Unprivileged processes may move idle -> best-effort."""
    prev = _ioprio()
    lifted = prev is not None and prev >> _IOPRIO_CLASS_SHIFT == _IOPRIO_CLASS_IDLE and \
        _ioprio((_IOPRIO_CLASS_BE << _IOPRIO_CLASS_SHIFT) | 4)
    try:
        yield lifted
    finally:
        if lifted:
            _ioprio(prev)


def begin_immediate(conn, retries=None):
    retries = getattr(conn, 'begin_retries', 0) if retries is None else retries
    for attempt in range(retries + 1):
        try:
            conn.execute('BEGIN IMMEDIATE')
            return
        except sqlite3.OperationalError as e:
            if 'locked' not in str(e) or attempt == retries:
                raise
            print(f'hive: hive.db is busy, retrying the write ({attempt + 1}/{retries})', file=sys.stderr)


@contextlib.contextmanager
def tx(conn, retries=None):
    """BEGIN IMMEDIATE: one writer; every read-check-write happens under it.

    Keep the body short and indexed: every other writer waits for it. A body that holds the lock
    longer than SLOW_TX_S is reported on stderr (the unit journal) with its caller."""
    with writer_io_priority():
        begin_immediate(conn, retries)
        started = time.monotonic()
        try:
            yield conn
        except BaseException:
            conn.execute('ROLLBACK')
            raise
        else:
            conn.execute('COMMIT')
        finally:
            held = time.monotonic() - started
            if held > SLOW_TX_S:
                frame = sys._getframe(2)
                print(f'hive: slow write transaction held hive.db for {held:.1f}s '
                      f'(pid {os.getpid()}, thread {threading.current_thread().name}, '
                      f'{Path(frame.f_code.co_filename).name}:{frame.f_lineno} {frame.f_code.co_name})',
                      file=sys.stderr, flush=True)


def event(conn, card_id, kind, data=None, actor='dispatcher', at=None):
    conn.execute('INSERT INTO events(card_id,at,kind,actor,data) VALUES(?,?,?,?,?)',
                 (card_id, at or time.time(), kind, actor,
                  json.dumps(data, ensure_ascii=False, default=str) if data is not None else None))


def cas_card(conn, card, new_state, **fields):
    """Move a card only if it is still in the state/version we read. Returns bool."""
    sets = ['state=?', 'version=version+1', 'updated_at=?']
    vals = [new_state, time.time()]
    for k, v in fields.items():
        sets.append(f'{k}=?')
        vals.append(v)
    vals += [card['id'], card['state'], card['version']]
    cur = conn.execute(f"UPDATE cards SET {', '.join(sets)} WHERE id=? AND state=? AND version=?", vals)
    return cur.rowcount == 1


def is_final(card):
    """A card is final when it reached a terminal state for a reason other than waiting."""
    return card['state'] in TERMINAL and card['wait_reason'] is None


def blockers(conn, card_id):
    """The card's blocked_by targets with their current states, in link order."""
    return [dict(r) for r in conn.execute("""SELECT c.id, c.state FROM links l JOIN cards c ON c.id=l.target_id
                                             WHERE l.card_id=? AND l.kind='blocked_by' ORDER BY l.rowid""",
                                          (card_id,))]


def children(conn, epic_id):
    """The epic's child cards with their states and whether each is optional, in link order."""
    return [dict(r, optional=bool(r['optional'])) for r in conn.execute(
        """SELECT c.id, c.state, c.wait_reason, l.optional FROM links l JOIN cards c ON c.id=l.card_id
           WHERE l.target_id=? AND l.kind='parent' ORDER BY l.rowid""", (epic_id,))]


def parent(conn, card_id):
    """The epic the card belongs to as {id, state, optional}, or None."""
    row = conn.execute("""SELECT c.id, c.state, l.optional FROM links l JOIN cards c ON c.id=l.target_id
                          WHERE l.card_id=? AND l.kind='parent'""", (card_id,)).fetchone()
    return dict(row, optional=bool(row['optional'])) if row else None


def instances(conn, series_id):
    """The series' instance cards in period order with their states and outcomes."""
    return [dict(r) for r in conn.execute(
        """SELECT c.id, c.series_period AS period, c.state, c.wait_reason, c.result, c.block_reason
           FROM links l JOIN cards c ON c.id=l.card_id WHERE l.target_id=? AND l.kind='series'
           ORDER BY c.series_period""", (series_id,))]


def instance_states(conn, series_id):
    """instances() without result/block_reason, read from the covering index only: the card rows of hundreds of
    old instances (wide goal/body with overflow pages) are not touched on every dispatcher tick."""
    return [dict(r) for r in conn.execute(
        """SELECT c.id, c.series_period AS period, c.state, c.wait_reason
           FROM links l JOIN cards c INDEXED BY cards_series_member ON c.id=l.card_id
           WHERE l.target_id=? AND l.kind='series' ORDER BY c.series_period""", (series_id,))]


def steers(conn, card_id):
    """All steer events of the card, oldest first; after_round = last worker round claimed before each."""
    rows = conn.execute("""SELECT s.id, s.data, COALESCE((SELECT max(json_extract(c.data, '$.round')) FROM events c
                               WHERE c.card_id=s.card_id AND c.kind='claimed' AND json_extract(c.data, '$.role')='worker'
                               AND c.id < s.id), 0) AS after_round
                           FROM events s WHERE s.card_id=? AND s.kind='steer' ORDER BY s.id""", (card_id,)).fetchall()
    return [dict(json.loads(r['data']), id=r['id'], after_round=r['after_round']) for r in rows]


def unseen_steers(conn, run_id):
    """Steers posted after this worker's claim, in journal order."""
    # The claim is always journaled on the run's own card: search that card's events, not the whole journal.
    claim = conn.execute("""SELECT id, card_id FROM events WHERE card_id=(SELECT card_id FROM runs WHERE id=?)
                            AND kind='claimed' AND json_extract(data, '$.run')=? AND json_extract(data, '$.role')='worker'""",
                         (run_id, run_id)).fetchone()
    delivered = live_steers(conn, run_id)
    return [s for s in steers(conn, claim['card_id']) if s['id'] > claim['id'] and s['id'] not in delivered]


def live_steers(conn, run_id):
    """Only vendor-confirmed input counts as delivered, never a successful pipe write."""
    return [json.loads(e['data'])['steer'] for e in conn.execute(
        "SELECT data FROM events WHERE card_id=(SELECT card_id FROM runs WHERE id=?) "
        "AND kind='steer_live' AND json_extract(data, '$.run')=? ORDER BY id", (run_id, run_id))]


def queued_steers(conn, run_id):
    """The steers the runner wrote whole into the head CLI's input queue (a Claude head replays them later)."""
    return {json.loads(e['data'])['steer'] for e in conn.execute(
        "SELECT data FROM events WHERE card_id=(SELECT card_id FROM runs WHERE id=?) "
        "AND kind='steer_queued' AND json_extract(data, '$.run')=?", (run_id, run_id))}


def live_failure(conn, run_id):
    row = conn.execute("SELECT data FROM events WHERE card_id=(SELECT card_id FROM runs WHERE id=?) "
                       "AND kind='steer_live_failed' AND json_extract(data, '$.run')=? ORDER BY id DESC LIMIT 1",
                       (run_id, run_id)).fetchone()
    return json.loads(row['data'])['error'] if row else None


def run_live_input(run):
    """Whether the run's head has a live input channel: its immutable launch job says."""
    try:
        return bool(json.loads((Path(run['run_dir']) / 'job.json').read_text()).get('live_input'))
    except (OSError, ValueError, TypeError):
        return False


def meta_get(conn, key):
    row = conn.execute('SELECT value, at FROM meta WHERE key=?', (key,)).fetchone()
    return (json.loads(row['value']), row['at']) if row else (None, None)


def meta_delete(conn, key):
    conn.execute('DELETE FROM meta WHERE key=?', (key,))


def meta_set(conn, key, value):
    conn.execute('INSERT INTO meta(key,value,at) VALUES(?,?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value, at=excluded.at',
                 (key, json.dumps(value, ensure_ascii=False, default=str), time.time()))
