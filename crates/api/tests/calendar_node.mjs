// The shared calendar under Node (ADR-0187, issue #966): the dashboard's own `i18n.js`, `views.js`, `calendar.js` and
// `app.js` on the stand-in DOM of `dom.mjs`, with `fetch` answering the host's `days` from synthetic plugins. The week
// is the last 7 days by default, from Monday or from Sunday by the setting, and the page asks the host for exactly
// those days; the month grid starts on the setting's weekday; a cell is green, amber or grey only by the plugin's
// state, today and later days stay plain; the totals are the plugin's; the places of the goals and the important days
// are rows even before anything answers them; Today draws its tiles with their goals and bars and the last seven days
// from one answer and its goals from home's `goals`, each refusal as a line that leaves the other blocks; a past
// day's page lists the layers with links into the plugins on that day and draws its summary (ADR-0188); Agents is the
// board, off Today.
// usage: node calendar_node.mjs <dir of i18n.js, views.js, calendar.js and app.js>; exit 0 when every check holds.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

import { Node, Element, makeDocument } from './dom.mjs';

const dir = process.argv[2];
const TODAY = '2026-12-17'; // a Thursday
const NUTRITION = { name: 'nutrition', version: '0.5.0', class: 'product', enabled: true, title: 'Nutrition', summary: 'Food.', has_program: true, tabs: ['web'], settings_count: 0, reads: [], writes: [] };

const failures = [];
function check(ok, what) { if (!ok) failures.push(what); }

// The synthetic plugins' days for any range: food met on even days and missed on odd ones before today, open today;
// sleep with no data on the 15th; a goals layer from a synthetic source with deadlines today and tomorrow.
function days(from, to) {
  const list = [];
  for (let d = from; d <= to; d = next(d)) list.push(d);
  const food = list.map(function (day) {
    if (day > TODAY) return { day: day, state: 'no_data' };
    if (day === TODAY) return { day: day, state: 'open', value: 1640, lines: ['protein 58 of 110 g'] };
    return { day: day, state: Number(day.slice(8)) % 2 ? 'missed' : 'met', value: 2000 + Number(day.slice(8)), lines: ['3 meals'] };
  });
  const sleep = list.map(function (day) {
    if (day === '2026-12-15' || day > TODAY) return { day: day, state: 'no_data' };
    return { day: day, state: 'met', value: 7.5, text: '7:30' };
  });
  const goals = list.map(function (day) {
    if (garden && day === '2026-12-15') return { day: day, state: 'met', value: 1, text: 'Return books', lines: ['Return books'] };
    if (day === TODAY) return { day: day, state: 'open', value: 1, text: '1 deadline', lines: ['Bank: sign the papers'] };
    if (day === next(TODAY)) return { day: day, state: 'open', value: 2, text: '2 deadlines', lines: ['Pay Kirill back', 'Book a cardiologist'] };
    return { day: day, state: 'no_data' };
  });
  return {
    plugins: [
      { plugin: 'activity', title: 'Sport and movement', refusal: { code: 'internal', message: 'the store is busy' } },
      // A layer id outside C12's pattern is left out; an id the dashboard does not know comes after all it knows.
      { plugin: 'oddsynth', title: 'Odd', days: { from: from, to: to, layers: [
        { id: 'bad id', label: 'Broken', unit: '', days: [] },
        { id: 'zzz', label: 'Other', unit: '', days: list.map(function (day) { return { day: day, state: 'open', value: 1 }; }) },
      ] } },
      { plugin: 'goalsynth', title: 'Goals', days: { from: from, to: to, layers: [{ id: 'goals', label: 'Goals / deadlines', unit: '', days: goals }] } },
      { plugin: 'nutrition', title: 'Nutrition', days: { from: from, to: to, layers: [
        { id: 'sleep', label: 'Sleep', unit: 'h', days: sleep, total: { average: 7.5, average_text: '7:30', met: 5, judged: 5 } },
        { id: 'food', label: 'Food', unit: 'kcal', days: food, total: { sum: 12093, met: 3, judged: 6 } },
      ] } },
    ],
  };
}
// The core's own entry of the garden's important days (ADR-0190), answered once `garden` is on.
let garden = false;
function important(from, to) {
  const marks = { '2026-12-14': ['Ada Example 🎂'], '2026-12-16': ['Launch of the example app', 'Team dinner'] };
  const list = [];
  for (let d = from; d <= to; d = next(d)) list.push(d);
  return { plugin: 'garden', title: 'Garden', core: true, days: { from: from, to: to, layers: [{ id: 'important', label: 'Important days', unit: '', days: list.map(function (day) {
    const lines = marks[day];
    return lines ? { day: day, state: 'open', value: lines.length, text: lines[0] + (lines.length > 1 ? ' +' + (lines.length - 1) : ''), lines: lines } : { day: day, state: 'no_data' };
  }) }] } };
}
function next(day) { const d = new Date(day + 'T12:00:00Z'); d.setUTCDate(d.getUTCDate() + 1); return d.toISOString().slice(0, 10); }

const asked = [];
// Answers `GET /api/days` in place of the synthetic plugins while it is set.
let daysAnswer = null;
// The core's goals of Today (ADR-0189): a draft due today with a linked last fact, one due tomorrow waiting on the
// assistant, and one with the owner's step and no due day or fact.
const GOALS = [
  { id: 3, gist: 'The papers are signed', draft: true, due: TODAY, next_step: { text: 'Sign at the bank', owner: 'owner' },
    last: { id: 11, aim: 3, text: 'The bank sent the papers', at: 1797400000, source: 'site:page:https://example.invalid/papers' }, link: 'https://example.invalid/papers' },
  { id: 5, gist: 'The loan is repaid', draft: false, due: next(TODAY), next_step: { text: 'Draft the transfer', owner: 'agent' },
    last: { id: 12, aim: 5, text: 'The amount is agreed', at: 1797300000, source: 'mail:message:<9@example.test>' }, link: null },
  { id: 8, gist: 'A cardiologist is booked', draft: false, next_step: { text: 'Pick a clinic', owner: 'owner' }, due: null, last: null, link: null },
];
const HOME = { today: TODAY, waiting: [{ plugin: 'nutrition', id: 1, question: 'One piece or two?', options: ['one', 'two'] }], prompt_proposals: [],
  goals: GOALS,
  done: [{ at_local: TODAY + ' 09:10', text: 'Reconciled the statement' }], next: [{ text: 'Book a cardiologist' }] };
let home = HOME;
// `paseka.theme` is what a browser that chose a theme of an older client still holds.
const store = { 'paseka.lang': 'en', 'paseka.theme': 'tetrad' };
const routes = {
  'GET /api/bootstrap': function () { return { body: { session: { language: 'en', version: 'test', board: true, models: false, day_summaries: true }, settings: { today: TODAY }, plugins: [NUTRITION] } }; },
  'GET /api/settings': function () { return { body: { today: TODAY } }; },
  'GET /api/plugins': function () { return { body: [NUTRITION] }; },
  'GET /api/home': function () { return { body: home }; },
  'GET /api/board': function () { return { body: { columns: [{ key: 'queued', count: 1, cards: [{ id: 'h_1', title: 'Reconcile the statement', state: 'queued' }] }], age_s: 3 } }; },
  'GET /api/core-settings': function () { return { body: [] }; },
  // The day summaries (ADR-0188): the 16th is written, the 15th is being written.
  'GET /api/days/2026-12-16/summary': function () {
    return { body: { day: '2026-12-16', state: 'ready', summary: {
      text: 'A quiet day at home.\n\nThe bank called about the papers.',
      events: [{ time: '10:15', text: 'The bank called about the papers', source: { kind: 'chat', label: 'Telegram' } }, { text: 'Lunch logged', source: { kind: 'plugin', label: 'Nutrition' } }],
      people: [{ name: 'Anna', note: 'from the bank' }],
      sources: ['chat', 'plugin'], generated_at: 1797379200, generated_local: '2026-12-17 03:00', model: 'qb/night' } } };
  },
  'GET /api/days/2026-12-15/summary': function () { return { body: { day: '2026-12-15', state: 'pending' } }; },
  'GET /api/days': function (query) {
    asked.push(query);
    if (daysAnswer) return daysAnswer(query);
    const answer = days(query.from, query.to);
    if (garden) answer.plugins.push(important(query.from, query.to));
    return { body: answer };
  },
};
function fetch(url, opts) {
  const [p, q] = url.split('?');
  const key = opts.method + ' ' + p;
  const query = {};
  (q || '').split('&').filter(Boolean).forEach(function (pair) { const [k, v] = pair.split('='); query[k] = v; });
  const handler = routes[key];
  if (!handler) { failures.push('unexpected request ' + key); return Promise.resolve({ status: 404, ok: false, text: function () { return Promise.resolve(''); } }); }
  return Promise.resolve(handler(query)).then(function (r) {
    const status = r.status || 200;
    return { status: status, ok: status < 300, text: function () { return Promise.resolve(JSON.stringify(r.body)); } };
  });
}

const document = makeDocument();
document.addEventListener = function () {};
document.removeEventListener = function () {};
const html = document.documentElement;
html.setAttribute('lang', 'en');
for (const [tag, id] of [['a', 'skip'], ['header', 'top'], ['nav', 'nav'], ['main', 'main'], ['footer', 'foot']]) {
  const el = new Element(tag);
  el.setAttribute('id', id);
  document.body.appendChild(el);
}
const listeners = {};
const sandbox = {
  document, Node, Intl, console, fetch,
  location: { hash: '#/calendar' },
  history: { replaceState: function (s, title, url) { sandbox.location.hash = url; } },
  addEventListener: function (type, fn) { (listeners[type] = listeners[type] || []).push(fn); },
  setTimeout: function (fn, ms) { if (!(ms >= 2000)) fn(); return 0; },
  clearTimeout: function () {},
  setInterval: function () { return 0; },
  clearInterval: function () {},
  confirm: function () { return false; },
  performance: { now: function () { return 0; } },
  localStorage: { getItem: function (k) { return Object.prototype.hasOwnProperty.call(store, k) ? store[k] : null; }, setItem: function (k, v) { store[k] = String(v); } },
};
sandbox.window = sandbox;
vm.createContext(sandbox);

async function settle() { for (let i = 0; i < 30; i++) await new Promise(function (r) { setImmediate(r); }); }
async function go(hash) {
  sandbox.location.hash = hash;
  (listeners.hashchange || []).forEach(function (fn) { fn({}); });
  await settle();
}
const main = document.getElementById('main');
const C = function () { return sandbox.window.PasekaCalendar; };

for (const name of ['i18n.js', 'views.js', 'calendar.js', 'app.js']) vm.runInContext(fs.readFileSync(path.join(dir, name), 'utf8'), sandbox, { filename: name });
await settle();

// ---------- the week setting, pure ----------
{
  const w = C().week;
  const r = w('rolling', TODAY);
  check(r.from === '2026-12-11' && r.to === TODAY && r.days.length === 7, 'rolling: the 7 days ending today, got ' + r.from + '..' + r.to);
  const m = w('monday', TODAY);
  check(m.from === '2026-12-14' && m.to === '2026-12-20', 'monday: Mon 14 to Sun 20, got ' + m.from + '..' + m.to);
  const s = w('sunday', TODAY);
  check(s.from === '2026-12-13' && s.to === '2026-12-19', 'sunday: Sun 13 to Sat 19, got ' + s.from + '..' + s.to);
  const mm = w('monday', '2026-12-14');
  check(mm.from === '2026-12-14', 'a Monday starts its own week, got ' + mm.from);
  const ss = w('sunday', '2026-12-19');
  check(ss.from === '2026-12-13' && ss.to === '2026-12-19', 'a Saturday ends the Sunday week, got ' + ss.from + '..' + ss.to);
  check(w('nonsense', TODAY).mode === 'rolling', 'an unknown setting is the rolling week');
  const across = w('monday', '2027-01-01');
  check(across.from === '2026-12-28' && across.to === '2027-01-03', 'a week across the year, got ' + across.from + '..' + across.to);
  const dm = C().month('2026-12', 'monday');
  check(dm.from === '2026-11-30' && dm.to === '2027-01-03' && dm.days.length === 35, 'December from Monday, got ' + dm.from + '..' + dm.to + ' ' + dm.days.length);
  const ds = C().month('2026-12', 'sunday');
  check(ds.from === '2026-11-29' && ds.to === '2027-01-02' && ds.days.length === 35, 'December from Sunday, got ' + ds.from + '..' + ds.to);
  const dr = C().month('2026-12', 'rolling');
  check(dr.from === '2026-11-30', 'the rolling setting draws a month from Monday, got ' + dr.from);
  const long = C().month('2026-08', 'monday');
  check(long.days.length === 42 && long.days.length <= 42, 'a six-week month is 42 days, got ' + long.days.length);
}

// ---------- the week page: the default asks for the last 7 days ----------
function matrix() { return main.querySelector('table.cal-matrix'); }
function rowOf(id) { const t = matrix(); return t ? t.querySelectorAll('tr.cal-row-' + id)[0] || null : null; }
function tones(row) {
  return row.querySelectorAll('td.cal-c').map(function (td) {
    return ['cal-met', 'cal-missed', 'cal-none', 'cal-open', 'cal-today', 'cal-future'].find(function (c) { return td.classList.contains(c); }) || '?';
  }).join(' ');
}
{
  const last = asked[asked.length - 1];
  check(last && last.from === '2026-12-11' && last.to === TODAY, 'the default week asks the host for the last 7 days, got ' + JSON.stringify(last));
  check(main.getAttribute('data-page') === 'calendar', 'the calendar page is drawn');
  const t = matrix();
  check(t !== null, 'a week matrix');
  if (t) {
    const order = t.querySelectorAll('tr.cal-row').map(function (tr) { return Array.from(tr.own).find(function (c) { return c.startsWith('cal-row-'); }).slice(8); });
    check(order.join(' ') === 'food sleep goals important zzz', 'the rows in the mockup\'s order with the places, got ' + order.join(' '));
    // 11 odd missed, 12 met, 13 missed, 14 met, 15 missed, 16 met, 17 today plain.
    check(tones(rowOf('food')) === 'cal-missed cal-met cal-missed cal-met cal-missed cal-met cal-today', 'food tones by the plugin\'s states, got ' + tones(rowOf('food')));
    check(tones(rowOf('sleep')).split(' ')[4] === 'cal-none', 'a day without data is grey, got ' + tones(rowOf('sleep')));
    const sleepCells = rowOf('sleep').querySelectorAll('td.cal-c');
    check(sleepCells[0].textContent === '7:30', 'a cell shows the plugin\'s text, got ' + sleepCells[0].textContent);
    const foodAgg = rowOf('food').querySelectorAll('td.cal-agg').map(function (td) { return td.textContent; });
    check(foodAgg[0] === '12,093' || foodAgg[0] === '12093', 'the sum is the plugin\'s, got ' + foodAgg[0]);
    check(foodAgg[1].indexOf('met 3/6') >= 0, 'the average cell says how many days met, got ' + foodAgg[1]);
    check(rowOf('important').classList.contains('is-place'), 'the important days hold their place before any source');
    const pastLink = rowOf('food').querySelectorAll('td.cal-c')[0].querySelector('a');
    check(pastLink && pastLink.getAttribute('href') === '#/day/2026-12-11', 'a past day\'s cell opens its day page');
    check(rowOf('food').querySelectorAll('td.cal-c')[6].querySelector('a') === null, 'today has no day page yet');
  }
  const failed = main.querySelectorAll('p.notice-warn').map(function (p) { return p.textContent; }).join(' | ');
  check(failed.indexOf('Sport and movement') >= 0 && failed.indexOf('the store is busy') >= 0, 'a plugin\'s refusal is a note, got ' + failed);
}

// ---------- the setting: Settings writes it, the week follows it ----------
{
  await go('#/settings');
  const select = main.all().find(function (e) { return e.tagName === 'SELECT' && e.getAttribute('id') === 'week'; });
  check(select && select.value === 'rolling', 'Settings shows the rolling week by default');
  if (select) {
    select.value = 'monday';
    select.dispatch('change');
    check(store['paseka.week'] === 'monday', 'the setting is kept in this browser, got ' + store['paseka.week']);
  }
  await go('#/calendar/week');
  let last = asked[asked.length - 1];
  check(last.from === '2026-12-14' && last.to === '2026-12-20', 'from Monday: Mon 14 to Sun 20, got ' + JSON.stringify(last));
  const future = rowOf('food') ? tones(rowOf('food')).split(' ') : [];
  check(future.slice(4).join(' ') === 'cal-future cal-future cal-future', 'later days stay plain, got ' + future.join(' '));
  store['paseka.week'] = 'sunday';
  await go('#/calendar/week/2026-12-10');
  last = asked[asked.length - 1];
  check(last.from === '2026-12-06' && last.to === '2026-12-12', 'from Sunday, the week of the 10th, got ' + JSON.stringify(last));
  await go('#/calendar/month/2026-12');
  last = asked[asked.length - 1];
  check(last.from === '2026-11-29' && last.to === '2027-01-02', 'the month from Sunday, got ' + JSON.stringify(last));
  const cells = main.querySelectorAll('.cal-md');
  check(cells.length === 35, 'the month grid has 35 days, got ' + cells.length);
  const today = cells.find(function (c) { return c.classList.contains('is-today'); });
  check(today && today.querySelector('.cal-mdn').textContent === '17', 'today is marked in the grid');
  const deadlines = main.querySelectorAll('span.cal-mw-goals').map(function (s) { return s.textContent; });
  check(deadlines.length === 3 && deadlines[0].indexOf('Bank') >= 0, 'the goals layer shows its deadlines as words, got ' + deadlines.join(' | '));
  const dots = cells[5].querySelectorAll('i.cal-dot');
  check(dots.length === 3, 'a past day has one dot per judged layer, got ' + dots.length);
  // The filter hides a layer and keeps that choice.
  const box = main.all().find(function (e) { return e.tagName === 'INPUT' && e.getAttribute('id') === 'layer-sleep'; });
  check(box && box.checked === true, 'a layer filter per row');
  if (box) {
    box.checked = false;
    box.dispatch('change');
    check(store['paseka.layers_off'] === 'sleep', 'the filter is kept, got ' + store['paseka.layers_off']);
    check(main.querySelectorAll('.cal-md')[5].querySelectorAll('i.cal-dot').length === 2, 'a hidden layer has no dot');
  }
  store['paseka.layers_off'] = '';
  store['paseka.week'] = 'rolling';
}

// ---------- a past day ----------
{
  await go('#/day/2026-12-16');
  const last = asked[asked.length - 1];
  check(last.from === '2026-12-16' && last.to === '2026-12-16', 'the day page asks for its day, got ' + JSON.stringify(last));
  const recs = main.querySelectorAll('li.cal-rec');
  check(recs.length === 4, 'one record per answered layer, no place rows, got ' + recs.length);
  const food = recs.find(function (r) { return r.querySelector('.cal-rec-n').textContent === 'Food'; });
  check(food && food.classList.contains('cal-met'), 'the day\'s food record is green by the plugin');
  const link = food && food.querySelector('a.cal-rec-p');
  check(link && link.getAttribute('href') === '#/tab/nutrition?day=2026-12-16', 'the record links into the plugin on that day, got ' + (link && link.getAttribute('href')));
  const summary = main.querySelector('div.day-summary');
  check(summary !== null, 'the day page draws the day summary');
  if (summary) {
    const paras = summary.querySelectorAll('p.day-summary-text').map(function (p) { return p.textContent; });
    check(paras.length === 2 && paras[1] === 'The bank called about the papers.', 'the summary text in paragraphs, got ' + paras.join(' | '));
    const events = summary.querySelectorAll('li.day-event').map(function (li) { return li.textContent; });
    check(events.length === 2 && events[0].indexOf('10:15') === 0 && events[0].indexOf('chat: Telegram') > 0 && events[1].indexOf('plugin: Nutrition') > 0,
      'the events with their time and source, got ' + events.join(' | '));
    const people = summary.querySelectorAll('li.day-person').map(function (li) { return li.textContent; });
    check(people.length === 1 && people[0] === 'Anna — from the bank', 'the people of the day, got ' + people.join(' | '));
    const at = summary.querySelector('p.day-summary-at');
    check(at && at.textContent.indexOf('qb/night') >= 0 && at.textContent.indexOf('03:00') >= 0, 'when and by which route it was written, got ' + (at && at.textContent));
  }
  await go('#/day/2026-12-15');
  const pending = main.querySelector('p.day-summary-pending');
  check(pending && pending.textContent.indexOf('being written') >= 0, 'a summary being written says so, got ' + (pending && pending.textContent));
  await go('#/day/' + TODAY);
  check(main.querySelectorAll('li.cal-rec').length === 0, 'today has no day page');
}

// ---------- Today ----------
{
  await go('#/');
  check(main.getAttribute('data-page') === 'today', 'Today is the home page');
  const tiles = main.querySelectorAll('a.cal-tile');
  check(tiles.length === 2, 'a tile per answered layer of food, steps, sleep and weight, got ' + tiles.length);
  check(tiles[0] && tiles[0].querySelector('.cal-tile-value').textContent.indexOf('1,640') === 0, 'the food tile shows today\'s value, got ' + (tiles[0] && tiles[0].textContent));
  check(tiles[0] && tiles[0].classList.contains('cal-open'), 'an open today is not coloured');
  const items = main.querySelectorAll('li.today-goal');
  const goals = items.map(function (li) { return li.textContent; });
  check(goals.length === 3, 'the goals of home, not of the calendar\'s layer, got ' + goals.join(' | '));
  check(goals[0] && goals[0].indexOf('today created automatically, please check The papers are signed') === 0, 'a draft due today has both marks, got ' + goals[0]);
  check(goals[0] && goals[0].indexOf('Next step: Sign at the bank') >= 0, 'the owner\'s next step, got ' + goals[0]);
  const link = items[0] && items[0].querySelector('a');
  check(link && link.getAttribute('href') === 'https://example.invalid/papers' && link.textContent === 'The bank sent the papers', 'the last fact links its source\'s address');
  check(goals[0] && goals[0].indexOf('Last fact: The bank sent the papers') >= 0, 'the last fact, got ' + goals[0]);
  check(goals[1] && goals[1].indexOf('tomorrow The loan is repaid') === 0 && goals[1].indexOf('Next step, the assistant\'s: Draft the transfer') >= 0, 'a goal due tomorrow with the assistant\'s step, got ' + goals[1]);
  check(items[1] && items[1].querySelector('a') === null && goals[1].indexOf('Last fact: The amount is agreed') >= 0, 'a last fact without an address is no link, got ' + goals[1]);
  check(items[1] && items[1].querySelectorAll('span.due').length === 1, 'a confirmed goal has no draft mark');
  check(goals[2] === 'A cardiologist is booked' + 'Next step: Pick a clinic', 'a goal without a due day or a fact, got ' + goals[2]);
  const sub = main.querySelector('p.today-sub');
  check(sub && sub.textContent === '2 things due today or tomorrow · 1 question waits for you', 'the one-line summary counts the goals due, got ' + (sub && sub.textContent));
  check(main.querySelector('section.blk-done') === null, 'the agents\' work is not on Today');
  const nav = document.getElementById('nav');
  const labels = nav.querySelectorAll('a.tab').map(function (a) { return a.textContent; });
  check(labels.join(' ') === 'Today1 Goals Agents Plugins Settings', 'the sections, Today with its waiting count, got ' + labels.join(' '));
  const calendar = main.querySelector('a.today-calendar');
  check(calendar && calendar.getAttribute('href') === '#/calendar', 'Today links to the calendar');
}

// ---------- Today's tiles against their goals ----------
{
  // Today drawn with one food layer whose cell of today is `cell`; its tile as the owner sees it.
  const tileOf = async function (cell) {
    daysAnswer = function (q) {
      return { body: { plugins: [{ plugin: 'nutrition', title: 'Nutrition', days: { from: q.from, to: q.to, layers: [{ id: 'food', label: 'Food', unit: 'kcal', days: [Object.assign({ day: TODAY }, cell)] }] } }] } };
    };
    await go('#/');
    daysAnswer = null;
    const tile = main.querySelector('a.cal-tile');
    const text = function (sel) { const e = tile.querySelector(sel); return e && e.textContent; };
    const fill = tile.querySelector('span.stat-bar-fill');
    return { tone: ['cal-met', 'cal-missed', 'cal-open', 'cal-none'].filter(function (c) { return tile.classList.contains(c); }).join(' '),
      href: tile.getAttribute('href'), value: text('.cal-tile-value'), goal: text('.cal-tile-goal'), bar: fill && fill.style.width };
  };
  const bars = [
    ['a lower bound', 2500, { min: 10000 }, '25.0%'],
    ['an upper bound', 60, { max: 80 }, '75.0%'],
    ['a range, by its lower bound', 900, { min: 1800, max: 2200 }, '50.0%'],
    ['a range at its lower bound', 1800, { min: 1800, max: 2200 }, '100.0%'],
    ['a range whose min is over its max', 1100, { min: 2200, max: 1800 }, '50.0%'],
    ['a value over the bound', 25000, { min: 10000 }, '100.0%'],
    ['a value under 0', -5, { min: 10 }, '0.0%'],
    ['a lower bound of 0', 0, { min: 0 }, '100.0%'],
    ['an upper bound of 0 passed', 5, { max: 0 }, '100.0%'],
    ['a value under a bound of 0', -5, { min: 0 }, '0.0%'],
  ];
  for (const [what, value, bounds, want] of bars) {
    const tile = await tileOf({ state: 'open', value: value, goal: Object.assign({ text: 'G' }, bounds) });
    check(tile.bar === want, 'the bar under ' + what + ' is ' + want + ', got ' + tile.bar);
  }
  const under = await tileOf({ state: 'open', value: 1240, goal: { min: 1800, max: 2200, text: '1800–2200' } });
  check(under.value === '1,240 kcal' && under.goal === 'goal 1800–2200' && under.href === '#/tab/nutrition', 'a tile has its value, unit, goal and plugin, got ' + JSON.stringify(under));
  check(under.tone === 'cal-open', 'a running day under its goal is plain, got ' + under.tone);
  const early = await tileOf({ state: 'missed', value: 2600, goal: { max: 2200, text: '≤2200' } });
  check(early.tone === 'cal-open', 'a running day the plugin already calls missed is plain, got ' + early.tone);
  const met = await tileOf({ state: 'met', value: 1999, goal: { min: 2000, text: '≥2000' } });
  check(met.tone === 'cal-met', 'the colour is the state\'s, not the bar\'s, got ' + met.tone);
  const free = await tileOf({ state: 'open', value: 1240 });
  check(free.value === '1,240 kcal' && free.goal === null && free.bar === null, 'no goal: no goal text and no bar, got ' + JSON.stringify(free));
  const unknown = await tileOf({ state: 'no_data', goal: { min: 1800, text: '≥1800' } });
  check(unknown.value === '—' && unknown.goal === 'goal ≥1800' && unknown.bar === null, 'no value: a dash, the goal and no bar, got ' + JSON.stringify(unknown));
}

// ---------- Today's last seven days ----------
{
  store['paseka.week'] = 'monday';
  store['paseka.layers_off'] = 'sleep';
  await go('#/');
  const last = asked[asked.length - 1];
  check(last.from === '2026-12-11' && last.to === TODAY, 'Today asks for the last 7 days though the calendar starts on Monday, got ' + JSON.stringify(last));
  const heads = matrix().querySelectorAll('span.cal-dn').map(function (s) { return s.textContent; }).join(' ');
  check(heads === '11 12 13 14 15 16 17', 'the table is the rolling seven days, got ' + heads);
  check(tones(rowOf('food')) === 'cal-missed cal-met cal-missed cal-met cal-missed cal-met cal-today', 'the table has the calendar\'s colours, got ' + tones(rowOf('food')));
  check(rowOf('sleep') !== null, 'the calendar\'s layer filter does not hide a row of Today');
  const past = rowOf('food').querySelectorAll('td.cal-c')[0].querySelector('a');
  check(past && past.getAttribute('href') === '#/day/2026-12-11', 'a past day opens its page');
  const blocks = main.querySelectorAll('section.blk').map(function (b) { return ['blk-waiting', 'blk-week', 'blk-meetings', 'blk-today-goals'].find(function (c) { return b.classList.contains(c); }); }).join(' ');
  check(blocks === 'blk-waiting blk-week blk-meetings blk-today-goals', 'the questions come before the table, got ' + blocks);
  store['paseka.week'] = 'rolling';
  store['paseka.layers_off'] = '';

  // The mean of the cells is 150; the plugin's total says otherwise and is what the table shows.
  daysAnswer = function (q) {
    return { body: { plugins: [{ plugin: 'nutrition', title: 'Nutrition', days: { from: q.from, to: q.to, layers: [{ id: 'food', label: 'Food', unit: 'kcal',
      days: [{ day: '2026-12-15', state: 'met', value: 100 }, { day: '2026-12-16', state: 'met', value: 200 }, { day: TODAY, state: 'open', value: 900 }],
      total: { sum: 100, average: 100, met: 1, judged: 1 } }] } }] } };
  };
  await go('#/');
  daysAnswer = null;
  const average = rowOf('food').querySelectorAll('td.cal-agg')[1].textContent;
  check(average === '100met 1/1', 'the average is the plugin\'s total, got ' + average);
}

// ---------- Today with refused days ----------
{
  await go('#/');
  const notes = main.querySelectorAll('p.notice-warn').map(function (p) { return p.textContent; });
  check(notes.length === 1 && notes[0].indexOf('Sport and movement') >= 0 && notes[0].indexOf('the store is busy') >= 0, 'a refused plugin is one line, got ' + notes.join(' | '));
  check(main.querySelectorAll('a.cal-tile').length === 2 && rowOf('food') !== null, 'the other plugins keep their tiles and rows');
  check(main.querySelectorAll('li.q').length === 1 && main.querySelectorAll('li.today-goal').length === 3, 'the questions and the goals stay');

  daysAnswer = function () { return { body: { plugins: [{ plugin: 'activity', title: 'Sport and movement', refusal: { code: 'internal', message: 'the store is busy' } }] } }; };
  await go('#/');
  const tilesText = main.querySelector('div.today-tiles').textContent;
  check(tilesText.indexOf('the store is busy') >= 0 && tilesText.indexOf('are on') < 0, 'without any tile a refusal is not "turn the plugins on", got ' + tilesText);

  daysAnswer = function () { return { status: 502, body: { refusal: { code: 'internal', message: 'the host is down' } } }; };
  await go('#/');
  daysAnswer = null;
  ['div.today-tiles', 'div.today-week-box'].forEach(function (sel) {
    const line = main.querySelector(sel).querySelector('p.notice-warn');
    check(line && line.textContent.indexOf('the host is down') >= 0, sel + ' says that the days did not load, got ' + (line && line.textContent));
  });
  check(main.querySelectorAll('li.q').length === 1 && main.querySelectorAll('li.today-goal').length === 3, 'the questions and the goals do not need the days');
}

// ---------- Agents ----------
{
  await go('#/agents');
  check(main.getAttribute('data-page') === 'agents', 'Agents is a page of its own');
  check(main.querySelectorAll('section.bcol').length === 1, 'Agents draws the board');
  const done = main.querySelector('section.blk-done');
  check(done && done.textContent.indexOf('09:10') >= 0 && done.textContent.indexOf('Reconciled the statement') >= 0, 'Agents shows what was done today, got ' + (done && done.textContent));
  const nextBlk = main.querySelector('section.blk-next');
  check(nextBlk && nextBlk.textContent.indexOf('Book a cardiologist') >= 0, 'Agents shows what is next, got ' + (nextBlk && nextBlk.textContent));
}

// ---------- Today without the list of questions ----------
{
  home = Object.assign({}, HOME, { waiting: undefined, waiting_refusal: { code: 'internal', message: 'the inbox is down' } });
  await go('#/');
  const sub = main.querySelector('p.today-sub');
  check(sub && sub.textContent === '2 things due today or tomorrow', 'a refused list of questions is not "none waits", got ' + (sub && sub.textContent));
  const line = main.querySelector('div.waiting-box').querySelector('p.notice-warn');
  check(line && line.textContent.indexOf('the inbox is down') >= 0, 'the refused questions are a line in their block, got ' + (line && line.textContent));
  check(main.querySelectorAll('a.cal-tile').length === 2 && matrix() !== null && main.querySelectorAll('li.today-goal').length === 3, 'the tiles, the table and the goals stay without the questions');
  home = HOME;
}

// ---------- Today without the goals ----------
{
  home = Object.assign({}, HOME, { goals: null, goals_refusal: { code: 'internal', message: 'the goals\' store is locked' } });
  await go('#/');
  const box = main.querySelector('div.today-goals-box');
  const notice = box && box.querySelector('p.notice-warn');
  check(notice && notice.textContent.indexOf('the goals\' store is locked') >= 0, 'a refused list of goals is the warning, got ' + (box && box.textContent));
  check(box && box.querySelector('p.empty') === null && main.querySelectorAll('li.today-goal').length === 0, 'a refused list of goals is not "no goals"');
  const sub = main.querySelector('p.today-sub');
  check(sub && sub.textContent === '1 question waits for you', 'a refused list of goals counts nothing due, got ' + (sub && sub.textContent));
  check(main.querySelectorAll('a.cal-tile').length === 2 && matrix() !== null && main.querySelectorAll('li.q').length === 1, 'the tiles, the table and the questions stay without the goals');
  home = HOME;
}

// ---------- the core's important days (ADR-0190) and a judged deadline ----------
{
  garden = true;
  await go('#/calendar/week/' + TODAY);
  const imp = rowOf('important');
  check(imp && !imp.classList.contains('is-place'), 'the garden\'s entry fills the important days row');
  const cells = imp ? imp.querySelectorAll('td.cal-c') : [];
  check(cells[3] && cells[3].textContent === 'Ada Example 🎂' && cells[3].classList.contains('cal-mark'), 'an important day is a mark, got ' + (cells[3] && cells[3].textContent));
  check(cells[5] && cells[5].textContent === 'Launch of the example app +1', 'a day of two shows the first and the count, got ' + (cells[5] && cells[5].textContent));
  const goal = rowOf('goals') ? rowOf('goals').querySelectorAll('td.cal-c')[4] : null;
  check(goal && goal.classList.contains('cal-met') && !goal.classList.contains('cal-mark'), 'a deadline met keeps its green, not the mark\'s colour');
  await go('#/calendar/month/2026-12');
  const marks = main.querySelectorAll('span.cal-mw-important').map(function (s) { return s.textContent; });
  check(marks.join(' | ') === '★ Ada Example 🎂 | ★ Launch of the example app | ★ Team dinner', 'the month draws each important day\'s lines, got ' + marks.join(' | '));
  const met = main.querySelectorAll('span.cal-mw-goals').find(function (s) { return s.textContent.indexOf('Return books') >= 0; });
  check(met && met.classList.contains('cal-met'), 'a deadline met is green in the month too');
  await go('#/day/2026-12-16');
  const rec = main.querySelectorAll('li.cal-rec').find(function (r) { return r.querySelector('.cal-rec-n').textContent === 'Important days'; });
  check(!rec && main.textContent.indexOf('Team dinner') < 0, 'the day page does not list the important days, got ' + (rec && rec.textContent));
  check(main.querySelectorAll('li.cal-rec').length > 0, 'the day page still lists the other layers');
  garden = false;
}

if (failures.length) { console.error(failures.join('\n')); process.exit(1); }
console.log('calendar: all checks hold');
