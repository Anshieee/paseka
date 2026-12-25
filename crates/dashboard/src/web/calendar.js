// The shared calendar of the dashboard (ADR-0187): the plugins' days (C12 `Days`, the host's `days`) drawn as the
// week matrix, the month grid, the day page's records and the Today tiles. Days are the owner's logical days
// `YYYY-MM-DD`; this file computes dates only, never a plugin's number or judgement: each value, total and state is
// the plugin's, and today and later days are never coloured.
'use strict';

window.PasekaCalendar = (function () {
  const I = window.PasekaI18n;
  const V = window.PasekaViews;
  const t = I.t;
  const h = V.h;

  const DAY = /^\d{4}-\d{2}-\d{2}$/;
  const MONTH = /^\d{4}-\d{2}$/;
  // The week setting (`paseka.week`): the 7 days ending on the anchor (default), or the calendar week from Monday or
  // from Sunday (the owner's decision of 2026-12-17).
  const WEEK_MODES = ['rolling', 'monday', 'sunday'];
  // The layers the dashboard knows, in the calendar's order; any other id comes after all of them in the plugins' order.
  const ORDER = ['food', 'steps', 'sleep', 'weight', 'money', 'goals', 'important'];
  // Rows shown even before anything answers them: the places of the goals (#668) and the timeline's important days.
  const PLACES = ['goals', 'important'];
  // Rows of marks (deadlines, dates), drawn as words in the month grid rather than as a dot.
  const MARKS = ['goals', 'important'];
  // Layers the day page does not list: the important days are kept off it until their own retrospective tab.
  const DAY_PAGE_OFF = ['important'];
  // The four tiles of Today, in their order.
  const TILES = ['food', 'steps', 'sleep', 'weight'];
  // A layer id as C12 bounds it; only such an id goes into a class name or an element id (the host refuses others).
  const ID = /^[a-z][a-z0-9_]{0,31}$/;

  // ---------- dates ----------

  function date(day) { return new Date(day + 'T12:00:00Z'); }

  function iso(d) { return d.toISOString().slice(0, 10); }

  function isDay(value) {
    if (typeof value !== 'string' || !DAY.test(value)) return false;
    const d = date(value);
    return !Number.isNaN(d.getTime()) && iso(d) === value;
  }

  function isMonth(value) { return typeof value === 'string' && MONTH.test(value) && isDay(value + '-01'); }

  function addDays(day, n) {
    const d = date(day);
    d.setUTCDate(d.getUTCDate() + n);
    return iso(d);
  }

  function addMonths(month, n) {
    const d = date(month + '-15');
    d.setUTCMonth(d.getUTCMonth() + n);
    return iso(d).slice(0, 7);
  }

  // 0 for Sunday to 6 for Saturday.
  function weekday(day) { return date(day).getUTCDay(); }

  function weekMode(value) { return WEEK_MODES.indexOf(value) >= 0 ? value : 'rolling'; }

  function span(from, count) {
    const days = [];
    for (let i = 0; i < count; i++) days.push(addDays(from, i));
    return days;
  }

  // The week of `anchor` under `mode`: with `rolling` the seven days ending on `anchor` (so the default week ends
  // today), with `monday` or `sunday` the calendar week from that day holding `anchor`.
  function week(mode, anchor) {
    const m = weekMode(mode);
    const from = m === 'rolling' ? addDays(anchor, -6) : addDays(anchor, -((weekday(anchor) - (m === 'monday' ? 1 : 0) + 7) % 7));
    const days = span(from, 7);
    return { mode: m, from: from, to: days[6], days: days };
  }

  // The grid of `month` (`YYYY-MM`): whole weeks from the week's first day (Sunday when the owner chose it, else
  // Monday) on or before the month's first day through the week of its last; 28 to 42 days.
  function month(value, mode) {
    const start = weekMode(mode) === 'sunday' ? 0 : 1;
    const first = value + '-01';
    const from = addDays(first, -((weekday(first) - start + 7) % 7));
    const last = addDays(addMonths(value, 1) + '-01', -1);
    const to = addDays(last, ((start + 6) % 7 - weekday(last) + 7) % 7);
    const days = span(from, Math.round((date(to).getTime() - date(from).getTime()) / 86400000) + 1);
    return { month: value, from: from, to: to, days: days };
  }

  // ---------- the plugins' layers ----------

  // The rows of a `days` answer, one per layer: the known ids in their order, then the others; the places of the goals
  // and the important days when nothing answered them. A plugin's refusal is a note (`failed`), not a row; a layer
  // whose id is not C12's is left out.
  function layers(answer) {
    const rows = [];
    const failed = [];
    const entries = answer && Array.isArray(answer.plugins) ? answer.plugins : [];
    entries.forEach(function (entry) {
      if (!entry || !entry.days) { if (entry) failed.push(entry); return; }
      (entry.days.layers || []).forEach(function (layer) {
        if (!layer || typeof layer.id !== 'string' || !ID.test(layer.id)) return;
        const cells = {};
        (layer.days || []).forEach(function (cell) { cells[cell.day] = cell; });
        // An entry the core answers itself (`core`, the garden's important days) has no plugin tab to link to.
        rows.push({ id: layer.id, label: layer.label, unit: layer.unit || '', plugin: entry.core ? null : entry.plugin, title: entry.title, cells: cells, total: layer.total || null });
      });
    });
    PLACES.forEach(function (id) {
      if (!rows.some(function (r) { return r.id === id; })) rows.push({ id: id, label: t('cal_layer_' + id), unit: '', plugin: null, title: '', cells: {}, total: null, place: true });
    });
    const rank = function (r) { const i = ORDER.indexOf(r.id); return i < 0 ? ORDER.length : i; };
    const ranked = rows.map(function (r, i) { return { r: r, i: i }; });
    ranked.sort(function (a, b) { return rank(a.r) - rank(b.r) || a.i - b.i; });
    return { rows: ranked.map(function (x) { return x.r; }), failed: failed };
  }

  function isMark(row) { return MARKS.indexOf(row.id) >= 0; }

  // The cell as the owner reads it: the plugin's `text`, else its value; nothing without either.
  function cellText(cell) {
    if (!cell) return '';
    if (cell.text) return cell.text;
    if (cell.value !== undefined && cell.value !== null) return V.num(cell.value, 1) || '';
    return '';
  }

  // The tone of a cell, its class: `met` green, `missed` amber, `no_data` grey, `open` plain; today and later days
  // are never coloured.
  function tone(cell, day, today) {
    if (day > today) return 'cal-future';
    if (day === today) return 'cal-today';
    const s = cell && cell.state;
    if (s === 'met') return 'cal-met';
    if (s === 'missed') return 'cal-missed';
    if (s === 'open') return 'cal-open';
    return 'cal-none';
  }

  // Today's tone of a tile: green once the plugin says the goal is met, grey without data, else plain. A running day is
  // never shown as missed.
  function todayTone(cell) {
    const s = cell && cell.state;
    if (s === 'met') return 'cal-met';
    return !s || s === 'no_data' ? 'cal-none' : 'cal-open';
  }

  // ---------- labels ----------

  function fmt(day, opts) {
    const o = Object.assign({ timeZone: 'UTC' }, opts);
    return new Intl.DateTimeFormat(I.lang(), o).format(date(day));
  }

  function capitalize(text) { return text ? text.charAt(0).toUpperCase() + text.slice(1) : text; }

  // "14–20 December", or "29 December – 4 January" across months; the year when it is not today's.
  function weekTitle(range, today) {
    const a = date(range.from);
    const b = date(range.to);
    const year = range.to.slice(0, 4) !== String(today).slice(0, 4) ? ' ' + range.to.slice(0, 4) : '';
    if (a.getUTCMonth() === b.getUTCMonth()) {
      const end = fmt(range.to, { day: 'numeric', month: 'long' });
      return I.lang() === 'en' ? fmt(range.from, { month: 'long' }) + ' ' + a.getUTCDate() + '–' + b.getUTCDate() + year
        : a.getUTCDate() + '–' + end + year;
    }
    return fmt(range.from, { day: 'numeric', month: 'long' }) + ' – ' + fmt(range.to, { day: 'numeric', month: 'long' }) + year;
  }

  function monthTitle(value) {
    return capitalize(fmt(value + '-15', { month: 'long' })) + ' ' + value.slice(0, 4);
  }

  function weekdayShort(day) { return fmt(day, { weekday: 'short' }); }

  // ---------- the week matrix ----------

  function dayLink(day, today, inner, cls) {
    return day < today ? h('a' + (cls || ''), { href: '#/day/' + day, title: t('cal_day_open') }, inner) : h('span' + (cls || ''), null, inner);
  }

  // The totals of a row: the plugin's sum and average of the finished days, and how many of them met the goal.
  function totals(row) {
    const total = row.total;
    if (!total) return [h('td.cal-agg', { text: row.place ? '' : '—' }), h('td.cal-agg', { text: row.place ? '' : '—' })];
    const sum = total.sum_text || (total.sum !== undefined && total.sum !== null ? V.num(total.sum, 1) : null);
    const avg = total.average_text || (total.average !== undefined && total.average !== null ? V.num(total.average, 1) : null);
    const judged = Number(total.judged) || 0;
    return [
      h('td.cal-agg', { text: sum || '—' }),
      h('td.cal-agg', null, avg || (judged ? '' : '—'), judged ? h('small', { text: t('cal_in_goal', { m: Number(total.met) || 0, j: judged }) }) : null),
    ];
  }

  // `range` of `week`, `rows` of `layers`, `hidden` the ids the filter turned off.
  function weekMatrix(range, rows, today, hidden) {
    const off = hidden || {};
    const head = h('tr', null, h('th.cal-corner', null), range.days.map(function (day) {
      const inner = [h('span.cal-wd', { text: weekdayShort(day) }), ' ', h('span.cal-dn', { text: String(date(day).getUTCDate()) })];
      return h('th.cal-dh' + (day === today ? '.is-today' : ''), { scope: 'col' }, dayLink(day, today, inner),
        day === today ? h('span.cal-today-mark', { text: t('cal_today_mark') }) : null);
    }), h('th.cal-agg-h', { scope: 'col', text: t('cal_sum') }), h('th.cal-agg-h', { scope: 'col' }, t('cal_average'), h('small', { text: t('cal_without_today') })));
    const body = rows.filter(function (row) { return !off[row.id]; }).map(function (row) {
      const cells = range.days.map(function (day) {
        const cell = row.cells[day];
        const text = cellText(cell);
        // A mark (a deadline, an important day) is drawn as a mark unless its source judged it: a deadline met or
        // missed keeps its green or amber.
        const judged = cell && (cell.state === 'met' || cell.state === 'missed') && day < today;
        const cls = '.cal-c.' + tone(cell, day, today) + (isMark(row) && text && !judged ? '.cal-mark' : '');
        const lines = cell && Array.isArray(cell.lines) ? cell.lines.join(' · ') : '';
        const inner = text || (day < today && !row.place ? '·' : '');
        return h('td' + cls, { title: lines || null }, inner ? dayLink(day, today, inner) : null);
      });
      const name = h('th.cal-ln', { scope: 'row', title: row.title || null }, row.label, row.unit ? h('small', { text: ' ' + row.unit }) : null);
      return h('tr.cal-row.cal-row-' + row.id + (row.place ? '.is-place' : ''), null, name, cells, totals(row));
    });
    return h('div.cal-week', null,
      h('div.cal-scroll', null, h('table.cal-matrix', null, h('thead', null, head), h('tbody', null, body))),
      legend(t('cal_hint_day')));
  }

  function legend(hint) {
    return h('p.cal-legend', null,
      h('span.cal-lg.cal-met'), t('cal_met'),
      h('span.cal-lg.cal-missed'), t('cal_missed'),
      h('span.cal-lg.cal-none'), t('cal_none'),
      hint ? h('span.cal-hint', { text: hint }) : null);
  }

  // ---------- the month grid ----------

  function monthGrid(range, rows, today, hidden) {
    const off = hidden || {};
    const shown = rows.filter(function (row) { return !off[row.id]; });
    const dotted = shown.filter(function (row) { return !isMark(row); });
    const marks = shown.filter(isMark);
    const head = h('div.cal-mh', null, range.days.slice(0, 7).map(function (day) { return h('span', { text: weekdayShort(day) }); }));
    const grid = h('div.cal-mg', null, range.days.map(function (day) {
      const out = day.slice(0, 7) !== range.month;
      const dots = day <= today ? h('span.cal-dots', null, dotted.map(function (row) {
        const cell = row.cells[day];
        return h('i.cal-dot.' + tone(cell, day, today), { title: row.label + ': ' + (cellText(cell) || t('cal_none')) });
      })) : null;
      const words = marks.map(function (row) {
        const cell = row.cells[day];
        if (!cell) return null;
        const items = Array.isArray(cell.lines) && cell.lines.length ? cell.lines : (cellText(cell) ? [cellText(cell)] : []);
        const judged = day < today && (cell.state === 'met' || cell.state === 'missed') ? '.' + tone(cell, day, today) : '';
        return items.map(function (text) { return h('span.cal-mw.cal-mw-' + row.id + judged, { title: text, text: (row.id === 'important' ? '★ ' : '⏱ ') + text }); });
      });
      const cls = '.cal-md' + (out ? '.is-out' : '') + (day === today ? '.is-today' : '') + (day < today ? '.is-past' : '');
      const inner = [h('span.cal-mdn', { text: String(date(day).getUTCDate()) }), dots, words];
      return day < today ? h('a' + cls, { href: '#/day/' + day, title: t('cal_day_open') }, inner) : h('div' + cls, null, inner);
    }));
    return h('div.cal-month', null, head, grid,
      legend(t('cal_dots_order', { l: dotted.map(function (r) { return r.label; }).join(', ') })));
  }

  // ---------- the layer filter ----------

  // One checkbox per row; `onToggle(id, on)` after a change.
  function layerFilter(rows, hidden, onToggle) {
    const off = hidden || {};
    return h('div.cal-filter', { role: 'group', 'aria-label': t('cal_layers') }, rows.map(function (row) {
      const box = h('input', { type: 'checkbox', checked: !off[row.id], id: 'layer-' + row.id });
      box.addEventListener('change', function () { onToggle(row.id, box.checked); });
      return h('label.cal-lf' + (off[row.id] ? '' : '.is-on'), { for: box.id }, box, ' ', row.label);
    }));
  }

  // ---------- the day page and Today ----------

  // The link into a plugin's tab on `day`.
  function pluginHref(plugin, day) { return '#/tab/' + encodeURIComponent(plugin) + (day ? '?day=' + day : ''); }

  // Each answered layer of `day`: its value, its lines and the link into its plugin.
  function dayRecords(day, rows, today) {
    const own = rows.filter(function (row) { return !row.place && DAY_PAGE_OFF.indexOf(row.id) < 0; });
    if (!own.length) return h('p.empty', { text: t('cal_no_layers') });
    return h('ul.cal-recs', null, own.map(function (row) {
      const cell = row.cells[day];
      const text = cellText(cell);
      const lines = cell && Array.isArray(cell.lines) ? cell.lines : [];
      return h('li.cal-rec.' + (day < today ? tone(cell, day, today) : todayTone(cell)), null,
        h('span.cal-rec-n', { text: row.label }),
        h('span.cal-rec-v', null, text || t('cal_none'), text && row.unit ? h('small', { text: ' ' + row.unit }) : null),
        h('span.cal-rec-x', { text: lines.join(' · ') }),
        row.plugin ? h('a.cal-rec-p', { href: pluginHref(row.plugin, day), text: t('cal_to_plugin') }) : null);
    }));
  }

  // How full a tile's bar is, in percent: the value against the goal's lower bound, else the upper one. At or over the
  // bound it is full, which holds for a bound of 0 too.
  function barFill(value, goal) {
    const bound = goal.min !== undefined ? goal.min : goal.max;
    if (value >= bound) return 100;
    return bound > 0 ? Math.max(0, value / bound * 100) : 0;
  }

  // The tiles of today: food, steps, sleep and weight, each with its value and, under a goal, the goal's text and the
  // bar. A day without a value has no bar: unknown is not 0.
  function tiles(rows, today) {
    const shown = TILES.map(function (id) { return rows.find(function (r) { return r.id === id && !r.place; }); }).filter(Boolean);
    if (!shown.length) return null;
    return h('div.cal-tiles', null, shown.map(function (row) {
      const cell = row.cells[today];
      const text = cellText(cell);
      const goal = cell && cell.goal;
      let bar = null;
      if (goal && cell.value !== undefined) {
        const fill = h('span.stat-bar-fill');
        fill.style.width = barFill(cell.value, goal).toFixed(1) + '%';
        bar = h('span.stat-bar', { 'aria-hidden': 'true' }, fill);
      }
      return h('a.cal-tile.' + todayTone(cell), { href: pluginHref(row.plugin, ''), title: row.title || null },
        h('span.cal-tile-label', { text: row.label }), ' ',
        h('span.cal-tile-value', null, text || '—', text && row.unit ? h('small', { text: ' ' + row.unit }) : null), ' ',
        goal ? h('span.cal-tile-goal', { text: t('today_tile_goal', { g: goal.text }) }) : null, bar);
    }));
  }

  return {
    WEEK_MODES: WEEK_MODES,
    isDay: isDay,
    isMonth: isMonth,
    addDays: addDays,
    addMonths: addMonths,
    weekMode: weekMode,
    week: week,
    month: month,
    layers: layers,
    cellText: cellText,
    tone: tone,
    weekTitle: weekTitle,
    monthTitle: monthTitle,
    weekMatrix: weekMatrix,
    monthGrid: monthGrid,
    layerFilter: layerFilter,
    dayRecords: dayRecords,
    tiles: tiles,
    pluginHref: pluginHref,
  };
})();
