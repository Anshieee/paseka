#!/usr/bin/env python3
"""Hive (Улей) CLI. The config comes from --config or HIVE_CONFIG.

  hive.py create --title T --goal G (--acceptance 'CMD' | --accept-review 'CRITERIA') --step 1..5 --source S --created-by secretary
                 [--review] [--body B] [--type T] [--idem KEY] [--hold | --not-before TIMESTAMP]
                 [--recheck-every DURATION] [--recheck-until TIMESTAMP] [--recheck-max COUNT] [--blocked-by CARD ...]
                 [--epic | --parent EPIC [--optional]] [--assignee EXECUTOR [--on-unavailable wait|fallback]]
                 [--model ID [--effort E]] [--executor NAME [--on-unavailable wait|fallback]]
                 [--every DURATION | --cron EXPR [--tz IANA] [--misfire skip|latest] [--start-window HH:MM-HH:MM]]
                 [--max-runs N] [--until TIMESTAMP] [--overlap skip|queue]
                 [--script PATH [--script-timeout SECONDS]] [--deliver owner-inbox|local] [--tag TAG]
                 [--reminder TEXT] [--urgent] [--via NAME] [--privileged] [--wait SECONDS] [--json]
  hive.py list [--state S ...] [--class C] [--parent EPIC] [--followup-of CARD] [--creator ACTOR]
                 [--placement board|hidden] [--query TEXT] [--limit N] [--json]
  hive.py board [--json] [--archive [--limit N]]   columns in progress, waiting (with a badge) and done;
                 --archive adds the archived cards, newest first
  hive.py show CARD [--json] [--prompts]
  hive.py inspect CARD [--json] [--no-github]   the card from the inside, read-only: every round's runs, reports,
                 gate and verdict; the live heads' processes, the commands and pull requests they wait on;
                 queue position and slot holders; links; steers with their text; deliveries to the owner inbox;
                 the workspace's files
  hive.py health [--json]   the hive read-only: config limits, the dispatcher's last tick, slot holders, queue,
                 series, outbox
  hive.py file CARD PATH [--offset N] [--limit N]   one file (JSON) of the card's workspace, read-only; PATH is
                 relative to it, or @out/NAME for a results file the card's goal names
  hive.py reader            the hive read only for one long-lived client (the dashboard's paseka-api): JSON lines of
                 board and card requests on stdin, one answer line each on stdout, until stdin ends (hive/reader.py)
  hive.py migrate           make the store, or check that it holds this release's schema, and exit; deploy/install.sh
                 runs it with the new release's code before it switches to it (ADR-0158)
  hive.py release CARD      lift a not_before hold (trigger happened)
  hive.py retry-now CARD [--by ACTOR]   lift the retry backoff of a queued card: its next round starts at the next
                 tick; exit 2 for a card that waits for no retry
  hive.py resolve CARD (accept|rework) [TEXT] [--by ACTOR]   the author decides a disputed card: accept closes it
                 done with the worker's result, rework starts a new round with TEXT as its instructions
  hive.py ask CARD QUESTION [--by ACTOR]   the running head of CARD asks the owner QUESTION: the card waits blocked
                 for the owner's answer while the head goes on, and the question goes to the owner inbox
  hive.py answer CARD TEXT [--by ACTOR]   the owner's answer to the question CARD waits on: a running head gets it as a
                 steer, an ended head as the instructions of the card's next round (a turn card: `answer JOB`)
  hive.py register-turn --turn TURN --title T --goal G --description D --details X --created-by ACTOR [--json]
                 register the engine's detached owner turn TURN, already running, as a `turn` card created running
                 that holds a head slot on the urgent lane; again with the same TURN: only a new title and description
  hive.py turn-ended JOB    the engine's notice that the turn of the turn card whose job is JOB ended: its run is polled
                 at the dispatcher's next pass, and the daemon wakes for it; exit 2 for a job of no turn card,
                 3 when the run already ended; a repeat changes nothing
  hive.py accept-review CARD CRITERIA [--by ACTOR]   give a task card that has not reached its gate a judge
  hive.py cancel CARD [--reason TEXT] [--by OWNER|secretary]   cancel and wait for active heads to exit;
                 OWNER is config owner_actor
  hive.py stop CARD [--by ACTOR]   a recurring card creates no further instances; existing ones run on
  hive.py reminder claim CARD [--by ACTOR]   take a due reminder; stops its unclaimed fallback
  hive.py reminder send CARD [--text TEXT] [--by ACTOR]   send a claimed reminder through paseka-tg notify, the original
                 text without --text; prints the Telegram receipt
  hive.py reminder withdraw CARD --reason TEXT [--by ACTOR]   withdraw a claimed reminder; nothing is sent
  hive.py watchdog          one run of the stall watchdog (its timer's oneshot): sends the overdue alerts, makes an
                 alert of each stall condition past its cooldown, publishes them; prints a JSON summary,
                 exit 1 after a source named in [watchdog] failed
  hive.py cooldown list [--json]   the active provider (vendor) and executor cooldowns: kind, name, until, failures
                 or reason
  hive.py cooldown clear NAME --reason TEXT [--by ACTOR]   lift the active cooldowns of vendor or executor NAME once
                 its cause is fixed; journals cooldown_cleared; exit 2 when none is active
  hive.py assign CARD (EXECUTOR | --none) [--on-unavailable wait|fallback] [--by ACTOR]
                 set or remove the worker executor (a [vendors.*] name) of a created, queued or waiting card
  hive.py tag CARD (TAG | --none) [--by ACTOR]   set or clear the user tag qb binds to a login; not on a final card
  hive.py depend CARD BLOCKER [--by ACTOR]     CARD waits in blocked until BLOCKER is done
  hive.py undepend CARD BLOCKER [--by ACTOR]   drop that dependency; the dispatcher unblocks CARD on its tick
  hive.py attach CARD EPIC [--optional] [--by ACTOR]   CARD becomes a child of EPIC (required unless --optional)
  hive.py detach CARD EPIC [--by ACTOR]                CARD leaves EPIC
  hive.py steer CARD TEXT [--by ACTOR]   deliver a clarification into the live worker session;
                 restart only if unavailable; `show` prints delivery and the transport method
  hive.py tick              one dispatcher pass (the systemd service runs `daemon`)
  hive.py daemon [--interval 10]   a pass every INTERVAL seconds, or at once after a `turn-ended`
  hive.py observe           anomalies JSON for the 30-min observer cron (exit 0 always)
  hive.py ladder            the step -> heads table from the config
"""
import argparse
import datetime as dt
import json
import re
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from hive import api, store, dispatcher, heads, isolate, liveness, delivery, inspect, reminder, wake, watchdog  # noqa: E402

TZ = dt.timezone(dt.timedelta(hours=1))
# `create --hold` parks a card with not_before this far ahead, until `release`; the board reads a hold more than
# OPEN_HOLD_S ahead as such an open one.
HOLD_S = 10 * 365 * 86400
OPEN_HOLD_S = 365 * 86400


def ts(v, tz):
    """`v` in the time zone `tz` as DD.MM HH:MM:SS, with the year (DD.MM.YYYY) when it is not the current one."""
    if not v:
        return '—'
    from zoneinfo import ZoneInfo
    at = dt.datetime.fromtimestamp(v, ZoneInfo(tz))
    this_year = dt.datetime.fromtimestamp(time.time(), ZoneInfo(tz)).year
    return at.strftime('%d.%m %H:%M:%S' if at.year == this_year else '%d.%m.%Y %H:%M:%S')


def until_text(entry, now, tz):
    """The ' until ...' of a waiting board entry: 'until released' for an open --hold, else its time."""
    if entry['until'] is None:
        return ''
    if entry['cause'] == 'hold' and entry['until'] - now > OPEN_HOLD_S:
        return ' until released'
    return f" until {ts(entry['until'], tz)}"


def span(seconds):
    """A compact duration: 45s, 12m, 3h, 2d."""
    for unit, size in (('d', 86400), ('h', 3600), ('m', 60)):
        if seconds >= size:
            return f'{int(seconds // size)}{unit}'
    return f'{int(seconds)}s'


def parse_deny_tools(value):
    try:
        return api.normalize_deny_tools(value.split(','))
    except api.CardError as e:
        raise argparse.ArgumentTypeError(str(e)) from e


def parse_duration(value):
    match = re.fullmatch(r'([1-9][0-9]*)([smhd])', value)
    if match is None:
        raise argparse.ArgumentTypeError('must be a positive Ns, Nm, Nh, or Nd duration')
    return int(match.group(1)) * {'s': 1, 'm': 60, 'h': 3600, 'd': 86400}[match.group(2)]


def parse_timestamp(value):
    try:
        parsed = dt.datetime.fromisoformat(value)
    except ValueError as e:
        raise argparse.ArgumentTypeError('must be an offset-aware ISO-8601 timestamp') from e
    if parsed.tzinfo is None or parsed.utcoffset() is None:
        raise argparse.ArgumentTypeError('must be an offset-aware ISO-8601 timestamp')
    return parsed.timestamp()


def print_inspect(s, tz):
    c = s['card']
    print(f"{s['card_id']} [{c['state']}{'/' + c['wait_reason'] if c['wait_reason'] else ''}] round {c['round']}  {c['title']}")
    q = s['queue']
    where = q['column'] or '-'
    if q['wait']:
        where += f" [{q['wait']['badge']}] {q['wait']['cause']}" + (f": {q['wait']['reason']}" if q['wait']['reason'] else '')
    if q.get('position'):
        where += f"  queue {q['position']}/{q['queue_length']}"
    if q.get('slots'):
        where += f"  slots {q['slots']['used']}/{q['slots']['limit_for_this_card']}"
    print(f"  board: {where}")
    if c['result']:
        print(f"  result: {c['result'].splitlines()[0][:240]}")
    if q.get('budget_wait'):
        bw = q['budget_wait']
        print(f"  budget wait ({span(bw['age_s'])} ago{', older than the config: stale' if bw['stale'] else ''}): {bw['vendors']}")
    if s.get('series'):
        sc = s['series']['schedule']
        rule = sc.get('cron') or (span(sc['every']) if sc.get('every') else '?')
        print(f"  series: {rule}{' ' + sc['tz'] if sc.get('tz') else ''}, runs {sc['created']}, next {ts(sc['next_start'], tz)}"
              f"{', stopped' if sc['stopped'] else ''}; holds a slot: {s['series']['holds_slot'] or 'no'}")
        for r in s['series']['last_runs']:
            print(f"    run {r['id']} #{r['period']} {r['state']} {ts(r['finished_at'], tz)}")
    links = s['links']
    for key in ('parent', 'followup_of', 'series'):
        if links[key]:
            print(f"  {key}: {links[key]['id']}")
    for key in ('children', 'followups', 'blocked_by', 'blocks'):
        if links[key]:
            print(f"  {key}: {', '.join(x['id'] + ':' + x['state'] for x in links[key])}")
    for h in s['heads']['heads']:
        print(f"  head run {h['run_id']} {h['role']} {h['model']}/{h['effort']} unit {h['unit']} for {span(h['running_s'])}")
        w = h['waiting_on']
        if w:
            print(f"    waiting on ({w['unit']}, {span(w['for_s'] or 0)}): {' '.join(w['command'].split())[:240]}")
            if w['now'] != w['command']:
                print(f"      now: {w['now'][:160]}")
        for u in h['linked_units']:
            print(f"    linked unit {u['unit']} populated={u['populated']} processes={u['processes']}")
        for p in h['pull_requests']:
            print(f"    PR #{p['pr']} {p['repo'] or ''} {p.get('state') or ''} checks {p.get('checks') or p.get('error')}"
                  + (f" failed {p['failed']}" if p.get('failed') else '') + (f" pending {p['pending']}" if p.get('pending') else ''))
        for wr in h['workflow_runs']:
            print(f"    workflow run {wr['run']} {wr['repo'] or ''} {wr.get('name') or ''} {wr.get('status') or ''} "
                  f"{wr.get('conclusion') or ''}{wr.get('error') or ''}")
        if h.get('log'):
            print(f"    log {h['log']['size']} bytes, last write {ts(h['log']['updated_at'], tz)}; last actions:")
        for a in h.get('actions') or []:
            print(f"      {ts(a['at'], tz) if a['at'] else '?'} {a['kind']}: {a['text'][:200]}")
    for r in s['heads'].get('repos') or []:
        lc = r['last_commit']
        pr = r['pull_request']
        print(f"  repo {r['path']} {r['repo'] or ''} branch {r['branch']}{' (dirty)' if r['dirty'] else ''}"
              f"{' ahead ' + str(r['ahead']) if r['ahead'] else ''}: {lc['sha'][:9]} {ts(lc['at'], tz)} {lc['subject'][:120]}")
        if pr:
            print(f"    PR #{pr['number']} {pr['state']} {pr['url']}" if 'error' not in pr else f"    PR: {pr['error'][:160]}")
    for r in s['rounds']:
        v = r['verdict']
        print(f"  round {r['round']}: {v['result'] + ' by ' + v['by'] + ' (' + str(v['detail']) + ')' if v else 'no verdict'}")
        for run in r['runs']:
            first = next((x for x in (run['report'] or '').splitlines() if x.strip()), '')
            print(f"    {run['role']} run {run['run_id']} {run['model']}/{run['effort']} {ts(run['started_at'], tz)}–"
                  f"{ts(run['ended_at'], tz)} {run['outcome'] or run['status']}{' ' + run['verdict'] if run['verdict'] else ''}"
                  f"{' (' + run['error'] + ')' if run['error'] else ''}  {first[:160]}")
        if r['judge'] and r['judge']['reason']:
            print(f"    judge {r['judge']['verdict']}: {r['judge']['reason'].splitlines()[0][:200]}")
    for st in s['steers']:
        print(f"  steer {st['id']} {st['delivery']}: {(st['text'] or '').splitlines()[0][:160] if st['text'] else ''}")
    for d in s['deliveries']:
        print(f"  delivery {d['event_id']}: published {ts(d['published_at'], tz)} → {d['destination']}"
              + (f" inbox {d['inbox']}" if d['destination'] == 'owner-inbox' else ' (quiet series run: kept local)'))
    print(f"  files: {', '.join(e['path'] for e in s['files']['entries'][:40])}")


def print_health(h, tz):
    d = h['dispatcher']
    print(f"dispatcher: {'ticking' if d['ticking'] else 'NOT ticking'}, last tick {ts(d['last_tick_at'], tz)}")
    sl = h['slots']
    print(f"slots: {sl['used']}/{sl['concurrency']} (urgent lane up to {sl['concurrency'] + sl['headroom']}); "
          f"scripts {len(sl['scripts'])}/{sl['script_concurrency']}")
    if h['resource_gate'] and h['resource_gate']['reason']:
        print(f"resource gate: {h['resource_gate']['reason']}")
    for r in sl['heads']:
        print(f"  run {r['run_id']} {r['card_id']} {r['role']} {r['card_class']}{' urgent' if r['urgent'] else ''} "
              f"since {ts(r['started_at'], tz)}  {r['title'][:80]}")
    for name, v in h['vendors_today'].items():
        print(f"vendor {name}: {'disabled' if v['disabled'] else 'enabled'}, runs today {v['runs_today']}"
              + (f" of {v['daily_runs']}" if v['daily_runs'] else ''))
    print(f"queue: {h['queue']['length']}")
    for q in h['queue']['next'][:10]:
        print(f"  {q['position']}. {q['card_id']} {q['state']} {q['admission_class']}  {q['title'][:80]}")
    print(f"cards: {h['cards_by_state']}")
    print(f"series: {len(h['series'])}")
    for x in h['series']:
        print(f"  {x['id']} next {ts(x['schedule']['next_start'], tz)} runs {x['schedule']['created']}  {x['title'][:80]}")
    print(f"outbox unpublished: {h['outbox']['unpublished']}")


def main(argv=None):
    ap = argparse.ArgumentParser(prog='hive.py')
    ap.add_argument('--config')
    sub = ap.add_subparsers(dest='cmd', required=True)
    c = sub.add_parser('create')
    c.add_argument('--title', required=True)
    c.add_argument('--goal', required=True)
    acceptance = c.add_mutually_exclusive_group()
    acceptance.add_argument('--acceptance', help='bash command; exit 0 = accepted')
    acceptance.add_argument('--accept-review', help='criteria the judge checks the report against (gate: REPORT.md non-empty); adds no reviewer, see --review')
    c.add_argument('--step', type=int, required=True, choices=range(1, 6))
    c.add_argument('--kind', choices=api.CLASSES, dest='card_class')
    c.add_argument('--owner-visible', action=argparse.BooleanOptionalAction, default=None)
    c.add_argument('--followup-of')
    c.add_argument('--source', required=True)
    c.add_argument('--created-by', required=True)
    c.add_argument('--review', action='store_true', help='independent review by the other vendor; off by default, only this flag turns it on (--accept-review does not)')
    c.add_argument('--deny-tools', type=parse_deny_tools, default=(),
                   help='comma-separated tool denials: browser,network,write')
    c.add_argument('--body', default='')
    c.add_argument('--body-file')
    c.add_argument('--type', dest='task_type', default='general')
    c.add_argument('--idem', dest='idem_key')
    c.add_argument('--gate-timeout', type=float, help='acceptance timeout in seconds')
    c.add_argument('--priority', type=int, default=None)
    c.add_argument('--urgent', action='store_true',
                   help='owner_task only: launch on the urgent lane, past the IO gate and above concurrency')
    schedule = c.add_mutually_exclusive_group()
    schedule.add_argument('--hold', action='store_true', help='park until `hive.py release` (card waits for a trigger)')
    schedule.add_argument('--not-before', type=parse_timestamp, help='offset-aware ISO-8601 time before which the card is held')
    c.add_argument('--recheck-every', type=parse_duration, help='positive Ns, Nm, Nh, or Nd recheck interval')
    c.add_argument('--recheck-until', type=parse_timestamp, help='offset-aware ISO-8601 recheck deadline')
    c.add_argument('--recheck-max', type=int, help='positive maximum number of rechecks')
    c.add_argument('--blocked-by', action='append', default=[], help='card id this card waits for (repeatable)')
    tree = c.add_mutually_exclusive_group()
    tree.add_argument('--epic', action='store_true', help='a container card: no heads, done when its required children are done and its acceptance passes')
    tree.add_argument('--parent', help='epic id this card is a child of')
    c.add_argument('--optional', action='store_true', help='with --parent: the epic does not wait for this child')
    c.add_argument('--assignee', help='worker executor: a [vendors.*] name the dispatcher can run')
    c.add_argument('--model', help='worker model id from the loaded ladder; implies its vendor as --assignee, '
                   'refuses a conflicting assignee or an epic; recurring instances copy the pin')
    c.add_argument('--effort', help='requires --model; an effort used by its ladder vendor; defaults to that '
                   'model at this step, otherwise required; reviewer keeps the other vendor and ladder head')
    c.add_argument('--panel', nargs='?', const=True,
                   help='independent members: model[:effort],model[:effort]; without a list, one ladder head per '
                   'configured runnable vendor at this step. Needs two distinct members across two vendors. '
                   'Each uses a slot and vendor budget, waits without substitution, and writes REPORT-<label>.md '
                   '(model name without vendor prefix or version, e.g. REPORT-opus.md, REPORT-astra.md; '
                   'collisions add effort, then a stable numeric suffix). '
                   'After all reports, a ladder synthesis head uses a slot and vendor budget to produce deliverables '
                   'and REPORT.md in the card workspace, where acceptance runs. REPORT.md must name every label. '
                   'Member or synthesis failure retries only that head; gate failure retries all members then synthesis. '
                   'Refuses model, effort, assignee, review, epic, recurring and steer')
    c.add_argument('--executor', help='external executor from [executors.*] (e.g. dots) instead of a head: the dispatcher '
                   'sends the card once per round when admitted (cooldown, max_parallel, daily_sends), polls for the '
                   'answer without a slot and gates its report; refuses assignee, model, effort, panel, epic, '
                   'recurring and a task type listed in its refuse_task_types')
    c.add_argument('--on-unavailable', default='wait',
                   help='wait (default) for the assignee, including provider failures, or fallback to the other '
                   'vendor\'s ladder head; model pins journal both models and never substitute within their vendor. '
                   'With --executor: wait while it is not admitted, or fallback to a ladder head when refused and '
                   'for the round after an executor timeout')
    cadence = c.add_mutually_exclusive_group()
    cadence.add_argument('--cron', help='five-field cron expression; unbounded unless max-runs or until is set')
    c.add_argument('--tz', help='IANA time zone for cron (default: config owner_tz)')
    c.add_argument('--misfire', choices=('skip', 'latest'), help='cron: skip expired minutes (default), or run the latest missed occurrence')
    c.add_argument('--start-window', help='cron script: local HH:MM-HH:MM, inclusive start, exclusive end; requires misfire skip')
    c.add_argument('--script', help='script file to execute without a model (shell/python or executable)')
    c.add_argument('--script-timeout', type=float, help='script timeout in seconds (default 300)')
    # `telegram` is the spelling of owner-inbox that v0.1.0-alpha.9 still showed; a script written for it keeps working.
    c.add_argument('--deliver', choices=('owner-inbox', 'local', 'telegram'), metavar='owner-inbox|local',
                   help='result destination (default owner-inbox)')
    cadence.add_argument('--every', type=parse_duration,
                   help='positive Ns, Nm, Nh, or Nd interval: a recurring card creating one instance per period')
    c.add_argument('--max-runs', type=int, help='with --every/--cron: maximum number of instances')
    c.add_argument('--until', type=parse_timestamp, help='with --every/--cron: offset-aware ISO-8601 time after which no instance starts')
    c.add_argument('--overlap', help='with --every/--cron: skip (default) a period while the previous instance runs, or queue it behind')
    c.add_argument('--tag', help='the user tag qb binds to a login: ^[a-z][a-z0-9_-]{0,63}$')
    c.add_argument('--via', help="the card's own access path of its heads, a [via.<name>] of the config (for example a "
                   'paid API key through the gateway): its heads run only on that path, never on the plain vendor')
    c.add_argument('--privileged', action='store_true',
                   help='its heads run without head isolation and may sudo; only the owner or the secretary sets it')
    c.add_argument('--reminder', help='a reminder: this text, verbatim, is due at --not-before or each period; '
                   'no head runs and the acceptance is optional')
    c.add_argument('--wait', type=float, default=0, help='block up to N seconds for done/blocked')
    c.add_argument('--json', action='store_true')
    ls = sub.add_parser('list')
    ls.add_argument('--state', action='append', choices=store.STATES,
                    help='filter states; cancelled cards are hidden unless explicitly selected')
    ls.add_argument('--class', dest='card_class', choices=api.CLASSES)
    ls.add_argument('--parent', help='only the children of this epic')
    ls.add_argument('--followup-of', help='only the followups of this card')
    ls.add_argument('--creator', dest='created_by', help='only cards this actor created')
    ls.add_argument('--placement', choices=inspect.PLACEMENTS,
                    help='board: on the board or its archive; hidden: schedule rules and series runs')
    ls.add_argument('--query', help='case-insensitive text in the title or goal')
    ls.add_argument('--limit', type=int, help='at most N cards (default 200; 20 with a filter)')
    ls.add_argument('--json', action='store_true')
    bd = sub.add_parser('board', help='the board: in progress, waiting with a badge, done within the window')
    bd.add_argument('--json', action='store_true')
    bd.add_argument('--archive', action='store_true', help='add the archived cards, newest first')
    bd.add_argument('--limit', type=int, default=50, help='with --archive: at most N archived cards (default 50)')
    sh = sub.add_parser('show')
    sh.add_argument('card')
    sh.add_argument('--json', action='store_true')
    sh.add_argument('--prompts', action='store_true')
    ins = sub.add_parser('inspect', help='the card from the inside, read-only')
    ins.add_argument('card')
    ins.add_argument('--json', action='store_true')
    ins.add_argument('--no-github', action='store_true', help='do not ask gh for the pull requests heads wait on')
    hl = sub.add_parser('health', help='the hive read-only: limits, dispatcher tick, slots, queue, series, outbox')
    hl.add_argument('--json', action='store_true')
    fl = sub.add_parser('file', help="one file of the card's workspace, read-only, as JSON")
    fl.add_argument('card')
    fl.add_argument('path')
    fl.add_argument('--offset', type=int, default=0)
    fl.add_argument('--limit', type=int, default=inspect.FILE_CHARS)
    sub.add_parser('reader', help='the hive read only for one long-lived client: JSON lines on stdin and stdout')
    sub.add_parser('migrate', help="make the store or check its schema, and exit (the installer runs it, ADR-0158)")
    rl = sub.add_parser('release', help='lift the not_before hold of a created card (its trigger happened)')
    rl.add_argument('card')
    rl.add_argument('--by', default='secretary')
    rn = sub.add_parser('retry-now', help='lift the retry backoff of a queued card (its next round starts at once)')
    rn.add_argument('card')
    rn.add_argument('--by', default='secretary')
    rs = sub.add_parser('resolve', help="the author's decision on a disputed card: accept (done) or rework TEXT")
    rs.add_argument('card')
    rs.add_argument('decision', choices=api.RESOLUTIONS)
    rs.add_argument('text', nargs='?', default='', help='why (accept) or the instructions of the next round (rework)')
    rs.add_argument('--by', default='secretary', help="the card's author, secretary or config owner_actor")
    ak = sub.add_parser('ask', help="the card's running head asks the owner a question; the card waits for the answer")
    ak.add_argument('card')
    ak.add_argument('question')
    ak.add_argument('--by', default='head', help='who asks')
    an = sub.add_parser('answer', help="the owner's answer to the question a card waits on, back to the head that asked")
    an.add_argument('card')
    an.add_argument('text')
    an.add_argument('--by', default='secretary', help="the card's author, secretary or config owner_actor")
    rt = sub.add_parser('register-turn', help="register the engine's detached owner turn, already running, as a turn "
                        'card holding a head slot; again with the same turn: a new title and description only')
    rt.add_argument('--turn', required=True, help="the turn's id, the run's job for the engine client")
    rt.add_argument('--title', required=True)
    rt.add_argument('--goal', required=True, help="the owner's words, verbatim")
    rt.add_argument('--description', required=True)
    rt.add_argument('--details', required=True, help='the owner session and the turn')
    rt.add_argument('--created-by', required=True)
    rt.add_argument('--json', action='store_true')
    te = sub.add_parser('turn-ended', help="the engine's notice that a turn card's turn ended: poll its run now")
    te.add_argument('job', help="the turn's id, the run's job")
    ar = sub.add_parser('accept-review', help='give a task card that has not reached its gate a judge with these criteria')
    ar.add_argument('card')
    ar.add_argument('criteria')
    ar.add_argument('--by', default='secretary')
    ca = sub.add_parser('cancel', help='cancel a card and wait for its active heads to exit')
    ca.add_argument('card')
    ca.add_argument('--reason', default='', help='required when closing a failed blocked card')
    ca.add_argument('--if-version', type=int, help='refuse if card version changed')
    ca.add_argument('--keep-card', help='steward duplicate keeper id')
    ca.add_argument('--keep-version', type=int, help='steward keeper snapshot version')
    ca.add_argument('--steward', action='store_true', help='validate housekeeping reason inside cancellation transaction')
    ca.add_argument('--by', default='secretary', help='config owner_actor, secretary or steward')
    sp = sub.add_parser('stop', help='stop a recurring card: no new instances, existing ones untouched')
    sp.add_argument('card')
    sp.add_argument('--by', default='secretary')
    asg = sub.add_parser('assign', help='set or remove the worker executor of a card')
    asg.add_argument('card')
    who = asg.add_mutually_exclusive_group(required=True)
    who.add_argument('executor', nargs='?')
    who.add_argument('--none', action='store_true', help='remove the assignment')
    asg.add_argument('--on-unavailable', default='wait')
    asg.add_argument('--by', default='secretary')
    tg = sub.add_parser('tag', help='set or clear the user tag of a card that is not final')
    tg.add_argument('card')
    which = tg.add_mutually_exclusive_group(required=True)
    which.add_argument('tag', nargs='?')
    which.add_argument('--none', action='store_true', help='clear the tag')
    tg.add_argument('--by', default='secretary')
    for name, text in (('depend', 'CARD waits in blocked until BLOCKER is done'),
                       ('undepend', 'drop the dependency of CARD on BLOCKER')):
        dp = sub.add_parser(name, help=text)
        dp.add_argument('card')
        dp.add_argument('blocker')
        dp.add_argument('--by', default='secretary')
    at = sub.add_parser('attach', help='make CARD a child of EPIC')
    at.add_argument('card')
    at.add_argument('epic')
    at.add_argument('--optional', action='store_true')
    at.add_argument('--by', default='secretary')
    dt_ = sub.add_parser('detach', help='remove CARD from EPIC')
    dt_.add_argument('card')
    dt_.add_argument('epic')
    dt_.add_argument('--by', default='secretary')
    st = sub.add_parser('steer', help='deliver a clarification to the live worker; restart only if input is unavailable')
    st.add_argument('card')
    st.add_argument('text')
    st.add_argument('--by', default='secretary')
    rm = sub.add_parser('reminder', help='the secretary claims a due reminder, then sends or withdraws it')
    verbs = rm.add_subparsers(dest='verb', required=True)
    for verb, text in (('claim', 'take a due reminder; stops its unclaimed fallback'),
                       ('send', 'send a claimed reminder through paseka-tg notify'),
                       ('withdraw', 'withdraw a claimed reminder; nothing is sent')):
        v = verbs.add_parser(verb, help=text)
        v.add_argument('card')
        v.add_argument('--by', default='secretary', help='secretary or config owner_actor')
        if verb == 'send':
            v.add_argument('--text', help='the text to send instead of the original')
        if verb == 'withdraw':
            v.add_argument('--reason', required=True)
    cd = sub.add_parser('cooldown', help='list or clear the provider and executor cooldowns')
    cverbs = cd.add_subparsers(dest='verb', required=True)
    v = cverbs.add_parser('list', help='the active cooldowns')
    v.add_argument('--json', action='store_true')
    v = cverbs.add_parser('clear', help='lift the active cooldowns of a vendor or executor')
    v.add_argument('name')
    v.add_argument('--reason', required=True, help='why the pause can end (the cause that was fixed)')
    v.add_argument('--by', default='secretary')
    sub.add_parser('watchdog', help='one run of the stall watchdog; JSON summary, exit 1 when a source failed')
    sub.add_parser('tick')
    d = sub.add_parser('daemon')
    d.add_argument('--interval', type=float, default=10)
    sub.add_parser('observe')
    sub.add_parser('ladder')
    a = ap.parse_args(argv)
    if a.cmd == 'create' and not (a.script or a.reminder or a.acceptance or a.accept_review):
        ap.error('one of the arguments --acceptance --accept-review is required (unless --script or --reminder is set)')
    if a.cmd == 'board' and a.limit < 1:
        ap.error('argument --limit: must be a positive number of cards')

    cfg = store.load_config(a.config)
    tz = cfg['owner_tz']
    cancellers = (cfg['owner_actor'], 'secretary', 'steward')
    if a.cmd == 'cancel' and a.by not in cancellers:
        ap.error(f"argument --by: invalid choice: {a.by!r} (choose from {', '.join(map(repr, cancellers))})")
    if a.cmd == 'reader':
        # Read only, before the writer's connect: a long-lived read path writes nothing.
        from hive import reader
        return reader.serve(cfg)
    # A CLI write waits busy_timeout (30 s) per attempt; ride out a stuck writer before failing.
    try:
        conn = store.connect(cfg['db'], begin_retries=0 if a.cmd in ('daemon', 'tick') else 2)
    except store.OldStore as e:
        print(f'hive: {e}', file=sys.stderr)
        return 1

    if a.cmd == 'migrate':
        # store.connect above made the store or checked that it holds this release's schema; nothing else to do.
        print(f"migrated {cfg['db']}: the store has the schema of this release")
        return 0
    if a.cmd == 'cancel':
        try:
            changed = dispatcher.Dispatcher(cfg, conn).cancel(a.card, a.reason, a.by, expected_version=a.if_version, steward_check=a.steward, keep_card=a.keep_card, keep_version=a.keep_version)
        except api.CardError as e:
            print(f'hive: {e}', file=sys.stderr)
            return 2
        print(f'{a.card} cancelled' + ('' if changed else ' (already cancelled)'))
        return 0

    if a.cmd == 'create':
        body = Path(a.body_file).read_text() if a.body_file else a.body
        judge = a.accept_review is not None
        try:
            cid, created = api.create(conn, title=a.title, goal=a.goal,
                                      acceptance='test -s REPORT.md' if judge else a.acceptance, step=a.step,
                                      source=a.source, created_by=a.created_by, card_class=a.card_class,
                                      owner_visible=a.owner_visible, followup_of=a.followup_of, review=a.review, body=body,
                                      task_type=a.task_type, idem_key=a.idem_key, priority=a.priority,
                                      not_before=time.time() + HOLD_S if a.hold else a.not_before,
                                      acceptance_kind='judge' if judge else 'command',
                                      judge_criteria=a.accept_review if judge else None, deny_tools=a.deny_tools,
                                      recheck_every=a.recheck_every, recheck_until=a.recheck_until,
                                      recheck_max=a.recheck_max, blocked_by=a.blocked_by,
                                      kind='epic' if a.epic else 'recurring' if a.every is not None or a.cron is not None else 'task',
                                      parent=a.parent, optional=a.optional,
                                      assignee=a.assignee, on_unavailable=a.on_unavailable, executors=heads.executors(cfg),
                                      model=a.model, effort=a.effort, cfg=cfg, panel=a.panel, executor=a.executor,
                                      every=a.every, max_runs=a.max_runs, until=a.until, overlap=a.overlap,
                                      cron=a.cron, tz=a.tz, misfire=a.misfire, start_window=a.start_window, script=a.script,
                                      script_timeout=a.script_timeout, deliver=a.deliver, gate_timeout=a.gate_timeout,
                                      tag=a.tag, reminder=a.reminder, urgent=a.urgent, via=a.via,
                                      privileged=a.privileged)
        except api.CardError as e:
            print(f'hive: card rejected: {e}', file=sys.stderr)
            return 2
        card = api.wait(conn, cid, a.wait) if a.wait else api.get(conn, cid)
        if a.json:
            print(json.dumps({'id': cid, 'created': created, 'state': card['state'], 'card_class': card['card_class'], 'owner_visible': bool(card['owner_visible'])}, ensure_ascii=False))
        else:
            print(f"{cid} {'created' if created else 'exists (idempotency key)'} state={card['state']}")
        return 0

    if a.cmd == 'list' and a.limit is not None and a.limit < 1:
        ap.error('argument --limit: must be a positive number of cards')
    if a.cmd == 'list' and any(v is not None for v in (a.card_class, a.parent, a.followup_of, a.created_by,
                                                       a.placement, a.query)):
        rows = inspect.find(conn, states=a.state, card_class=a.card_class, parent=a.parent, followup_of=a.followup_of,
                            created_by=a.created_by, placement=a.placement, query=a.query, limit=a.limit or 20)
        if a.json:
            print(json.dumps(rows, ensure_ascii=False))
        else:
            for r in rows:
                print(f"{r['id']}  {r['state']:<8} r{r['round']}  {r['card_class'] or '-':<10} {ts(r['created_at'], tz)}  "
                      f"{r['created_by']:<12} {r['title']}" + (f"  (epic {r['parent']})" if r['parent'] else '')
                      + (f"  (followup of {r['followup_of']})" if r['followup_of'] else ''))
        return 0

    if a.cmd == 'inspect':
        try:
            adapter = delivery.open_adapter(cfg)
        except Exception as e:  # noqa: BLE001 - the snapshot names what it could not read
            adapter = None
            print(f'hive: delivery adapter unavailable: {e}', file=sys.stderr)
        snap = inspect.card(conn, cfg, a.card, time.time(), inspect.Probe(gh=None if a.no_github else ('gh',)), adapter)
        if snap is None:
            print('no such card', file=sys.stderr)
            return 1
        if a.json:
            print(json.dumps(snap, ensure_ascii=False, default=str))
        else:
            print_inspect(snap, tz)
        return 0

    if a.cmd == 'health':
        try:
            adapter = delivery.open_adapter(cfg)
        except Exception:  # noqa: BLE001
            adapter = None
        h = inspect.health(conn, cfg, time.time(), adapter)
        if a.json:
            print(json.dumps(h, ensure_ascii=False, default=str))
        else:
            print_health(h, tz)
        return 0

    if a.cmd == 'file':
        c = conn.execute('SELECT * FROM cards WHERE id=?', (a.card,)).fetchone()
        if c is None:
            print('no such card', file=sys.stderr)
            return 1
        try:
            out = inspect.read_file(cfg, c, a.path, a.offset, a.limit)
        except (inspect.FileError, OSError) as e:
            print(f'hive: {e}', file=sys.stderr)
            return 2
        print(json.dumps(out, ensure_ascii=False))
        return 0

    if a.cmd == 'list':
        rows = [dict(r, admission_class=api.admission_class(r, cfg)) for r in api.listing(conn, a.state, a.limit or 200)]
        if a.json:
            print(json.dumps(rows, ensure_ascii=False))
        else:
            for r in rows:
                print(f"{r['id']}  {r['state']:<8} {r['admission_class']:<10} s{r['step']} r{r['round']}{' +review' if r['review'] else ''}"
                      f"{' @' + r['assignee'] if r['assignee'] else ''}{' executor=' + r['executor'] if r['executor'] else ''}  "
                      + (f"{r['model']}/{r['effort']}  " if r['model'] is not None else '') +
                      ('panel=' + ','.join(f"{m['label']}:{m['model']}/{m['effort']}" for m in r['panel']) + '  ' if r['panel'] else '') +
                      f"{ts(r['updated_at'], tz)}  {r['created_by']:<12} {'[' + r['kind'] + '] ' if r['kind'] != 'task' else ''}{r['title']}"
                      + (f"  (epic {r['parent']})" if r['parent'] else '')
                      + (f"  (series {r['series']} #{r['series_period']})" if r['series'] else ''))
        return 0

    if a.cmd == 'board':
        b = api.board(conn, time.time(), archive_limit=a.limit if a.archive else 0, alive=liveness.alive,
                      cgroup_root=liveness.CGROUP_ROOT)
        if a.json:
            print(json.dumps(b, ensure_ascii=False))
            return 0
        titles = {'in_progress': 'In progress', 'waiting': 'Waiting', 'done': 'Done', 'archive': 'Archive'}
        for name, entries in [*b['columns'].items(), *([('archive', b['archive'])] if a.archive else [])]:
            print(f"{titles[name]} ({len(entries)})")
            for e in entries:
                if name == 'waiting':
                    detail = f"[{e['badge']}] {e['cause']} for {span(b['now'] - e['waiting_since'])}" + (' ' + ','.join(e['cards']) if e['cards'] else '') \
                        + until_text(e, b['now'], tz) \
                        + (f": {e['reason']}" if e['reason'] else '')
                elif e['finished_at'] is not None:
                    detail = f"{e['state']} {ts(e['finished_at'], tz)}"
                else:
                    detail = e['state']
                print(f"  {e['id']}  {detail}  {e['title']}")
        return 0

    if a.cmd == 'show':
        card = api.get(conn, a.card)
        if card is None:
            print('no such card', file=sys.stderr)
            return 1
        if a.json:
            print(json.dumps(card, ensure_ascii=False, default=str, indent=1))
            return 0
        print(f"{card['id']} [{card['state']}] {card['title']}\n  goal: {card['goal']}\n  acceptance: {card['acceptance']}")
        print(f"  step {card['step']} · review {'on' if card['review'] else 'off'} · round {card['round']} · by {card['created_by']} · source {card['source']}")
        print(f"  workdir: {card['workdir'] or '—'}  result: {card['result'] or '—'}")
        print(f"  assignee: {card['assignee'] or '—'} · on unavailable: {card['on_unavailable']} · not before: {ts(card['not_before'], tz)}")
        if card['executor'] is not None:
            print(f"  executor: {card['executor']}")
        if card['tag'] is not None:
            print(f"  tag: {card['tag']}")
        if card['reminder'] is not None:
            rs = card['reminder_state']
            print('  reminder: ' + (f"{rs['state']} · due {ts(rs['due_at'], tz)} · attempts {rs['attempts']}"
                                    + (f" · claimed by {rs['claimed_by']}" if rs['claimed_by'] else '')
                                    + (f" · sent by {rs['sent_by']}" if rs['sent_by'] else '')
                                    + (f" · reason: {rs['reason']}" if rs['reason'] else '')
                                    + (f" · error: {rs['error']}" if rs['error'] else '') if rs else 'not due yet'))
            print(f"    text: {card['reminder']}")
        if card['model'] is not None:
            print(f"  model: {card['model']} · effort: {card['effort']}")
        if card['panel']:
            print('  panel: ' + ', '.join(f"{m['label']} {m['vendor']}:{m['model']}/{m['effort']}" for m in card['panel']))
        if card['executor_wait']:
            print(f"  waiting for executor {card['executor_wait']['executor']}: {card['executor_wait']['reason']}")
        if card['parent']:
            p = card['parent']
            print(f"  epic: {p['id']} [{p['state']}]{' optional' if p['optional'] else ''}")
        if card['progress'] is not None:
            pr = card['progress']
            print(f"  progress: {pr['done']}/{pr['total']} required done; blocked: {pr['blocked_waiting']} waiting, "
                  f"{pr['blocked_failed']} failed")
            for ch in card['children']:
                print(f"  child {ch['id']} [{ch['state']}]{' optional' if ch['optional'] else ''}")
        if card['schedule'] is not None:
            sc = card['schedule']
            cadence_text = f"cron {sc['cron']} ({sc['tz']})" if sc.get('cron') else f"every {sc['every']:g}s"
            print(f"  {cadence_text} · max runs {sc['max_runs'] or '—'} · until {ts(sc['until'], tz)} · overlap {sc['overlap']}"
                  f" · start {ts(sc['start'], tz)}{' · stopped ' + ts(sc['stopped_at'], tz) if sc['stopped'] else ''}")
            print(f"  next start: {ts(sc['next_start'], tz)} · created {sc['created']} · skipped {sc['skipped']}")
            if sc.get('cron'):
                print(f"  misfire: {sc['misfire']} · start window: {sc['start_window'] or 'unrestricted'}")
            for inst in card['instances']:
                print(f"  instance #{inst['period']} {inst['id']} [{inst['state']}] "
                      f"{inst['block_reason'] or inst['wait_reason'] or inst['result'] or ''}".rstrip())
        if card['series']:
            print(f"  series: {card['series']['id']} period #{card['series']['period']}")
        if card['series_start_window'] is not None:
            print(f"  start window: {card['series_start_window']} ({card['series_tz']}) · completion: existing script timeout")
            if card['kind'] != 'recurring':
                print(f"  eligible: [{ts(card['eligible_from'], tz)}, {ts(card['eligible_until'], tz)})")
        if card['blocked_by']:
            print('  blocked by: ' + ', '.join(f"{b['id']} [{b['state']}]" for b in card['blocked_by']))
        for reason in card['block_reasons']:
            print(f"  block reason: {json.dumps(reason, ensure_ascii=False)}")
        for r in card['runs']:
            print(f"  run {r['id']} r{r['round']} {r['member'] or r['role']:<8} {r['vendor']}:{r['model']}/{r['effort']} {r['status']} "
                  f"exit={r['exit_code']} {r['duration_s']}s tok={r['tokens_in']}/{r['tokens_out']} {r['verdict'] or ''}"
                  + (f" job={r['job']}" if r['job'] else ''))
            if a.prompts:
                print('    prompt:\n      ' + r['prompt'].replace('\n', '\n      '))
            if r['report']:
                print('    report: ' + r['report'][:600].replace('\n', '\n      '))
        for g in card['gates']:
            print(f"  gate r{g['round']} exit={g['exit_code']} {'PASS' if g['passed'] else 'FAIL'} {(g['output'] or '').strip()[:200]}")
        for st in card['steers']:
            print(f"  steer {st['id']} by {st['by']}: {st['delivery']}" + (f" (run {st['run']})" if st['run'] else '')
                  + (f" via {st['method']}" if st['method'] else '') + (f"; {st['reason']}" if st['reason'] else ''))
        for e in card['events']:
            print(f"  {ts(e['at'], tz)} {e['kind']} {json.dumps(e['data'], ensure_ascii=False) if e['data'] else ''}"[:300])
        return 0

    if a.cmd == 'resolve':
        try:
            state = dispatcher.Dispatcher(cfg, conn).resolve(a.card, a.decision, a.text, a.by)
        except api.CardError as e:
            print(f'hive: resolve rejected: {e}', file=sys.stderr)
            return 2
        print(f'{a.card} dispute resolved: {a.decision}, now {state}')
        return 0

    if a.cmd == 'ask':
        try:
            event_id = dispatcher.Dispatcher(cfg, conn).ask(a.card, a.question, a.by)
        except api.CardError as e:
            print(f'hive: ask rejected: {e}', file=sys.stderr)
            return 2
        print(f"{a.card} asks the owner, {api.OWNER_WAIT_STATUS}: event {event_id}")
        return 0

    if a.cmd == 'answer':
        try:
            state = dispatcher.Dispatcher(cfg, conn).answer(a.card, a.text, a.by)
        except api.CardError as e:
            print(f'hive: answer rejected: {e}', file=sys.stderr)
            return 2
        how = 'the running head gets it as a steer' if state == 'running' else 'the next round gets it'
        print(f'{a.card} answered, now {state}: {how}')
        return 0

    if a.cmd == 'register-turn':
        try:
            cid, created = dispatcher.Dispatcher(cfg, conn).register_turn(a.turn, a.title, a.goal, a.description,
                                                                          a.details, a.created_by)
        except api.CardError as e:
            print(f'hive: turn rejected: {e}', file=sys.stderr)
            return 2
        card = api.card_row(conn, cid)
        if a.json:
            print(json.dumps({'id': cid, 'created': created, 'state': card['state'], 'card_class': card['card_class'],
                              'owner_visible': bool(card['owner_visible'])}, ensure_ascii=False))
        else:
            print(f"{cid} {'registered' if created else 'described'} state={card['state']}")
        return 0

    if a.cmd == 'turn-ended':
        try:
            cid, rid, notice = api.note_turn_end(conn, a.job)
        except api.TurnOver as e:
            print(f'hive: turn-ended: {e}', file=sys.stderr)
            return 3
        except api.CardError as e:
            print(f'hive: turn-ended refused: {e}', file=sys.stderr)
            return 2
        if notice == 'taken':
            print(f'{cid} run {rid}: end already noted and polled')
            return 0
        woken = wake.send(cfg)
        print(f"{cid} run {rid}: end {'noted' if notice == 'noted' else 'already noted'}, "
              + ('the dispatcher is woken' if woken else 'no dispatcher listens: its next pass polls it'))
        return 0

    if a.cmd == 'accept-review':
        try:
            changed = api.accept_review(conn, a.card, a.criteria, actor=a.by)
        except api.CardError as e:
            print(f'hive: accept-review rejected: {e}', file=sys.stderr)
            return 2
        print(f"{a.card} judge {'assigned' if changed else 'unchanged'}")
        return 0

    if a.cmd == 'reminder':
        d = dispatcher.Dispatcher(cfg, conn)
        try:
            if a.verb == 'claim':
                reminder.claim(d, a.card, a.by)
                print(f'{a.card} reminder claimed by {a.by}')
            elif a.verb == 'send':
                print(json.dumps({'card': a.card, 'state': 'delivered', 'receipt': reminder.send(d, a.card, a.text, a.by)}))
            else:
                reminder.withdraw(d, a.card, a.reason, a.by)
                print(f'{a.card} reminder withdrawn')
        except api.CardError as e:
            print(f'hive: reminder {a.verb} refused: {e}', file=sys.stderr)
            return 2
        except reminder.SendFailed as e:
            print(f'hive: reminder send failed: {e}', file=sys.stderr)
            return 1
        return 0

    if a.cmd == 'release':
        try:
            ok = api.release(conn, a.card, actor=a.by)
        except api.CardError as e:
            print(f'hive: release rejected: {e}', file=sys.stderr)
            return 2
        print(f"{a.card} {'released' if ok else 'not released (missing, or neither created nor waiting)'}")
        return 0 if ok else 1

    if a.cmd == 'retry-now':
        try:
            api.retry_now(conn, a.card, actor=a.by)
        except api.CardError as e:
            print(f'hive: retry-now refused: {e}', file=sys.stderr)
            return 2
        print(f'{a.card} retries at the next tick')
        return 0

    if a.cmd == 'stop':
        try:
            changed = api.stop(conn, a.card, actor=a.by)
        except api.CardError as e:
            print(f'hive: stop rejected: {e}', file=sys.stderr)
            return 2
        print(f"{a.card} {'stopped' if changed else 'unchanged (already stopped or final)'}")
        return 0

    if a.cmd == 'assign':
        try:
            changed = api.assign(conn, a.card, None if a.none else a.executor, on_unavailable=a.on_unavailable,
                                 executors=heads.executors(cfg), actor=a.by)
        except api.CardError as e:
            print(f'hive: assignment rejected: {e}', file=sys.stderr)
            return 2
        card = api.get(conn, a.card)
        print(f"{a.card} assign: {'changed' if changed else 'unchanged'} assignee={card['assignee'] or '—'} "
              f"on_unavailable={card['on_unavailable']}")
        return 0

    if a.cmd == 'tag':
        try:
            changed = api.set_tag(conn, a.card, None if a.none else a.tag, actor=a.by)
        except api.CardError as e:
            print(f'hive: tag rejected: {e}', file=sys.stderr)
            return 2
        print(f"{a.card} tag: {'changed' if changed else 'unchanged'} tag={a.tag or '—'}")
        return 0

    if a.cmd in ('depend', 'undepend'):
        change = api.add_blocker if a.cmd == 'depend' else api.remove_blocker
        try:
            changed = change(conn, a.card, a.blocker, actor=a.by)
        except api.CardError as e:
            print(f'hive: dependency rejected: {e}', file=sys.stderr)
            return 2
        state = api.get(conn, a.card)['state']
        print(f"{a.card} {a.cmd} {a.blocker}: {'changed' if changed else 'unchanged'} state={state}")
        return 0

    if a.cmd in ('attach', 'detach'):
        try:
            if a.cmd == 'attach':
                changed = api.add_child(conn, a.card, a.epic, optional=a.optional, actor=a.by)
            else:
                changed = api.remove_child(conn, a.card, a.epic, actor=a.by)
        except api.CardError as e:
            print(f'hive: epic link rejected: {e}', file=sys.stderr)
            return 2
        print(f"{a.card} {a.cmd} {a.epic}: {'changed' if changed else 'unchanged'}")
        return 0

    if a.cmd == 'steer':
        try:
            sid = api.steer(conn, a.card, a.text, actor=a.by)
        except api.CardError as e:
            print(f'hive: steer rejected: {e}', file=sys.stderr)
            return 2
        st = next(s for s in api.steer_deliveries(conn, a.card) if s['id'] == sid)
        card = conn.execute('SELECT state, round, wait_reason, card_class FROM cards WHERE id=?', (a.card,)).fetchone()
        then = 'a new worker head gets it in the same workspace'
        closed = store.is_final(card)
        why = {'pending': f'not delivered yet: {then}',
               'pending-live': f"not delivered yet: worker run {st['run']} has not seen it; live delivery pending, restart only if its live input fails",
               'queued-live': f"queued in the live input of worker run {st['run']}; its head reads it when its running tool call returns",
               'delivered-live': f"delivered-live to worker run {st['run']}; waiting for its report acknowledgement",
               'restarted': f"restarted: handed off to worker run {st['run']}; {st['reason']}",
               'stopping': f"not delivered yet: worker run {st['run']} has not seen it; the dispatcher stops that run on its next tick and {then}",
               'handed_off': f"handed off to worker run {st['run']} in its prompt, not acknowledged until its report quotes it",
               'acknowledged': f"acknowledged: the report of worker run {st['run']} quotes it",
               'unacknowledged': f"not acknowledged: worker run {st['run']} ended without quoting it in its report; "
                                 + (f"the card is {card['state']}" if closed else 'the next worker round must quote it or the card blocks'),
               'undelivered': 'not delivered: the card is closed'}[st['delivery']]
        if card['card_class'] == api.TURN and st['delivery'] in ('pending-live', 'queued-live'):
            why = {'pending-live': f"not delivered yet: the dispatcher hands it to the turn of worker run {st['run']} "
                                   'through the engine client, never stopping the turn',
                   'queued-live': f"queued in the turn of worker run {st['run']}; its next model request carries it"
                   }[st['delivery']]
        print(f"{a.card} steer {sid} recorded, {why}. `hive.py show {a.card}` prints its delivery")
        return 0

    if a.cmd == 'cooldown':
        if a.verb == 'list':
            active = dispatcher.cooldowns(conn, time.time())
            if a.json:
                print(json.dumps(active, ensure_ascii=False))
            for c in [] if a.json else active:
                why = f"{c['failures']} failures" if c['failures'] is not None else c['reason'] or ''
                print(f"{c['kind']} {c['name']} until {ts(c['until'], tz)} ({why})")
            return 0
        try:
            data = dispatcher.Dispatcher(cfg, conn).clear_cooldown(a.name, a.reason, a.by)
        except api.CardError as e:
            print(f'hive: {e}', file=sys.stderr)
            return 2
        kinds = ', '.join(k.split(':', 1)[0] for k in data['keys'])
        print(f"cooldown of {a.name} cleared ({kinds}, was until {ts(data['until'], tz)}, by {a.by})")
        return 0

    if a.cmd == 'watchdog':
        summary = watchdog.Watchdog(cfg, conn).run()
        print(json.dumps(summary, ensure_ascii=False))
        for error in summary['errors']:
            print(f'hive: watchdog: {error}', file=sys.stderr)
        for skipped in summary['skipped']:
            print(f'hive: watchdog: skipped: {skipped}', file=sys.stderr)
        return 1 if summary['errors'] else 0

    if a.cmd in ('tick', 'daemon') and cfg['head_isolation']['enabled']:
        try:
            isolate.probe()
        except isolate.Unavailable as e:
            print(f'hive: head isolation needs Landlock: {e}; heads start only with it, or set [head_isolation] '
                  f'enabled = false in the config', file=sys.stderr)
            return 1

    if a.cmd == 'tick':
        print(json.dumps(dispatcher.Dispatcher(cfg, conn).tick(), ensure_ascii=False))
        return 0

    if a.cmd == 'daemon':
        with wake.Listener(cfg) as listener:
            while True:
                soon = False
                try:
                    cfg = store.load_config(a.config)   # ladder/limits edits apply without restart
                    d = dispatcher.Dispatcher(cfg, conn)
                    s = d.tick()
                    # A CLI write holding the lock skipped this pass: a due end notice must not wait an interval.
                    soon = 'skipped' in s and api.turn_end_due(conn)
                    if s.get('launched') or s.get('advanced') or s.get('published') or s.get('reaped'):
                        print(json.dumps(s, ensure_ascii=False), flush=True)
                except Exception as e:  # keep the loop alive; the error is visible in the journal
                    print(f'tick error: {type(e).__name__}: {e}', file=sys.stderr, flush=True)
                listener.wait(min(a.interval, wake.RETRY_S) if soon else a.interval)

    if a.cmd == 'observe':
        cards = {s: conn.execute('SELECT count(*) FROM cards WHERE state=?', (s,)).fetchone()[0] for s in store.STATES}
        print(json.dumps({'counts': cards, 'anomalies': dispatcher.observe(conn, cfg)}, ensure_ascii=False, indent=1))
        return 0

    if a.cmd == 'ladder':
        for step in sorted(cfg['ladder'], reverse=True):
            row = cfg['ladder'][step]
            print(f"{step}: " + ' / '.join(f"{v} {h['model']} {h['effort']}" for v, h in row.items()))
        return 0


if __name__ == '__main__':
    sys.exit(main())
