// An OAuth connector on Settings → Connectors under Node: the dashboard's own `i18n.js`, `views.js` and `app.js` on the
// stand-in DOM of `dom.mjs`, with `fetch`, the clipboard and the navigation stubbed. Its services are checkboxes that
// follow `granted`; a press opens its guide once with one authorize call and changes no box; the guide shows the
// redirect URI with a copy button, "Continue to Google" for a `url`, the todo for a `todo`, an error inside it, and the
// unverified-app illustration with its caption; the callback's outcome in the hash is one line above the list.
// usage: node oauth_node.mjs <dir of i18n.js, views.js and app.js>; exit 0 when every check holds.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

import { Node, Element, makeDocument } from './dom.mjs';

const REDIRECT = 'http://127.0.0.1:8760/api/connectors/google/callback';
const CONSENT = 'https://accounts.example.com/consent?state=fixture-state-0000';
const SERVICES = [['gmail', 'Gmail'], ['calendar', 'Calendar'], ['drive', 'Drive'], ['sheets', 'Sheets'], ['docs', 'Docs'], ['contacts', 'Contacts'], ['tasks', 'Tasks']];
const GUIDE = [
  { text: 'Make a project here:', links: ['https://console.example.com/projectcreate'] },
  { text: 'Make a Web application client with {redirect_uri} under Authorized redirect URIs, here:', links: ['https://console.example.com/clients'] },
  { text: 'Send its JSON with /secret GOOGLE_OAUTH_CLIENT.' },
  { text: 'Press Continue to Google below.' },
];
function google(granted) {
  return {
    name: 'google', title: 'Google', capabilities: ['tools'], secret: 'GOOGLE_OAUTH_CLIENT',
    state: granted.length ? 'connected' : 'not_connected',
    observed: granted.length ? 'connected: the token refresh answered HTTP 200' : 'not connected: no GOOGLE_OAUTH_CLIENT in the stash',
    guide: GUIDE,
    services: SERVICES.map(function ([name, title]) { return { name: name, title: title, granted: granted.indexOf(name) >= 0 }; }),
    redirect_uri: REDIRECT,
  };
}
const SEARCHER = { name: 'searcher', title: 'Web search', capabilities: ['tools'], secret: 'SEARCHER_API_KEY', state: 'not_connected', observed: 'no SEARCHER_API_KEY in the stash' };

const failures = [];
function check(ok, what) { if (!ok) failures.push(what); }

const requests = [];
let connectors = [google(['calendar']), SEARCHER];
let authorize = function () { return { body: { url: CONSENT } }; };
const routes = {
  'GET /api/bootstrap': function () { return { body: { session: { language: 'en', version: 'test', board: false, models: false }, settings: { today: '2030-01-15' }, plugins: [] } }; },
  'GET /api/settings': function () { return { body: { today: '2030-01-15' } }; },
  'GET /api/plugins': function () { return { body: [] }; },
  'GET /api/connectors': function () { return { body: connectors }; },
  'POST /api/connectors/google/authorize': function (opts) {
    check(opts.headers['Content-Type'] === 'application/json', 'authorize is sent as JSON');
    return authorize();
  },
};
function fetch(url, opts) {
  const key = opts.method + ' ' + url.split('?')[0];
  requests.push(key);
  const handler = routes[key];
  if (!handler) { failures.push('unexpected request ' + key); return Promise.resolve({ status: 404, ok: false, text: function () { return Promise.resolve(''); } }); }
  return Promise.resolve(handler(opts)).then(function (r) {
    const status = r.status || 200;
    return { status: status, ok: status < 300, text: function () { return Promise.resolve(JSON.stringify(r.body)); } };
  });
}
function asked(key) { return requests.filter(function (r) { return r === key; }).length; }
const AUTHORIZE = 'POST /api/connectors/google/authorize';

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
const assigned = [];
const copied = [];
const sandbox = {
  document, Node, Intl, console, fetch,
  location: { hash: '#/settings/connectors', assign: function (url) { assigned.push(url); } },
  navigator: { clipboard: { writeText: function (v) { copied.push(v); return Promise.resolve(); } } },
  history: { replaceState: function (s, title, url) { sandbox.location.hash = url; } },
  addEventListener: function (type, fn) { (listeners[type] = listeners[type] || []).push(fn); },
  setTimeout: function () { return 0; },
  clearTimeout: function () {},
  setInterval: function () { return 0; },
  clearInterval: function () {},
  performance: { now: function () { return 0; } },
  localStorage: { getItem: function (k) { return k === 'paseka.lang' ? 'en' : null; }, setItem: function () {} },
};
sandbox.window = sandbox;
vm.createContext(sandbox);

async function settle() { for (let i = 0; i < 20; i++) await new Promise(function (r) { setImmediate(r); }); }
async function go(hash) { sandbox.location.hash = hash; (listeners.hashchange || []).forEach(function (fn) { fn(); }); await settle(); }
const main = document.getElementById('main');
function row(name) { return main.all().filter(function (e) { return e.getAttribute('data-connector') === name; })[0] || null; }
function boxes() { return row('google').querySelectorAll('input.conn-service-box'); }
function guideBox() { return row('google').querySelector('div.conn-guide-box'); }
// A press as a browser makes it: the box flips before the click's listeners run.
function press(box) { box.checked = !box.checked; box.dispatch('click', { preventDefault: function () {} }); }
function outcome() { return main.querySelector('p.conn-outcome'); }

const dir = process.argv[2];
for (const name of ['i18n.js', 'views.js', 'calendar.js', 'app.js']) vm.runInContext(fs.readFileSync(path.join(dir, name), 'utf8'), sandbox, { filename: name });
await settle();

// The checkboxes follow `granted`, in order, with no generic /secret line; an entry without services is unchanged.
{
  const labels = row('google').querySelectorAll('label.conn-service');
  check(JSON.stringify(labels.map(function (l) { return [l.getAttribute('data-service'), l.textContent.trim()]; })) === JSON.stringify(SERVICES),
    'one labelled checkbox per service in order, got ' + labels.map(function (l) { return l.textContent.trim(); }).join(', '));
  check(JSON.stringify(boxes().map(function (b) { return b.checked; })) === '[false,true,false,false,false,false,false]', 'a box is on exactly when its service is granted');
  check(row('google').querySelector('.conn-how') === null, 'a row with services has no generic /secret line');
  check(row('google').querySelector('.conn-state').textContent === 'Connected' && row('google').querySelector('.conn-observed').textContent === 'connected: the token refresh answered HTTP 200',
    'a row with services keeps its state and check line');
  check(guideBox().hidden && row('google').querySelector('ol.conn-guide') === null, 'the guide stays closed until a press');
  check(asked(AUTHORIZE) === 0, 'no authorize before a press');
  const plain = row('searcher');
  check(plain.querySelector('input') === null && plain.querySelector('.conn-how').textContent === 'To connect it, send the bot /secret SEARCHER_API_KEY', 'an entry without services draws as before');
}

// A press, on or off, opens the guide once with one authorize call and leaves every box as granted says.
press(boxes()[0]);
await settle();
press(boxes()[1]);
await settle();
check(!guideBox().hidden && guideBox().querySelector('ol.conn-guide') !== null, 'a press opens the guide under the checkboxes');
check(asked(AUTHORIZE) === 1, 'opening the guide posts authorize once, got ' + asked(AUTHORIZE));
check(JSON.stringify(boxes().map(function (b) { return b.checked; })) === '[false,true,false,false,false,false,false]', 'a press changes no box');
{
  const steps = guideBox().querySelector('ol.conn-guide').children;
  check(steps.length === GUIDE.length, 'the guide shows each step');
  const uri = steps[1].querySelector('code.conn-uri');
  check(uri && uri.textContent === REDIRECT && steps[1].textContent.indexOf('{redirect_uri}') < 0, 'the redirect URI shows in its step in place of the token, got «' + steps[1].textContent + '»');
  const copy = steps[1].querySelector('button.conn-copy');
  check(copy !== null, 'the redirect URI has a copy button');
  copy.click();
  await settle();
  check(JSON.stringify(copied) === JSON.stringify([REDIRECT]) && steps[1].querySelector('.conn-copied').textContent === 'Copied', 'the copy button copies the redirect URI');
  const last = steps[steps.length - 1];
  const go_ = last.querySelector('button.conn-continue');
  check(go_ && go_.textContent === 'Continue to Google', 'a `url` gives "Continue to Google" in the last step');
  go_.click();
  check(JSON.stringify(assigned) === JSON.stringify([CONSENT]), 'the button opens the consent page in this tab');
  const figure = last.querySelector('figure.conn-unverified');
  check(figure !== null, 'the unverified-app illustration is in the consent part');
  const pictured = figure ? figure.querySelector('div.gx-screen').textContent : '';
  for (const words of ['Google hasn’t verified this app', 'Advanced', 'Back to safety', 'Go to My assistant (unsafe)']) check(pictured.indexOf(words) >= 0, 'the illustration shows «' + words + '»');
  const caption = figure ? figure.querySelector('figcaption') : null;
  check(caption && caption.textContent.indexOf('An illustration, not a screenshot') === 0, 'the illustration is captioned as one');
  const note = last.querySelector('p.conn-unverified-note');
  check(note && note.textContent.indexOf('This is your own app') === 0, 'the note that the app is the owner\'s own is beside it');
}

// A `todo` shows in place of the button.
authorize = function () { return { body: { todo: 'send the bot /secret GOOGLE_OAUTH_CLIENT with the JSON of a Web application OAuth client' } }; };
connectors = [google([]), SEARCHER];
main.querySelector('button.conn-again').click();
await settle();
press(boxes()[3]);
await settle();
{
  check(asked(AUTHORIZE) === 2, 'a fresh row posts authorize again on its first press');
  check(guideBox().querySelector('button.conn-continue') === null, 'a `todo` gives no button');
  const todo = guideBox().querySelector('p.conn-todo');
  check(todo && todo.textContent === 'What to do: send the bot /secret GOOGLE_OAUTH_CLIENT with the JSON of a Web application OAuth client', 'a `todo` shows in its place');
  check(row('google').querySelector('.conn-how') === null, 'a not connected row with services has no generic /secret line');
}

// An error is a line inside the guide, and the page keeps working.
authorize = function () { return { status: 503, body: { refusal: { code: 'unavailable', message: 'the host is busy' } } }; };
main.querySelector('button.conn-again').click();
await settle();
press(boxes()[0]);
await settle();
{
  const error = guideBox().querySelector('p.conn-consent-error');
  check(error && error.textContent === 'Error: the host is busy', 'an authorize failure is a line inside the guide');
  check(guideBox().querySelector('button.conn-continue') === null && main.querySelector('p.conn-error') === null, 'the failure shows no button and no page error');
  main.querySelector('button.conn-again').click();
  await settle();
  check(row('google') !== null && row('searcher') !== null, 'the page still works after it');
}

// The callback's outcome: one line above the list, kept by "Check again".
connectors = [google(['gmail', 'drive']), SEARCHER];
await go('#/settings/connectors?connector=google&outcome=granted');
{
  check(main.getAttribute('data-page') === 'connectors', 'the hash with a query draws the Connectors page');
  const line = outcome();
  check(line && line.textContent === 'Google is connected: the checkboxes below show the services you granted.', 'granted: its line, got «' + (line ? line.textContent : '') + '»');
  const blk = main.querySelector('section.blk-connectors');
  check(blk.children.indexOf(line) < blk.children.indexOf(blk.querySelector('div.conn-list')), 'the line is above the list');
  check(boxes().filter(function (b) { return b.checked; }).length === 2, 'the checkboxes show the two granted services');
  main.querySelector('button.conn-again').click();
  await settle();
  check(outcome() === line, '"Check again" leaves the line in place');
}
const REASONS = {
  denied: 'You declined access on Google\'s screen, so nothing was connected. Press a checkbox again when you want to connect.',
  state: 'The consent took more than 10 minutes or came from another tab, so nothing was connected. Press a checkbox again.',
  client: 'There is no usable OAuth client in the stash. Send its JSON to the bot with /secret, as the guide says, then press a checkbox again.',
  exchange: 'Google did not exchange the consent for access: check that the client is of type Web application with the Authorized redirect URI the guide shows, then press a checkbox again.',
  session: 'Your dashboard session ended during the consent. Sign in again with a new link (paseka login), then press a checkbox again.',
  unavailable: 'The functions service did not answer, so nothing was connected. Try again later: press a checkbox again.',
  'never-heard-of': 'The connection did not complete. Press a checkbox again.',
};
for (const reason of Object.keys(REASONS)) {
  await go('#/settings/connectors?connector=google&outcome=refused&reason=' + reason);
  const line = outcome();
  check(line && line.textContent === REASONS[reason], reason + ': its own line, got «' + (line ? line.textContent : '') + '»');
  check(main.querySelectorAll('p.conn-outcome').length === 1, reason + ': one line');
}
await go('#/settings/connectors');
check(outcome() === null, 'no outcome in the hash, no line');

if (failures.length) { console.error(failures.join('\n')); process.exit(1); }
console.log('oauth: all checks hold');
