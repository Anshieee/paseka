"""The store's schema (store.SCHEMA: made in a new file; a store of v0.1.0-alpha.9 or a later release opens, an older
one is refused) and the config checks at load."""
import importlib.util
import json
import re
import sqlite3
import threading
from pathlib import Path

import pytest
from hive import api, classification, delivery, store

HERE = Path(__file__).resolve().parent
EXAMPLE = HERE.parents[1] / 'config.example.toml'
# A store v0.1.0-alpha.9's code wrote: its schema, and nine cards that release's api.create made (one recurring card
# stopped), with their events and links; its times are moved to synthetic ones.
ALPHA9_STORE = json.loads((HERE / 'alpha9_store.json').read_text())
NARROW_CHECK = "CHECK(card_class IN ('owner_task','series_run','system','followup'))"
# What this release's connect adds to a store of v0.1.0-alpha.9.
ADDED = [f'ALTER TABLE {table} ADD COLUMN {column} {definition}' for table, column, definition in store.ADDED_COLUMNS]


def schema(path):
    conn = sqlite3.connect(path)
    rows = sorted(tuple(r) for r in conn.execute('SELECT type, name, tbl_name, sql FROM sqlite_master'))
    conn.close()
    return rows


def alpha9_store(path, *changes, replace=('', '')):
    """A file holding ALPHA9_STORE, its schema with replace[0] replaced by replace[1], then the SQL `changes`."""
    conn = sqlite3.connect(path)
    for sql in ALPHA9_STORE['schema']:
        conn.execute(sql.replace(*replace) if replace[0] else sql)
    for table, rows in ALPHA9_STORE['rows'].items():
        names = rows['columns']
        conn.executemany(f"INSERT INTO {table}({','.join(names)}) VALUES({','.join('?' * len(names))})", rows['rows'])
    for sql in changes:
        conn.execute(sql)
    conn.commit()
    conn.close()
    return path


def test_a_new_store_gets_the_schema_and_a_second_connect_changes_nothing(tmp_path):
    db, mem = tmp_path / 'hive.db', tmp_path / 'schema.db'
    store.connect(db).close()
    conn = sqlite3.connect(mem)
    conn.executescript(store.SCHEMA)
    conn.close()
    made = schema(db)
    assert made == schema(mem)
    store.connect(db).close()
    assert schema(db) == made


def test_connections_opening_one_new_file_at_once_make_one_schema(tmp_path):
    db = tmp_path / 'hive.db'
    errors = []

    def open_it():
        try:
            store.connect(db).close()
        except Exception as e:  # noqa: BLE001 - the test reports every failure of either opener
            errors.append(e)
    openers = [threading.Thread(target=open_it) for _ in range(4)]
    for t in openers:
        t.start()
    for t in openers:
        t.join()
    assert errors == []
    store.connect(db).close()


def test_a_new_file_another_connection_writes_opens_once_the_write_ends(tmp_path, monkeypatch):
    """Switching a file that is not WAL yet to WAL fails at once with "database is locked" while another connection
    writes it, whatever the busy timeout: the race of several openers of one new file. connect retries the switch
    (store.journal_mode_wal); here the write ends at the first retry."""
    db = tmp_path / 'hive.db'
    writer = sqlite3.connect(db, isolation_level=None)
    writer.execute('BEGIN IMMEDIATE')
    sleeps = []
    sleep = store.time.sleep

    def retry(seconds):
        sleeps.append(seconds)
        if writer.in_transaction:
            writer.execute('COMMIT')
        sleep(seconds)
    with monkeypatch.context() as patch:
        patch.setattr(store.time, 'sleep', retry)
        conn = store.connect(db)
    writer.close()
    assert sleeps == [store.WAL_RETRY_S]
    assert conn.execute('PRAGMA journal_mode').fetchone()[0] == 'wal' and store.lacking(conn) == []
    conn.close()


def test_statistics_of_analyze_are_not_a_schema_change(tmp_path):
    db = tmp_path / 'hive.db'
    conn = store.connect(db)
    conn.execute('ANALYZE')
    conn.close()
    store.connect(db).close()
    store.connect_readonly(db).close()


def test_a_store_of_alpha9_gains_the_added_columns_and_its_cards_read_and_take_new_ones(tmp_path):
    db = alpha9_store(tmp_path / 'hive.db')
    with pytest.raises(store.OldStore, match=f"^store {re.escape(str(db))} lacks cards.privileged, runs.end_notice of "
                                             "this release: open it once with this release's paseka-hive migrate$"):
        store.connect_readonly(db)
    conn = store.connect(db)
    assert store.lacking(conn) == []
    store.connect_readonly(db).close()
    cards = ALPHA9_STORE['cards']
    assert {api.get(conn, cid)['privileged'] for cid in cards.values()} == {0}
    assert {c['id'] for c in api.listing(conn)} == set(cards.values())
    assert all(api.get(conn, cid)['id'] == cid for cid in cards.values())
    board = api.board(conn, 2_000_000_000.0)
    assert {e['id'] for column in board['columns'].values() for e in column} >= {cards['task'], cards['blocked']}
    child, _ = api.create(conn, title='Part two', goal='The second part', acceptance='true', step=1, source='msg:5',
                          created_by='secretary', parent=cards['epic'], blocked_by=[cards['child']], tag='ops')
    assert api.get(conn, child)['card_class'] == api.get(conn, cards['child'])['card_class']
    conn.close()


@pytest.mark.parametrize('changes', [
    # Columns in another order: an older store that v0.1.0-alpha.9 brought up to its schema by adding them.
    ('ALTER TABLE cards DROP COLUMN tag', 'ALTER TABLE cards ADD COLUMN tag TEXT'),
    # What a newer release adds while this one's dispatcher still runs, and what nothing in the hive reads.
    ('ALTER TABLE cards ADD COLUMN extra TEXT', 'CREATE INDEX cards_extra ON cards(title)', 'CREATE TABLE extra(x)'),
])
def test_a_store_holding_the_schema_in_another_order_or_with_more_opens_as_it_is(tmp_path, changes):
    db = alpha9_store(tmp_path / 'hive.db', *ADDED, *changes)
    before = schema(db)
    store.connect_readonly(db).close()
    store.connect(db).close()
    assert schema(db) == before


@pytest.mark.parametrize('changes,replace,named', [
    (['ALTER TABLE cards DROP COLUMN via'], ('', ''), 'cards.via'),
    (['DROP INDEX cards_board'], ('', ''), 'cards_board'),
    (['DROP TABLE reminders'], ('', ''), 'reminders, reminders_open'),
    ([], (classification.CHECK, NARROW_CHECK), f'cards.card_class {classification.CHECK}'),
])
def test_a_store_older_than_alpha9_is_refused_naming_the_file_and_left_as_it_is(tmp_path, changes, replace, named):
    db = alpha9_store(tmp_path / 'hive.db', *changes, replace=replace)
    before = schema(db)
    for connect in (store.connect, store.connect_readonly):
        with pytest.raises(store.OldStore, match=f'^store {re.escape(str(db))} is older than v0.1.0-alpha.9 '
                                                 fr'\(it lacks {re.escape(named)}\): .*remove the file'):
            connect(db)
    assert schema(db) == before


def test_config_example_loads_with_every_required_key():
    cfg = store.load_config(EXAMPLE)
    assert set(store.REQUIRED_KEYS) <= set(cfg) and set(cfg['texts']) == set(store.TEXTS)


def test_a_config_from_the_alpha9_template_loads(tmp_path):
    """alpha9_config.toml holds the keys and values of v0.1.0-alpha.9's config.example.toml, which its bootstrap tells
    the owner to write hive.toml from: a later release loads it, so no key of it is required anew or refused."""
    config = tmp_path / 'config.toml'
    config.write_text((HERE / 'alpha9_config.toml').read_text().replace('"texts/', f'"{EXAMPLE.parent}/texts/'))
    cfg = store.load_config(config)
    assert set(store.REQUIRED_KEYS) <= set(cfg) and set(cfg['texts']) == set(store.TEXTS)


def test_a_relative_config_path_is_kept_absolute(tmp_path, monkeypatch):
    """The dispatcher hands cfg['_path'] to the gate and to script runs, which start in a card's workdir: a relative
    HIVE_CONFIG must still name the config there."""
    (tmp_path / 'etc').mkdir()
    config = tmp_path / 'etc' / 'hive.toml'
    config.write_text(EXAMPLE.read_text().replace('"texts/', f'"{EXAMPLE.parent}/texts/'))
    monkeypatch.chdir(tmp_path)
    monkeypatch.setenv('HIVE_CONFIG', 'etc/hive.toml')
    cfg = store.load_config()
    workdir = tmp_path / 'card'
    workdir.mkdir()
    monkeypatch.chdir(workdir)
    assert Path(cfg['_path']).is_absolute() and Path(cfg['_path']) == config
    assert store.load_config(cfg['_path'])['_path'] == cfg['_path']


def test_example_config_ships_daily_runs_off(tmp_path):
    assert store.load_config(EXAMPLE)['vendors']['claude']['daily_runs'] == 0
    config = tmp_path / 'config.toml'
    config.write_text(''.join(l for l in EXAMPLE.read_text().splitlines(keepends=True) if not l.startswith('daily_runs'))
                      .replace('"texts/', f'"{EXAMPLE.parent}/texts/'))
    assert 'daily_runs' not in store.load_config(config)['vendors']['claude']


@pytest.mark.parametrize('value', ['-1', 'true', '1.5', '"140"'])
def test_daily_runs_must_be_a_non_negative_integer(tmp_path, value):
    config = tmp_path / 'config.toml'
    config.write_text(EXAMPLE.read_text().replace('daily_runs = 0 ', f'daily_runs = {value} ', 1)
                      .replace('"texts/', f'"{EXAMPLE.parent}/texts/'))
    with pytest.raises(ValueError, match='config: vendors.claude.daily_runs must be a non-negative integer'):
        store.load_config(config)


def without(text, key):
    """Config text without the top-level `key` or the table `[key]`."""
    out, skipping = [], False
    for line in text.splitlines(keepends=True):
        if line.startswith('['):
            skipping = line.strip() == f'[{key}]'
        if not skipping and not line.startswith(f'{key} ='):
            out.append(line)
    return ''.join(out)


@pytest.mark.parametrize('key', store.REQUIRED_KEYS)
def test_config_without_a_deployment_key_is_refused_naming_it(tmp_path, key):
    config = tmp_path / 'config.toml'
    config.write_text(without(EXAMPLE.read_text(), key))
    with pytest.raises(ValueError, match=f'config: missing key {key}$'):
        store.load_config(config)


@pytest.mark.parametrize('value,error', [
    ('"inbox"', "config: delivery must be one of drop, paseka, got 'inbox'$"),
])
def test_delivery_without_an_adapter_is_refused_at_load(tmp_path, value, error):
    config = tmp_path / 'config.toml'
    config.write_text(EXAMPLE.read_text().replace('delivery = "drop"', f'delivery = {value}'))
    with pytest.raises(ValueError, match=error):
        store.load_config(config)


def example_with(tmp_path, adapter, without_keys=(), key=bytes(32), mode=0o600):
    """The example config selecting `adapter`, with its texts, the fake inbox library, an inbox and a producer key file
    holding `key` at `mode` (none for None) under tmp_path, without the top-level `without_keys`."""
    key_file = tmp_path / 'producer.key'
    if key is not None:
        key_file.write_bytes(key)
        key_file.chmod(mode)
    text = (EXAMPLE.read_text().replace('delivery = "drop"', f'delivery = "{adapter}"')
            .replace('"/srv/hive/keys/hive-producer.key"', f'"{key_file}"').replace('"texts/', f'"{EXAMPLE.parent}/texts/')
            .replace('"/srv/hive/inbox-library"', f'"{HERE / "fake_inbox_library"}"')
            .replace('"/srv/hive/data/owner-inbox"', f'"{tmp_path / "inbox"}"'))
    for key_name in without_keys:
        text = without(text, key_name)
    config = tmp_path / 'config.toml'
    config.write_text(text)
    return config


@pytest.mark.parametrize('adapter,unused', [('drop', ('inbox_socket', 'inbox_producer_key_file')),
                                            ('paseka', ('inbox', 'inbox_library'))])
def test_config_needs_only_the_keys_of_the_selected_adapter(tmp_path, adapter, unused):
    cfg = store.load_config(example_with(tmp_path, adapter, unused))
    assert type(delivery.open_adapter(cfg)) is delivery.ADAPTERS[adapter]


@pytest.mark.parametrize('adapter,key', [('drop', 'inbox'), ('drop', 'inbox_library'),
                                         ('paseka', 'inbox_socket'), ('paseka', 'inbox_producer_key_file')])
def test_config_without_a_key_of_the_selected_adapter_is_refused_naming_it(tmp_path, adapter, key):
    with pytest.raises(ValueError, match=f'config: missing key {key}$'):
        store.load_config(example_with(tmp_path, adapter, [key]))


@pytest.mark.parametrize('key,mode,error', [
    (None, 0o600, 'No such file or directory'),
    (bytes(31), 0o600, 'must hold 32 bytes, got 31'),
    (bytes(33), 0o600, 'must hold 32 bytes, got 33'),
    (bytes(40), 0o600, 'must hold 32 bytes, got 33'),  # a longer file is read no further than its 33rd byte
    (bytes(32), 0o640, r'open to group or others \(mode 640\)'),
    (bytes(32), 0o604, r'open to group or others \(mode 604\)'),
])
def test_bad_producer_key_file_is_refused_at_load_naming_the_key(tmp_path, key, mode, error):
    with pytest.raises(ValueError, match=f'^config: inbox_producer_key_file {re.escape(str(tmp_path))}/producer.key: {error}$'):
        store.load_config(example_with(tmp_path, 'paseka', key=key, mode=mode))


@pytest.mark.parametrize('value,got', [('""', "''"), ('5', '5')])
def test_an_inbox_socket_that_is_no_path_is_refused_at_load_naming_the_key(tmp_path, value, got):
    config = example_with(tmp_path, 'paseka', ['inbox_socket'])
    config.write_text(f'inbox_socket = {value}\n' + config.read_text())
    with pytest.raises(ValueError, match=f'^config: inbox_socket must be a path, got {got}$'):
        store.load_config(config)


@pytest.mark.parametrize('table,error', [
    ('max_tokens = 1\ntimeout_s = 1\n', 'missing key steward.route$'),
    ('route = "Not An Alias"\nmax_tokens = 1\ntimeout_s = 1\n', 'steward.route must be a C4G route alias'),
    ('route = "steward"\ntimeout_s = 1\n', 'missing key steward.max_tokens$'),
    ('route = "steward"\nmax_tokens = 1.5\ntimeout_s = 1\n', 'steward.max_tokens must be a positive number'),
    ('route = "steward"\nmax_tokens = 1\ntimeout_s = 0\n', 'steward.timeout_s must be a positive number'),
])
def test_steward_table_is_checked_at_load(tmp_path, table, error):
    config = tmp_path / 'config.toml'
    config.write_text(without(EXAMPLE.read_text(), 'steward') + '\n[steward]\n' + table)
    with pytest.raises(ValueError, match=error):
        store.load_config(config)


@pytest.mark.parametrize('old,new,error', [
    ('tag_launcher = false\n', '', 'missing key vendors.codex.tag_launcher$'),
    ('tag_launcher = true\n', 'tag_launcher = "yes"\n', "vendors.claude.tag_launcher must be true or false, got 'yes'"),
])
def test_vendor_tag_launcher_is_checked_at_load(tmp_path, old, new, error):
    config = tmp_path / 'config.toml'
    config.write_text(EXAMPLE.read_text().replace(old, new))
    with pytest.raises(ValueError, match=error):
        store.load_config(config)


def test_config_is_required(monkeypatch):
    monkeypatch.delenv('HIVE_CONFIG', raising=False)
    with pytest.raises(ValueError, match='HIVE_CONFIG is not set'):
        store.load_config()


def cli(name):
    spec = importlib.util.spec_from_file_location(name, HERE.parents[1] / 'scripts' / 'hive.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_migrate_command_makes_the_store_opens_one_of_alpha9_and_refuses_an_older_one(tmp_path, monkeypatch, capsys):
    """`hive.py migrate`, which deploy/install.sh runs with a new release's code before it switches to it
    (ADR-0158): it makes a new store and a second run changes nothing; a store of v0.1.0-alpha.9 gains the columns
    added since; an older store is refused with one stderr line naming it and left as it is."""
    monkeypatch.setenv('HIVE_CONFIG', str(example_with(tmp_path, 'drop')))
    migrate = cli('hive_cli_migrate')
    new, alpha9, old = tmp_path / 'new.db', tmp_path / 'alpha9.db', tmp_path / 'old.db'
    alpha9_store(alpha9)
    alpha9_store(old, 'ALTER TABLE cards DROP COLUMN via')
    for db in (new, new, alpha9):
        monkeypatch.setenv('HIVE_DB', str(db))
        before = schema(db) if db.exists() else None
        assert migrate.main(['migrate']) == 0
        assert capsys.readouterr().out == f'migrated {db}: the store has the schema of this release\n'
        assert before in (None, schema(db)) or db == alpha9
    added = sqlite3.connect(alpha9)
    assert store.lacking(added) == []
    added.close()
    monkeypatch.setenv('HIVE_DB', str(old))
    before = schema(old)
    assert migrate.main(['migrate']) == 1
    out, err = capsys.readouterr()
    assert out == '' and len(err.splitlines()) == 1
    assert err.startswith(f'hive: store {old} is older than v0.1.0-alpha.9 (it lacks cards.via): ')
    assert schema(old) == before


def test_gate_timeout_is_the_card_override_else_the_config_else_300():
    assert store.gate_timeout({}) == 300
    assert store.gate_timeout({'gate_timeout_s': 120}) == 120
    assert store.gate_timeout({'gate_timeout_s': 120}, {'gate_timeout': None}) == 120
    assert store.gate_timeout({'gate_timeout_s': 120}, {'gate_timeout': 45.5}) == 45.5
