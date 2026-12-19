// One order on a plugin's tab under Node (the owner, msg:18550): the dashboard's own `i18n.js`, `views.js` and
// `app.js` on the stand-in DOM of `dom.mjs`, drawing the nutrition and finances packages' real `views/web.json` with
// `fetch` answering fixtures. The nutrition tab is the day's summary on one large line (energy · protein, the rest
// small, red only when out of its target), the day's meals, the Monday-to-Sunday week, no catalogue, no 30-day chart
// and no weight; a week table shows the day, energy and protein until "In detail"; a date names its month; a table
// of months heads its first column "Month".
// usage: node tab_order_node.mjs <dir of i18n.js, views.js and app.js>; exit 0 when every check holds.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

import { Node, Element, makeDocument } from './dom.mjs';

const dir = process.argv[2];
const views = function (name) { return JSON.parse(fs.readFileSync(path.join(dir, '../../../../plugins/' + name + '/views/web.json'), 'utf8')); };
const NUTRITION = { name: 'nutrition', version: '0.5.0', class: 'product', enabled: true, title: 'Nutrition', summary: 'Meals.', has_program: true, tabs: ['web'], settings_count: 0, reads: [], writes: [] };
const FINANCES = { name: 'finances', version: '0.3.0', class: 'product', enabled: true, title: 'Finances', summary: 'Money.', has_program: true, tabs: ['web'], settings_count: 0, reads: [], writes: [] };

const stat = function (value, unit, state, target) { return { value: value, unit: unit, state: state, target: target || null }; };
const DAY = {
  day: '2030-01-15',
  stats: {
    energy_kcal: stat(2400, 'kcal', 'over', { min: 1900, max: 2200 }),
    protein_g: stat(80, 'g', 'under', { min: 110 }),
    fat_g: stat(37.5, 'g', 'unknown'),
    carbs_g: stat(98, 'g', 'unknown'),
    fibre_g: stat(7, 'g', 'under', { min: 30 }),
    free_sugar_share: stat(5, '%', 'met', { max: 10 }),
    sat_fat_share: stat(14.3, '%', 'over', { max: 10 }),
    weight: stat(82.05, 'kg', 'unknown'),
  },
  meals: [],
};
const KEYS = ['energy_kcal', 'protein_g', 'fat_g', 'carbs_g', 'fibre_g', 'free_sugar_share', 'sat_fat_share', 'caffeine_mg'];
const totals = function (k) { const o = {}; KEYS.forEach(function (key, i) { o[key] = k * (i + 1); }); return o; };
const PERIOD = { from: '2030-01-14', to: '2030-01-15', days: [{ day: '2030-01-14', totals: totals(10), states: {} }, { day: '2030-01-15', totals: totals(20), states: {} }], sums: {} };
const MONTHS = {
  metrics: ['Groceries', 'Taxes', 'Eating out', 'Total'],
  days: [{ day: 'December 2029', month: '2029-12', totals: { Groceries: 10, Taxes: 0, 'Eating out': 5, Total: 15 } }, { day: 'January 2030', month: '2030-01', totals: { Groceries: 20, Taxes: 0, 'Eating out': 0, Total: 20 } }],
  sums: { Groceries: 30, Taxes: 0, 'Eating out': 5, Total: 35 },
};
const ANSWERS = {
  nutrition_day: DAY,
  nutrition_period: PERIOD,
  nutrition_waiting: { waiting: [] },
  finances_month: { expenses: stat(10, 'EUR', 'unknown'), income: stat(0, 'EUR', 'unknown'), records: [] },
  finances_balances: { owed_to_me: stat(0, 'EUR', 'unknown'), i_owe: stat(0, 'EUR', 'unknown'), items: [] },
  finances_waiting: { waiting: [] },
  finances_by_category: { items: [] },
  finances_period: { days: [] },
  finances_months: MONTHS,
};

const failures = [];
function check(ok, what) { if (!ok) failures.push(what); }

const requests = [];
const routes = {
  'GET /api/bootstrap': function () { return { body: { session: { language: 'en', version: 'test', board: false, models: false }, settings: { today: '2030-01-15' }, plugins: [NUTRITION, FINANCES] } }; },
  'GET /api/settings': function () { return { body: { today: '2030-01-15' } }; },
  'GET /api/plugins': function () { return { body: [NUTRITION, FINANCES] }; },
  'GET /api/connectors': function () { return { body: [] }; },
  'GET /api/plugins/nutrition/view/web': function () { return { body: views('nutrition') }; },
  'GET /api/plugins/finances/view/web': function () { return { body: views('finances') }; },
};
['nutrition', 'finances'].forEach(function (p) {
  routes['POST /api/plugins/' + p + '/calls'] = function (body) { return { body: { results: body.calls.map(function (c) { return { status: 200, body: ANSWERS[c.tool] || {} }; }) } }; };
});
function fetch(url, opts) {
  const key = opts.method + ' ' + url.split('?')[0];
  const body = opts.body ? JSON.parse(opts.body) : null;
  requests.push({ key: key, body: body });
  const one = /^POST \/api\/plugins\/[a-z]+\/call\/([a-z_]+)$/.exec(key);
  const handler = routes[key] || (one ? function () { return { body: ANSWERS[one[1]] || {} }; } : null);
  if (!handler) { failures.push('unexpected request ' + key); return Promise.resolve({ status: 404, ok: false, text: function () { return Promise.resolve(''); } }); }
  return Promise.resolve(handler(body)).then(function (r) {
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
  location: { hash: '#/tab/nutrition' },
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
async function go(hash) { sandbox.location.hash = hash; (listeners.hashchange || []).forEach(function (fn) { fn({}); }); await settle(); }
const main = document.getElementById('main');
function block(id) { return main.all().find(function (e) { return e.getAttribute('id') === 'c-' + id; }) || null; }
function headCells(b) { const t = b.querySelector('table.matrix'); const head = t ? t.querySelector('thead') : null; return head ? head.querySelectorAll('th') : []; }
function outParts(b) { return b.querySelectorAll('span.sum-part').filter(function (p) { return p.classList.contains('is-out'); }).map(function (p) { return p.textContent; }); }

for (const name of ['i18n.js', 'views.js', 'calendar.js', 'app.js']) vm.runInContext(fs.readFileSync(path.join(dir, name), 'utf8'), sandbox, { filename: name });
await settle();

// The nutrition tab: the summary, the meals, the week and the questions, in this order; no catalogue, chart or weight.
{
  const ids = main.all().map(function (e) { return e.getAttribute('id'); }).filter(function (id) { return id && /^c-[a-z_-]+$/.test(id); });
  const order = ['c-day', 'c-meals', 'c-week', 'c-waiting'].map(function (id) { return ids.indexOf(id); });
  check(order.every(function (i, k) { return i >= 0 && (k === 0 || i > order[k - 1]); }), 'the day, its meals, the week, then the questions, got ' + ids.join(' '));
  check(block('catalogue') === null && block('month') === null && block('weight') === null, 'no catalogue, no 30-day chart and no weight');
  check(main.querySelector('section.blk-sources') === null, 'no block "Sources" on the tab');
}

// The summary: energy and protein on one large line, the rest small; red only what is out of its target, and an
// under of today, still running, is not red.
{
  const b = block('day');
  check(b !== null && b.classList.contains('comp-summary'), 'a summary block');
  if (b) {
    const big = b.querySelector('p.sum-main');
    check(big && big.textContent === '2,400 kcal · protein 80 g', 'one line of energy and protein, got «' + (big ? big.textContent : '') + '»');
    const rest = b.querySelector('p.sum-rest');
    check(rest && rest.textContent.indexOf('Fat 37.5 g') === 0 && rest.textContent.indexOf('Fibre 7 g') > 0, 'the rest small under it, got «' + (rest ? rest.textContent : '') + '»');
    const out = outParts(b);
    check(out.length === 2 && out[0] === '2,400 kcal' && out[1].indexOf('14.3') > 0, 'red only energy over and saturated fat over, got ' + JSON.stringify(out));
  }
}

// The week: Monday to Sunday by the shown day, its table the day, energy and protein until "In detail", a date with its month.
{
  const asked = requests.filter(function (r) { return /nutrition\/calls?/.test(r.key); }).flatMap(function (r) { return r.body && r.body.calls ? r.body.calls : [{ tool: r.key.split('/').pop(), args: r.body }]; })
    .filter(function (c) { return c.tool === 'nutrition_period'; });
  check(asked.length === 1 && asked[0].args.week === true && asked[0].args.to === '2030-01-15' && asked[0].args.days === undefined, 'the week is asked as the week of the shown day, got ' + JSON.stringify(asked));
  const b = block('week');
  check(b !== null, 'a week table');
  if (b) {
    const head = headCells(b);
    check(head.length === 3 && head[1].textContent.indexOf('Energy') === 0 && head[2].textContent.indexOf('Protein') === 0, 'the brief table is the day, energy and protein, got ' + head.map(function (th) { return th.textContent; }).join('|'));
    const first = b.querySelector('table.matrix').querySelector('tbody').querySelector('th');
    check(first && first.textContent.indexOf('Jan') >= 0, 'a day names its month, got «' + (first ? first.textContent : '') + '»');
    const more = b.querySelector('button.matrix-more');
    check(more && more.textContent === 'In detail', 'an "In detail" button');
    if (more) {
      more.click();
      check(headCells(b).length === 1 + KEYS.length, 'in detail every column, got ' + headCells(b).length);
      more.click();
      check(headCells(b).length === 3, 'in brief again');
    }
  }
}

// A past day: its under is finished and red.
{
  const pick = block('week').querySelectorAll('button.matrix-pick')[0];
  pick.click();
  await settle();
  const out = outParts(block('day'));
  check(out.some(function (p) { return p.indexOf('protein') === 0; }) && out.some(function (p) { return p.indexOf('Fibre') === 0; }), 'a past day\'s under is red, got ' + JSON.stringify(out));
}

// Finances: the months table heads its first column "Month" and shows the categories with money and the total.
await go('#/tab/finances');
{
  const b = block('months');
  check(b !== null && b.classList.contains('is-folded'), 'the months table, folded');
  if (b) {
    const head = headCells(b).map(function (th) { return th.textContent; });
    check(head.join('|') === 'Month|Groceries|Eating out|Total', 'the month column and the main ones, got ' + head.join('|'));
  }
}

if (failures.length) { console.error(failures.join('\n')); process.exit(1); }
console.log('tab order: all checks hold');
