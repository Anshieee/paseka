// The C12 view components (ADR-0126 section 7, ADR-0130 section 5): one renderer per component
// type, the same DOM under every theme. A plugin tab is drawn only from its view spec; the
// numbers are the plugin's, the client adds no sum and no average of its own.
'use strict';

window.PasekaViews = (function () {
  const I = window.PasekaI18n;
  const t = I.t;

  // ---------- DOM ----------

  // h('tag.class1.class2', {attr: value, onclick: fn, text: '...'}, children...)
  function h(spec, attrs) {
    const parts = spec.split('.');
    const el = document.createElement(parts[0] || 'div');
    for (let i = 1; i < parts.length; i++) el.classList.add(parts[i]);
    if (attrs) {
      for (const key of Object.keys(attrs)) {
        const value = attrs[key];
        if (value === null || value === undefined || value === false) continue;
        if (key === 'text') el.textContent = String(value);
        else if (key.startsWith('on') && typeof value === 'function') el.addEventListener(key.slice(2), value);
        else if (key === 'class') String(value).split(' ').filter(Boolean).forEach(function (c) { el.classList.add(c); });
        else if (key === 'value') el.value = value;
        else if (key === 'checked') el.checked = Boolean(value);
        else if (key !== 'style') el.setAttribute(key, value === true ? '' : String(value));
      }
    }
    for (let i = 2; i < arguments.length; i++) append(el, arguments[i]);
    return el;
  }

  function append(el, child) {
    if (child === null || child === undefined || child === false) return;
    if (Array.isArray(child)) { child.forEach(function (c) { append(el, c); }); return; }
    el.appendChild(child instanceof Node ? child : document.createTextNode(String(child)));
  }

  function clear(el) { while (el.firstChild) el.removeChild(el.firstChild); }

  const SVG = 'http://www.w3.org/2000/svg';
  function s(tag, attrs) {
    const el = document.createElementNS(SVG, tag);
    for (const key of Object.keys(attrs || {})) el.setAttribute(key, String(attrs[key]));
    return el;
  }

  // ---------- values ----------

  function num(value, digits) {
    if (value === null || value === undefined || value === '') return null;
    const n = Number(value);
    if (!Number.isFinite(n)) return String(value);
    return new Intl.NumberFormat(I.lang(), { maximumFractionDigits: digits === undefined ? 1 : digits }).format(n);
  }

  // A value cell: a number, or "unknown" marked as such, never 0 for unknown.
  function valueNode(value, unit) {
    const shown = num(value);
    if (shown === null) return h('span.value.is-unknown', { title: t('unknown') }, '—');
    return h('span.value', null, shown, unit ? h('span.unit', { text: ' ' + unit }) : null);
  }

  const UNITS = ['kcal', 'kj', 'g', 'mg', 'mcg', 'ml', 'l', 'pct', 'percent', 'share', 'min', 'h', 'km', 'm', 'kg', 'count'];

  // `energy_kcal` -> {label: 'Energy', unit: 'kcal'}, both in the asked language: a known nutrient
  // by its `nutrient_*` string, any other key by its own words.
  function metricLabel(key) {
    const parts = String(key).split('_');
    let unit = '';
    if (parts.length > 1 && UNITS.indexOf(parts[parts.length - 1]) >= 0) {
      unit = parts.pop();
      if (unit === 'pct' || unit === 'percent') unit = '%';
    }
    const known = t('nutrient_' + parts.join('_'));
    const label = known.startsWith('nutrient_') ? parts.join(' ') : known;
    const shownUnit = unit && t('unit_' + unit) !== 'unit_' + unit ? t('unit_' + unit) : unit;
    return { label: label.charAt(0).toUpperCase() + label.slice(1), unit: shownUnit };
  }

  // KBZhU first: energy, protein, fat, carbs, then the other keys in their own order.
  const KEY_ORDER = ['energy_kcal', 'protein_g', 'fat_g', 'carbs_g'];
  function orderedKeys(obj) {
    const keys = Object.keys(obj);
    const first = KEY_ORDER.filter(function (k) { return keys.indexOf(k) >= 0; });
    return first.concat(keys.filter(function (k) { return KEY_ORDER.indexOf(k) < 0; }));
  }

  // The `HH:MM` of a local wall time the plugin or the API answers (`12:19`,
  // `2026-11-30 12:19`, `2026-11-30T12:19`), shown as is: the owner's times are in the
  // install's zone, and the client converts no epoch into the browser's (ADR-0130 section 4).
  // A number (Unix seconds) has no wall time here and shows nothing.
  function timeOf(value) {
    if (typeof value !== 'string' || value === '') return '';
    const m = /(?:^|[ T])(\d{1,2}:\d{2})/.exec(value);
    return m ? m[1] : '';
  }

  function dayLabel(day, short) {
    const date = new Date(day + 'T12:00:00Z');
    if (Number.isNaN(date.getTime())) return String(day);
    // Every date names its month (the owner, msg:18550: a weekday and a day alone said nothing): `Tue, Dec 1` short,
    // `Tuesday, December 1` long.
    const opts = short ? { weekday: 'short', day: 'numeric', month: 'short' } : { weekday: 'long', day: 'numeric', month: 'long' };
    opts.timeZone = 'UTC';
    return new Intl.DateTimeFormat(I.lang(), opts).format(date);
  }

  // The first array among `keys` of `result`, or `result` itself when it is an array.
  function rows(result, keys) {
    if (Array.isArray(result)) return result;
    if (result && typeof result === 'object') {
      for (const key of keys) if (Array.isArray(result[key])) return result[key];
    }
    return [];
  }

  function textOf(item, keys) {
    for (const key of keys) {
      if (item && item[key] !== undefined && item[key] !== null && item[key] !== '') return I.text(item[key]);
    }
    return '';
  }

  const TEXT_KEYS = ['words', 'text', 'title', 'name', 'question', 'description', 'label'];
  const LIST_KEYS = ['items', 'entries', 'records', 'products', 'list', 'results', 'candidates'];

  // `ul` with `items`; `keep` of them shown and the rest behind a "show more" button: the
  // last `keep` when `latest`, else the first. A page fits one screen; long lists fold.
  function fold(ul, items, keep, latest) {
    const hidden = function (k) { return latest ? k < items.length - keep : k >= keep; };
    items.forEach(function (li, k) { if (hidden(k)) li.hidden = true; ul.appendChild(li); });
    if (items.length <= keep) return ul;
    const more = t('view_more', { n: items.length - keep });
    const button = h('button.linkish.fold', { type: 'button', text: more, 'aria-expanded': 'false' });
    button.addEventListener('click', function () {
      const open = button.getAttribute('aria-expanded') !== 'true';
      items.forEach(function (li, k) { if (hidden(k)) li.hidden = !open; });
      button.setAttribute('aria-expanded', open ? 'true' : 'false');
      button.textContent = open ? t('view_less') : more;
    });
    return latest ? h('div.fold-box', null, button, ul) : h('div.fold-box', null, ul, button);
  }

  // A unit as the language writes it: `kcal` has a Russian form.
  function unitText(unit) {
    if (!unit) return '';
    const known = t('unit_' + unit);
    return known === 'unit_' + unit ? unit : known;
  }

  // An item's own `url` and `copy` (C12 `WaitingEntry`, an item of a list or ledger): a link opened in a new tab, for
  // an `https://` url only, and a button that copies the text.
  function itemActions(item) {
    const link = typeof item.url === 'string' && item.url.startsWith('https://')
      ? h('a.item-link', { href: item.url, target: '_blank', rel: 'noopener noreferrer', text: t('item_open') })
      : null;
    const copy = typeof item.copy === 'string' ? copyButton(item.copy) : null;
    return link || copy ? h('span.item-actions', null, link, copy) : null;
  }

  const COPIED_MS = 1500;

  // A button that copies `text` and says so for a moment. Where the browser gives no clipboard or refuses it, the
  // button gives way to the text selected in a read-only field, for the owner to copy by hand.
  function copyButton(text) {
    const button = h('button.btn.btn-small.item-copy', { type: 'button', text: t('item_copy') });
    function byHand() {
      const field = h('input.item-copy-field', { type: 'text', readonly: true, value: text, 'aria-label': t('item_copy') });
      button.parentNode.replaceChild(field, button);
      field.focus();
      field.select();
    }
    button.addEventListener('click', function () {
      const clip = window.navigator && window.navigator.clipboard;
      if (!clip) { byHand(); return; }
      clip.writeText(text).then(function () {
        button.textContent = t('item_copied');
        button.classList.add('is-copied');
        window.setTimeout(function () {
          button.textContent = t('item_copy');
          button.classList.remove('is-copied');
        }, COPIED_MS);
      }, byHand);
    });
    return button;
  }

  // ---------- the components ----------

  const RENDERERS = {};

  function pickStat(result, metric) {
    if (!result || typeof result !== 'object') return null;
    const isStat = function (v) { return v && typeof v === 'object' && 'state' in v && 'value' in v; };
    if (metric) {
      if (isStat(result[metric])) return result[metric];
      if (result.stats && isStat(result.stats[metric])) return result.stats[metric];
      if (result.totals && isStat(result.totals[metric])) return result.totals[metric];
    }
    return isStat(result) ? result : null;
  }

  function targetText(target, unit) {
    if (!target) return t('no_target');
    const u = unit ? ' ' + unit : '';
    const a = num(target.min);
    const b = num(target.max);
    if (a !== null && b !== null) return t('target_range', { a: a, b: b }) + u;
    if (a !== null) return t('target_min', { a: a }) + u;
    if (b !== null) return t('target_max', { b: b }) + u;
    return t('no_target');
  }

  // One stat into `box`: its value (a dash when unknown), its target or note, its state and bar.
  // Decimals a stat shows by its unit: a weight to the 10 g a scale reads (ADR-0165); others to one.
  const STAT_DIGITS = { kg: 2 };

  function drawStat(stat, comp, box) {
    const digits = STAT_DIGITS[stat.unit || comp.unit || ''];
    const unit = unitText(stat.unit || comp.unit || '');
    const state = ['met', 'over', 'under', 'unknown'].indexOf(stat.state) >= 0 ? stat.state : 'unknown';
    const known = stat.value !== null && stat.value !== undefined;
    box.classList.add('state-' + state);
    // No value is a dash, never 0 and never the word "unknown"; a state the plugin could not
    // judge gets no line (the owner, 2026-12-01: "unknown" was shown twice).
    append(box, [
      h('p.stat-line', null,
        known
          ? h('span.stat-value', null, num(stat.value, digits), unit ? h('span.stat-unit', { text: ' ' + unit }) : null)
          : h('span.stat-value.is-unknown', { title: t('unknown') }, '—')),
      // A stat without a target may carry a note instead (C12 0.1.2 `Stat.note`: the period, or a part left
      // out), so a money total does not read "no target set".
      h('p.stat-target', { text: !stat.target && stat.note ? String(stat.note) : targetText(stat.target, unit) }),
      state !== 'unknown' ? h('p.stat-state', { text: t('state_' + state) }) : null,
    ]);
    if (stat.target && known && Number.isFinite(Number(stat.target.max || stat.target.min))) {
      const top = Number(stat.target.max || stat.target.min);
      const share = Math.max(0, Math.min(1.25, Number(stat.value) / (top * 1.25 || 1)));
      const bar = h('span.stat-bar-fill');
      bar.style.width = (share * 100).toFixed(1) + '%';
      box.appendChild(h('span.stat-bar', { 'aria-hidden': 'true' }, bar));
    }
  }

  // A stat without `metric` whose answer has an array `stats` (items `{id, title, stat}`, C12 0.1.4) is one stat
  // per item, each a block of its own in the row of stats: the goals are the owner's data, the view cannot name
  // them (ADR-0147 section 9). None is the plugin's `stats_empty` line.
  function drawStats(items, comp, box, empty) {
    const section = box.parentNode;
    if (!items.length || !section || !section.parentNode) {
      box.appendChild(h('p.empty', { text: empty ? I.text(empty) : t('empty_list') }));
      return;
    }
    items.forEach(function (item, i) {
      const id = 'c-' + comp.id + '-' + String(item.id === undefined ? i : item.id).replace(/[^a-zA-Z0-9_-]/g, '_');
      const body = h('div.comp-body');
      const one = h('section.comp.comp-stat', { id: id, 'aria-labelledby': id + '-t' },
        h('h2.comp-title', { id: id + '-t', text: I.text(item.title) }), body);
      drawStat(item.stat || { value: null, target: null, state: 'unknown', unit: '' }, comp, body);
      section.parentNode.insertBefore(one, section);
    });
    section.parentNode.removeChild(section);
  }

  // A stat out of its target: over always, under only once its day is over (today can still reach it). Only these
  // are coloured in a summary; a met target or one not judged stays plain (the owner, msg:18550).
  function outOfTarget(stat, running) {
    if (!stat) return false;
    return stat.state === 'over' || (stat.state === 'under' && !running);
  }

  // One metric of a summary: its value, unit and label, red when out of its target, the target in its title.
  function summaryPart(stat, metric, big, running) {
    const m = metricLabel(metric);
    const unit = unitText(stat && stat.unit) || m.unit;
    const known = stat && stat.value !== null && stat.value !== undefined;
    const value = known ? num(stat.value, STAT_DIGITS[stat.unit || '']) : '—';
    const label = big ? m.label.toLowerCase() : m.label;
    const title = stat ? targetText(stat.target, unit) + (outOfTarget(stat, running) ? ' · ' + t('state_' + stat.state) : '') : '';
    return h('span.sum-part' + (outOfTarget(stat, running) ? '.is-out' : ''), { title: title },
      big && KEY_ORDER[0] === metric ? null : h('span.sum-k', { text: label + ' ' }),
      h('span.sum-v' + (known ? '' : '.is-unknown'), { text: value }),
      unit ? h('span.sum-u', { text: ' ' + unit }) : null);
  }

  // A stat with `metrics` and no `metric` is the day's summary in one block: the first two metrics on one large line
  // (`900 kcal · protein 41 g`), the others small under it, coloured only when out of their target.
  function drawSummary(result, comp, ctx, box) {
    const running = ctx.day === ctx.today;
    const parts = comp.metrics.map(function (metric, i) { return summaryPart(pickStat(result, metric), metric, i < 2, running); });
    const sep = function (list) {
      const out = [];
      list.forEach(function (node, i) { if (i) out.push(h('span.sum-sep', { text: ' · ' })); out.push(node); });
      return out;
    };
    append(box, [h('p.sum-main', null, sep(parts.slice(0, 2))), parts.length > 2 ? h('p.sum-rest', null, sep(parts.slice(2))) : null]);
  }

  RENDERERS.stat = function (comp, ctx, box) {
    return ctx.call(comp).then(function (result) {
      if (!comp.metric && Array.isArray(comp.metrics) && comp.metrics.length) {
        drawSummary(result, comp, ctx, box);
        return;
      }
      if (!comp.metric && result && Array.isArray(result.stats)) {
        drawStats(result.stats, comp, box, result.stats_empty);
        return;
      }
      drawStat(pickStat(result, comp.metric) || { value: null, target: null, state: 'unknown', unit: comp.unit || '' }, comp, box);
    });
  };

  function itemsBlock(items) {
    const list = h('ul.rec-items');
    items.forEach(function (item) {
      const name = textOf(item, TEXT_KEYS) || textOf(item, ['product', 'dish']);
      const amount = item.amount !== undefined ? [num(item.amount), item.unit || ''].join(' ').trim() : '';
      const values = item.values && typeof item.values === 'object' ? item.values : null;
      list.appendChild(h('li.rec-item', null,
        h('span.rec-item-name', { text: name }),
        amount ? h('span.rec-item-amount', { text: amount }) : null,
        values ? h('span.rec-item-values', null, totalsLine(values)) : null));
    });
    return list;
  }

  // The totals as `label value unit` spans; `main` keeps only the KBZhU keys when the totals
  // hold any of them (a record's head line), the rest is in its items.
  function totalsLine(totals, main) {
    const out = [];
    let keys = orderedKeys(totals);
    if (main && keys.some(function (k) { return KEY_ORDER.indexOf(k) >= 0; })) keys = keys.filter(function (k) { return KEY_ORDER.indexOf(k) >= 0; });
    keys.forEach(function (key) {
      let v = totals[key];
      if (v !== null && typeof v === 'object') {
        if (!('value' in v)) return;
        v = v.value;
      }
      const m = metricLabel(key);
      out.push(h('span.kv', null, h('span.kv-k', { text: m.label + ' ' }), valueNode(v, m.unit)));
    });
    return out;
  }

  RENDERERS.ledger = function (comp, ctx, box) {
    return ctx.call(comp).then(function (result) {
      const records = rows(result, ['meals', 'records', 'entries', 'items']);
      if (!records.length) { box.appendChild(h('p.empty', { text: t('empty_ledger') })); return; }
      const list = h('ol.ledger');
      const lis = [];
      records.forEach(function (rec) {
        // A record of another day than the chosen one (a month's ledger) shows its day before its time.
        const at = (rec.day && rec.day !== ctx.day ? dayLabel(rec.day, true) + ' ' : '') + timeOf(rec.local_at || rec.time || rec.at);
        const head = [
          h('span.rec-time', { text: at }),
          h('span.rec-text', { text: textOf(rec, TEXT_KEYS), title: textOf(rec, TEXT_KEYS) }),
          rec.totals && typeof rec.totals === 'object' ? h('span.rec-totals', null, totalsLine(rec.totals, true))
            : rec.detail ? h('span.rec-totals', { text: I.text(rec.detail) }) : null,
          itemActions(rec),
        ];
        const items = Array.isArray(rec.items) ? rec.items : [];
        if (items.length) {
          lis.push(h('li.rec', null,
            h('details.rec-details', null, h('summary.rec-head', null, head),
              h('p.rec-items-title', { text: t('ledger_items') }), itemsBlock(items))));
        } else {
          lis.push(h('li.rec', null, h('div.rec-head', null, head)));
        }
      });
      box.appendChild(fold(list, lis, 3, true));
      const totals = result && !Array.isArray(result) && result.totals && typeof result.totals === 'object' ? result.totals : null;
      if (totals) {
        const flat = {};
        Object.keys(totals).forEach(function (k) {
          const v = totals[k];
          flat[k] = v && typeof v === 'object' && 'value' in v ? v.value : v;
        });
        box.appendChild(h('p.ledger-total', null, totalsLine(flat)));
      }
    });
  };

  function dayRows(result) {
    return rows(result, ['days', 'rows', 'series', 'points']);
  }

  // The keys shown: the view's, else the order the tool answers in `metrics` (an object's keys lose their
  // order on the way), else the first row's keys.
  function metricsOf(comp, days, result) {
    if (Array.isArray(comp.metrics) && comp.metrics.length) return comp.metrics;
    if (result && Array.isArray(result.metrics) && result.metrics.length) return result.metrics;
    if (comp.metric) return [comp.metric];
    const first = days[0] || {};
    const source = first.totals && typeof first.totals === 'object' ? first.totals : first;
    return Object.keys(source).filter(function (k) { return k !== 'day' && (source[k] === null || typeof source[k] !== 'object'); });
  }

  // A row's value of `metric`: at the row or in its `totals` (C12: the keys of each row's
  // `totals`); a `{value}` or `{sum}` object gives that number.
  function cellValue(row, metric) {
    let v = row[metric];
    if (v === undefined && row.totals && typeof row.totals === 'object') v = row.totals[metric];
    if (v === undefined && row.values) v = row.values[metric];
    if (v && typeof v === 'object') {
      if ('value' in v) return v.value;
      if ('sum' in v) return v.sum;
    }
    return v;
  }

  // A cell's mark by the goal state the plugin put beside the numbers (C12 `matrix`): a row's
  // `states` and the answer's `sums_states`, `{<metric>: met|under|over}`. `met` is green, `under` and
  // `over` red; a cell without a state (no goal) stays plain, and `under` of a line still running
  // (today, or a period that holds today) is not marked, since the day can still reach its goal.
  function goalCell(states, metric, running) {
    const state = states && typeof states === 'object' ? states[metric] : null;
    if (state === 'met') return { class: 'goal-met', title: t('state_met') };
    if (state === 'over') return { class: 'goal-missed', title: t('state_over') };
    if (state === 'under' && !running) return { class: 'goal-missed', title: t('state_under') };
    return null;
  }

  // The words of a goal `{min?, max?}` as the stat says them: a range, a minimum or a maximum.
  function goalWords(goal) {
    const min = goal && goal.min !== null && goal.min !== undefined ? num(goal.min) : null;
    const max = goal && goal.max !== null && goal.max !== undefined ? num(goal.max) : null;
    if (min !== null && max !== null) return t('target_range', { a: min, b: max });
    if (min !== null) return t('target_min', { a: min });
    if (max !== null) return t('target_max', { b: max });
    return '';
  }

  // The footer lines of a `matrix` (C12): `sums` and `averages`, each with its goal states
  // (`<line>_states`), and for the averages the days each covers (`averages_days`) and the goal it
  // was judged against (`averages_goals`, `{min?, max?, days}`). When the plugin left a running today
  // out of them (`totals_without_today`) the lines are "Total without today" and "Average without
  // today"; their days are finished, so the averages' `under` is red, while the sums' `under` of a
  // period holding today is not (a week goal can still be reached).
  function matrixFoot(result, metrics, holdsToday) {
    const past = !!(result && result.totals_without_today);
    const foot = h('tfoot');
    [['sums', 'matrix_sum'], ['averages', 'matrix_avg']].forEach(function (pair) {
      const key = pair[0];
      const line = result && result[key];
      if (!line || typeof line !== 'object' || Array.isArray(line)) return;
      const states = result[key + '_states'];
      const days = result[key + '_days'] || {};
      const goals = result[key + '_goals'] || {};
      const running = key === 'sums' ? holdsToday : holdsToday && !past;
      const label = past ? pair[1] + '_past' : pair[1];
      foot.appendChild(h('tr', { class: 'matrix-' + key },
        h('th', { scope: 'row', title: t(label + '_d') }, t(label)),
        metrics.map(function (m) {
          const attrs = goalCell(states, m, running) || {};
          const notes = [];
          if (attrs.title) notes.push(attrs.title);
          if (key === 'averages' && days[m] !== undefined) notes.push(t(past ? 'matrix_avg_days_past' : 'matrix_avg_days', { n: days[m] }));
          const goal = goals[m];
          if (key === 'averages' && goal && typeof goal === 'object' && goalWords(goal)) {
            notes.push(t('matrix_avg_goal', { g: goalWords(goal), n: goal.days === undefined ? '' : goal.days }));
          }
          if (notes.length) attrs.title = notes.join(' · ');
          return h('td', attrs, valueNode(cellValue(line, m)));
        })));
    });
    return foot;
  }

  // The columns a table shows until the owner asks for the rest ("In detail", the owner, msg:18550): the first two
  // keys of the view's own `metrics` (energy and protein); without them the first two columns that hold a number
  // other than 0, and the last column when it is the total of the others in every row (a money table's total). So a
  // table fits a phone's width without a sideways scroll.
  const MAIN_COLUMNS = 2;
  function mainColumns(comp, metrics, days, result) {
    if (metrics.length <= MAIN_COLUMNS + 1) return metrics;
    if (Array.isArray(comp.metrics) && comp.metrics.length) return metrics.slice(0, MAIN_COLUMNS);
    const sums = result && result.sums && typeof result.sums === 'object' ? result.sums : null;
    const filled = function (m) {
      if (sums && Number(cellValue(sums, m))) return true;
      return days.some(function (row) { const v = Number(cellValue(row, m)); return Number.isFinite(v) && v !== 0; });
    };
    const last = metrics[metrics.length - 1];
    const sumOf = function (row) {
      let sum = 0;
      metrics.forEach(function (m) { if (m !== last) sum += Number(cellValue(row, m)) || 0; });
      return sum;
    };
    const total = !(Array.isArray(comp.metrics) && comp.metrics.length) && days.every(function (row) {
      return Math.abs((Number(cellValue(row, last)) || 0) - sumOf(row)) < 0.5;
    }) ? last : null;
    const main = metrics.filter(function (m) { return m !== total && filled(m); }).slice(0, MAIN_COLUMNS);
    if (!main.length) main.push(metrics[0]);
    if (total) main.push(total);
    return metrics.filter(function (m) { return main.indexOf(m) >= 0; });
  }

  // Whether a table's rows are months (a row's `month` is `YYYY-MM`): its first column is "Month", not "Day".
  function rowsAreMonths(days) {
    return days.every(function (row) { return /^\d{4}-\d{2}$/.test(String(row.month || '')); });
  }

  RENDERERS.matrix = function (comp, ctx, box) {
    return ctx.call(comp).then(function (result) {
      const days = dayRows(result);
      if (!days.length) { box.appendChild(h('p.empty', { text: t('series_none') })); return; }
      const all = metricsOf(comp, days, result);
      const main = mainColumns(comp, all, days, result);
      const holdsToday = days.some(function (row) { return row.day === ctx.today; });
      const wrap = h('div.table-wrap');
      const draw = function (metrics) {
        clear(wrap);
        wrap.appendChild(matrixTable(ctx, result, days, metrics, holdsToday));
      };
      draw(main);
      box.appendChild(wrap);
      if (main.length < all.length) {
        const more = h('button.linkish.fold.matrix-more', { type: 'button', 'aria-expanded': 'false', text: t('matrix_more') });
        more.addEventListener('click', function () {
          const open = more.getAttribute('aria-expanded') !== 'true';
          more.setAttribute('aria-expanded', open ? 'true' : 'false');
          more.textContent = open ? t('matrix_less') : t('matrix_more');
          draw(open ? all : main);
        });
        box.appendChild(more);
      }
    });
  };

  function matrixTable(ctx, result, days, metrics, holdsToday) {
    const head = h('tr', null, h('th', { scope: 'col', text: t(rowsAreMonths(days) ? 'matrix_month' : 'matrix_day') }), metrics.map(function (m) {
      const l = metricLabel(m);
      return h('th', { scope: 'col' }, l.label, l.unit ? h('span.unit', { text: ' ' + l.unit }) : null);
    }));
    const body = h('tbody');
    days.forEach(function (row) {
      const today = row.day === ctx.today;
      const picked = !!ctx.selectDay && row.day === ctx.day;
      // A day of the table is a way to the day: the page's other blocks show it (the day bar's day).
      const label = ctx.selectDay && /^\d{4}-\d{2}-\d{2}$/.test(String(row.day))
        ? h('button.linkish.matrix-pick', { type: 'button', 'aria-pressed': picked ? 'true' : 'false', title: t('matrix_pick_day', { d: dayLabel(row.day) }), onclick: function () { ctx.selectDay(row.day); } }, dayLabel(row.day, true))
        : dayLabel(row.day, true);
      body.appendChild(h('tr', { class: (today ? 'is-today' : '') + (picked ? ' is-picked' : '') },
        h('th', { scope: 'row' }, label, today ? h('span.today-mark', { text: ' ' + t('today_mark') }) : null),
        metrics.map(function (m) { return h('td', goalCell(row.states, m, today), valueNode(cellValue(row, m))); })));
    });
    const foot = matrixFoot(result, metrics, holdsToday);
    return h('table.matrix', null, h('thead', null, head), body, foot);
  }

  RENDERERS.series = function (comp, ctx, box) {
    return ctx.call(comp).then(function (result) {
      const days = dayRows(result);
      if (!days.length) { box.appendChild(h('p.empty', { text: t('series_none') })); return; }
      const grid = h('div.series-grid');
      box.appendChild(grid);
      metricsOf(comp, days, result).forEach(function (metric) {
        const l = metricLabel(metric);
        const values = days.map(function (row) { const v = cellValue(row, metric); return v === null || v === undefined ? null : Number(v); });
        const known = values.filter(function (v) { return v !== null && Number.isFinite(v); });
        const max = known.length ? Math.max.apply(null, known.concat([0])) : 0;
        // A measure whose changes are small next to its size (a weight) gives the `floor` its bars start from
        // (ADR-0165); without one they start from 0.
        const floor = result && !Array.isArray(result) && Number.isFinite(Number(result.floor)) && result.floor !== null
          && Number(result.floor) < max ? Number(result.floor) : 0;
        const width = 300;
        const height = 48;
        const step = width / days.length;
        const svg = s('svg', { viewBox: '0 0 ' + width + ' ' + (height + 2), class: 'series-chart', role: 'img', 'aria-label': l.label, preserveAspectRatio: 'none' });
        values.forEach(function (v, i) {
          if (v === null || !Number.isFinite(v)) {
            svg.appendChild(s('rect', { x: (i * step + step * 0.2).toFixed(2), y: height - 2, width: (step * 0.6).toFixed(2), height: 2, class: 'series-unknown' }));
            return;
          }
          const bh = max > floor ? (Math.max(0, v - floor) / (max - floor)) * height : 0;
          const rect = s('rect', { x: (i * step + step * 0.15).toFixed(2), y: (height - bh).toFixed(2), width: (step * 0.7).toFixed(2), height: bh.toFixed(2), class: days[i].day === ctx.today ? 'series-bar is-today' : 'series-bar' });
          const title = s('title', {});
          title.textContent = dayLabel(days[i].day, true) + ': ' + num(v);
          rect.appendChild(title);
          svg.appendChild(rect);
        });
        svg.appendChild(s('line', { x1: 0, y1: height + 1, x2: width, y2: height + 1, class: 'series-axis' }));
        grid.appendChild(h('figure.series', null,
          h('figcaption.series-title', null, l.label, l.unit ? h('span.unit', { text: ' ' + l.unit }) : null,
            known.length ? h('span.series-max', { text: ' (max ' + num(max) + ')' }) : null,
            floor ? h('span.series-floor', { text: ' ' + t('series_from', { v: num(floor) }) }) : null),
          svg,
          h('p.series-range', null, h('span', { text: dayLabel(days[0].day, true) }), h('span', { text: dayLabel(days[days.length - 1].day, true) }))));
      });
    });
  };

  RENDERERS.list = function (comp, ctx, box) {
    return ctx.call(comp).then(function (result) {
      const items = rows(result, LIST_KEYS);
      if (!items.length) { box.appendChild(h('p.empty', { text: t('empty_list') })); return; }
      const list = h('ul.plain-list');
      items.forEach(function (item) {
        if (typeof item !== 'object' || item === null) { list.appendChild(h('li', { text: String(item) })); return; }
        const time = timeOf(item.local_at || item.time || item.at);
        const when = time || (item.day ? dayLabel(item.day, true) : '');
        // An item's `share` (0 to 1, such as a category's part of the month) is drawn as a bar under it.
        const share = typeof item.share === 'number' && Number.isFinite(item.share) ? Math.max(0, Math.min(1, item.share)) : null;
        let bar = null;
        if (share !== null) {
          const fill = h('span.li-bar-fill');
          fill.style.width = (share * 100).toFixed(1) + '%';
          bar = h('span.li-bar', { 'aria-hidden': 'true' }, fill);
        }
        list.appendChild(h('li', { class: share !== null ? 'has-bar' : '' },
          when ? h('span.li-time', { text: when }) : null,
          h('span.li-text', { text: textOf(item, TEXT_KEYS) }),
          item.detail || item.summary ? h('span.li-detail', { text: I.text(item.detail || item.summary) }) : null,
          itemActions(item),
          bar));
      });
      box.appendChild(list);
    });
  };

  // A list of questions with their options; an answer is one call of the component's write tool.
  // A pressed answer turns green at once, before the call returns (the owner, msg:15313: an
  // answer that files many workouts took 5 to 8 s), and leaves the list once the plugin took it.
  // A question the plugin no longer has open (`conflict`: answered first in Telegram or by an
  // agent; `not_found`: gone) leaves the same way with a quiet line, never as an error. A failed
  // answer turns back to an open question and says so in the interface's words, not in the
  // plugin's. `onGone(entry)` hears each question that left; when the last one leaves, the list
  // gives way to the "no questions" line.
  const WAITING_GREEN_MS = 1200;
  const WAITING_FADE_MS = 400;
  const WAITING_CLOSED = ['conflict', 'not_found'];
  function waitingList(entries, answer, onGone) {
    const list = h('ul.waiting');
    // Green for WAITING_GREEN_MS from the press (the time the call took counts), then it fades.
    function leave(li, entry, pressed) {
      const left = Math.max(0, WAITING_GREEN_MS - (window.performance.now() - pressed));
      window.setTimeout(function () {
        li.classList.add('is-leaving');
        window.setTimeout(function () {
          if (li.parentNode) li.parentNode.removeChild(li);
          if (!list.firstChild && list.parentNode) list.parentNode.replaceChild(h('p.empty', { text: t('home_waiting_none') }), list);
          if (onGone) onGone(entry);
        }, WAITING_FADE_MS);
      }, left);
    }
    entries.forEach(function (entry) {
      const li = h('li.q', { 'data-plugin': entry.plugin || '' });
      const mark = h('span.q-mark', { 'aria-hidden': 'true', text: '?' });
      const opts = h('div.opts');
      const note = h('p.q-note', { role: 'status' });
      (entry.options || []).forEach(function (option) {
        opts.appendChild(h('button.btn.btn-answer', {
          type: 'button',
          text: option,
          onclick: function () {
            const pressed = window.performance.now();
            const buttons = opts.querySelectorAll('button');
            buttons.forEach(function (b) { b.disabled = true; b.hidden = true; });
            li.classList.add('is-answered');
            mark.textContent = '\u2713';
            note.textContent = t('home_answered', { a: option });
            answer(entry, option).then(function () {
              clear(opts);
              leave(li, entry, pressed);
            }, function (err) {
              if (err && WAITING_CLOSED.indexOf(err.code) >= 0) {
                clear(opts);
                note.textContent = t('home_answered_before');
                leave(li, entry, pressed);
                return;
              }
              li.classList.remove('is-answered');
              mark.textContent = '?';
              buttons.forEach(function (b) { b.disabled = false; b.hidden = false; });
              note.textContent = t(err && err.code === 'network' ? 'home_answer_offline' : 'home_answer_failed');
            });
          },
        }));
      });
      append(li, [
        mark,
        h('p.q-text', { text: entry.question }),
        itemActions(entry),
        timeOf(entry.created_local) ? h('p.q-meta', { text: t('asked_at', { t: timeOf(entry.created_local) }) }) : null,
        opts,
        note,
      ]);
      list.appendChild(li);
    });
    return list;
  }

  RENDERERS.waiting = function (comp, ctx, box) {
    return ctx.call(comp).then(function (result) {
      const entries = rows(result, ['waiting', 'questions', 'open', 'items']);
      if (!entries.length) { box.appendChild(h('p.empty', { text: t('home_waiting_none') })); return; }
      box.appendChild(waitingList(entries, function (entry, option) {
        return ctx.callTool(comp.plugin || ctx.plugin, comp.write_tool || comp.tool, { answer: { id: entry.id, option: option } });
      }));
    });
  };

  function fieldId() { return 'f-' + Math.random().toString(36).slice(2); }

  function fieldInput(field, value) {
    const type = field.type || 'text';
    const id = fieldId();
    let input;
    if (type === 'bool') {
      input = h('input', { type: 'checkbox', id: id, checked: value === true || value === 'true' });
    } else if (type === 'enum' && Array.isArray(field.options)) {
      // A value is shown by its label in the interface's language when the plugin gives one (remark 7).
      const labels = Array.isArray(field.option_labels) ? field.option_labels : [];
      input = h('select', { id: id }, field.options.map(function (o, i) { return h('option', { value: o, text: labels[i] || o }); }));
      input.value = value === undefined || value === null ? '' : String(value);
    } else {
      const kind = { int: 'number', decimal: 'number', number: 'number', time: 'time', date: 'date' }[type] || 'text';
      input = h('input', { type: kind, id: id, value: value === undefined || value === null ? '' : String(value) });
      if (type === 'decimal' || type === 'number') input.step = 'any';
      if (type === 'int') input.step = '1';
      if (type === 'range') input.placeholder = '1800-2200';
    }
    return input;
  }

  function inputValue(input, type) {
    if (input.type === 'checkbox') return input.checked;
    if ((type === 'int' || type === 'decimal' || type === 'number') && input.value !== '') return Number(input.value);
    return input.value;
  }

  RENDERERS.form = function (comp, ctx, box) {
    const tool = comp.write_tool || comp.tool;
    const status = h('p.form-status', { role: 'status' });
    const fields = Array.isArray(comp.fields) ? comp.fields : null;
    const inputs = [];
    const form = h('form.form', { novalidate: true });
    if (fields) {
      fields.forEach(function (f) {
        const input = fieldInput(f, f.default !== undefined && ctx.substitute ? ctx.substitute(f.default) : f.default);
        inputs.push([f, input]);
        form.appendChild(h('div.field', null, h('label.field-label', { for: input.id, text: I.text(f.label) || f.key }), input));
      });
    } else {
      const area = h('textarea.json', { rows: '4', id: 'f-' + comp.id, spellcheck: 'false' });
      area.value = JSON.stringify(comp.args || {}, null, 1);
      inputs.push([null, area]);
      form.appendChild(h('div.field', null, h('label.field-label', { for: area.id, text: t('form_args') }), area));
    }
    form.appendChild(h('div.form-actions', null, h('button.btn.btn-primary', { type: 'submit', text: t('form_save') }), status));
    form.addEventListener('submit', function (ev) {
      ev.preventDefault();
      let args = {};
      if (fields) {
        // The view's `args` with each field's value over them; an empty field is left out (C12 `Component.fields`).
        args = Object.assign({}, comp.args || {});
        inputs.forEach(function (pair) {
          const value = inputValue(pair[1], pair[0].type);
          if (value === '') delete args[pair[0].key]; else args[pair[0].key] = value;
        });
      } else {
        try { args = JSON.parse(inputs[0][1].value || '{}'); } catch (e) { args = null; }
        if (!args || typeof args !== 'object' || Array.isArray(args)) { status.textContent = t('form_bad_json'); return; }
      }
      status.textContent = t('loading');
      ctx.callTool(comp.plugin || ctx.plugin, tool, ctx.substitute(args)).then(function () {
        status.textContent = t('form_saved');
        ctx.refresh();
      }, function (err) { status.textContent = t('component_failed', { m: err.message }); });
    });
    box.appendChild(form);
  };

  // A grid of compact cards (C12 `CardItem`, ADR-0130 section 13), one per item in the answer's order: the face shows
  // what a glance needs (the logo letter, the status chip, the progress bar, the badges of what is missing, the due
  // date); a tap opens the steps with their links, the checklist and the facts under it. The archived items wait in a
  // folded archive after the grid. The client draws only what the item says: it ranks, counts and judges nothing.
  const TONES = ['good', 'warn', 'bad', 'neutral'];
  function toneOf(value) { return TONES.indexOf(value) >= 0 ? value : 'neutral'; }

  function cardLabel(label, cls) {
    if (!label || typeof label !== 'object' || !label.text) return null;
    return h('span.' + cls + '.tone-' + toneOf(label.tone), { text: I.text(label.text) });
  }

  // A stable hue of the logo square from the title, so a card is found again by its colour.
  function hueOf(text) {
    let n = 0;
    for (let i = 0; i < text.length; i++) n = (n * 31 + text.charCodeAt(i)) % 360;
    return n;
  }

  function safeUrl(url) { return typeof url === 'string' && url.startsWith('https://') ? url : null; }

  function cardIcon(name) {
    // Inline marks drawn with the text colour: a clock for the due date, an arrow for a link out.
    const svg = s('svg', { viewBox: '0 0 16 16', width: 14, height: 14, 'aria-hidden': 'true', class: 'card-icon' });
    if (name === 'clock') {
      svg.appendChild(s('circle', { cx: 8, cy: 8, r: 6.25, fill: 'none', stroke: 'currentColor', 'stroke-width': 1.5 }));
      svg.appendChild(s('path', { d: 'M8 4.5V8l2.5 1.5', fill: 'none', stroke: 'currentColor', 'stroke-width': 1.5, 'stroke-linecap': 'round' }));
    } else {
      svg.appendChild(s('path', { d: 'M6 3h7v7M13 3L5.5 10.5M11 13H3V5', fill: 'none', stroke: 'currentColor', 'stroke-width': 1.5, 'stroke-linecap': 'round', 'stroke-linejoin': 'round' }));
    }
    return svg;
  }

  function cardFace(item, title) {
    const mark = h('span.card-mark', { 'aria-hidden': 'true', text: (item.mark ? I.text(item.mark) : title.charAt(0)).slice(0, 2).toUpperCase() });
    mark.style.setProperty('--hue', String(hueOf(title)));
    let progress = null;
    const p = item.progress;
    if (p && typeof p === 'object' && Number(p.max) > 0 && Number.isFinite(Number(p.value))) {
      const share = Math.max(0, Math.min(1, Number(p.value) / Number(p.max)));
      const fill = h('span.card-bar-fill');
      fill.style.width = (share * 100).toFixed(1) + '%';
      progress = h('span.card-progress' + (share >= 1 ? '.is-full' : ''), { title: t('cards_progress', { v: num(p.value, 0), m: num(p.max, 0) }) },
        h('span.card-bar', { 'aria-hidden': 'true' }, fill),
        h('span.card-ratio', { text: num(p.value, 0) + '/' + num(p.max, 0) }));
    }
    const badges = Array.isArray(item.badges) ? item.badges.map(function (b) { return cardLabel(b, 'card-badge'); }).filter(Boolean) : [];
    const due = item.due && item.due.text ? h('span.card-due.tone-' + toneOf(item.due.tone), null, cardIcon('clock'), h('span', { text: I.text(item.due.text) })) : null;
    return [
      h('span.card-top', null, mark, h('span.card-title', { text: title }), cardLabel(item.chip, 'card-chip')),
      progress,
      badges.length || due ? h('span.card-tags', null, due, badges) : null,
    ];
  }

  function cardMore(item) {
    const parts = [];
    const steps = Array.isArray(item.steps) ? item.steps.filter(function (st) { return st && st.text; }) : [];
    if (steps.length) {
      parts.push(h('div.card-sec.card-steps', null, h('h3.card-h', { text: t('cards_steps') }), h('ol', null, steps.map(function (st) {
        const url = safeUrl(st.url);
        return h('li.tone-' + toneOf(st.tone), null, h('span.card-step-text', { text: I.text(st.text) }),
          url ? h('a.card-go', { href: url, target: '_blank', rel: 'noopener noreferrer', title: url }, h('span', { text: t('cards_go') }), cardIcon('out')) : null);
      }))));
    }
    const checks = Array.isArray(item.checks) ? item.checks.filter(function (c) { return c && c.text; }) : [];
    if (checks.length) {
      parts.push(h('div.card-sec.card-checks', null, h('h3.card-h', { text: t('cards_checks') }), h('ul', null, checks.map(function (c) {
        const state = c.done === true ? 'yes' : c.done === false ? 'no' : 'unknown';
        return h('li.check-' + state, null,
          h('span.check-mark', { 'aria-hidden': 'true', text: state === 'yes' ? '✓' : state === 'no' ? '✕' : '?' }),
          h('span.sr', { text: t('cards_check_' + state) + ': ' }),
          h('span', { text: I.text(c.text) }));
      }))));
    }
    const facts = Array.isArray(item.facts) ? item.facts.filter(function (f) { return f && f.label && f.value; }) : [];
    const url = safeUrl(item.url);
    if (facts.length || url || typeof item.copy === 'string') {
      parts.push(h('div.card-sec.card-facts', null,
        facts.length ? h('dl', null, facts.map(function (f) { return [h('dt', { text: I.text(f.label) }), h('dd', { text: I.text(f.value) })]; })) : null,
        url || typeof item.copy === 'string' ? h('p.card-links', null,
          url ? h('a.card-go.card-open', { href: url, target: '_blank', rel: 'noopener noreferrer' }, h('span', { text: t('item_open') }), cardIcon('out')) : null,
          typeof item.copy === 'string' ? copyButton(item.copy) : null) : null));
    }
    return parts;
  }

  let cardSeq = 0;
  function card(item) {
    if (!item || typeof item !== 'object') return null;
    const title = textOf(item, ['title', 'name', 'text']) || '—';
    const more = cardMore(item);
    const id = 'card-' + (++cardSeq);
    const face = cardFace(item, title);
    const cls = 'li.card' + (item.urgent === true ? '.is-urgent' : '') + (item.archived === true ? '.is-archived' : '');
    if (!more.length) return h(cls, null, h('div.card-face', null, face));
    const body = h('div.card-more', { id: id }, more);
    body.hidden = true;
    const button = h('button.card-face', { type: 'button', 'aria-expanded': 'false', 'aria-controls': id }, face);
    const li = h(cls + '.has-more', null, button, body);
    button.addEventListener('click', function () {
      const open = button.getAttribute('aria-expanded') !== 'true';
      button.setAttribute('aria-expanded', open ? 'true' : 'false');
      body.hidden = !open;
      li.classList.toggle('is-open', open);
    });
    return li;
  }

  RENDERERS.cards = function (comp, ctx, box) {
    return ctx.call(comp).then(function (result) {
      const items = rows(result, LIST_KEYS).filter(function (item) { return item && typeof item === 'object'; });
      const live = items.filter(function (item) { return item.archived !== true; });
      const archived = items.filter(function (item) { return item.archived === true; });
      if (!items.length) { box.appendChild(h('p.empty', { text: t('empty_list') })); return; }
      if (live.length) box.appendChild(h('ul.cards', null, live.map(card)));
      if (archived.length) {
        const grid = h('ul.cards.cards-archive', { id: 'c-' + comp.id + '-archive' }, archived.map(card));
        grid.hidden = true;
        const toggle = h('button.linkish.cards-archive-toggle', { type: 'button', 'aria-expanded': 'false', 'aria-controls': grid.id, text: t('cards_archive', { n: archived.length }) });
        toggle.addEventListener('click', function () {
          const open = toggle.getAttribute('aria-expanded') !== 'true';
          toggle.setAttribute('aria-expanded', open ? 'true' : 'false');
          grid.hidden = !open;
        });
        box.appendChild(h('div.cards-archive-box', null, toggle, grid));
      }
    });
  };

  RENDERERS.catalogue = function (comp, ctx, box) {
    const results = h('ul.catalogue');
    const status = h('p.form-status', { role: 'status' });
    const query = h('input', { type: 'search', id: 'q-' + comp.id, placeholder: t('catalogue_query') });
    const form = h('form.catalogue-search', { role: 'search' },
      h('label.sr', { for: query.id, text: t('catalogue_query') }), query,
      h('button.btn', { type: 'submit', text: t('catalogue_search') }));
    // A plugin's `hint` (in the asked language) says what to do, such as how to add a new entry.
    function show(items, result) {
      clear(results);
      const hint = result && !Array.isArray(result) && typeof result.hint === 'string' ? result.hint : '';
      if (!items.length) { status.textContent = hint || t('catalogue_none'); return; }
      status.textContent = hint;
      items.forEach(function (entry) {
        const li = h('li.cat-entry');
        // A field's label and its choices come from the entry's `labels` and `choices` objects when the plugin
        // gives them (in the asked language, ADR-0147 section 9), else from its key.
        const labelOf = function (k) {
          return entry.labels && typeof entry.labels[k] === 'string' ? { label: entry.labels[k], unit: '' } : metricLabel(k);
        };
        const choicesOf = function (k) {
          const list = entry.choices && Array.isArray(entry.choices[k]) ? entry.choices[k] : null;
          return list ? list.map(function (c) { return c && typeof c === 'object' ? { value: String(c.value), label: I.text(c.label || c.value) } : { value: String(c), label: String(c) }; }) : null;
        };
        const shown = function (k) {
          if (entry[k] === true) return '✓';
          const choices = choicesOf(k);
          const pick = choices ? choices.find(function (c) { return c.value === String(entry[k]); }) : null;
          return pick ? pick.label : String(entry[k]);
        };
        // The fields in the entry's `order` when it gives one, else all its plain values.
        const fieldKeys = function () {
          const keys = Array.isArray(entry.order) ? entry.order.filter(function (k) { return Object.prototype.hasOwnProperty.call(entry, k); }) : Object.keys(entry);
          return keys.filter(function (k) { return entry[k] === null || typeof entry[k] !== 'object'; });
        };
        const view = function () {
          clear(li);
          const scalars = fieldKeys();
          append(li, [
            h('p.cat-name', { text: textOf(entry, ['name', 'title', 'text']) }),
            h('p.cat-meta', null, scalars.filter(function (k) { return ['name', 'title', 'text', 'id'].indexOf(k) < 0 && entry[k] !== false; }).slice(0, 8).map(function (k) {
              const m = labelOf(k);
              return h('span.kv', null, h('span.kv-k', { text: m.label + ' ' }), typeof entry[k] === 'number' || entry[k] === null ? valueNode(entry[k], m.unit) : h('span.value', { text: shown(k) }));
            })),
            comp.write_tool ? h('button.btn.btn-small', { type: 'button', text: t('catalogue_edit'), onclick: edit }) : null,
          ]);
        };
        const edit = function () {
          clear(li);
          const keys = fieldKeys().filter(function (k) { return k !== 'id'; });
          const inputs = keys.map(function (k) {
            const choices = choicesOf(k);
            const input = choices
              ? fieldInput({ type: 'enum', options: choices.map(function (c) { return c.value; }), option_labels: choices.map(function (c) { return c.label; }) }, entry[k])
              : fieldInput({ type: typeof entry[k] === 'number' ? 'decimal' : typeof entry[k] === 'boolean' ? 'bool' : 'text' }, entry[k]);
            return [k, input];
          });
          const note = h('p.form-status', { role: 'status' });
          const form2 = h('form.form.cat-edit', null, inputs.map(function (pair) {
            return h('div.field', null, h('label.field-label', { for: pair[1].id, text: labelOf(pair[0]).label }), pair[1]);
          }), h('div.form-actions', null,
            h('button.btn.btn-primary', { type: 'submit', text: t('catalogue_save') }),
            h('button.btn', { type: 'button', text: t('catalogue_cancel'), onclick: view }), note));
          form2.addEventListener('submit', function (ev) {
            ev.preventDefault();
            const changed = Object.assign({}, entry);
            inputs.forEach(function (pair) {
              const v = inputValue(pair[1], typeof entry[pair[0]] === 'number' ? 'decimal' : 'text');
              changed[pair[0]] = v === '' && entry[pair[0]] === null ? null : v;
            });
            // The labels and choices are the plugin's words for the form, not the entry's data.
            delete changed.labels;
            delete changed.choices;
            delete changed.order;
            ctx.callTool(comp.plugin || ctx.plugin, comp.write_tool, changed).then(function (saved) {
              // A plugin may answer the saved entry (with its new id); else the form's values stand.
              const fresh = saved && typeof saved === 'object' && saved.saved && typeof saved.saved === 'object' ? saved.saved : changed;
              Object.assign(entry, fresh);
              view();
            }, function (err) { note.textContent = t('component_failed', { m: err.message }); });
          });
          li.appendChild(form2);
        };
        view();
        results.appendChild(li);
      });
    }
    form.addEventListener('submit', function (ev) {
      ev.preventDefault();
      status.textContent = t('loading');
      ctx.call(comp, { query: query.value }).then(function (result) { show(rows(result, LIST_KEYS), result); },
        function (err) { status.textContent = t('component_failed', { m: err.message }); });
    });
    append(box, [form, status, results]);
    // On a plugin's settings page the catalogue lists everything at once (ADR-0147 section 9).
    if (ctx.listOnOpen) {
      ctx.call(comp, { query: '' }).then(function (result) { show(rows(result, LIST_KEYS), result); },
        function (err) { status.textContent = t('component_failed', { m: err.message }); });
    }
    return null;
  };

  // The longest value of a `text` and a `text_long` setting (C12 `SettingType`).
  const TEXT_MAX = 200;
  const TEXT_LONG_MAX = 4000;

  // The plugin's settings (SettingEntry list of the host): each saved on its own, to the plugin's
  // settings or to `ctx.path` (the core's own, ADR-0139).
  function settingsForm(plugin, entries, ctx) {
    const path = ctx.path || '/api/plugins/' + encodeURIComponent(plugin) + '/settings';
    if (!entries.length) return h('p.empty', { text: t('settings_none') });
    const list = h('div.settings-list');
    entries.forEach(function (entry) {
      // An enum with one value is no choice: it is not shown until a plugin offers a second (remark 7, 30.11).
      if (entry.type === 'enum' && Array.isArray(entry.options) && entry.options.length < 2) return;
      let input;
      let input2 = null;
      if (entry.type === 'range') {
        const parts = String(entry.value || '').split('-');
        input = fieldInput({ type: 'decimal' }, parts[0] || '');
        input2 = fieldInput({ type: 'decimal' }, parts[1] || '');
        input.setAttribute('aria-label', I.text(entry.label) + ' min');
        input2.setAttribute('aria-label', I.text(entry.label) + ' max');
      } else if (entry.type === 'text_long') {
        input = h('textarea.setting-long', { id: fieldId(), rows: 6, maxlength: TEXT_LONG_MAX, value: entry.value === null || entry.value === undefined ? '' : String(entry.value) });
      } else {
        input = fieldInput(entry, entry.type === 'bool' ? entry.value === 'true' : entry.value);
        if (entry.type === 'text') { input.setAttribute('maxlength', TEXT_MAX); input.classList.add('setting-text'); }
      }
      const note = h('span.form-status', { role: 'status' });
      const save = h('button.btn.btn-small', {
        type: 'button',
        text: t('settings_save'),
        onclick: function () {
          let value;
          if (entry.type === 'range') value = input.value + '-' + input2.value;
          else if (entry.type === 'bool') value = input.checked ? 'true' : 'false';
          else value = String(input.value);
          const body = { key: entry.key, value: value };
          if (entry.dated) body.valid_from = ctx.today;
          note.textContent = t('loading');
          ctx.api('POST', path, body).then(function () {
            note.textContent = t('settings_saved');
          }, function (err) { note.textContent = t('component_failed', { m: err.message }); });
        },
      });
      list.appendChild(h('div.field.setting', null,
        h('label.field-label', { for: input.id }, I.text(entry.label) || entry.key, entry.unit && I.text(entry.label).indexOf(unitText(entry.unit)) < 0 ? h('span.unit', { text: ', ' + unitText(entry.unit) }) : null),
        h('div.setting-row', null, input, input2 ? h('span.range-dash', { text: '–' }) : null, input2, save, note),
        entry.dated && entry.valid_from ? h('p.small.muted', { text: t('settings_from', { d: dayLabel(entry.valid_from) }) }) : null));
    });
    return list;
  }

  // A plugin's settings have one place, Settings → Plugins → <plugin> (ADR-0130 section 10): a view's `settings`
  // component is a link there and draws no second form. A tab's own one is the gear in the page's head instead.
  RENDERERS.settings = function (comp, ctx, box) {
    const plugin = comp.plugin || ctx.plugin;
    box.appendChild(h('p', null, h('a.gear-link', { href: '#/settings/plugins/' + encodeURIComponent(plugin), text: '⚙ ' + t('settings_open', { p: ctx.pluginTitle(plugin) }) })));
    return null;
  };

  // ---------- the view ----------

  function renderComponent(comp, ctx) {
    const known = Object.prototype.hasOwnProperty.call(RENDERERS, comp.type);
    const box = h('div.comp-body');
    const title = h('h2.comp-title', { id: 'c-' + comp.id + '-t' });
    const section = h('section.comp.comp-' + (known ? comp.type : 'unknown'), { id: 'c-' + comp.id, 'aria-labelledby': 'c-' + comp.id + '-t' }, title, box);
    if (comp.type === 'stat') {
      title.textContent = I.text(comp.title);
      if (!comp.metric && Array.isArray(comp.metrics) && comp.metrics.length) section.classList.add('comp-summary');
    } else {
      // Every block but a stat folds under its title; forms start folded.
      const key = 'paseka.fold.' + (comp.plugin || ctx.plugin) + '.' + comp.id;
      let saved = null;
      try { saved = window.localStorage.getItem(key); } catch (e) { saved = null; }
      // A settings page's form is open (ADR-0147 section 9); a tab's below-the-day blocks start folded.
      const open = saved ? saved === 'open' : ctx.listOnOpen || !folded(comp);
      box.id = 'c-' + comp.id + '-b';
      const toggle = h('button.comp-toggle', { type: 'button', 'aria-expanded': open ? 'true' : 'false', 'aria-controls': box.id, text: I.text(comp.title) });
      box.hidden = !open;
      section.classList.toggle('is-folded', !open);
      toggle.addEventListener('click', function () {
        const now = toggle.getAttribute('aria-expanded') !== 'true';
        toggle.setAttribute('aria-expanded', now ? 'true' : 'false');
        box.hidden = !now;
        section.classList.toggle('is-folded', !now);
        try { window.localStorage.setItem(key, now ? 'open' : 'closed'); } catch (e) { /* private mode */ }
      });
      title.appendChild(toggle);
    }
    if (!known) {
      box.appendChild(h('p.empty', { text: t('component_unknown', { t: comp.type }) }));
      return section;
    }
    let done;
    try { done = RENDERERS[comp.type](comp, ctx, box); } catch (e) { done = Promise.reject(e); }
    if (done && typeof done.then === 'function') {
      section.classList.add('is-loading');
      done.then(function () { section.classList.remove('is-loading'); }, function (err) {
        section.classList.remove('is-loading');
        clear(box);
        if (err && err.code === 'off' && comp.plugin && comp.plugin !== ctx.plugin) {
          box.appendChild(h('p.needs-off', { text: t('needs_off', { p: ctx.pluginTitle(comp.plugin) }) }));
        } else {
          box.appendChild(h('p.comp-error', { text: t('component_failed', { m: err ? err.message : '?' }) }));
        }
      });
    }
    return section;
  }

  // The components shown folded until the owner opens them (each remembered in this browser): the ones below the
  // day's own numbers, so a tab fits one 1440×900 screen (ADR-0130 §8). Besides forms, charts and catalogues, a
  // ledger or list of a period (`days` or `months` in its args, such as the weigh-ins of 90 days) and a table of
  // months; the week's table, asked with `week`, stays open.
  const FOLDED = ['form', 'series', 'catalogue'];
  function folded(comp) {
    if (FOLDED.indexOf(comp.type) >= 0) return true;
    const args = comp.args || {};
    return ['ledger', 'list', 'matrix'].indexOf(comp.type) >= 0 && (args.days !== undefined || args.months !== undefined);
  }

  // Draws `comps` into `into`, one order on every tab (the owner, msg:18550): the day's summary (the stats) in a row,
  // then the open blocks in the view's order (the day's records, its week, the rest) in the first column and the
  // folded ones in the second; on a narrow screen the second column follows the first. A grid of `cards` takes the
  // whole width above the columns.
  function drawComponents(into, comps, ctx) {
    const stats = h('div.stats');
    const wide = h('div.view-wide');
    const first = h('div.view-col.view-col-1');
    const second = h('div.view-col.view-col-2');
    comps.forEach(function (comp) {
      if (comp.type === 'settings' && (comp.plugin || ctx.plugin) === ctx.plugin) return;
      const node = renderComponent(comp, ctx);
      if (comp.type === 'stat') stats.appendChild(node);
      else if (comp.type === 'cards') wide.appendChild(node);
      else (folded(comp) && !ctx.listOnOpen ? second : first).appendChild(node);
    });
    append(into, [
      stats.childNodes.length ? stats : null,
      wide.childNodes.length ? wide : null,
      first.childNodes.length || second.childNodes.length
        ? h('div.view-grid', null, first.childNodes.length ? first : null, second.childNodes.length ? second : null)
        : null,
    ]);
  }

  // The sub-tab open on each plugin's tab in this page's life, and remembered in this browser.
  const openTabs = {};
  function tabKey(ctx) { return 'paseka.subtab.' + ctx.plugin; }

  // Draws `spec` into `root`. A view with `tabs` (C12 1.1.0, ADR-0130 section 13) shows its components without a
  // `tab` first, then the sub-tabs' bar and the open sub-tab's components; a sub-tab is drawn when first opened.
  function renderView(root, spec, ctx) {
    clear(root);
    const comps = spec.components || [];
    const tabs = Array.isArray(spec.tabs) ? spec.tabs.filter(function (tab) { return tab && tab.id; }) : [];
    const ids = tabs.map(function (tab) { return tab.id; });
    if (tabs.length < 2) { drawComponents(root, comps, ctx); return; }
    drawComponents(root, comps.filter(function (comp) { return ids.indexOf(comp.tab) < 0; }), ctx);
    let open = openTabs[ctx.plugin];
    if (!open) { try { open = window.localStorage.getItem(tabKey(ctx)); } catch (e) { open = null; } }
    if (ids.indexOf(open) < 0) open = ids[0];
    const bar = h('div.subtabs', { role: 'tablist', 'aria-label': t('subtabs_label') });
    const buttons = [];
    const panels = [];
    const drawn = {};
    function show(id, focus) {
      openTabs[ctx.plugin] = id;
      try { window.localStorage.setItem(tabKey(ctx), id); } catch (e) { /* private mode */ }
      tabs.forEach(function (tab, k) {
        const on = tab.id === id;
        buttons[k].setAttribute('aria-selected', on ? 'true' : 'false');
        buttons[k].setAttribute('tabindex', on ? '0' : '-1');
        panels[k].hidden = !on;
        if (on && !drawn[tab.id]) {
          drawn[tab.id] = true;
          drawComponents(panels[k], comps.filter(function (comp) { return comp.tab === tab.id; }), ctx);
        }
        if (on && focus) buttons[k].focus();
      });
    }
    tabs.forEach(function (tab, k) {
      const button = h('button.subtab', { type: 'button', role: 'tab', id: 'st-' + tab.id, 'aria-controls': 'sp-' + tab.id, text: I.text(tab.title) });
      button.addEventListener('click', function () { show(tab.id, false); });
      button.addEventListener('keydown', function (ev) {
        const step = ev.key === 'ArrowRight' ? 1 : ev.key === 'ArrowLeft' ? -1 : 0;
        if (!step) return;
        ev.preventDefault();
        show(tabs[(k + step + tabs.length) % tabs.length].id, true);
      });
      buttons.push(button);
      panels.push(h('div.subtab-panel', { role: 'tabpanel', id: 'sp-' + tab.id, 'aria-labelledby': 'st-' + tab.id }));
      bar.appendChild(button);
    });
    append(root, [bar, panels]);
    show(open, false);
  }

  // Whether a spec uses the selected day.
  function usesDay(spec) {
    return JSON.stringify(spec || {}).indexOf('"$day"') >= 0;
  }

  return {
    RENDERERS: RENDERERS,
    h: h,
    clear: clear,
    append: append,
    renderView: renderView,
    fold: fold,
    usesDay: usesDay,
    waitingList: waitingList,
    settingsForm: settingsForm,
    dayLabel: dayLabel,
    timeOf: timeOf,
    num: num,
  };
})();
