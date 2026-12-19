// The footer of the week table under Node: the dashboard's own `i18n.js`, `views.js` and `app.js` on the stand-in DOM of
// `dom.mjs`, drawing the activity package's real `views/web.json` with `fetch` answering fixtures. When the plugin left a
// running today out of its sums and averages (`totals_without_today`), the lines read "Total without today" and "Average
// without today"; the averages are of finished days, so their `under` is red even in a week that holds today, `met` green,
// no state plain, and a cell's title says how many days it averages and the goal it was judged against. A past week reads
// "Total" and "Average". A day of the table is a button that makes it the page's day.
// usage: node averages_node.mjs <dir of i18n.js, views.js and app.js>; exit 0 when every check holds.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

import { Node, Element, makeDocument } from './dom.mjs';

const dir = process.argv[2];
const WEB_VIEW = JSON.parse(fs.readFileSync(path.join(dir, '../../../../plugins/activity/views/web.json'), 'utf8'));
const ACTIVITY = { name: 'activity', version: '0.3.0', class: 'product', enabled: true, title: 'Sport and movement', summary: 'Steps, workouts, weight.', has_program: true, tabs: ['web', 'settings'], settings_count: 0, reads: [], writes: [] };
const GARMIN = { name: 'garmin', version: '0.3.0', class: 'connector', enabled: false, title: 'Garmin', summary: 'Steps.', has_program: true, tabs: ['settings'], settings_count: 0, reads: [], writes: [] };
const CONNECTED = { name: 'garmin', title: 'Garmin', capabilities: ['source'], secret: 'GARMIN_API_KEY', state: 'connected', observed: 'ok' };
// The current week, Monday 2030-01-14 to today, Thursday 2030-01-17; the sums and averages cover Monday to Wednesday.
const WEEK = {
  from: '2030-01-14', to: '2030-01-17', week: true,
  metrics: ['Push-ups, times', 'Steps, steps', 'Yoga, min'],
  days: [
    { day: '2030-01-14', totals: { 'Push-ups, times': 30, 'Steps, steps': 12000, 'Yoga, min': 20 }, states: { 'Push-ups, times': 'under', 'Steps, steps': 'met' } },
    { day: '2030-01-15', totals: { 'Push-ups, times': 36, 'Steps, steps': 11000, 'Yoga, min': 0 }, states: { 'Push-ups, times': 'under', 'Steps, steps': 'met' } },
    { day: '2030-01-16', totals: { 'Push-ups, times': 12, 'Steps, steps': 10000, 'Yoga, min': 10 }, states: { 'Push-ups, times': 'under', 'Steps, steps': 'met' } },
    { day: '2030-01-17', totals: { 'Push-ups, times': 20, 'Steps, steps': 0, 'Yoga, min': 0 }, states: { 'Push-ups, times': 'under', 'Steps, steps': 'under' } },
  ],
  sums: { 'Push-ups, times': 78, 'Steps, steps': 33000, 'Yoga, min': 30 },
  sums_states: { 'Push-ups, times': 'under' },
  averages: { 'Push-ups, times': 26, 'Steps, steps': 11000, 'Yoga, min': 10 },
  averages_days: { 'Push-ups, times': 3, 'Steps, steps': 3, 'Yoga, min': 3 },
  averages_states: { 'Push-ups, times': 'under', 'Steps, steps': 'met' },
  averages_goals: { 'Push-ups, times': { min: 50, days: 3 }, 'Steps, steps': { min: 10000, days: 3 } },
  totals_without_today: true,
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
  'GET /api/bootstrap': function () { return { body: { session: { language: 'en', version: 'test', board: false, models: false }, settings: { today: '2030-01-17' }, plugins: [ACTIVITY, GARMIN] } }; },
  'GET /api/settings': function () { return { body: { today: '2030-01-17' } }; },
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

function foot() {
  const b = block('week');
  const table = b ? b.querySelector('table.matrix') : null;
  const f = table ? table.querySelector('tfoot') : null;
  return f ? f.querySelectorAll('tr').map(function (tr) { return { head: tr.querySelector('th'), cells: tr.querySelectorAll('td') }; }) : null;
}
function mark(td) { return td.classList.contains('goal-met') ? 'met' : td.classList.contains('goal-missed') ? 'missed' : 'plain'; }
function periodCalls() { return requests.filter(function (r) { return r.key === 'POST /api/plugins/activity/calls'; }).flatMap(function (r) { return r.body.calls; }).filter(function (c) { return c.tool === 'activity_period'; }); }

check(WEB_VIEW.components.some(function (c) { return c.type === 'matrix' && c.args && c.args.exclude_today === true; }), 'the activity week asks its sums and averages without today');
{
  const lines = foot();
  check(lines !== null && lines.length === 2, 'two footer lines, got ' + (lines && lines.length));
  if (lines && lines.length === 2) {
    check(lines[0].head.textContent === 'Total without today', 'the sums line is "Total without today", got ' + lines[0].head.textContent);
    check(lines[1].head.textContent === 'Average without today', 'the averages line is "Average without today", got ' + lines[1].head.textContent);
    // The week still runs: its push-ups under is not red.
    check(lines[0].cells.map(mark).join(' ') === 'plain plain plain', 'the running week\'s sums marks, got ' + lines[0].cells.map(mark).join(' '));
    // The averages are of finished days: under red, met green, no goal plain.
    check(lines[1].cells.map(mark).join(' ') === 'missed met plain', 'the averages\' marks, got ' + lines[1].cells.map(mark).join(' '));
    const title = lines[1].cells[0].getAttribute('title') || '';
    check(title.indexOf('below target') >= 0 && title.indexOf('average of 3 past days, without today') >= 0 && title.indexOf('target from 50: the mean goal of the 3 days that had one') >= 0, 'the red average says why, got ' + title);
    check(lines[1].cells[0].textContent === '26', 'the push-ups average, got ' + lines[1].cells[0].textContent);
  }
}

// A day of the table makes it the page's day: the blocks are asked again for it.
{
  const b = block('week');
  const picks = b ? b.querySelectorAll('button.matrix-pick') : [];
  check(picks.length === 4, 'a button per day, got ' + picks.length);
  if (picks.length === 4) {
    check(picks[3].getAttribute('aria-pressed') === 'true' && picks[1].getAttribute('aria-pressed') === 'false', 'today is the picked day at first');
    const before = periodCalls().length;
    picks[1].click();
    await settle();
    const after = periodCalls();
    check(after.length > before && after[after.length - 1].args.to === '2030-01-15', 'a picked day asks the week of that day, got ' + JSON.stringify(after[after.length - 1]));
  }
}

// A past week has nothing left out: the lines are "Total" and "Average".
{
  WEEK.totals_without_today = false;
  WEEK.from = '2030-01-07'; WEEK.to = '2030-01-13';
  WEEK.days.forEach(function (d, i) { d.day = '2030-01-0' + (7 + i); });
  sandbox.location.hash = '#/tab/activity';
  (listeners.hashchange || []).forEach(function (fn) { fn({}); });
  await settle();
  const lines = foot();
  check(lines !== null && lines.length === 2 && lines[0].head.textContent === 'Total' && lines[1].head.textContent === 'Average', 'a past week\'s lines are "Total" and "Average", got ' + (lines && lines.map(function (l) { return l.head.textContent; }).join(', ')));
  if (lines && lines.length === 2) {
    check(lines[0].cells.map(mark).join(' ') === 'missed plain plain', 'a past week\'s sums under is red, got ' + lines[0].cells.map(mark).join(' '));
    check((lines[1].cells[0].getAttribute('title') || '').indexOf('average of 3 days') >= 0, 'a past week\'s average says its days, got ' + lines[1].cells[0].getAttribute('title'));
  }
}

if (failures.length) { console.error(failures.join('\n')); process.exit(1); }
console.log('averages: all checks hold');
