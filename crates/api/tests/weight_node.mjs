// Weight on "Sport and movement" under Node (ADR-0165): the dashboard's own `i18n.js`, `views.js` and `app.js` on the
// stand-in DOM of `dom.mjs`, drawing the activity package's real `views/web.json` with `fetch` answering fixtures. The
// stat shows the last weigh-in in kg with its time and sources; the series' bars start at the answer's `floor`, a day
// without a weigh-in drawn as unknown; the ledger names each weigh-in's sources; the form's date starts at the shown
// day and a save sends the view's `args` with the fields' values, an empty field left out; "Sources" names weigh-ins.
// usage: node weight_node.mjs <dir of i18n.js, views.js and app.js>; exit 0 when every check holds.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

import { Node, Element, makeDocument } from './dom.mjs';

const dir = process.argv[2];
const WEB_VIEW = JSON.parse(fs.readFileSync(path.join(dir, '../../../../plugins/activity/views/web.json'), 'utf8'));
const ACTIVITY = { name: 'activity', version: '0.4.0', class: 'product', enabled: true, title: 'Sport and movement', summary: 'Steps, workouts, weight.', has_program: true, tabs: ['web', 'settings'], settings_count: 0, reads: ['steps_day', 'workout', 'weight'], writes: ['weight'] };
const GARMIN = { name: 'garmin', version: '0.3.0', class: 'connector', enabled: true, title: 'Garmin', summary: 'Steps, workouts and weigh-ins.', has_program: true, tabs: ['settings'], settings_count: 2, reads: [], writes: ['steps_day', 'workout', 'weight'] };
const CONNECTED = { name: 'garmin', title: 'Garmin', capabilities: ['source'], secret: 'GARMIN_API_KEY', state: 'connected', observed: 'the exchange answered 200' };
const WEIGHT = {
  unit: 'kg', from: '2030-01-13', to: '2030-01-15',
  last: { value: 78.45, target: null, state: 'unknown', unit: 'kg', note: '01/15 07:52 · Garmin, scale + by hand' },
  metrics: ['weight_kg'],
  days: [{ day: '2030-01-13', weight_kg: 79.1 }, { day: '2030-01-14', weight_kg: null }, { day: '2030-01-15', weight_kg: 78.45 }],
  floor: 77,
  records: [
    { id: 6, day: '2030-01-13', local_at: '2030-01-13 08:01', weight_kg: 79.1, text: '79.1 kg', detail: 'Garmin, scale' },
    { id: 7, day: '2030-01-15', local_at: '2030-01-15 07:52', weight_kg: 78.45, text: '78.45 kg', detail: 'Garmin, scale + by hand' },
  ],
  count: 2,
};
const ANSWERS = {
  activity_day: { stats: [], entries: [] },
  activity_waiting: { waiting: [] },
  activity_period: { days: [], metrics: [] },
  activity_weight: WEIGHT,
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
  'GET /api/plugins/activity/settings': function () { return { body: [] }; },
  'GET /api/plugins/activity/view/settings': function () { return { body: { view: 'settings', components: [] } }; },
  'POST /api/plugins/activity/calls': function (body) { return { body: { results: body.calls.map(function (c) { return { status: 200, body: ANSWERS[c.tool] || {} }; }) } }; },
  'POST /api/plugins/activity/call/activity_weight': function () { return { body: WEIGHT }; },
  'POST /api/plugins/activity/call/activity_weight_log': function () { return { body: { logged: { ...WEIGHT.records[1], id: null, revision: null }, note: 'The weight is logged.' } }; },
};
['activity_day', 'activity_waiting', 'activity_period', 'activity_sleep'].forEach(function (tool) {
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

// The stat: the last weigh-in in kg, with its time and sources in place of a target.
{
  const b = block('weight');
  check(b !== null, 'a stat "Weight"');
  if (b) {
    check(b.querySelector('h2').textContent === 'Weight', 'the stat\'s title, got «' + b.querySelector('h2').textContent + '»');
    const value = b.querySelector('span.stat-value');
    check(value && value.textContent === '78.45 kg', 'the stat\'s value in kg, got «' + (value ? value.textContent : '') + '»');
    const note = b.querySelector('p.stat-target');
    check(note && note.textContent === '01/15 07:52 · Garmin, scale + by hand', 'the stat\'s note, got «' + (note ? note.textContent : '') + '»');
    check(b.querySelector('p.stat-state') === null, 'no state line without a target');
  }
}

// The series: bars from the floor 77, the day without a weigh-in unknown, never 0.
{
  const b = block('weight_days');
  check(b !== null, 'a series "Weight, 90 days"');
  if (b) {
    const bars = b.all().filter(function (e) { return e.getAttribute('class') && e.getAttribute('class').indexOf('series-bar') === 0; });
    const unknown = b.all().filter(function (e) { return e.getAttribute('class') === 'series-unknown'; });
    check(bars.length === 2 && unknown.length === 1, 'two bars and one unknown day, got ' + bars.length + ' and ' + unknown.length);
    if (bars.length === 2) {
      check(bars[0].getAttribute('height') === '48.00', 'the heaviest day is a full bar, got ' + bars[0].getAttribute('height'));
      // (78.45 - 77) / (79.1 - 77) * 48 = 33.14; from 0 it would be 47.6.
      check(bars[1].getAttribute('height') === '33.14', 'a bar starts at the floor, got ' + bars[1].getAttribute('height'));
    }
    const caption = b.querySelector('figcaption.series-title');
    check(caption && caption.textContent.indexOf('Weight kg') === 0 && caption.textContent.indexOf('scale from 77') > 0, 'the caption names weight in kg and the floor, got «' + (caption ? caption.textContent : '') + '»');
  }
}

// The ledger: each weigh-in with its time, weight and sources.
{
  const b = block('weigh_ins');
  const text = b ? b.textContent : '';
  check(text.indexOf('07:52') >= 0 && text.indexOf('78.45 kg') >= 0 && text.indexOf('Garmin, scale + by hand') >= 0, 'the ledger names the weigh-in and its sources, got «' + text + '»');
}

// The form: weight, day (the shown day) and time; a save sends origin web with the fields, without the empty time.
{
  const b = block('weight_log');
  check(b !== null, 'a form "Log weight"');
  if (b) {
    const inputs = b.querySelectorAll('input');
    check(inputs.length === 3, 'three fields, got ' + inputs.length);
    if (inputs.length === 3) {
      check(inputs[1].getAttribute('type') === 'date' && inputs[1].value === '2030-01-15', 'the day field is a date at the shown day, got ' + inputs[1].getAttribute('type') + ' ' + inputs[1].value);
      check(inputs[2].getAttribute('type') === 'time' && inputs[2].value === '', 'the time field is empty');
      inputs[0].value = '78.4';
      b.querySelector('form').dispatch('submit', { preventDefault: function () {} });
      await settle();
      const sent = requests.filter(function (r) { return r.key === 'POST /api/plugins/activity/call/activity_weight_log'; });
      check(sent.length === 1, 'one call of activity_weight_log, got ' + sent.length);
      if (sent.length === 1) {
        check(JSON.stringify(sent[0].body) === JSON.stringify({ origin: 'web', weight_kg: 78.4, day: '2030-01-15' }), 'the form sends its args and fields, got ' + JSON.stringify(sent[0].body));
      }
    }
  }
}

// "Sources" names weigh-ins among what Garmin gives, on the plugin's settings page (the tab has no block).
check(main.querySelector('p.src-types') === null, 'the tab has no block "Sources"');
sandbox.location.hash = '#/settings/plugins/activity';
(listeners.hashchange || []).forEach(function (fn) { fn({}); });
await settle();
{
  const types = main.querySelector('p.src-types');
  check(types && types.textContent === 'steps by day, workouts, weigh-ins', 'Sources names weigh-ins, got «' + (types ? types.textContent : '') + '»');
}

if (failures.length) { console.error(failures.join('\n')); process.exit(1); }
console.log('weight: all checks hold');
