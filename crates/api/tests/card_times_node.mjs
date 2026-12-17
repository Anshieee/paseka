// The times of one card of the agents' board under Node: the dashboard's own `i18n.js`, `views.js` and `app.js` on the
// stand-in DOM of `dom.mjs`, drawing `#/board/<id>` from a card the API answers as it does on the install. A card made
// yesterday at 11:20 whose head acts today at 10:00 must not read as if the head acted before the card was made: the
// card's "created" says its day, so each action says its day too whenever it is not the day the card was made.
// usage: node card_times_node.mjs <dir of i18n.js, views.js and app.js>; exit 0 when every check holds.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

import { Node, Element, makeDocument } from './dom.mjs';

const dir = process.argv[2];
const TODAY = '2026-12-12';
const CARD = {
  id: 'h_00000001',
  title: 'A card made yesterday',
  state: 'running',
  step: 2,
  round: 1,
  goal: 'Do it.',
  created_local: '2026-12-11 11:20',
  age_s: 81600,
  heads: [{
    role: 'worker', model: 'm', effort: 'high', running_s: 50,
    actions: [
      { kind: 'text', text: 'first, today', at_local: '2026-12-12 10:00' },
      { kind: 'tool', text: 'second, today', at_local: '2026-12-12 10:01' },
      { kind: 'tool', text: 'made the same day as the card', at_local: '2026-12-11 11:30' },
    ],
  }],
  rounds: [],
  steers: [],
  links: {},
};

const failures = [];
function check(ok, what) { if (!ok) failures.push(what); }

const routes = {
  'GET /api/bootstrap': function () { return { body: { session: { language: 'en', version: 'test', board: true, models: false }, settings: { today: TODAY }, plugins: [] } }; },
  'GET /api/settings': function () { return { body: { today: TODAY } }; },
  'GET /api/plugins': function () { return { body: [] }; },
  'GET /api/connectors': function () { return { body: [] }; },
  'GET /api/board/card/h_00000001': function () { return { body: CARD }; },
};
function fetch(url, opts) {
  const key = opts.method + ' ' + url.split('?')[0];
  const handler = routes[key];
  if (!handler) { failures.push('unexpected request ' + key); return Promise.resolve({ status: 404, ok: false, text: function () { return Promise.resolve(''); } }); }
  const r = handler();
  return Promise.resolve({ status: 200, ok: true, text: function () { return Promise.resolve(JSON.stringify(r.body)); } });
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
  location: { hash: '#/board/h_00000001' },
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

for (const name of ['i18n.js', 'views.js', 'calendar.js', 'app.js']) vm.runInContext(fs.readFileSync(path.join(dir, name), 'utf8'), sandbox, { filename: name });
await settle();

const created = main.all().find(function (e) { return e.tagName === 'P' && /^created /.test(e.textContent); });
check(created && /created .*11:20/.test(created.textContent), 'the card says when it was made, got «' + (created ? created.textContent : '') + '»');

// The list shows the newest action first: the one of the card's own day, then today's 10:01, then today's 10:00.
const times = main.all().filter(function (e) { return e.tagName === 'SPAN' && e.classList.contains('li-time'); }).map(function (e) { return e.textContent; });
check(times.length === 3, 'three actions are shown, got ' + times.length);
check(times[0] === '11:30', 'an action of the day the card was made shows the clock only, got «' + times[0] + '»');
check(/\S.*10:01$/.test(times[1] || ''), 'an action of another day than the card\'s creation names its day, got «' + times[1] + '»');
check(/\S.*10:00$/.test(times[2] || ''), 'the first action names its day too, got «' + times[2] + '»');

if (failures.length) { console.error(failures.join('\n')); process.exit(1); }
