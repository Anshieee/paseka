"""The result a finished card hands to the secretary: every field of a done and of a blocked card, the report's excerpt,
the note, and the text the outbox keeps."""
import pytest
from test_hive import env, mk  # noqa: F401
from test_judge import REPORT, in_check
from hive import api

RESULT, NEWS = 'result_note', 'series_news_note'


def reported(conn, report, tail=None):
    """A card whose worker wrote `report`, with `tail` as the stored end of it."""
    cid = in_check(conn)
    conn.execute('UPDATE runs SET report=?, report_tail=? WHERE card_id=?', (report, tail, cid))
    return cid


def test_a_done_card_hands_over_its_task_runs_gate_and_report(env):
    cfg, conn, d = env
    cid = in_check(conn, review=('PASS', 'The totals match.'))
    conn.execute("UPDATE runs SET duration_s=12.34 WHERE card_id=? AND role='worker'", (cid,))
    conn.execute("UPDATE cards SET workdir='ledger-workspace' WHERE id=?", (cid,))
    assert d.result_payload(cid, 'done', 'judge done') == {
        'result_line': 'RESULT: done, the totals add up.', 'result': {'news': False, 'series_stopped': False},
        'card_class': api.card_row(conn, cid)['card_class'], 'owner_visible': False, 'loop_stopped': False,
        'source': 'hive', 'card_id': cid, 'state': 'done', 'reason': 'judge done', 'title': 'sum the ledger',
        'goal': 'write the totals', 'acceptance': 'echo gate-says-ok', 'created_by': 'secretary',
        'card_source': 'system:test', 'step': 1, 'rounds': 1, 'review': True,
        'heads': ['worker:fake/fake:exited', 'reviewer:fake/fake:exited:PASS'], 'duration_s': 12.3,
        'gate': {'exit': 0, 'passed': True}, 'report_excerpt': REPORT, 'steers': [], 'workdir': 'ledger-workspace',
        'next_actor': 'secretary', 'how_to_read': f'hive.py show {cid}', 'note': cfg['texts'][RESULT]}


def test_a_blocked_card_without_a_run_hands_over_its_task_and_empty_results(env):
    cfg, conn, d = env
    cid = mk(conn, '[ok] never started')
    conn.execute("UPDATE cards SET state='blocked' WHERE id=?", (cid,))
    assert d.result_payload(cid, 'blocked', 'no vendor') == {
        'result_line': '', 'result': {'news': False, 'series_stopped': False},
        'card_class': api.card_row(conn, cid)['card_class'], 'owner_visible': False, 'loop_stopped': False,
        'source': 'hive', 'card_id': cid, 'state': 'blocked', 'reason': 'no vendor', 'title': '[ok] never started',
        'goal': 'make out.txt', 'acceptance': 'test -s out.txt', 'created_by': 'secretary',
        'card_source': 'system:test', 'step': 1, 'rounds': 0, 'review': False, 'heads': [], 'duration_s': 0,
        'gate': None, 'report_excerpt': '', 'steers': [], 'workdir': None, 'next_actor': 'secretary',
        'how_to_read': f'hive.py show {cid}', 'note': cfg['texts'][RESULT]}


def test_a_worker_without_a_report_leaves_the_result_empty(env):
    _, conn, d = env
    payload = d.result_payload(reported(conn, None), 'blocked', 'worker crashed')
    assert (payload['result_line'], payload['report_excerpt']) == ('', '')


def test_a_stopped_series_says_so_without_a_marker_in_the_report(env):
    _, conn, d = env
    cid = reported(conn, 'RESULT: done')
    conn.execute('UPDATE cards SET series_stopped=1000 WHERE id=?', (cid,))
    assert d.result_payload(cid, 'done', 'gate passed')['result'] == {'news': False, 'series_stopped': True}


def test_a_report_over_2500_characters_is_its_first_line_and_its_stored_end(env):
    _, conn, d = env
    whole = 'RESULT: done\n' + 'x' * 2487
    excerpts = [d.result_payload(reported(conn, report, 'the stored end'), 'done', 'gate passed')['report_excerpt']
                for report in (whole, whole + 'x')]
    assert excerpts == [whole, 'RESULT: done\nthe stored end']


@pytest.mark.parametrize('series,line,note', [
    (True, 'RESULT: done [NEWS]', NEWS), (True, 'RESULT: done', RESULT), (True, 'done [NEWS]', RESULT),
    (False, 'RESULT: done [NEWS]', RESULT)])
def test_only_news_of_a_series_come_with_the_note_about_news(env, series, line, note):
    cfg, conn, d = env
    cid = reported(conn, line)
    if series:
        conn.execute("UPDATE cards SET card_class='series_run' WHERE id=?", (cid,))
    assert d.result_payload(cid, 'done', 'gate passed')['note'] == cfg['texts'][note]


def test_the_outbox_keeps_a_result_readable_in_any_script(env):
    _, conn, d = env
    cid = mk(conn, '[ok] café')
    d.finish(api.card_row(conn, cid), 'blocked', 'the café is closed')
    [row] = conn.execute('SELECT payload FROM outbox WHERE card_id=?', (cid,)).fetchall()
    assert '"reason": "the café is closed"' in row['payload']
