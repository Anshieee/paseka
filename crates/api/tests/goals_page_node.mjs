// The page Goals under Node: the dashboard's own files on the stand-in DOM of `dom.mjs` against a small synthetic
// store of goals that answers `/api/goals` as `paseka-api` does.
// usage: node goals_page_node.mjs <dir of the client's files>; exit 0 when every check holds.
import assert from 'node:assert/strict';

import { openClient } from './dom.mjs';

const TODAY = '2030-01-15';
const entry = function (id, text, source, link) { return Object.assign({ id, aim: 1, at: 1894000000 + id, text, source }, link ? { link } : {}); };
const goal = function (id, state, gist, more) {
  return Object.assign({ id, state, gist, done_when: 'condition ' + id, links: [], revision: 1, created_at: 1893000000 + id, journal: [] }, more);
};
const step = function (owner, text) { return { text, owner }; };

const GOALS = function () {
  return [
    goal(1, 'open', 'The permit is issued', {
      due: '2030-01-14', next_step: step('owner', 'call the office'),
      links: [{ source: 'site:page:https://example.invalid/case', link: 'https://example.invalid/case' }],
      journal: [
        entry(1, 'the oldest fact', 'chat:turn:synthetic-1'),
        entry(2, 'fact two', 'site:page:https://example.invalid/two', 'https://example.invalid/two'),
        entry(3, 'fact three', 'site:page:javascript:alert(1)', 'javascript:alert(1)'),
        entry(4, 'fact four', 'chat:turn:synthetic-4'),
        entry(5, 'fact five', 'chat:turn:synthetic-5'),
        entry(6, 'the newest fact', 'chat:turn:synthetic-6'),
      ],
    }),
    goal(2, 'draft', 'The report is sent', { due: TODAY, next_step: step('agent', 'draft it') }),
    goal(3, 'open', 'The parcel is here', { due: '2030-01-16', next_step: step('third_party', 'deliver it') }),
    goal(4, 'open', '<img src=x onerror=alert(1)>', { due: '2031-02-01' }),
    goal(5, 'looks_done', 'The owner looks done', { next_step: step('owner', 'a step') }),
    goal(6, 'looks_done', 'The agent looks done', { next_step: step('agent', 'a step') }),
    goal(7, 'looks_done', 'Others look done', { next_step: step('third_party', 'a step') }),
    goal(8, 'looks_done', 'Nobody looks done'),
    goal(9, 'draft', 'A draft of the owner', { next_step: step('owner', 'a step') }),
    goal(10, 'done', 'A reached goal', { due: '2030-01-01' }),
    goal(11, 'rejected', 'A goal not needed'),
  ];
};

// A page over `goals`. `on(method, target, body, apply)` may answer first; `apply()` makes the store's own answer.
async function open(goals, on) {
  const shell = {
    '/api/bootstrap': { session: { language: 'en', version: 'test' }, settings: { today: TODAY }, plugins: [] },
    '/api/settings': { today: TODAY }, '/api/plugins': [],
  };
  const store = function (method, target, body) {
    if (shell[target]) return { body: shell[target] };
    const listed = /^\/api\/goals\?state=(\w+)$/.exec(target);
    if (listed) return { body: { aims: goals.filter(function (g) { return g.state === listed[1]; }), cut: false } };
    const [, id, what] = /^\/api\/goals\/(\d+)(?:\/(state|edit))?$/.exec(target);
    const found = goals.find(function (g) { return g.id === Number(id); });
    if (what) Object.assign(found, body);
    return { body: structuredClone(found) };
  };
  const client = await openClient(process.argv[2], '#/goals', function (method, target, body) {
    const apply = function () { return store(method, target, body); };
    return (on && on(method, target, body, apply)) || apply();
  });
  client.sent = function () { return client.requests.filter(function (r) { return r[0] === 'POST'; }); };
  client.card = function (id) { return client.main.all().find(function (e) { return e.getAttribute('data-goal') === String(id); }) || null; };
  client.group = function (key) {
    return client.main.querySelector('section.aims-' + key).querySelectorAll('li.aim').map(function (li) { return Number(li.getAttribute('data-goal')); });
  };
  client.press = async function (id, label) {
    const button = client.card(id).querySelectorAll('button').find(function (b) { return b.textContent === label; });
    assert.ok(button, 'goal ' + id + ' has a button ' + label);
    button.click();
    await client.settle();
  };
  client.openGoal = function (id) { return client.press(id, client.card(id).querySelector('button.aim-open').textContent); };
  client.note = function (id) { return client.card(id).querySelector('p.aim-note').textContent; };
  client.submit = async function (id, fill) {
    const form = client.card(id).querySelector('form');
    fill(form);
    form.dispatch('submit', { preventDefault: function () {} });
    await client.settle();
  };
  return client;
}

const refusal = function (status, code, message) { return { status, body: { refusal: { code, message } } }; };
const columns = ['looks_done', 'owner', 'agent', 'third_party', 'none', 'closed'];
const tests = {
  async 'each state and step owner has its group, and closed goals are read only behind the switch'() {
    const c = await open(GOALS());
    assert.deepEqual(c.nav.querySelectorAll('a.tab').slice(0, 2).map(function (a) { return a.getAttribute('href'); }), ['#/', '#/goals']);
    assert.deepEqual(columns.map(c.group), [[8, 7, 6, 5], [1, 9], [2], [3], [4], []]);
    const asked = function () { return c.requests.map(function (r) { return r[1]; }).filter(function (p) { return p.startsWith('/api/goals'); }); };
    const live = ['open', 'draft', 'looks_done'].map(function (st) { return '/api/goals?state=' + st; });
    assert.deepEqual(asked(), live);
    const box = c.main.querySelector('input.switch');
    box.checked = true;
    box.dispatch('change');
    await c.settle();
    assert.deepEqual(asked().slice(3), ['/api/goals?state=done', '/api/goals?state=rejected']);
    assert.deepEqual(c.group('closed'), [11, 10]);
    await c.openGoal(10);
    assert.deepEqual(c.card(10).querySelectorAll('button').length, 1, 'a closed goal has no action');
    assert.equal(c.card(10).querySelector('span.due-overdue'), null);
    box.checked = false;
    box.dispatch('change');
    await c.settle();
    assert.deepEqual(c.group('closed'), []);
  },

  async 'a goal is marked by the logical day and as a draft'() {
    const c = await open(GOALS());
    const marks = function (id) { return c.card(id).querySelectorAll('span.due').map(function (m) { return m.textContent; }); };
    assert.deepEqual([1, 2, 3, 4, 9].map(marks), [['overdue'], ['today', 'created automatically, please check'], ['tomorrow'], [], ['created automatically, please check']]);
    assert.equal(c.card(4).querySelector('span.aim-due').textContent, 'Due Sat, Feb 1 2031');
    assert.equal(c.card(1).querySelector('p.aim-step').textContent, 'Next step: call the office');
  },

  async 'an opened goal shows its condition and journal, linked only at https'() {
    const c = await open(GOALS());
    await c.openGoal(1);
    assert.equal(c.card(1).querySelector('p.aim-done-when').textContent, 'condition 1');
    const entries = c.card(1).querySelectorAll('li.aim-entry');
    assert.deepEqual([entries[0].textContent, entries[5].textContent], ['the newest factchat:turn:synthetic-6', 'the oldest factchat:turn:synthetic-1']);
    assert.equal(entries[5].hidden, true);
    c.card(1).querySelector('button.fold').click();
    assert.equal(entries[5].hidden, false);
    assert.deepEqual(entries.map(function (e) { const a = e.querySelector('a'); return a && a.getAttribute('href'); }),
      [null, null, null, null, 'https://example.invalid/two', null]);
    assert.equal(entries[3].textContent, 'fact threesite:page:javascript:alert(1)');
    assert.equal(c.card(1).querySelector('ul.aim-sources').querySelector('a').getAttribute('href'), 'https://example.invalid/case');
  },

  async 'markup in a goal is text'() {
    const c = await open(GOALS());
    assert.equal(c.card(4).querySelector('button.aim-open').textContent, '<img src=x onerror=alert(1)>');
    assert.equal(c.card(4).querySelector('img'), null);
  },

  async 'each change is one request with its exact body'() {
    const c = await open(GOALS());
    await c.openGoal(1);
    const field = function (tag, value) { return function (form) { form.querySelector(tag).value = value; }; };
    const edits = [
      ['Edit the goal', field('textarea', ' The permit is renewed '), { gist: 'The permit is renewed' }],
      ['Edit the due day', field('input', '2030-01-16'), { due: '2030-01-16' }],
      ['Edit the due day', field('input', ''), { due: null }],
      ['Edit the step', field('select', 'agent'), { next_step: step('agent', 'call the office') }],
      ['Edit the step', field('textarea', ''), { next_step: null }],
      ['Edit the step', function (form) { form.querySelector('textarea').value = 'wait'; form.querySelector('select').value = 'third_party'; }, { next_step: step('third_party', 'wait') }],
    ];
    for (const [button, fill, body] of edits) {
      await c.press(1, button);
      await c.submit(1, fill);
      assert.deepEqual(c.sent().splice(-1), [['POST', '/api/goals/1/edit', body]]);
      assert.deepEqual([c.note(1), c.card(1).querySelector('form')], ['Saved.', null]);
    }
    assert.deepEqual(c.group('third_party'), [3, 1]);
    await c.press(1, 'Not needed');
    await c.press(8, 'Yes, it is done');
    assert.deepEqual(c.sent().slice(edits.length), [['POST', '/api/goals/1/state', { state: 'rejected' }], ['POST', '/api/goals/8/state', { state: 'done' }]]);
    assert.deepEqual([c.card(1), c.card(8)], [null, null]);
    assert.equal(c.main.querySelector('li.aim-gone').textContent, 'Saved. The goal “Nobody looks done” is closed: done.');
  },

  async 'a change locks its goal and shows what the server then answers'() {
    let release;
    const c = await open(GOALS(), function (method, target, body, apply) {
      if (method !== 'POST') return null;
      return new Promise(function (resolve) { release = function () { const a = apply(); a.body.gist = 'an echo'; resolve(a); }; });
    });
    await c.openGoal(1);
    await c.press(1, 'Edit the goal');
    await c.submit(1, function (form) { form.querySelector('textarea').value = 'A new gist'; });
    const locked = function (id) { return ['button', 'textarea'].flatMap(function (tag) { return c.card(id).querySelectorAll(tag); }).every(function (e) { return e.disabled; }); };
    assert.deepEqual([locked(1), locked(9), c.note(1)], [true, false, 'Saving…']);
    assert.equal(c.card(1).querySelector('button.aim-open').textContent, 'The permit is issued');
    release();
    await c.settle();
    assert.deepEqual([locked(1), c.card(1).querySelector('button.aim-open').textContent], [false, 'A new gist']);
  },

  async 'a refusal shows its reason and the true state'() {
    const goals = GOALS();
    const c = await open(goals, function (method) {
      if (method !== 'POST') return null;
      goals[0].gist = 'Changed elsewhere';
      return refusal(400, 'invalid', 'gist is 1 to 1000 characters');
    });
    await c.openGoal(1);
    await c.press(1, 'Edit the goal');
    await c.submit(1, function (form) { form.querySelector('textarea').value = 'x'; });
    assert.equal(c.note(1), 'Not accepted: gist is 1 to 1000 characters.');
    assert.equal(c.card(1).querySelector('button.aim-open').textContent, 'Changed elsewhere');
    assert.equal(c.card(1).querySelector('textarea').value, 'x', 'the owner can correct what was typed');
    await c.press(5, 'Yes, it is done');
    assert.deepEqual([c.note(5), c.group('looks_done')], ['Not accepted: gist is 1 to 1000 characters.', [8, 7, 6, 5]]);
  },

  async 'a lost connection shows the state the server has, whether the change was made or not'() {
    let made = false;
    let down = false;
    const c = await open(GOALS(), function (method, target, body, apply) {
      if (method === 'POST') { if (made) apply(); return Promise.reject(new Error('lost')); }
      return down ? Promise.reject(new Error('lost')) : null;
    });
    await c.press(5, 'Yes, it is done');
    assert.deepEqual([c.note(5), c.group('looks_done')], ['The server did not answer. The goal is shown as the server has it now.', [8, 7, 6, 5]]);
    down = true;
    await c.press(5, 'Yes, it is done');
    assert.equal(c.note(5), 'The server did not answer. The goal could not be read, its state may differ: lost.');
    assert.deepEqual(c.card(5).querySelectorAll('button').map(function (b) { return b.textContent; }), ['The owner looks done', 'Try again']);
    down = false;
    await c.press(5, 'Try again');
    made = true;
    await c.press(5, 'Yes, it is done');
    assert.deepEqual(c.group('looks_done'), [8, 7, 6]);
    assert.match(c.main.querySelector('li.aim-gone').textContent, /did not answer.* is closed: done\.$/);
  },

  async 'a cut list says so, and a failed read is not an empty one'() {
    const NONE = 'There are no live goals.';
    let failing = '';
    const c = await open([], function (method, target, body, apply) {
      if (target === failing) return refusal(502, 'internal', 'the synthetic store is busy');
      if (target === '/api/goals?state=draft' && failing === 'cut') { const a = apply(); a.body.cut = true; return a; }
      return null;
    });
    const seen = function () {
      return c.main.all().filter(function (e) { return e.tagName === 'P' && e.textContent && !e.hidden && !e.parentNode.hidden; }).map(function (e) { return e.textContent; }).join(' | ');
    };
    assert.ok(seen().includes(NONE), seen());
    failing = '/api/goals?state=looks_done';
    await c.go('#/goals');
    assert.ok(seen().includes('The goals did not load: the synthetic store is busy') && !seen().includes(NONE), seen());
    failing = 'cut';
    c.main.querySelector('div.aims-failed').querySelector('button').click();
    await c.settle();
    assert.ok(seen().includes('older goals are not shown') && !seen().includes(NONE) && !seen().includes('did not load'), seen());
    const some = await open(GOALS().slice(0, 1));
    assert.deepEqual(['owner', 'agent', 'third_party', 'none'].map(function (key) { return some.main.querySelector('section.aims-' + key).querySelector('p.empty').hidden; }), [true, false, false, false]);
  },
};

let failed = 0;
for (const [name, run] of Object.entries(tests)) {
  try { await run(); } catch (e) { failed += 1; console.error(name + ': ' + e.stack); }
}
if (failed) process.exit(1);
console.log('goals page: all checks hold');
