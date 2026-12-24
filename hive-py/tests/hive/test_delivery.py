"""Result delivery goes to the owner inbox; the Hive has no direct Telegram sender. Which outbox rows a publication
hands over, what it journals of each and the whole payload the secretary gets."""
import json
from pathlib import Path

import pytest
from test_audit345 import report_run
from test_hive import before_next_lock, env, hive_cli, mk  # noqa: F401
from test_run_handling import journaled
from test_turn_card import inbox, turns  # noqa: F401
from hive import api, store


def finished_card(conn, destination='owner-inbox', stdout='', state='done', script=None):
    cid = api.create(conn, title='synthetic', goal='check', acceptance='true', step=1,
                     source='system:test', created_by='secretary', deliver=destination, script=script)[0]
    with store.tx(conn):
        c = conn.execute('SELECT * FROM cards WHERE id=?', (cid,)).fetchone()
        store.cas_card(conn, c, 'running', round=1)
        conn.execute("""INSERT INTO runs(card_id,round,role,vendor,model,effort,step,prompt,status,started_at,report,exit_code)
                        VALUES(?,1,'worker','script','','',1,'','exited',0,?,?)""", (cid, stdout, 0 if state == 'done' else 7))
    return cid


def test_watch_telegram_result_reaches_inbox_with_full_text(env, tmp_path, monkeypatch):
    _, conn, d = env
    script = tmp_path / 'job.sh'
    script.write_text('exit 0')
    text = 'full collector result ' * 200
    cid = finished_card(conn, stdout=text, script=str(script))
    conn.execute("INSERT INTO runs(card_id,round,role,vendor,model,effort,step,prompt,status,started_at,report) VALUES(?,1,'reviewer','fake','','',1,'','exited',1,'PASS reviewer')", (cid,))
    # watch.check routes a watch child with news to `telegram`; it is published to the owner inbox too.
    conn.execute("UPDATE cards SET deliver='telegram' WHERE id=?", (cid,))
    conn.commit()
    with store.tx(conn):
        d.finish(conn.execute('SELECT * FROM cards WHERE id=?', (cid,)).fetchone(), 'done', 'gate passed')
    assert d.publish() == 1
    assert d.publish() == 0
    event_id = conn.execute('SELECT event_id FROM outbox').fetchone()[0]
    packet = d.adapter().inbox.get(event_id)
    assert packet is not None
    assert json.loads(d.adapter().inbox.packets[event_id]['payload'])['text'] == text


def test_long_result_text_is_bounded(env):
    _, conn, d = env
    cid = finished_card(conn, stdout='я' * 12000)
    with store.tx(conn):
        d.finish(conn.execute('SELECT * FROM cards WHERE id=?', (cid,)).fetchone(), 'done', 'gate passed')
    assert d.publish() == 1
    event_id = conn.execute('SELECT event_id FROM outbox').fetchone()[0]
    payload = json.loads(d.adapter().inbox.packets[event_id]['payload'])
    assert payload['text'] == 'я' * 8000
    assert payload['text_truncated'] is True


def test_create_takes_owner_inbox_or_local_and_local_stays_local(env, monkeypatch):
    """No destination and `telegram`, the spelling v0.1.0-alpha.9's CLI showed, are owner-inbox."""
    _, conn, d = env
    with pytest.raises(api.CardError, match='deliver must be owner-inbox or local'):
        finished_card(conn, destination='inbox')
    for destination in (None, 'telegram'):
        cid = finished_card(conn, destination=destination)
        assert conn.execute('SELECT deliver FROM cards WHERE id=?', (cid,)).fetchone()[0] == 'owner-inbox'
    local = finished_card(conn, destination='local')
    with store.tx(conn):
        d.finish(conn.execute('SELECT * FROM cards WHERE id=?', (local,)).fetchone(), 'done', 'gate passed')
    monkeypatch.setattr(d, 'deliver', lambda *a: pytest.fail('local published'))
    assert d.publish() == 1


def test_cli_takes_the_telegram_spelling_of_owner_inbox(env, monkeypatch, capsys):
    """A script written for v0.1.0-alpha.9's CLI, whose usage showed `--deliver telegram`, keeps working; the usage
    shows only owner-inbox and local."""
    cfg, conn, _ = env
    assert hive_cli(monkeypatch, cfg, 'create', '--title', 'collector', '--goal', 'check', '--acceptance', 'true',
                    '--step', '1', '--source', 'system:test', '--created-by', 'secretary', '--deliver', 'telegram') == 0
    assert conn.execute('SELECT deliver FROM cards').fetchone()[0] == 'owner-inbox'
    with pytest.raises(SystemExit):
        hive_cli(monkeypatch, cfg, 'create', '--help')
    assert '--deliver owner-inbox|local' in capsys.readouterr().out


def test_cli_flags_and_missing_agent_acceptance(env, tmp_path, monkeypatch):
    cfg, conn, _ = env
    script = tmp_path / 'job.sh'
    script.write_text('exit 0')
    base = ['create', '--title', 'cron', '--goal', 'check', '--step', '1', '--source', 'test', '--created-by', 'secretary']
    assert hive_cli(monkeypatch, cfg, *base, '--cron', '0 8 * * *', '--tz', 'UTC', '--script', str(script),
                    '--script-timeout', '10', '--deliver', 'local') == 0
    card = conn.execute('SELECT * FROM cards').fetchone()
    assert card['kind'] == 'recurring' and card['series_tz'] == 'UTC' and card['script_timeout'] == 10
    with pytest.raises(SystemExit):
        hive_cli(monkeypatch, cfg, *base)


# ── what a publication does with each row ────────────────────────────────

def queue_event(conn, cid, kind, **payload):
    """An unpublished outbox row about card `cid`, published after the rows queued before it; returns its event id."""
    n = conn.execute('SELECT count(*) FROM outbox').fetchone()[0]
    event_id = f'hive:{cid}:{kind}:{n}'
    conn.execute('INSERT INTO outbox(event_id,card_id,kind,payload,source_ts,created_at) VALUES(?,?,?,?,1,?)',
                 (event_id, cid, kind, json.dumps(payload), n))
    return event_id


@pytest.mark.parametrize('kind,payload', [
    ('provider_outage', {}), ('reminder_due', {}), ('watchdog_alert', {}), ('task_result', {'loop_stopped': True}),
    ('task_blocked', {'state': 'missed'}), ('task_blocked', {'disputed': {'by': 'judge'}}),
    ('task_blocked', {'owner_question': {'question': 'which ledger?'}})],
    ids=['provider', 'reminder', 'watchdog', 'loop', 'missed', 'disputed', 'question'])
def test_an_event_the_secretary_must_act_on_leaves_even_a_local_card(turns, inbox, kind, payload):  # noqa: F811
    _, conn, d, _ = turns
    cid = mk(conn, 'local', deliver='local')
    event_id = queue_event(conn, cid, kind, **payload)
    assert journaled(conn, cid, d.publish) == (1, [('secretary_event', {'event_id': event_id, 'kind': kind})])
    assert [e.id for e in inbox.events] == [event_id]


def test_a_quiet_series_result_without_a_parsed_result_stays_local(turns, inbox):  # noqa: F811
    _, conn, d, _ = turns
    cid = mk(conn, 'quiet period')
    conn.execute("UPDATE cards SET card_class='series_run', owner_visible=0 WHERE id=?", (cid,))
    event_id = queue_event(conn, cid, 'task_result', state='done')
    assert journaled(conn, cid, d.publish) == (1, [
        ('result_delivered', {'event_id': event_id, 'destination': 'local'})])
    assert inbox.events == []


def test_an_event_of_a_card_the_store_does_not_hold_reaches_the_inbox(turns, inbox):  # noqa: F811
    _, conn, d, _ = turns
    event_id = queue_event(conn, 'h_00000000', 'task_result', state='done')
    assert d.publish() == 1
    assert [(e.id, json.loads(e.payload)) for e in inbox.events] == [(event_id, {'state': 'done'})]


def test_a_row_that_cannot_be_published_keeps_its_error_and_not_the_next_one_waiting(turns, inbox):  # noqa: F811
    _, conn, d, _ = turns
    cid = mk(conn, 'two events')
    broken, whole = (queue_event(conn, cid, 'task_result', state='done') for _ in range(2))
    conn.execute("UPDATE outbox SET payload='{' WHERE event_id=?", (broken,))
    assert d.publish() == 1
    assert [e.id for e in inbox.events] == [whole]
    [row] = conn.execute('SELECT event_id, error FROM outbox WHERE published_at IS NULL').fetchall()
    assert row['event_id'] == broken and row['error'].startswith('JSONDecodeError: ')


def test_a_row_another_process_published_meanwhile_is_not_journaled_again_nor_ends_the_pass(turns, inbox,  # noqa: F811
                                                                                           monkeypatch):
    _, conn, d, _ = turns
    cid = mk(conn, 'local', deliver='local')
    first, second = (queue_event(conn, cid, 'task_result', state='done') for _ in range(2))
    before_next_lock(monkeypatch, lambda: conn.execute('UPDATE outbox SET published_at=1 WHERE event_id=?', (first,)))
    assert journaled(conn, cid, d.publish) == (1, [
        ('result_delivered', {'event_id': second, 'destination': 'local'})])


@pytest.mark.parametrize('length,truncated', [(8000, False), (8001, True)])
def test_the_secretary_gets_the_bounded_summary_the_report_and_who_may_see_the_card(turns, inbox, length,  # noqa: F811
                                                                                   truncated):
    _, conn, d, _ = turns
    cid = mk(conn, 'long result', owner_visible=True)
    report_run(conn, cid, 1, 't' * length)
    queue_event(conn, cid, 'task_result', state='done', result_line='r' * 2001, report_excerpt='e' * 2501)
    assert d.publish() == 1
    [event] = inbox.events
    assert json.loads(event.payload) == {
        'state': 'done', 'result_line': 'r' * 2000, 'report_excerpt': 'e' * 2500, 'card_class': 'system',
        'owner_visible': True, 'text': 't' * 8000, 'text_truncated': truncated}
