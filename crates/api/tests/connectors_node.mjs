// Settings → Connectors under Node: the dashboard's own `i18n.js`, `views.js` and `app.js` on the stand-in DOM of
// `dom.mjs`, with `fetch` answering fixtures. The host's entries show in its order with each state's words, "Check
// again" asks the host once more, a guide shows on a row still to connect, a host failure is the page's error; a
// plugin of class `connector` has its page under Connectors with its settings view and is on neither the
// Plugins page nor in Settings → Plugins, while the Plugins page links to the page of each product and developer
// plugin that is on.
// usage: node connectors_node.mjs <dir of i18n.js, views.js and app.js>; exit 0 when every check holds.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

import { Node, Element, makeDocument } from './dom.mjs';

const PLUGINS = [
  { name: 'activity', version: '0.3.0', class: 'product', enabled: true, title: 'Sport and movement', summary: 'Steps, workouts and their goals.', has_program: true, tabs: ['web', 'settings'], settings_count: 0, reads: [], writes: [] },
  { name: 'garmin', version: '0.2.0', class: 'connector', enabled: true, title: 'Garmin', summary: 'Steps and workouts from the watch.', has_program: true, tabs: ['settings'], settings_count: 1, reads: [], writes: [] },
  { name: 'probe', version: '0.1.0', class: 'developer', enabled: true, title: 'Probe', summary: 'A developer plugin.', has_program: true, tabs: ['web'], settings_count: 0, reads: [], writes: [] },
];
const CONNECTORS = [
  { name: 'garmin', title: 'Garmin', capabilities: ['source'], secret: 'GARMIN_API_KEY', state: 'connected', observed: 'the key-for-token exchange answered 200' },
  { name: 'searcher', title: 'Web search', capabilities: ['tools'], secret: 'SEARCHER_API_KEY', state: 'not_connected', observed: 'no SEARCHER_API_KEY in the stash' },
  { name: 'weather', title: 'Weather', capabilities: ['tools', 'service'], secret: 'WEATHER_API_KEY', state: 'failing', observed: 'the check answered HTTP 503', todo: 'check again later: the service is failing' },
];
const SETTINGS_VIEW = {
  view: 'settings',
  components: [
    { type: 'list', id: 'status', title: { en: 'Connection and sync' }, tool: 'garmin_status', args: {} },
    { type: 'waiting', id: 'waiting', title: { en: 'Waiting for you' }, tool: 'garmin_waiting', args: {} },
  ],
};

const failures = [];
function check(ok, what) { if (!ok) failures.push(what); }

// `fetch` by `METHOD /path`: each handler gives `{status, body}` or a promise of one.
const requests = [];
const routes = {
  'GET /api/bootstrap': function () { return { body: { session: { language: 'en', version: 'test', board: false, models: false }, settings: { today: '2030-01-15' }, plugins: PLUGINS } }; },
  'GET /api/settings': function () { return { body: { today: '2030-01-15' } }; },
  'GET /api/plugins': function () { return { body: PLUGINS }; },
  'GET /api/connectors': function () { return { body: CONNECTORS }; },
  'GET /api/plugins/activity/settings': function () { return { body: [] }; },
  'GET /api/plugins/garmin/settings': function () { return { body: [{ key: 'history_days', type: 'int', value: '30', default: '30', label: { en: 'History to import, days' }, dated: false }] }; },
  'GET /api/plugins/garmin/view/settings': function () { return { body: SETTINGS_VIEW }; },
  'POST /api/plugins/probe/toggle': function () { return { body: Object.assign({}, PLUGINS[2], { enabled: false }) }; },
  'POST /api/plugins/garmin/call/garmin_status': function () { return { body: { items: [{ text: 'Key saved, last sync at 10:05' }] } }; },
  'POST /api/plugins/garmin/call/garmin_waiting': function () { return { body: [] }; },
};
function fetch(url, opts) {
  const key = opts.method + ' ' + url.split('?')[0];
  requests.push(key);
  const handler = routes[key];
  if (!handler) { failures.push('unexpected request ' + key); return Promise.resolve({ status: 404, ok: false, text: function () { return Promise.resolve(''); } }); }
  return Promise.resolve(handler()).then(function (r) {
    const status = r.status || 200;
    return { status: status, ok: status < 300, text: function () { return Promise.resolve(JSON.stringify(r.body)); } };
  });
}
function asked(key) { return requests.filter(function (r) { return r === key; }).length; }

const document = makeDocument();
const html = document.documentElement;
html.setAttribute('lang', 'en');
for (const [tag, id] of [['a', 'skip'], ['header', 'top'], ['nav', 'nav'], ['main', 'main'], ['footer', 'foot']]) {
  const el = new Element(tag);
  el.setAttribute('id', id);
  document.body.appendChild(el);
}
const listeners = {};
const timers = [];
const sandbox = {
  document, Node, Intl, console, fetch,
  location: { hash: '#/settings/connectors' },
  history: { replaceState: function (s, title, url) { sandbox.location.hash = url; } },
  addEventListener: function (type, fn) { (listeners[type] = listeners[type] || []).push(fn); },
  setTimeout: function (fn) { timers.push(fn); return timers.length; },
  clearTimeout: function () {},
  setInterval: function () { return 0; },
  clearInterval: function () {},
  performance: { now: function () { return 0; } },
  localStorage: { getItem: function (k) { return k === 'paseka.lang' ? 'en' : null; }, setItem: function () {} },
};
sandbox.window = sandbox;
vm.createContext(sandbox);

async function settle() { for (let i = 0; i < 20; i++) await new Promise(function (r) { setImmediate(r); }); }
async function runTimers() { while (timers.length) { timers.shift()(); await settle(); } }
async function go(hash) { sandbox.location.hash = hash; (listeners.hashchange || []).forEach(function (fn) { fn(); }); await settle(); }
const main = document.getElementById('main');
function withAttr(root, k, v) { return root.all().filter(function (e) { return e.getAttribute(k) === v; }); }
function rows() { return main.querySelectorAll('li.conn-row'); }
function row(name) { return withAttr(main, 'data-connector', name)[0] || null; }
function status() { return main.querySelector('p.conn-status'); }
function currentSubtab() { const a = withAttr(main, 'aria-current', 'page')[0]; return a ? a.textContent : null; }

// The first answer is held back: the loading line shows while the checks run.
let release = null;
routes['GET /api/connectors'] = function () { return new Promise(function (r) { release = function () { r({ body: CONNECTORS }); }; }); };
const dir = process.argv[2];
for (const name of ['i18n.js', 'views.js', 'calendar.js', 'app.js']) vm.runInContext(fs.readFileSync(path.join(dir, name), 'utf8'), sandbox, { filename: name });
await settle();
check(currentSubtab() === 'Connectors', 'the Connectors sub-tab is current, got ' + currentSubtab());
check(!status().hidden && status().textContent.indexOf('Checking the connectors') === 0, 'a loading line shows while the checks run, got «' + status().textContent + '»');
check(rows().length === 0, 'no rows before the host answers');
release();
await settle();
check(status().hidden, 'the loading line goes once the host answered');
check(JSON.stringify(rows().map(function (r) { return r.getAttribute('data-connector'); })) === '["garmin","searcher","weather"]', 'one row per entry in the host\'s order');
check(asked('GET /api/connectors') === 1, 'the page asks the host once, got ' + asked('GET /api/connectors'));
{
  const r = row('garmin');
  check(r.querySelector('.conn-state').textContent === 'Connected', 'connected: its state in words');
  check(r.querySelector('.conn-caps').textContent === 'a data source', 'connected: its capabilities in words');
  check(r.textContent.indexOf('the key-for-token exchange answered 200') >= 0, 'connected: the check\'s line shows');
  const link = r.querySelector('a.conn-name');
  check(link && link.getAttribute('href') === '#/settings/connectors/garmin' && link.textContent === 'Garmin', 'an installed connector plugin links to its page');
}
{
  const r = row('searcher');
  check(r.querySelector('.conn-state').textContent === 'Not connected', 'not_connected: its state in words');
  check(r.querySelector('.conn-how').textContent === 'To connect it, send the bot /secret SEARCHER_API_KEY', 'not_connected: how to connect, got «' + r.querySelector('.conn-how').textContent + '»');
  check(r.querySelector('a.conn-name') === null && r.querySelector('.conn-name').textContent === 'Web search', 'a connector that is no plugin shows its title without a link');
}
{
  const r = row('weather');
  check(r.querySelector('.conn-state').textContent === 'Failing', 'failing: its state in words');
  check(r.querySelector('.conn-caps').textContent === 'tools for the agent, a service', 'failing: every capability in words');
  check(r.querySelector('.conn-todo').textContent === 'What to do: check again later: the service is failing', 'failing: the host\'s todo');
  check(r.querySelector('.conn-observed').textContent === 'Check: the check answered HTTP 503', 'failing: the host\'s observed line');
}

// "Check again" asks the host once more and redraws from its answer.
routes['GET /api/connectors'] = function () { return new Promise(function (r) { release = function () { r({ body: CONNECTORS.slice(2) }); }; }); };
const again = main.querySelector('button.conn-again');
again.click();
await settle();
check(asked('GET /api/connectors') === 2, '"Check again" asks the host once more, got ' + asked('GET /api/connectors'));
check(again.disabled && !status().hidden && rows().length === 0, 'the loading line shows again while the checks run');
release();
await settle();
check(rows().length === 1 && rows()[0].getAttribute('data-connector') === 'weather' && !again.disabled, 'the page shows the new answer only');

// A guide shows on a `not_connected` and on a `failing` row, above the /secret line and the todo, with its steps in
// order and each step's links; a `connected` row shows none, and an entry without one draws as before.
const GUIDE = [
  { text: 'Choose one of the two kinds of token.' },
  { text: 'Fine-grained: make one here:', links: ['https://github.com/settings/personal-access-tokens/new'] },
  { text: 'Classic: make one here:', links: ['https://github.com/settings/tokens/new'] },
  { text: 'Send it with /secret GITHUB_TOKEN.' },
];
const GUIDED = [
  { name: 'github', title: 'GitHub', capabilities: ['tools'], secret: 'GITHUB_TOKEN', state: 'not_connected', observed: 'not connected: no GITHUB_TOKEN in the stash', guide: GUIDE },
  { name: 'hosting', title: 'Hosting', capabilities: ['tools'], secret: 'HOSTING_TOKEN', state: 'connected', observed: 'connected: the account answered HTTP 200', guide: GUIDE },
  { name: 'mail', title: 'Mail', capabilities: ['tools'], secret: 'MAIL_TOKEN', state: 'failing', observed: 'the account answered HTTP 401', todo: 'send the bot /secret with the name MAIL_TOKEN', guide: GUIDE },
  CONNECTORS[1],
];
routes['GET /api/connectors'] = function () { return { body: GUIDED }; };
again.click();
await settle();
{
  const r = row('github');
  const guide = r.querySelector('ol.conn-guide');
  const steps = guide ? guide.children : [];
  check(JSON.stringify(steps.map(function (li) { return li.textContent; })) === JSON.stringify([
    'Choose one of the two kinds of token.',
    'Fine-grained: make one here: https://github.com/settings/personal-access-tokens/new',
    'Classic: make one here: https://github.com/settings/tokens/new',
    'Send it with /secret GITHUB_TOKEN.',
  ]), 'not_connected: the guide\'s steps in order, got «' + steps.map(function (li) { return li.textContent; }).join(' | ') + '»');
  const links = guide ? guide.querySelectorAll('a') : [];
  check(JSON.stringify(links.map(function (a) { return a.getAttribute('href'); })) === JSON.stringify(['https://github.com/settings/personal-access-tokens/new', 'https://github.com/settings/tokens/new']),
    'not_connected: the guide links each page it names');
  check(links.every(function (a) { return a.getAttribute('rel') === 'noopener noreferrer'; }), 'a guide link opens without the opener');
  check(r.querySelector('.conn-how').textContent === 'To connect it, send the bot /secret GITHUB_TOKEN', 'not_connected with a guide: the /secret line still shows');
  check(r.children.indexOf(guide) >= 0 && r.children.indexOf(guide) < r.children.indexOf(r.querySelector('.conn-how')), 'the guide shows above the /secret line');
}
check(row('hosting').querySelector('ol.conn-guide') === null, 'connected: no guide');
{
  const r = row('mail');
  const guide = r.querySelector('ol.conn-guide');
  check(guide && guide.children.length === GUIDE.length, 'failing: the guide shows');
  check(r.children.indexOf(guide) < r.children.indexOf(r.querySelector('.conn-todo')), 'failing: the guide shows above the todo');
}
{
  const r = row('searcher');
  check(r.querySelector('ol.conn-guide') === null, 'an entry without a guide shows none');
  check(r.querySelector('.conn-how').textContent === 'To connect it, send the bot /secret SEARCHER_API_KEY', 'an entry without a guide keeps its /secret line');
}

// A host failure is the page's error, never an empty list.
routes['GET /api/connectors'] = function () { return { status: 503, body: { refusal: { code: 'unavailable', message: 'the host is busy' } } }; };
again.click();
await settle();
const error = main.querySelector('p.conn-error');
check(error && error.textContent === 'Error: the host is busy', 'a host failure shows as the page\'s error, got «' + (error ? error.textContent : '') + '»');
check(rows().length === 0 && main.querySelector('p.empty') === null && status().hidden, 'a host failure shows no list and no loading line');

// An answer that never comes ends as the page's error once the page's deadline passed, not as "Checking…" for ever.
routes['GET /api/connectors'] = function () { return new Promise(function () {}); };
again.click();
await settle();
check(!status().hidden, 'the loading line shows while the answer is missing');
await runTimers();
const lost = main.querySelector('p.conn-error');
check(lost && lost.textContent.indexOf('Error: ') === 0 && status().hidden, 'a missing answer becomes the page\'s error, got «' + (lost ? lost.textContent : '') + '»');

// The settings search lists the connector plugin under Connectors.
routes['GET /api/connectors'] = function () { return { body: CONNECTORS }; };
{
  const search = main.querySelector('input.set-search');
  search.value = 'garmin';
  search.dispatch('input');
  await runTimers();
  const results = main.querySelector('section.blk-search');
  const general = results.querySelector('ul.search-general').children;
  const hits = general.filter(function (li) { return /Garmin$/.test(li.textContent); });
  check(hits.length === 1 && hits[0].textContent === 'Connectors › Garmin' && hits[0].querySelector('a').getAttribute('href') === '#/settings/connectors/garmin',
    'the search lists the connector under Connectors, got «' + general.map(function (li) { return li.textContent; }).join('; ') + '»');
  const form = results.querySelector('div.search-plugin');
  check(form && form.querySelector('h3').textContent === 'Connectors › Garmin' && form.querySelector('h3').querySelector('a').getAttribute('href') === '#/settings/connectors/garmin',
    'the search\'s form of the connector points to its page');
}

// The Plugins page and Settings → Plugins: the product plugin, not the connector.
await go('#/functions');
check(withAttr(main, 'data-plugin', 'activity').length === 1, 'a product plugin still shows on Plugins');
check(withAttr(main, 'data-plugin', 'garmin').length === 0, 'a connector plugin is not on Plugins');
function openLinks() { return main.querySelectorAll('a.fn-open').filter(function (a) { return !a.hidden; }).map(function (a) { return a.getAttribute('href'); }).join(' '); }
check(openLinks() === '#/tab/activity #/tab/probe', 'Plugins links to the page of each plugin that is on, developer ones included, got ' + openLinks());
{
  const sw = withAttr(main, 'id', 'sw-probe')[0];
  sw.checked = false;
  sw.dispatch('change');
  await settle();
  check(openLinks() === '#/tab/activity', 'a plugin turned off loses its link, got ' + openLinks());
}
await go('#/settings/plugins');
check(withAttr(main, 'data-plugin', 'activity').length === 1 && withAttr(main, 'data-plugin', 'garmin').length === 0, 'Settings → Plugins lists the product plugin and not the connector');

// The connector's page: its switch, settings form and settings view, also from a Plugins link.
async function connectorPage(name) {
  check(sandbox.location.hash === '#/settings/connectors/garmin', name + ': the page is #/settings/connectors/garmin, got ' + sandbox.location.hash);
  check(currentSubtab() === 'Connectors', name + ': the Connectors sub-tab is current, got ' + currentSubtab());
  const crumb = main.querySelector('p.crumb');
  check(crumb && crumb.textContent === 'Connectors › Garmin' && crumb.querySelector('a').getAttribute('href') === '#/settings/connectors', name + ': the crumb leads to Connectors');
  check(withAttr(main, 'id', 'sw-garmin').length === 1, name + ': the plugin\'s switch');
  check(main.textContent.indexOf('History to import, days') >= 0, name + ': the plugin\'s settings form');
  const view = withAttr(main, 'id', 'c-status')[0];
  check(view && view.textContent.indexOf('Key saved, last sync at 10:05') >= 0, name + ': the plugin\'s settings view');
  check(withAttr(main, 'id', 'c-waiting').length === 1, name + ': its "Waiting for you"');
}
await go('#/settings/connectors/garmin');
await connectorPage('direct');
await go('#/settings/plugins/garmin');
await connectorPage('from Plugins');

if (failures.length) { console.error(failures.join('\n')); process.exit(1); }
console.log('connectors: all checks hold');
