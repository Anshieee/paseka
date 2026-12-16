// Sub-tabs and the `cards` component (C12 1.1.0, ADR-0130 section 13) under Node, from the dashboard's own `i18n.js`
// and `views.js` on the stand-in DOM of `dom.mjs`: a view with `tabs` draws its components without a `tab` above the
// sub-tabs' bar and only the open sub-tab's components, calling a sub-tab's tools when it is first opened and
// remembering the pick; a `cards` grid keeps the answer's order, shows each card's status, progress, badges and due
// date with their tones, opens a card's steps, checklist and facts on a tap, links only `https://`, and keeps the
// archived items in a folded archive.
// usage: node cards_node.mjs <dir of i18n.js and views.js>; exit 0 when every check holds.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

import { Node, Element, makeDocument } from './dom.mjs';

const stored = {};
const window = {
  setTimeout: function (fn) { fn(); return 1; },
  clearTimeout: function () {},
  performance: { now: function () { return 0; } },
  localStorage: { getItem: function (k) { return Object.prototype.hasOwnProperty.call(stored, k) ? stored[k] : null; }, setItem: function (k, v) { stored[k] = String(v); } },
  navigator: {},
};
const document = makeDocument();
const sandbox = { window, document, Node, Intl, console };
vm.createContext(sandbox);
const dir = process.argv[2];
for (const name of ['i18n.js', 'views.js']) vm.runInContext(fs.readFileSync(path.join(dir, name), 'utf8'), sandbox, { filename: name });
const V = window.PasekaViews;
const I = window.PasekaI18n;
I.setLang('ru');

const failures = [];
function check(ok, what) { if (!ok) failures.push(what); }
async function settle() { for (let i = 0; i < 5; i++) await new Promise(function (r) { setImmediate(r); }); }
function texts(nodes) { return nodes.map(function (n) { return n.textContent; }); }

const CARDS = {
  items: [
    {
      title: 'Alpha Market', urgent: true, chip: { text: 'active', tone: 'good' }, progress: { value: 7, max: 10 },
      badges: [{ text: 'no ID', tone: 'bad' }, { text: 'old profile text', tone: 'bad' }], due: { text: '21.12 · 9 d', tone: 'bad' },
      steps: [{ text: 'Upload an ID', url: 'https://example.org/verify', tone: 'bad' }, { text: 'Not a link', url: 'http://example.org/x' }],
      checks: [{ text: 'e-mail', done: true }, { text: 'identity', done: false }, { text: 'tax form', done: null }],
      facts: [{ label: 'rating', value: '4.9' }],
      url: 'https://example.org/alpha',
      status: 'active',
    },
    { title: 'beta Works', mark: 'Bw', chip: { text: 'blocked', tone: 'bad' }, progress: { value: 2, max: 2 } },
    { title: 'Gamma', chip: { text: 'paused', tone: 'purple' } },
    { title: 'Delta', archived: true, chip: { text: 'archived', tone: 'neutral' } },
    { title: 'Epsilon', archived: true },
  ],
};

// ---------- the cards ----------
{
  const box = new Element('div');
  await V.RENDERERS.cards({ id: 'places', type: 'cards', tool: 'demo_cards' }, { plugin: 'demo', call: function () { return Promise.resolve(CARDS); } }, box);
  const grids = box.querySelectorAll('ul.cards');
  check(grids.length === 2, 'cards: a grid and an archive grid, got ' + grids.length);
  const live = grids[0].children;
  check(live.length === 3, 'cards: three live cards, got ' + live.length);
  check(texts(grids[0].querySelectorAll('span.card-title')).join('|') === 'Alpha Market|beta Works|Gamma', 'cards: the answer\'s order, got ' + texts(grids[0].querySelectorAll('span.card-title')).join('|'));
  check(texts(grids[0].querySelectorAll('span.card-mark')).join('|') === 'A|BW|G', 'cards: the mark or the first letter, got ' + texts(grids[0].querySelectorAll('span.card-mark')).join('|'));
  const alpha = live[0];
  check(alpha.classList.contains('is-urgent'), 'cards: an urgent card is marked');
  check(!live[1].classList.contains('is-urgent'), 'cards: another is not');
  const chip = alpha.querySelector('span.card-chip');
  check(chip && chip.textContent === 'active' && chip.classList.contains('tone-good'), 'cards: the chip with its tone');
  check(live[2].querySelector('span.card-chip').classList.contains('tone-neutral'), 'cards: an unknown tone is neutral');
  check(alpha.querySelector('span.card-ratio').textContent === '7/10', 'cards: the progress as value/max, got ' + alpha.querySelector('span.card-ratio').textContent);
  check(alpha.querySelector('span.card-bar-fill').style.width === '70.0%', 'cards: the bar filled to the share, got ' + alpha.querySelector('span.card-bar-fill').style.width);
  check(!alpha.querySelector('span.card-progress').classList.contains('is-full') && live[1].querySelector('span.card-progress').classList.contains('is-full'), 'cards: a full bar is marked full');
  const badges = alpha.querySelectorAll('span.card-badge');
  check(texts(badges).join('|') === 'no ID|old profile text' && badges.every(function (b) { return b.classList.contains('tone-bad'); }), 'cards: the badges with their tones');
  const due = alpha.querySelector('span.card-due');
  check(due && due.textContent === '21.12 · 9 d' && due.classList.contains('tone-bad') && due.querySelector('svg') !== null, 'cards: the due date with a clock and its tone');
  check(live[2].querySelector('span.card-progress') === null && live[2].querySelector('span.card-tags') === null, 'cards: nothing drawn for what an item lacks');

  // A tap opens the details; another closes them.
  const face = alpha.querySelector('button.card-face');
  const more = alpha.querySelector('div.card-more');
  check(face && more && more.hidden && face.getAttribute('aria-expanded') === 'false', 'cards: the details start closed');
  check(face.getAttribute('aria-controls') === more.id, 'cards: the face controls its details');
  face.click();
  check(!more.hidden && face.getAttribute('aria-expanded') === 'true' && alpha.classList.contains('is-open'), 'cards: a tap opens the details');
  const steps = more.querySelectorAll('div.card-steps')[0].querySelectorAll('li');
  check(steps.length === 2, 'cards: two steps, got ' + steps.length);
  const go = steps[0].querySelectorAll('a.card-go');
  check(go.length === 1 && go[0].getAttribute('href') === 'https://example.org/verify' && go[0].getAttribute('target') === '_blank' && go[0].getAttribute('rel') === 'noopener noreferrer', 'cards: a step links to where it is done');
  check(steps[1].querySelectorAll('a').length === 0, 'cards: an http url is no link');
  const marks = texts(more.querySelectorAll('span.check-mark')).join('');
  check(marks === '✓✕?', 'cards: the checklist marks, got ' + marks);
  check(more.querySelectorAll('li.check-yes').length === 1 && more.querySelectorAll('li.check-no').length === 1 && more.querySelectorAll('li.check-unknown').length === 1, 'cards: each check\'s state as its class');
  check(more.querySelector('span.sr').textContent.startsWith(I.t('cards_check_yes')), 'cards: the state also as words for a screen reader');
  check(more.querySelector('dt').textContent === 'rating' && more.querySelector('dd').textContent === '4.9', 'cards: the facts');
  const open = more.querySelector('a.card-open');
  check(open && open.getAttribute('href') === 'https://example.org/alpha', 'cards: the item\'s own link');
  face.click();
  check(more.hidden && !alpha.classList.contains('is-open'), 'cards: a second tap closes them');
  check(live[2].querySelector('button.card-face') === null, 'cards: a card with no details is no button');

  // The archive: folded, with its count.
  const toggle = box.querySelector('button.cards-archive-toggle');
  check(toggle && toggle.textContent === I.t('cards_archive', { n: 2 }), 'cards: the archive names its count, got ' + (toggle && toggle.textContent));
  check(grids[1].hidden && grids[1].children.length === 2 && grids[1].children.every(function (li) { return li.classList.contains('is-archived'); }), 'cards: the archive starts folded with its two cards');
  toggle.click();
  check(!grids[1].hidden && toggle.getAttribute('aria-expanded') === 'true', 'cards: the archive opens');

  const empty = new Element('div');
  await V.RENDERERS.cards({ id: 'none', type: 'cards', tool: 'demo_cards' }, { call: function () { return Promise.resolve({ items: [] }); } }, empty);
  check(empty.querySelector('p.empty') !== null, 'cards: an empty answer says so');
}

// ---------- the sub-tabs ----------
const SPEC = {
  view: 'web',
  tabs: [{ id: 'feed', title: { en: 'Feed' } }, { id: 'places', title: { en: 'Places' } }],
  components: [
    { type: 'stat', id: 'today', title: { en: 'Today' }, tool: 'demo_day' },
    { type: 'list', id: 'feed', tab: 'feed', title: { en: 'Feed' }, tool: 'demo_feed' },
    { type: 'cards', id: 'places', tab: 'places', title: { en: 'Places' }, tool: 'demo_cards' },
    { type: 'list', id: 'stray', tab: 'nowhere', title: { en: 'Stray' }, tool: 'demo_stray' },
  ],
};
const ANSWERS = { demo_day: { value: 3, target: null, state: 'unknown', unit: '' }, demo_feed: { items: [{ text: 'a gig' }] }, demo_cards: CARDS, demo_stray: { items: [] } };

async function draw() {
  const called = [];
  const root = new Element('div');
  document.body.appendChild(root);
  V.renderView(root, SPEC, { plugin: 'demo', day: '2026-01-05', today: '2026-01-05', call: function (comp) { called.push(comp.tool); return Promise.resolve(ANSWERS[comp.tool]); } });
  await settle();
  return { root: root, called: called };
}

{
  const { root, called } = await draw();
  const tabs = root.querySelectorAll('button.subtab');
  check(texts(tabs).join('|') === 'Feed|Places', 'tabs: the bar in the view\'s words, got ' + texts(tabs).join('|'));
  check(root.querySelector('div.subtabs').getAttribute('role') === 'tablist' && tabs.every(function (b) { return b.getAttribute('role') === 'tab'; }), 'tabs: a tablist of tabs');
  check(tabs[0].getAttribute('aria-selected') === 'true' && tabs[1].getAttribute('aria-selected') === 'false', 'tabs: the first is open first');
  const panels = root.querySelectorAll('div.subtab-panel');
  check(panels.length === 2 && !panels[0].hidden && panels[1].hidden, 'tabs: only the open panel shows');
  check(root.children[0].classList.contains('stats'), 'tabs: the stats come before the bar');
  check(root.querySelector('section.comp-stat') !== null && root.querySelector('div.subtabs').parentNode === root, 'tabs: a component without a tab is above the bar');
  check(called.indexOf('demo_feed') >= 0 && called.indexOf('demo_cards') < 0, 'tabs: a closed sub-tab calls no tool, got ' + called.join(','));
  check(called.indexOf('demo_stray') >= 0 && panels.every(function (p) { return p.querySelectorAll('section.comp-list').every(function (s) { return s.id !== 'c-stray'; }); }), 'tabs: a component naming no listed sub-tab shows above the bar');
  tabs[1].click();
  await settle();
  check(panels[0].hidden && !panels[1].hidden && tabs[1].getAttribute('aria-selected') === 'true', 'tabs: a click opens the other');
  check(called.indexOf('demo_cards') >= 0 && panels[1].querySelector('ul.cards') !== null, 'tabs: its tools are called when opened');
  check(stored['paseka.subtab.demo'] === 'places', 'tabs: the pick is remembered, got ' + stored['paseka.subtab.demo']);
  const before = called.length;
  tabs[0].click();
  tabs[1].click();
  await settle();
  check(called.length === before, 'tabs: a sub-tab is drawn once');
  tabs[1].dispatch('keydown', { key: 'ArrowRight', preventDefault: function () {} });
  check(tabs[0].getAttribute('aria-selected') === 'true', 'tabs: an arrow moves to the next sub-tab, round');
  tabs[0].dispatch('keydown', { key: 'ArrowRight', preventDefault: function () {} });
}

{
  const { root } = await draw();
  const tabs = root.querySelectorAll('button.subtab');
  check(tabs[1].getAttribute('aria-selected') === 'true', 'tabs: a new draw opens the remembered sub-tab');
}

{
  const root = new Element('div');
  V.renderView(root, { view: 'web', components: SPEC.components.slice(0, 2) }, { plugin: 'plain', call: function (comp) { return Promise.resolve(ANSWERS[comp.tool]); } });
  await settle();
  check(root.querySelector('div.subtabs') === null && root.querySelector('div.view-grid') !== null, 'tabs: a view without tabs is drawn as before');
}

if (failures.length) { console.error(failures.join('\n')); process.exit(1); }
console.log('cards: all checks hold');
