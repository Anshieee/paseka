"""What `observe` reports of a store at a given time: each anomaly whole, and none before its limit has passed."""
import pytest
from test_delivery import queue_event
from test_hive import env, mk  # noqa: F401
from test_inspect import running
from test_script_executor import create as script_card
from hive import dispatcher, store


def anomalies(conn, cfg, now, ticked=0):
    """What observe reports at `now`, `ticked` seconds after the dispatcher's last tick."""
    store.meta_set(conn, 'dispatcher_tick', {})
    conn.execute("UPDATE meta SET at=? WHERE key='dispatcher_tick'", (now - ticked,))
    return dispatcher.observe(conn, cfg, now=now)


def test_a_dispatcher_is_silent_past_300_seconds_without_a_tick_or_before_its_first(env):
    cfg, conn, _ = env
    assert dispatcher.observe(conn, cfg, now=1000.0) == [{'kind': 'dispatcher_silent', 'last_tick_age_s': None}]
    assert anomalies(conn, cfg, 1000.0, ticked=300) == []
    assert anomalies(conn, cfg, 1000.0, ticked=300.5) == [{'kind': 'dispatcher_silent', 'last_tick_age_s': 300}]


@pytest.mark.parametrize('state,retry_at,since', [
    ('running', None, 1000), ('running', 5000, 1000), ('check', None, 1000), ('check', 5000, 5000),
    ('check', 500, 1000)],
    ids=['running', 'running-with-retry', 'check', 'judge-retry', 'past-judge-retry'])
@pytest.mark.parametrize('script', [False, True], ids=['head', 'script'])
def test_a_card_is_stuck_past_one_and_a_half_times_its_limit(env, tmp_path, state, retry_at, since, script):
    """The age of a check starts when a judge retry falls due."""
    cfg, conn, _ = env
    cid = script_card(conn, tmp_path, script_timeout=40) if script else mk(conn, 'head')
    conn.execute('UPDATE cards SET state=?, updated_at=1000, retry_at=? WHERE id=?', (state, retry_at, cid))
    limit = 60 if script else 1800  # [timeouts] gives step 1 1200 s
    assert anomalies(conn, cfg, since + limit) == []
    assert anomalies(conn, cfg, since + limit + 0.5) == [{'kind': 'stuck', 'card': cid, 'state': state, 'age_s': limit}]


@pytest.mark.parametrize('retry_at,since', [(None, 1000), (5000, 5000), (500, 1000)],
                         ids=['no-retry', 'retry', 'past-retry'])
def test_a_card_is_queued_long_past_an_hour_since_it_could_start(env, retry_at, since):
    cfg, conn, _ = env
    cid = mk(conn, 'queued')
    conn.execute("UPDATE cards SET state='queued', updated_at=1000, retry_at=? WHERE id=?", (retry_at, cid))
    assert anomalies(conn, cfg, since + 3600) == []
    assert anomalies(conn, cfg, since + 3600.5) == [{'kind': 'queued_long', 'card': cid, 'age_s': 3600}]


def test_a_blocked_card_is_reported_with_its_reason_for_a_day(env):
    cfg, conn, _ = env
    cid = mk(conn, 'blocked')
    conn.execute("UPDATE cards SET state='blocked', block_reason='gate exit 1', finished_at=1000 WHERE id=?", (cid,))
    assert anomalies(conn, cfg, 87399.5) == [{'kind': 'blocked_24h', 'card': cid, 'reason': 'gate exit 1'}]
    assert anomalies(conn, cfg, 87400) == []


def test_an_unpublished_event_is_reported_with_the_error_of_its_last_try(env):
    cfg, conn, _ = env
    event_id = queue_event(conn, 'h_00000000', 'task_result', state='done')
    conn.execute("UPDATE outbox SET error='OSError: secretary unreachable' WHERE event_id=?", (event_id,))
    assert anomalies(conn, cfg, 1000.0) == [
        {'kind': 'event_unpublished', 'card': 'h_00000000', 'error': 'OSError: secretary unreachable'}]


def test_a_steer_stop_is_stuck_once_its_run_outlives_the_grace(env):
    cfg, conn, _ = env
    cid = mk(conn, 'steered')
    rid = running(conn, cid, None, None)
    store.event(conn, cid, 'steer_stop', {'run': rid}, at=1000.0)
    assert anomalies(conn, cfg, 1060.0) == []
    assert anomalies(conn, cfg, 1060.5) == [{'kind': 'steer_stop_stuck', 'card': cid, 'run': rid, 'age_s': 60}]
