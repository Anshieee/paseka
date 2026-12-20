// A refused core setting under Node: Settings → General's "max per day" set to 9 (the host's bound is 1 to 6) shows the
// page's own text in Russian, never the host's English words with the raw key, and the field goes back to the stored
// value, 3, instead of keeping 9; the same holds for the "min gap" field (stored 2, refused 9). The dashboard's `i18n.js`, `views.js`, `calendar.js` and `app.js` run on the stand-in
// DOM of `dom.mjs`; `fetch` answers the bootstrap and the core settings, and refuses the POST with `invalid`.
// usage: node core_refusal_node.mjs <dir of i18n.js, views.js, calendar.js and app.js>; exit 0 when every check holds.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

import { Node, Element, makeDocument } from './dom.mjs';

const dir = process.argv[2];
const RUSSIAN_NOTE = 'Такое значение не подходит. Осталось прежнее.';
const HOST_TEXT = 'goal_nudges_max_per_day must be a whole number from 1 to 6 or empty';
const CORE = [
  { key: 'goal_nudges', type: 'bool', label: 'Goal nudges', value: 'true', default: 'true', options: null, option_labels: null },
  { key: 'goal_nudges_max_per_day', type: 'int', label: 'Max per day', value: '3', default: '3', options: null, option_labels: null },
  { key: 'goal_nudges_min_gap_hours', type: 'int', label: 'Min gap', value: '2', default: '2', options: null, option_labels: null },
];

const failures = [];
function check(ok, what) { if (!ok) failures.push(what); }

const requests = [];
let refused = false;
const routes = {
  'GET /api/bootstrap': function () { return { body: { session: { language: 'ru', version: 'test', board: false, models: false }, settings: { today: '2030-01-15' }, plugins: [] } }; },
  'GET /api/settings': function () { return { body: { today: '2030-01-15' } }; },
  'GET /api/plugins': function () { return { body: [] }; },
  'GET /api/connectors': function () { return { body: [] }; },
  'GET /api/core-settings': function () { return { body: CORE }; },
  'POST /api/core-settings': function () {
    refused = true;
    return { status: 400, body: { refusal: { code: 'invalid', message: HOST_TEXT } } };
  },
};
function fetch(url, opts) {
  const key = opts.method + ' ' + url.split('?')[0];
  requests.push(key);
  const handler = routes[key];
  if (!handler) return Promise.resolve({ status: 404, ok: false, text: function () { return Promise.resolve(''); } });
  return Promise.resolve(handler(opts.body ? JSON.parse(opts.body) : null)).then(function (r) {
    const status = r.status || 200;
    return { status: status, ok: status < 300, text: function () { return Promise.resolve(JSON.stringify(r.body)); } };
  });
}

const document = makeDocument();
const html = document.documentElement;
html.setAttribute('lang', 'ru');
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
  location: { hash: '#/settings' },
  history: { replaceState: function (s, title, url) { sandbox.location.hash = url; } },
  addEventListener: function (type, fn) { (listeners[type] = listeners[type] || []).push(fn); },
  setTimeout: function (fn, ms) { if (!(ms >= 45000)) fn(); return 0; },
  clearTimeout: function () {},
  setInterval: function () { return 0; },
  clearInterval: function () {},
  confirm: function () { return false; },
  performance: { now: function () { return 0; } },
  localStorage: { getItem: function (k) { return k === 'paseka.lang' ? 'ru' : null; }, setItem: function () {} },
};
sandbox.window = sandbox;
vm.createContext(sandbox);

async function settle() { for (let i = 0; i < 30; i++) await new Promise(function (r) { setImmediate(r); }); }
for (const name of ['i18n.js', 'views.js', 'calendar.js', 'app.js']) vm.runInContext(fs.readFileSync(path.join(dir, name), 'utf8'), sandbox, { filename: name });
await settle();

const main = document.getElementById('main');
const field = main.all().find(function (e) { return e.getAttribute('id') === 'goal_nudges_max_per_day'; }) || null;
check(field !== null, 'the "max per day" field is on the settings page');
if (field) {
  check(field.value === '3', 'the field starts at the stored 3, got ' + field.value);
  field.value = '9';
  field.dispatch('change');
  await settle();
  check(refused, 'the host refused the value 9');
  check(field.value === '3', 'a refused value puts the field back at the stored 3, got ' + field.value);
}
const gap = main.all().find(function (e) { return e.getAttribute('id') === 'goal_nudges_min_gap_hours'; }) || null;
check(gap !== null, 'the "min gap" field is on the settings page');
if (gap) {
  gap.value = '9';
  gap.dispatch('change');
  await settle();
  check(gap.value === '2', 'a refused min gap puts the field back at the stored 2, got ' + gap.value);
}
const texts = main.all().map(function (e) { return e.textContent || ''; });
check(texts.some(function (x) { return x === RUSSIAN_NOTE; }), 'the refusal says "' + RUSSIAN_NOTE + '" in the page language');
check(!texts.some(function (x) { return x.indexOf('must be') >= 0 || x.indexOf('goal_nudges_max_per_day') >= 0; }), 'no host English text or raw key is shown');

if (failures.length) { console.error(failures.join('\n')); process.exit(1); }
