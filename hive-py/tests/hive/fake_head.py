#!/usr/bin/env python3
"""Fake head for Hive tests: behaves like `claude -p` / `codex exec` reading the prompt on stdin.

Behaviour is chosen by tokens in the card title: [ok] [never] [round2] [crash] [exit1]
[reviewfail] [reviewround2] [sleep]. Writes REPORT.md / REVIEW.md in cwd.
A worker whose cwd has a `hold-r<round>` FIFO writes work-r<round>.txt, writes its round into the
`ready-r<round>` FIFO and blocks until a byte is written to `hold-r<round>`; with [ignore-term] it ignores SIGTERM
from before it writes `ready-r<round>`, so only that byte ends it. The report lists the work-*
files it found and copies the prompt's owner clarifications verbatim, except in a round named by
[noquote-r<round>], as a `> ` blockquote with [blockquote]; [noreport-r<round>] writes no REPORT.md in that round; [placeholder-r<round>] opens that
round's report with an unfinished-placeholder RESULT line. A first worker call with [poisoned] or [errorend], and
the first two with [poisoned-twice], read `401 Unauthorized` in a tool result, then end on a 400 invalid-request
error or an unclassified error and exit 1;
with [leftover] it leaves a detached child running and writes its pid to leftover.pid. `head_stream` builds the
stream lines a head prints, for tests that need a head.log without a head.
"""
import json
import os
import re
import signal
import subprocess
import sys
import textwrap
import time


# What a head's own work may print: a tool result naming an auth failure of some other service.
WORK_401 = 'HTTP/1.1 401 Unauthorized'
# The vendor's answer to a transcript it can no longer take.
POISONED = {
    'claude': ('API Error: 400 {"type":"error","error":{"type":"invalid_request_error",'
               '"message":"messages.105.content.1.content: tool result content may hold text blocks only"}}'),
    'codex': ('unexpected status 400 Bad Request: {"error":{"type":"invalid_request_error",'
              '"message":"Invalid input[42].content: expected text"}}'),
}
UNCLASSIFIED = 'the turn ended on an unexpected tool state'
# A billing refusal the vendor sends as an invalid request.
CREDIT_400 = ('API Error: 400 {"type":"error","error":{"type":"invalid_request_error",'
              '"message":"Your credit balance is too low to access the API."}}')

# A multi-paragraph owner clarification and reports that quote it, or fail to, with the expected `api.quotes` answer.
STEER = 'Keep the totals in euros.\nRound each one to cents.\n\nList the regions\nalphabetically, north first.'


def blockquote(text):
    return '\n'.join(('> ' + line).rstrip() for line in text.splitlines())


QUOTE_REPORTS = {
    'exact': (f'round 1 done\n{STEER}\napplied', True),
    'blockquote': (f'round 1 done\n{blockquote(STEER)}\n\napplied', True),
    'nested blockquote': (f'round 1 done\n{blockquote(blockquote(STEER))}\napplied', True),
    'rewrapped': (f"round 1 done\n{textwrap.fill(' '.join(STEER.split()), 20)}\napplied", True),
    'indented': (f"round 1 done\n{textwrap.indent(STEER, '    ')}\napplied", True),
    'missing a word': (f"round 1 done\n{STEER.replace(' each', '')}\napplied", False),
    'paraphrase': ('round 1 done\nTotals are in euro, rounded to cents; regions sorted from the north.', False),
    'empty': ('', False),
    'absent': (None, False),
}


def head_stream(vendor, work_output, end_error, live=False):
    """The JSON lines of one head turn: a shell call whose result is `work_output`, then the vendor's terminal event,
    an error with text `end_error` or, when it is None, a success. `live` is a codex app-server session, whose log
    ends with the runner's usage line."""
    usage = {'input_tokens': 10, 'output_tokens': 3}
    if vendor == 'claude':
        events = [
            {'type': 'system', 'subtype': 'init', 'session_id': 'root'},
            {'type': 'assistant', 'session_id': 'root', 'message': {'content': [
                {'type': 'tool_use', 'id': 'call-1', 'name': 'Bash', 'input': {'command': 'curl -sI "$BOT_URL"'}}]}},
            {'type': 'user', 'session_id': 'root', 'message': {'content': [
                {'type': 'tool_result', 'tool_use_id': 'call-1', 'content': work_output}]}},
            {'type': 'result', 'subtype': 'success', 'is_error': end_error is not None, 'session_id': 'root',
             'result': end_error or 'fake', 'usage': usage, 'modelUsage': {'fake': {}}}]
    elif live:
        root = {'threadId': 'root', 'turnId': 'turn-1'}
        error = {'message': end_error, 'codexErrorInfo': 'badRequest'}
        events = [
            {'id': 1, 'result': {'thread': {'id': 'root'}}},
            {'method': 'turn/started', 'params': {**root, 'turn': {'id': 'turn-1'}}},
            {'method': 'item/completed', 'params': {**root, 'item': {
                'type': 'commandExecution', 'command': 'curl -sI "$BOT_URL"', 'aggregatedOutput': work_output}}},
            *([{'method': 'error', 'params': {**root, 'error': error, 'willRetry': False}}] if end_error else []),
            {'method': 'turn/completed', 'params': {**root, 'turn': {
                'id': 'turn-1', 'status': 'failed' if end_error else 'completed', 'error': error if end_error else None}}},
            {'type': 'turn.completed', 'usage': usage}]
    else:
        events = [
            {'type': 'thread.started', 'thread_id': 'root'},
            {'type': 'turn.started'},
            {'type': 'item.completed', 'item': {'id': 'item_0', 'type': 'command_execution', 'command': 'curl -sI "$BOT_URL"',
                                                'aggregated_output': work_output, 'exit_code': 0, 'status': 'completed'}},
            {'type': 'turn.failed', 'error': {'message': end_error}} if end_error else {'type': 'turn.completed', 'usage': usage}]
    return [json.dumps(e) for e in events]


def main():
    prompt = sys.stdin.read()
    m = re.search(r'# Card (\S+): (.*)', prompt)
    title = m.group(2) if m else ''
    rnd = int(re.search(r'Round (\d+)', prompt).group(1)) if re.search(r'Round (\d+)', prompt) else 1
    reviewer = prompt.startswith('You are an independent REVIEWER')
    with open(os.path.join(os.getcwd(), 'calls.log'), 'a') as f:
        f.write(json.dumps({'argv': sys.argv[1:], 'reviewer': reviewer, 'round': rnd}) + '\n')
    if not reviewer and os.path.exists(f'hold-r{rnd}'):
        open(f'work-r{rnd}.txt', 'w').write(f'draft of round {rnd}\n')
        hold = os.open(f'hold-r{rnd}', os.O_RDWR)  # open before ready, read after: a release byte cannot be missed
        if '[ignore-term]' in title:
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
        with open(f'ready-r{rnd}', 'w') as f:
            f.write(str(rnd))
        os.read(hold, 1)
    if '[sleep]' in title:
        time.sleep(30)
    if '[crash-once]' in title and not reviewer and not os.path.exists('crashed-once'):
        open('crashed-once', 'w').write('1')
        os.kill(os.getppid(), 9)
        time.sleep(5)
        sys.exit(9)
    if '[crash]' in title and not reviewer:
        os.kill(os.getppid(), 9)  # kill the runner: no final status is written
        time.sleep(5)
        sys.exit(9)
    if '[exit1]' in title and not reviewer:
        print(json.dumps({'type': 'result', 'result': 'task failed', 'usage': {'output_tokens': 3}}))
        sys.exit(1)
    if '[provider429]' in title and not reviewer and not os.path.exists('provider-failed'):
        open('provider-failed', 'w').write('1')
        print('HTTP 429: too many requests', file=sys.stderr)
        sys.exit(1)
    if '[provideroutage]' in title and not reviewer and len(open('calls.log').readlines()) <= 2:
        print('HTTP 429: too many requests', file=sys.stderr)
        sys.exit(1)
    poisonings = int(open('poisoned').read()) if os.path.exists('poisoned') else 0
    limit = 2 if '[poisoned-twice]' in title else 1 if '[poisoned]' in title or '[errorend]' in title else 0
    if poisonings < limit and not reviewer:
        open('poisoned', 'w').write(str(poisonings + 1))
        if '[leftover]' in title:
            child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'], start_new_session=True,
                                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            open('leftover.pid', 'w').write(str(child.pid))
        vendor = 'codex' if 'exec' in sys.argv else 'claude'
        print('\n'.join(head_stream(vendor, WORK_401, UNCLASSIFIED if '[errorend]' in title else POISONED[vendor])))
        sys.exit(1)
    if reviewer:
        fail = '[reviewfail]' in title or ('[reviewround2]' in title and '(round 1)' in prompt)
        notes = '## Notes\nminor wording\n' if '[reviewnotes]' in title else ''
        open('REVIEW.md', 'w').write(('VERDICT: FAIL\nmissing thing\n' if fail else 'VERDICT: PASS\nlooks right\n') + notes)
    else:
        write = '[ok]' in title or ('[round2]' in title and rnd >= 2) or '[reviewfail]' in title or '[reviewround2]' in title
        if write and '[never]' not in title:
            open('out.txt', 'w').write('42\n')
        found = sorted(n for n in os.listdir('.') if n.startswith('work-'))
        quote = '## Owner clarifications' in prompt and f'[noquote-r{rnd}]' not in title
        clarified = prompt[prompt.index('## Owner clarifications'):] if quote else ''
        if '[blockquote]' in title:
            clarified = blockquote(clarified)
        if f'[noreport-r{rnd}]' not in title:
            report_file = re.search(r'When done, write (\S+) here', prompt).group(1)
            members = re.findall(r'^### Member (\S+)', prompt, re.MULTILINE)
            stub = 'RESULT: in progress, placeholder, overwritten on finish\n' if f'[placeholder-r{rnd}]' in title else ''
            open(report_file, 'w').write(stub + f'round {rnd} done\nfound: {" ".join(found)}\n{clarified}'
                                         + ('\nMembers: ' + ', '.join(members) if members else ''))
    print(json.dumps({'type': 'result', 'result': 'fake', 'usage': {'input_tokens': 10, 'output_tokens': 3}, 'modelUsage': {'fake': {}}}))


if __name__ == '__main__':
    main()
