// "Sources" of a plugin that reads data types under Node: the dashboard's own `i18n.js`, `views.js` and `app.js`
// on the stand-in DOM of `dom.mjs`, with `fetch` answering fixtures. Activity's tab has no block; its settings page
// draws it with the connector package garmin connected, not connected, failing and off; "Connect" opens the connector's
// page, "Disconnect" confirms and turns the package off once; a connectors failure stays inside the block while the
// tab renders; no connector package gives one line to Settings → Connectors; a plugin with no `reads` has no block.
// usage: node sources_node.mjs <dir of i18n.js, views.js and app.js>; exit 0 when every check holds.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

import { Node, Element, makeDocument } from './dom.mjs';

const ACTIVITY = { name: 'activity', version: '0.3.0', class: 'product', enabled: true, title: 'Sport and movement', summary: 'Steps, workouts and their goals.', has_program: true, tabs: ['web', 'settings'], settings_count: 0, reads: ['steps_day', 'workout'], writes: [] };
const NOTES = { name: 'notes', version: '0.1.0', class: 'product', enabled: true, title: 'Notes', summary: 'Fictional notes.', has_program: true, tabs: ['web'], settings_count: 0, reads: [], writes: [] };
const GARMIN = { name: 'garmin', version: '0.2.0', class: 'connector', enabled: true, title: 'Garmin', summary: 'Steps and workouts from the watch.', has_program: true, tabs: ['settings'], settings_count: 1, reads: [], writes: ['steps_day', 'workout'] };
const ENTRY = { name: 'garmin', title: 'Garmin', capabilities: ['source'], secret: 'GARMIN_API_KEY' };
const CONNECTED = Object.assign({ state: 'connected', observed: 'the key-for-token exchange answered 200' }, ENTRY);
const NOT_CONNECTED = Object.assign({ state: 'not_connected', observed: 'no GARMIN_API_KEY in the stash' }, ENTRY);
const FAILING = Object.assign({ state: 'failing', observed: 'the exchange answered 401', todo: 'send a new key with /secret GARMIN_API_KEY' }, ENTRY);
const WEB_VIEW = { view: 'web', components: [{ type: 'list', id: 'today', title: { en: 'Today' }, tool: 'activity_day', args: {} }] };

const failures = [];
function check(ok, what) { if (!ok) failures.push(what); }

let plugins = [ACTIVITY, NOTES, GARMIN];
let connectors = [CONNECTED];
const requests = [];
const routes = {
  'GET /api/bootstrap': function () { return { body: { session: { language: 'en', version: 'test', board: false, models: false }, settings: { today: '2030-01-15' }, plugins: plugins } }; },
  'GET /api/settings': function () { return { body: { today: '2030-01-15' } }; },
  'GET /api/plugins': function () { return { body: plugins }; },
  'GET /api/connectors': function () { return { body: connectors }; },
  'GET /api/plugins/activity/view/web': function () { return { body: WEB_VIEW }; },
  'GET /api/plugins/notes/view/web': function () { return { body: { view: 'web', components: [] } }; },
  'POST /api/plugins/activity/call/activity_day': function () { return { body: { items: [{ text: 'Walked 5 km' }] } }; },
  'GET /api/plugins/activity/settings': function () { return { body: [] }; },
  'GET /api/plugins/activity/view/settings': function () { return { body: { view: 'settings', components: [] } }; },
  'POST /api/plugins/garmin/toggle': function (body) { return { body: Object.assign({}, GARMIN, { enabled: body.enabled }) }; },
};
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
function asked(key) { return requests.filter(function (r) { return r.key === key; }); }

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
const confirms = [];
let confirmAnswer = false;
const sandbox = {
  document, Node, Intl, console, fetch,
  location: { hash: '#/tab/activity' },
  history: { replaceState: function (s, title, url) { sandbox.location.hash = url; } },
  addEventListener: function (type, fn) { (listeners[type] = listeners[type] || []).push(fn); },
  setTimeout: function () { return 0; },
  clearTimeout: function () {},
  setInterval: function () { return 0; },
  clearInterval: function () {},
  confirm: function (text) { confirms.push(text); return confirmAnswer; },
  performance: { now: function () { return 0; } },
  localStorage: { getItem: function (k) { return k === 'paseka.lang' ? 'en' : null; }, setItem: function () {} },
};
sandbox.window = sandbox;
vm.createContext(sandbox);

async function settle() { for (let i = 0; i < 20; i++) await new Promise(function (r) { setImmediate(r); }); }
async function go(hash) { sandbox.location.hash = hash; (listeners.hashchange || []).forEach(function (fn) { fn(); }); await settle(); }
const main = document.getElementById('main');
function withAttr(root, k, v) { return root.all().filter(function (e) { return e.getAttribute(k) === v; }); }
function sources() { return main.querySelector('section.blk-sources'); }
function line() { const b = sources(); return b ? withAttr(b, 'data-connector', 'garmin')[0] || null : null; }

// The block is the page's first block, right under its head, with garmin's line in `state`'s words.
function sourcesLine(where, state, words) {
  const b = sources();
  check(b !== null, where + ': a block "Sources"');
  if (!b) return null;
  check(b.querySelector('h2').textContent === 'Sources', where + ': its title');
  const r = line();
  check(r !== null && b.querySelectorAll('li.src-row').length === 1, where + ': one line, garmin\'s');
  if (!r) return null;
  check(r.getAttribute('data-state') === state, where + ': state ' + state + ', got ' + r.getAttribute('data-state'));
  check(r.querySelector('.src-name').textContent === 'Garmin', where + ': the connector\'s title');
  check(r.querySelector('.src-state').textContent === words, where + ': «' + words + '», got «' + r.querySelector('.src-state').textContent + '»');
  check(r.querySelector('.src-types').textContent === 'steps by day, workouts', where + ': the types it gives in words');
  return r;
}
function connects(where, r) {
  const link = r.querySelector('a.src-connect');
  check(link !== null && link.textContent === 'Connect' && link.getAttribute('href') === '#/settings/connectors/garmin', where + ': "Connect" opens the connector\'s page');
  check(r.querySelector('button.src-disconnect') === null, where + ': no "Disconnect"');
}

const dir = process.argv[2];
for (const name of ['i18n.js', 'views.js', 'calendar.js', 'app.js']) vm.runInContext(fs.readFileSync(path.join(dir, name), 'utf8'), sandbox, { filename: name });
await settle();

// Activity's tab starts with its day: the block lives only on the plugin's settings page (the owner, msg:18550).
check(sources() === null, 'tab: no block "Sources"');
check(withAttr(main, 'id', 'c-today')[0].textContent.indexOf('Walked 5 km') >= 0, 'tab: the view renders');

// Activity's settings page, connected: the block with "Disconnect".
await go('#/settings/plugins/activity');
{
  const r = sourcesLine('tab connected', 'connected', 'Connected');
  check(r && r.querySelector('a.src-connect') === null, 'tab connected: no "Connect"');
  const off = r && r.querySelector('button.src-disconnect');
  check(off && off.textContent === 'Disconnect', 'tab connected: "Disconnect"');
  // Declined: nothing is sent. Confirmed: the package is turned off once and its line reads "Off".
  off.click();
  await settle();
  check(confirms.length === 1 && confirms[0].indexOf('GARMIN_API_KEY') >= 0 && confirms[0].indexOf('stays saved') >= 0, 'Disconnect asks first and says the key stays, got «' + confirms[0] + '»');
  check(asked('POST /api/plugins/garmin/toggle').length === 0, 'a declined Disconnect sends nothing');
  confirmAnswer = true;
  off.click();
  await settle();
  const toggles = asked('POST /api/plugins/garmin/toggle');
  check(toggles.length === 1 && toggles[0].body.enabled === false, 'a confirmed Disconnect turns the package off once');
  const after = sourcesLine('after Disconnect', 'off', 'Off');
  if (after) connects('after Disconnect', after);
}

// Not connected, failing, and a package that is off whatever its check says.
plugins = [ACTIVITY, NOTES, GARMIN];
connectors = [NOT_CONNECTED];
await go('#/settings/plugins/activity');
{ const r = sourcesLine('not connected', 'not_connected', 'Not connected'); if (r) connects('not connected', r); }
connectors = [FAILING];
await go('#/settings/plugins/activity');
{
  const r = sourcesLine('failing', 'failing', 'Failing');
  if (r) {
    connects('failing', r);
    check(r.querySelector('.src-todo').textContent === 'What to do: send a new key with /secret GARMIN_API_KEY', 'failing: the host\'s todo');
  }
}
plugins = [ACTIVITY, NOTES, Object.assign({}, GARMIN, { enabled: false })];
connectors = [CONNECTED];
await go('#/settings/plugins/activity');
{ const r = sourcesLine('off', 'off', 'Off'); if (r) connects('off', r); }

// The block sits above the plugin's settings.
plugins = [ACTIVITY, NOTES, GARMIN];
await go('#/settings/plugins/activity');
{
  const b = sources();
  const box = main.querySelector('section.blk-plugin-settings');
  check(b !== null && box !== null && box.children.indexOf(b) >= 0 && box.children.indexOf(b) < box.children.indexOf(box.querySelector('div.plugin-settings-body')),
    'settings: the block sits above the plugin\'s settings');
  sourcesLine('settings connected', 'connected', 'Connected');
}
connectors = [NOT_CONNECTED];
await go('#/settings/plugins/activity');
{ const r = sourcesLine('settings not connected', 'not_connected', 'Not connected'); if (r) connects('settings not connected', r); }

// A connectors failure shows inside the block; the rest of the tab renders.
routes['GET /api/connectors'] = function () { return { status: 503, body: { refusal: { code: 'unavailable', message: 'the host is busy' } } }; };
await go('#/settings/plugins/activity');
{
  const b = sources();
  const error = b && b.querySelector('p.src-error');
  check(error && error.textContent === 'Error: the host is busy', 'a connectors failure shows in the block, got «' + (error ? error.textContent : '') + '»');
  check(main.querySelectorAll('p.notice').length === 1, 'a connectors failure shows nowhere else');
  check(main.querySelector('div.plugin-settings-body') !== null, 'a connectors failure leaves the settings drawn');
}
routes['GET /api/connectors'] = function () { return { body: connectors }; };

// No connector package: one line to Settings → Connectors, and the host's checks are not asked.
plugins = [ACTIVITY, NOTES];
const before = asked('GET /api/connectors').length;
await go('#/settings/plugins/activity');
{
  const b = sources();
  const none = b && b.querySelector('p.src-none');
  check(none && none.querySelector('a').getAttribute('href') === '#/settings/connectors' && b.querySelectorAll('li.src-row').length === 0, 'no connector: one line to Settings → Connectors');
  check(asked('GET /api/connectors').length === before, 'no connector: the checks are not asked');
}

// A plugin with no `reads` draws no block.
plugins = [ACTIVITY, NOTES, GARMIN];
await go('#/tab/notes');
check(main.querySelector('h1').textContent === 'Notes' && sources() === null, 'a plugin with no reads draws no block');

if (failures.length) { console.error(failures.join('\n')); process.exit(1); }
console.log('sources: all checks hold');
