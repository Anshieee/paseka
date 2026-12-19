// Goal marks of the week table under Node: the dashboard's own `i18n.js`, `views.js` and `app.js` on the stand-in DOM
// of `dom.mjs`, drawing the activity package's real `views/web.json` with `fetch` answering fixtures. A `matrix` cell
// whose row's `states` (or the answer's `sums_states` for the sums line) says `met` is green (`goal-met`), `over` and
// a finished day's `under` red (`goal-missed`); a cell without a state stays plain, and `under` of today or of a week
// that holds today is not marked. A second answer, a past week, marks its sums line's `under` red.
// usage: node goals_node.mjs <dir of i18n.js, views.js and app.js>; exit 0 when every check holds.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

import { Node, Element, makeDocument } from './dom.mjs';

const dir = process.argv[2];
const WEB_VIEW = JSON.parse(fs.readFileSync(path.join(dir, '../../../../plugins/activity/views/web.json'), 'utf8'));
const ACTIVITY = { name: 'activity', version: '0.3.0', class: 'product', enabled: true, title: 'Sport and movement', summary: 'Steps, workouts, weight.', has_program: true, tabs: ['web', 'settings'], settings_count: 0, reads: [], writes: [] };
const GARMIN = { name: 'garmin', version: '0.3.0', class: 'connector', enabled: false, title: 'Garmin', summary: 'Steps.', has_program: true, tabs: ['settings'], settings_count: 0, reads: [], writes: [] };
const CONNECTED = { name: 'garmin', title: 'Garmin', capabilities: ['source'], secret: 'GARMIN_API_KEY', state: 'connected', observed: 'ok' };
// The current week, Monday 2030-01-14 to today, Tuesday 2030-01-15.
const WEEK = {
  from: '2030-01-14', to: '2030-01-15', week: true,
  metrics: ['Push-ups, times', 'Steps, steps', 'Yoga, min', 'Sugar, g'],
  days: [
    { day: '2030-01-14', totals: { 'Push-ups, times': 50, 'Steps, steps': 3000, 'Yoga, min': 20, 'Sugar, g': 10 }, states: { 'Push-ups, times': 'met', 'Steps, steps': 'under', 'Sugar, g': 'met' } },
    { day: '2030-01-15', totals: { 'Push-ups, times': 10, 'Steps, steps': 12000, 'Yoga, min': 0, 'Sugar, g': 90 }, states: { 'Push-ups, times': 'under', 'Steps, steps': 'met', 'Sugar, g': 'over' } },
  ],
  sums: { 'Push-ups, times': 60, 'Steps, steps': 15000, 'Yoga, min': 20, 'Sugar, g': 100 },
  sums_states: { 'Push-ups, times': 'under', 'Steps, steps': 'met' },
};
const ANSWERS = {
  activity_day: { stats: [], entries: [] },
  activity_waiting: { waiting: [] },
  activity_period: WEEK,
  activity_weight: { unit: 'kg', days: [], records: [], metrics: ['weight_kg'], last: null },
  activity_sleep: { from: '2030-01-02', to: '2030-01-15', last: { value: null, target: null, state: 'unknown', unit: 'h', note: 'no night yet' }, last_night: null, naps: [], records: [], count: 0 },
};

const failures = [];
function check(ok, what) { if (!ok) failures.push(what); }

const requests = [];
const routes = {
  'GET /api/bootstrap': function () { return { body: { session: { language: 'en', version: 'test', board: false, models: false }, settings: { today: '2030-01-15' }, plugins: [ACTIVITY, GARMIN] } }; },
  'GET /api/settings': function () { return { body: { today: '2030-01-15' } }; },
  'GET /api/plugins': function () { return { body: [ACTIVITY, GARMIN] }; },
  'GET /api/connectors': function () { return { body: [CONNECTED] }; },
  'GET /api/plugins/activity/view/web': function () { return { body: WEB_VIEW }; },
  'POST /api/plugins/activity/calls': function (body) { return { body: { results: body.calls.map(function (c) { return { status: 200, body: ANSWERS[c.tool] || {} }; }) } }; },
};
['activity_day', 'activity_waiting', 'activity_period', 'activity_weight', 'activity_sleep'].forEach(function (tool) {
  routes['POST /api/plugins/activity/call/' + tool] = function () { return { body: ANSWERS[tool] }; };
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
const listeners = {};
const sandbox = {
  document, Node, Intl, console, fetch,
  location: { hash: '#/tab/activity' },
  history: { replaceState: function (s, title, url) { sandbox.location.hash = url; } },
  addEventListener: function (type, fn) { (listeners[type] = listeners[type] || []).push(fn); },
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

async function settle() { for (let i = 0; i < 30; i++) await new Promise(function (r) { setImmediate(r); }); }
const main = document.getElementById('main');
function block(id) { return main.all().find(function (e) { return e.getAttribute('id') === 'c-' + id; }) || null; }

for (const name of ['i18n.js', 'views.js', 'calendar.js', 'app.js']) vm.runInContext(fs.readFileSync(path.join(dir, name), 'utf8'), sandbox, { filename: name });
await settle();

// The table shows its main columns first (the push-ups and steps, the columns with a number); "In detail" shows all.
function weekCells() {
  const b = block('week');
  if (!b) return null;
  const more = b.querySelector('button.matrix-more');
  if (more && more.getAttribute('aria-expanded') !== 'true') {
    const head = b.querySelector('table.matrix').querySelector('thead');
    const n = head ? head.querySelectorAll('th').length : 0;
    check(n === 3, 'the brief table is the day and two columns, got ' + n);
    more.click();
  }
  const table = b.querySelector('table.matrix');
  if (!table) return null;
  const rowsOf = function (part) { const p = table.querySelector(part); return p ? p.querySelectorAll('tr').map(function (tr) { return tr.querySelectorAll('td'); }) : []; };
  return { body: rowsOf('tbody'), foot: rowsOf('tfoot') };
}
function mark(td) { return td.classList.contains('goal-met') ? 'met' : td.classList.contains('goal-missed') ? 'missed' : 'plain'; }

{
  const cells = weekCells();
  check(cells !== null, 'a matrix "The week by kind"');
  if (cells) {
    check(cells.body.length === 2 && cells.foot.length === 1, 'two days and the sums line, got ' + cells.body.length + ' and ' + cells.foot.length);
    if (cells.body.length === 2 && cells.foot.length === 1) {
      const got = [cells.body[0], cells.body[1], cells.foot[0]].map(function (r) { return r.map(mark).join(' '); });
      // Monday: push-ups met, steps under (a finished day), yoga without a goal, sugar met.
      check(got[0] === 'met missed plain met', 'Monday\'s marks, got ' + got[0]);
      // Today: push-ups under (still running, not red), steps met, yoga without a goal, sugar over (red).
      check(got[1] === 'plain met plain missed', 'today\'s marks, got ' + got[1]);
      // The week holds today: its push-ups under is not red, its steps met is green.
      check(got[2] === 'plain met plain plain', 'the running week\'s sums marks, got ' + got[2]);
      check(cells.body[0][1].getAttribute('title') === 'below target', 'a red cell says why, got ' + cells.body[0][1].getAttribute('title'));
    }
  }
}

// A past week: nothing runs, so the sums line's under is red and every day's under too.
{
  WEEK.from = '2030-01-07'; WEEK.to = '2030-01-13';
  WEEK.days[0].day = '2030-01-07'; WEEK.days[1].day = '2030-01-08';
  sandbox.location.hash = '#/tab/activity';
  (listeners.hashchange || []).forEach(function (fn) { fn({}); });
  await settle();
  const cells = weekCells();
  check(cells !== null && cells.body.length === 2 && cells.foot.length === 1, 'the past week\'s table');
  if (cells && cells.body.length === 2 && cells.foot.length === 1) {
    check(cells.body[1].map(mark).join(' ') === 'missed met plain missed', 'a past day\'s under is red, got ' + cells.body[1].map(mark).join(' '));
    check(cells.foot[0].map(mark).join(' ') === 'missed met plain plain', 'a past week\'s sums under is red, got ' + cells.foot[0].map(mark).join(' '));
  }
}

if (failures.length) { console.error(failures.join('\n')); process.exit(1); }
console.log('goals: all checks hold');
