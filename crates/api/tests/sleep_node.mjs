// Sleep on "Sport and movement" under Node (ADR-0167): the dashboard's own `i18n.js`, `views.js` and `app.js` on the
// stand-in DOM of `dom.mjs`, drawing the activity package's real `views/web.json` with `fetch` answering fixtures. With a
// night, the stat shows last night's hours with its interval and sources, the ledger lists the period's sleeps, and the
// form sends bed, waking and the shown day to `activity_sleep_log`; with no sleep, the stat shows no value and the
// ledger its empty line, and nothing fails.
// usage: node sleep_node.mjs <dir of i18n.js, views.js and app.js>; exit 0 when every check holds.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

import { Node, Element, makeDocument } from './dom.mjs';

const dir = process.argv[2];
const WEB_VIEW = JSON.parse(fs.readFileSync(path.join(dir, '../../../../plugins/activity/views/web.json'), 'utf8'));
const ACTIVITY = { name: 'activity', version: '0.5.0', class: 'product', enabled: true, title: 'Sport and movement', summary: 'Steps, workouts, weight, sleep.', has_program: true, tabs: ['web', 'settings'], settings_count: 0, reads: ['steps_day', 'workout', 'weight', 'sleep'], writes: ['weight', 'sleep'] };
const NIGHT = {
  id: 3, revision: 2, kind: 'night', day: '2030-01-15', start_local: '2030-01-15 01:30', end_local: '2030-01-15 09:00',
  duration_s: 27000, asleep_s: 24000, score: 82, text: 'Night 01:30–09:00, 7 h 30 min', detail: 'Garmin + by hand · score 82',
  corrected: false, sources: [],
};
const NAP = {
  id: 4, revision: 1, kind: 'nap', day: '2030-01-14', start_local: '2030-01-14 14:00', end_local: '2030-01-14 14:40',
  duration_s: 2400, text: 'Nap 14:00–14:40, 40 min', detail: 'by hand', corrected: false, sources: [],
};
const SLEPT = {
  from: '2030-01-02', to: '2030-01-15',
  last: { value: 7.5, target: null, state: 'unknown', unit: 'h', note: '01/15 01:30–09:00 · Garmin + by hand · score 82' },
  last_night: NIGHT, naps: [], records: [NAP, NIGHT], count: 2,
};
const NONE = {
  from: '2030-01-02', to: '2030-01-15',
  last: { value: null, target: null, state: 'unknown', unit: 'h', note: 'no night yet' },
  last_night: null, naps: [], records: [], count: 0,
};

const failures = [];
function check(ok, what) { if (!ok) failures.push(what); }

async function settle() { for (let i = 0; i < 30; i++) await new Promise(function (r) { setImmediate(r); }); }

// The activity tab drawn with `sleep` as the answer of `activity_sleep`: its main element and the requests sent.
async function tab(sleep) {
  const answers = {
    activity_day: { stats: [], entries: [] },
    activity_waiting: { waiting: [] },
    activity_period: { days: [], metrics: [] },
    activity_weight: { unit: 'kg', days: [], records: [], metrics: ['weight_kg'], last: null },
    activity_sleep: sleep,
  };
  const requests = [];
  const routes = {
    'GET /api/bootstrap': function () { return { body: { session: { language: 'en', version: 'test', board: false, models: false }, settings: { today: '2030-01-15' }, plugins: [ACTIVITY] } }; },
    'GET /api/settings': function () { return { body: { today: '2030-01-15' } }; },
    'GET /api/plugins': function () { return { body: [ACTIVITY] }; },
    'GET /api/connectors': function () { return { body: [] }; },
    'GET /api/plugins/activity/view/web': function () { return { body: WEB_VIEW }; },
    'POST /api/plugins/activity/calls': function (body) { return { body: { results: body.calls.map(function (c) { return { status: 200, body: answers[c.tool] || {} }; }) } }; },
    'POST /api/plugins/activity/call/activity_sleep_log': function () { return { body: { logged: { ...NIGHT, id: null, revision: null }, note: 'The sleep is logged.' } }; },
  };
  Object.keys(answers).forEach(function (tool) {
    routes['POST /api/plugins/activity/call/' + tool] = function () { return { body: answers[tool] }; };
  });
  function fetch(url, opts) {
    const key = opts.method + ' ' + url.split('?')[0];
    requests.push({ key: key, body: opts.body ? JSON.parse(opts.body) : null });
    const handler = routes[key];
    if (!handler) { failures.push('unexpected request ' + key); return Promise.resolve({ status: 404, ok: false, text: function () { return Promise.resolve(''); } }); }
    return Promise.resolve(handler(opts.body ? JSON.parse(opts.body) : null)).then(function (r) {
      const status = r.status || 200;
      return { status: status, ok: status < 300, text: function () { return Promise.resolve(JSON.stringify(r.body)); } };
    });
  }
  const document = makeDocument();
  const html = document.documentElement;
  html.setAttribute('lang', 'en');
  html.setAttribute('data-theme', 'tetrad');
  const theme = new Element('link');
  theme.setAttribute('id', 'theme');
  html.appendChild(theme);
  for (const [tag, id] of [['a', 'skip'], ['header', 'top'], ['nav', 'nav'], ['main', 'main'], ['footer', 'foot']]) {
    const el = new Element(tag);
    el.setAttribute('id', id);
    document.body.appendChild(el);
  }
  const sandbox = {
    document, Node, Intl, console, fetch,
    location: { hash: '#/tab/activity' },
    history: { replaceState: function (s, title, url) { sandbox.location.hash = url; } },
    addEventListener: function () {},
    setTimeout: function (fn, ms) { if (!(ms >= 45000)) fn(); return 0; }, // the page's answer deadline never passes
    clearTimeout: function () {},
    setInterval: function () { return 0; },
    clearInterval: function () {},
    confirm: function () { return false; },
    performance: { now: function () { return 0; } },
    localStorage: { getItem: function (k) { return k === 'paseka.lang' ? 'en' : null; }, setItem: function () {} },
  };
  sandbox.window = sandbox;
  vm.createContext(sandbox);
  for (const name of ['i18n.js', 'views.js', 'calendar.js', 'app.js']) vm.runInContext(fs.readFileSync(path.join(dir, name), 'utf8'), sandbox, { filename: name });
  await settle();
  return { main: document.getElementById('main'), requests: requests };
}

function block(main, id) { return main.all().find(function (e) { return e.getAttribute('id') === 'c-' + id; }) || null; }

// A night: last night's hours with its interval and sources, the period's sleeps, and the form.
{
  const { main, requests } = await tab(SLEPT);
  const stat = block(main, 'sleep');
  check(stat !== null, 'a stat "Last night"');
  if (stat) {
    const value = stat.querySelector('span.stat-value');
    check(value && value.textContent === '7.5 h', 'last night in hours, got «' + (value ? value.textContent : '') + '»');
    const note = stat.querySelector('p.stat-target');
    check(note && note.textContent === SLEPT.last.note, 'last night\'s interval and sources, got «' + (note ? note.textContent : '') + '»');
  }
  const ledger = block(main, 'sleeps');
  const text = ledger ? ledger.textContent : '';
  check(text.indexOf('Night 01:30–09:00, 7 h 30 min') >= 0 && text.indexOf('Garmin + by hand · score 82') >= 0, 'the ledger names the night and its sources, got «' + text + '»');
  check(text.indexOf('Nap 14:00–14:40, 40 min') >= 0, 'the ledger names the nap, got «' + text + '»');
  const form = block(main, 'sleep_log');
  check(form !== null, 'a form "Log sleep"');
  if (form) {
    const inputs = form.querySelectorAll('input');
    check(inputs.length === 4, 'four fields, got ' + inputs.length);
    if (inputs.length === 4) {
      check(inputs[2].getAttribute('type') === 'date' && inputs[2].value === '2030-01-15', 'the waking day starts at the shown day');
      inputs[0].value = '01:30';
      inputs[1].value = '09:00';
      form.querySelector('form').dispatch('submit', { preventDefault: function () {} });
      await settle();
      const sent = requests.filter(function (r) { return r.key === 'POST /api/plugins/activity/call/activity_sleep_log'; });
      check(sent.length === 1, 'one call of activity_sleep_log, got ' + sent.length);
      if (sent.length === 1) {
        const body = sent[0].body;
        check(body.start === '01:30' && body.end === '09:00' && body.day === '2030-01-15', 'the form sends bed, waking and the day, got ' + JSON.stringify(body));
      }
    }
  }
}

// No sleep: no value, the empty ledger line, and no failure.
{
  const { main } = await tab(NONE);
  const stat = block(main, 'sleep');
  check(stat !== null, 'a stat "Last night" without a night');
  if (stat) {
    check(stat.querySelector('span.is-unknown') !== null, 'no value without a night');
    const note = stat.querySelector('p.stat-target');
    check(note && note.textContent === 'no night yet', 'the stat says there is no night, got «' + (note ? note.textContent : '') + '»');
  }
  const ledger = block(main, 'sleeps');
  check(ledger !== null && ledger.querySelector('p.empty') !== null && ledger.querySelector('li.rec') === null, 'an empty ledger lists nothing');
  check(main.textContent.indexOf('Not shown') < 0, 'nothing fails, got «' + main.textContent + '»');
}

if (failures.length) { console.error(failures.join('\n')); process.exit(1); }
console.log('sleep: all checks hold');
