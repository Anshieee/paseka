// The paseka dashboard (ADR-0130 section 5): hash routing over the pages Today, the calendar, Goals, Agents,
// Plugins, a page per enabled plugin drawn from its view spec, and Settings. The logic lives behind
// /api/; this file only shows it.
'use strict';

(function () {
  const I = window.PasekaI18n;
  const V = window.PasekaViews;
  const C = window.PasekaCalendar;
  const t = I.t;
  const h = V.h;

  // The assistant's settings, its prompts behind the warning: a part of Settings (owner 2026-12-01), once the top tab "Advanced".
  const SECRETARY = '#/settings/secretary';
  const store = {
    get: function (key) { try { return window.localStorage.getItem('paseka.' + key); } catch (e) { return null; } },
    set: function (key, value) { try { window.localStorage.setItem('paseka.' + key, value); } catch (e) { /* private mode */ } },
  };

  const state = {
    session: null,
    settings: null,
    plugins: null,
    pluginsError: null,
    day: null,
    waitingCount: null,
    views: {},
  };

  // ---------- language ----------

  function applyLang(lang) {
    I.setLang(lang);
    document.documentElement.setAttribute('lang', I.lang());
    document.title = t('brand');
  }

  applyLang(store.get('lang') || document.documentElement.getAttribute('lang') || 'ru');

  // ---------- the API ----------

  function apiUrl(path) {
    return path + (path.indexOf('?') >= 0 ? '&' : '?') + 'lang=' + I.lang();
  }

  // A page's data asked before the page is drawn (at start, beside the bootstrap; on a tab
  // change, beside the shell's refresh), taken by the page's own `api` call of the same URL.
  const PREFETCH_MS = 10000;
  const prefetched = {};

  function prefetch(path) {
    const url = apiUrl(path);
    if (prefetched[url]) return;
    const promise = send('GET', url);
    promise.catch(function () {});
    prefetched[url] = { at: performance.now(), promise: promise };
  }

  function api(method, path, body) {
    const url = apiUrl(path);
    const early = method === 'GET' ? prefetched[url] : null;
    if (early) {
      delete prefetched[url];
      if (performance.now() - early.at < PREFETCH_MS) return early.promise;
    }
    return send(method, url, body);
  }

  // Every deadline of the server is 30 s at most: an answer still missing after this is lost, and the page says so
  // instead of staying on "Loading…".
  const ANSWER_MS = 45000;

  function send(method, url, body) {
    const opts = { method: method, headers: { Accept: 'application/json' }, credentials: 'same-origin' };
    if (body !== undefined) {
      opts.headers['Content-Type'] = 'application/json';
      opts.body = JSON.stringify(body);
    }
    const abort = typeof AbortController === 'function' ? new AbortController() : null;
    if (abort) opts.signal = abort.signal;
    let timer = null;
    const late = new Promise(function (resolve, reject) {
      timer = window.setTimeout(function () {
        if (abort) abort.abort();
        const err = new Error('no answer in ' + ANSWER_MS / 1000 + ' s');
        err.code = 'network';
        reject(err);
      }, ANSWER_MS);
    });
    return Promise.race([answer(fetch(url, opts)), late]).finally(function () { window.clearTimeout(timer); });
  }

  function answer(fetched) {
    return fetched.then(function (response) {
      if (response.status === 204) return null;
      return response.text().then(function (text) {
        let data = null;
        try { data = text ? JSON.parse(text) : null; } catch (e) { data = null; }
        if (response.ok) return data;
        const refusal = data && data.refusal ? data.refusal : { code: 'http_' + response.status, message: 'HTTP ' + response.status };
        const err = new Error(refusal.message || refusal.code);
        err.code = refusal.code;
        err.status = response.status;
        if (response.status === 401 && refusal.code === 'session') {
          state.session = null;
          showLogin();
        }
        throw err;
      });
    }, function (e) {
      const err = new Error(e && e.message ? e.message : 'network');
      err.code = 'network';
      throw err;
    });
  }

  function callTool(plugin, tool, args) {
    return api('POST', '/api/plugins/' + encodeURIComponent(plugin) + '/call/' + encodeURIComponent(tool), args || {});
  }

  function refusalError(status, body) {
    const refusal = body && body.refusal ? body.refusal : { code: 'http_' + status, message: 'HTTP ' + status };
    const err = new Error(refusal.message || refusal.code);
    err.code = refusal.code;
    err.status = status;
    return err;
  }

  // The reading calls one drawing of a view makes: those made in the same turn go as one
  // `POST /api/plugins/<p>/calls` per plugin, and identical ones (same tool and arguments) are
  // asked once, each component getting its own copy of the answer. A single call goes alone.
  const MAX_BATCH = 32;
  function callBatcher() {
    const queue = {};
    let scheduled = false;
    function settle(item, ok, value) {
      item.waiters.forEach(function (w, i) {
        if (!ok) w.reject(value);
        else w.resolve(i === 0 ? value : JSON.parse(JSON.stringify(value)));
      });
    }
    function flush() {
      scheduled = false;
      Object.keys(queue).forEach(function (plugin) {
        const items = queue[plugin];
        delete queue[plugin];
        if (items.length === 1) {
          callTool(plugin, items[0].tool, items[0].args).then(function (r) { settle(items[0], true, r); }, function (e) { settle(items[0], false, e); });
          return;
        }
        for (let at = 0; at < items.length; at += MAX_BATCH) {
          const chunk = items.slice(at, at + MAX_BATCH);
          api('POST', '/api/plugins/' + encodeURIComponent(plugin) + '/calls', {
            calls: chunk.map(function (it) { return { tool: it.tool, args: it.args }; }),
          }).then(function (answer) {
            const results = (answer && answer.results) || [];
            chunk.forEach(function (it, i) {
              const r = results[i] || { status: 502, body: null };
              if (r.status >= 200 && r.status < 300) settle(it, true, r.body);
              else settle(it, false, refusalError(r.status, r.body));
            });
          }, function (err) { chunk.forEach(function (it) { settle(it, false, err); }); });
        }
      });
    }
    return function (plugin, tool, args) {
      return new Promise(function (resolve, reject) {
        const key = tool + '\n' + JSON.stringify(args);
        const items = queue[plugin] || (queue[plugin] = []);
        let item = items.find(function (x) { return x.key === key; });
        if (!item) {
          item = { key: key, tool: tool, args: args, waiters: [] };
          items.push(item);
        }
        item.waiters.push({ resolve: resolve, reject: reject });
        if (!scheduled) {
          scheduled = true;
          Promise.resolve().then(flush);
        }
      });
    };
  }

  // ---------- days ----------

  // The owner's logical day as the API computes it in `engine.timezone` with `engine.day_start`
  // (ADR-0126 section 6, ADR-0130 section 4); never the browser's date.
  function logicalToday() {
    return (state.settings && state.settings.today) || '';
  }

  function refreshSettings() {
    return api('GET', '/api/settings').then(function (settings) { state.settings = settings; }, function () {});
  }

  // Settings and plugins do not depend on each other: ask for both at once, so a tab change costs
  // one round trip through the tunnel, not two in a row.
  function refreshShell() {
    return Promise.all([refreshSettings(), loadPlugins()]);
  }

  function addDays(day, n) {
    const d = new Date(day + 'T12:00:00Z');
    d.setUTCDate(d.getUTCDate() + n);
    return d.toISOString().slice(0, 10);
  }

  function substitute(value, day, today) {
    if (value === '$day') return day;
    if (value === '$today') return today;
    if (Array.isArray(value)) return value.map(function (v) { return substitute(v, day, today); });
    if (value && typeof value === 'object') {
      const out = {};
      Object.keys(value).forEach(function (k) { out[k] = substitute(value[k], day, today); });
      return out;
    }
    return value;
  }

  // ---------- plugins and navigation ----------

  function loadPlugins() {
    return api('GET', '/api/plugins').then(function (list) {
      state.plugins = Array.isArray(list) ? list : [];
      state.pluginsError = null;
    }, function (err) {
      if (err.status === 401) throw err;
      state.plugins = null;
      state.pluginsError = err;
    });
  }

  function plugin(name) {
    return (state.plugins || []).find(function (p) { return p.name === name; }) || null;
  }

  function pluginTitle(name) {
    const p = plugin(name);
    return p ? p.title : name;
  }

  function hasTab(p) { return p.enabled && (!Array.isArray(p.tabs) || p.tabs.indexOf('web') >= 0); }

  // Whether the plugin's settings page has a form of its own data (C12 0.1.4 view `settings`, ADR-0147).
  function hasSettingsView(p) { return Array.isArray(p.tabs) && p.tabs.indexOf('settings') >= 0; }

  // Whether the plugin has anything on its settings page: typed settings or its data's form.
  function hasSettings(p) { return p.settings_count > 0 || hasSettingsView(p); }

  // A plugin of class `connector` is not listed on the Plugins page (ADR-0160 section 6): it lives in Settings → Connectors.
  function isConnector(p) { return p.class === 'connector'; }

  // The Settings tab of a plugin's page: `connectors` or `plugins`.
  function settingsSection(p) { return isConnector(p) ? 'connectors' : 'plugins'; }

  function pluginSettingsHref(p) { return '#/settings/' + settingsSection(p) + '/' + encodeURIComponent(p.name); }

  const SECTION_TITLES = { plugins: 'set_plugins_tab', connectors: 'set_connectors_tab' };

  // The hash without its leading `#`, split at its first `?` into the path and the query.
  function hashSplit() {
    const hash = (window.location.hash || '').replace(/^#/, '');
    const at = hash.indexOf('?');
    return at < 0 ? [hash, ''] : [hash.slice(0, at), hash.slice(at + 1)];
  }

  function route() {
    return decodeURIComponent(hashSplit()[0]).split('/').filter(Boolean);
  }

  // The parameters of the hash's query, such as `#/settings/connectors?connector=google&outcome=granted`.
  function routeQuery() {
    const query = {};
    hashSplit()[1].split('&').filter(Boolean).forEach(function (pair) {
      const at = pair.indexOf('=');
      const key = at < 0 ? pair : pair.slice(0, at);
      query[decodeURIComponent(key)] = at < 0 ? '' : decodeURIComponent(pair.slice(at + 1).replace(/\+/g, ' '));
    });
    return query;
  }

  function navLink(href, label, current) {
    return h('a.tab', { href: href, 'aria-current': current ? 'page' : null }, label);
  }

  function renderNav() {
    const nav = document.getElementById('nav');
    V.clear(nav);
    if (!state.session) { nav.hidden = true; return; }
    nav.hidden = false;
    nav.setAttribute('aria-label', t('nav_label'));
    const at = route()[0] || '';
    const count = state.waitingCount ? h('span.tab-count', { text: String(state.waitingCount), 'aria-label': t('home_waiting_count', { n: state.waitingCount }) }) : null;
    // The calendar opens from Today and a plugin's page from Plugins, so each marks that section.
    V.append(nav, [
      navLink('#/', [t('nav_home'), count], ['', 'calendar', 'day'].indexOf(at) >= 0),
      navLink('#/goals', t('nav_goals'), at === 'goals'),
      navLink('#/agents', t('nav_agents'), at === 'agents' || at === 'board'),
      navLink('#/functions', t('nav_plugins'), at === 'functions' || at === 'tab'),
      navLink('#/settings', t('nav_settings'), at === 'settings'),
    ]);
  }

  function renderFoot() {
    const foot = document.getElementById('foot');
    V.clear(foot);
    if (!state.session) return;
    V.append(foot, [
      h('span.foot-version', { text: t('version', { v: state.session.version }) }),
      h('button.linkish', { type: 'button', text: t('logout'), onclick: logout }),
    ]);
  }

  function renderTop() {
    const top = document.getElementById('top');
    V.clear(top);
    V.append(top, [h('span.brand', { text: t('brand') })]);
  }

  // ---------- pages ----------

  function page(title, lead) {
    const main = document.getElementById('main');
    V.clear(main);
    main.removeAttribute('data-page');
    const head = h('header.page-head', null, h('h1.h1', { text: title }), lead ? h('p.lead', { text: lead }) : null);
    main.appendChild(head);
    return main;
  }

  function block(title, cls) {
    return h('section.blk' + (cls || ''), null, title ? h('h2.h2', { text: title }) : null);
  }

  function hostDown(main) {
    if (state.pluginsError) main.appendChild(h('p.notice.notice-warn', { text: t('host_down', { m: state.pluginsError.message }) }));
  }

  function homeDate() {
    return V.dayLabel(logicalToday());
  }

  // One line of Home's "done today" or "next": the wall time the API wrote, then the title.
  function homeItem(x) {
    const at = x.at_local ? whenText(x.at_local) : '';
    return h('li', null, at ? h('span.li-time', { text: at }) : null, h('span.li-text', { text: I.text(x.text || x.title || '') }));
  }

  // `YYYY-MM-DD HH:MM` of the install as "HH:MM" today, else "Mon, 1, HH:MM".
  function whenText(local) {
    const day = String(local).slice(0, 10);
    const time = V.timeOf(local);
    if (day === logicalToday()) return time;
    return V.dayLabel(day, true) + (time ? ', ' + time : '');
  }

  // The time of a head's action on a card's page: the clock alone on the day the card was made, else with its day, so
  // that an action of today never reads as earlier than a card made yesterday ("created Dec 11, 11:20" above "10:00").
  function actionWhen(local, createdLocal) {
    const day = String(local).slice(0, 10);
    if (createdLocal && day === String(createdLocal).slice(0, 10)) return V.timeOf(local);
    const time = V.timeOf(local);
    return V.dayLabel(day, true) + (time ? ', ' + time : '');
  }

  // Seconds as "2 h 15 min", "3 d 4 h", "under a minute".
  function duration(seconds) {
    const n = Math.max(0, Math.floor(Number(seconds) || 0));
    const d = Math.floor(n / 86400);
    const hours = Math.floor((n % 86400) / 3600);
    const m = Math.floor((n % 3600) / 60);
    if (d) return t('dur_d', { n: d }) + (hours ? ' ' + t('dur_h', { n: hours }) : '');
    if (hours) return t('dur_h', { n: hours }) + (m ? ' ' + t('dur_min', { n: m }) : '');
    if (m) return t('dur_min', { n: m });
    return t('dur_now');
  }

  // ---------- the agents' board ----------

  function waitText(wait) {
    if (!wait) return '';
    const c = wait.cause;
    if (c === 'hold') return wait.until_local ? t('wait_hold', { t: whenText(wait.until_local) }) : t('wait_hold_open');
    if (c === 'retry') return wait.until_local ? t('wait_retry', { t: whenText(wait.until_local) }) : t('wait_retry_open');
    if (c === 'queue') return t('board_doing_queue');
    const key = 'wait_' + c;
    const known = t(key);
    return known === key ? t('wait_other', { c: c }) : known;
  }

  function boardCard(card, key) {
    const doing = key === 'waiting' ? waitText(card.wait)
      : key === 'check' ? t(card.state === 'review' ? 'board_doing_review' : 'board_doing_check')
        : t('board_doing_' + (key === 'working' ? 'running' : key));
    const reason = card.wait && card.wait.reason ? card.wait.reason : '';
    const waitsFor = card.wait && Array.isArray(card.wait.cards) && card.wait.cards.length ? card.wait.cards.join(', ') : '';
    let time = '';
    if (key === 'done') time = [card.finished_local ? t('board_finished', { t: whenText(card.finished_local) }) : '', card.took_s !== undefined ? t('board_took', { d: duration(card.took_s) }) : ''].filter(Boolean).join(', ');
    else if (card.for_s !== undefined) time = t(key === 'waiting' || key === 'queue' ? 'board_waits' : 'board_for', { d: duration(card.for_s) });
    const meta = [card.step ? t('board_step', { s: card.step }) : '', card.round ? t('board_round', { r: card.round }) : '', card.id].filter(Boolean).join(' · ');
    return h('li.bcard.bcard-' + key, { 'data-card': card.id },
      h('p.bcard-title', null, h('a.bcard-open', { href: '#/board/' + encodeURIComponent(card.id), text: card.title || card.id })),
      h('p.bcard-doing', { text: doing }),
      reason ? h('p.bcard-reason.small.muted', { text: reason, title: reason }) : null,
      waitsFor ? h('p.bcard-reason.small.muted', { text: waitsFor }) : null,
      time ? h('p.bcard-time.small', { text: time }) : null,
      card.privileged === true ? h('p.bcard-label', { text: t('board_privileged') }) : null,
      h('p.bcard-meta.small.muted', { text: meta }));
  }

  let boardTimer = null;
  let boardShown = null;

  // ---------- one card of the board, read only ----------

  // The words of `key`, else `fallback` (a value the hive may add later).
  function tOr(key, fallback) {
    const v = t(key);
    return v === key ? fallback : v;
  }

  function cardStateText(st) {
    return st ? tOr('card_state_' + st, st) : '';
  }

  // What the card waits for, in words: the board's wait cause, else the hive's wait reason.
  function cardWaitText(card) {
    const w = card.wait || {};
    const parts = [];
    if (w.cause) parts.push(waitText(w));
    else if (card.wait_reason) parts.push(t('wait_other', { c: card.wait_reason }));
    if (w.reason) parts.push(w.reason);
    if (Array.isArray(w.cards) && w.cards.length) parts.push(t('card_waits_cards', { c: w.cards.join(', ') }));
    if (w.position) parts.push(t('card_queue_pos', { n: w.position, of: w.queue_length || w.position }));
    if (w.retry_local) parts.push(t('wait_retry', { t: whenText(w.retry_local) }));
    if (w.executor_wait) parts.push(t('wait_executor'));
    return parts.filter(Boolean).join(' · ');
  }

  function cardLink(x) {
    return h('a', { href: '#/board/' + encodeURIComponent(x.id), text: x.title ? x.title + ' (' + x.id + ')' : x.id });
  }

  function verdictText(v) {
    if (!v || !v.result) return t('card_round_open');
    const by = v.by ? tOr('card_by_' + v.by, v.by) : '';
    const word = v.result === 'PASS' ? t('card_pass') : v.result === 'DISPUTED' ? t('card_disputed') : t('card_fail');
    return word + (by ? ' · ' + by : '') + (v.detail ? ' (' + v.detail + ')' : '');
  }

  function runLine(r) {
    const who = [r.role ? tOr('card_role_' + r.role, r.role) : '', [r.model, r.effort].filter(Boolean).join('/')].filter(Boolean).join(' · ');
    const when = [r.started_local ? whenText(r.started_local) : '', r.ended_local ? whenText(r.ended_local) : ''].filter(Boolean).join(' – ');
    const how = [r.duration_s !== undefined ? duration(r.duration_s) : '', r.outcome || r.status || '', r.verdict || '', r.exit_code !== undefined && r.exit_code !== 0 ? t('card_exit', { n: r.exit_code }) : ''].filter(Boolean).join(', ');
    return h('li.card-run', null,
      h('p', null, h('span.card-who', { text: who }), when ? h('span.small.muted', { text: ' · ' + when }) : null, how ? h('span.small', { text: ' · ' + how }) : null),
      r.result_line ? h('p.small.card-result', { text: r.result_line }) : null,
      r.error ? h('p.small.notice-warn', { text: r.error }) : null,
      r.provider_failure ? h('p.small.notice-warn', { text: r.provider_failure }) : null);
  }

  function longText(label, text, open) {
    const d = h('details.card-long', { open: open ? true : null }, h('summary', { text: label }), h('pre.card-pre', { text: text }));
    return d;
  }

  function roundBlock(r) {
    const box = h('li.card-round', null,
      h('p.card-round-head', null, h('strong', { text: t('board_round', { r: r.round }) }), h('span', { text: ' — ' + verdictText(r.verdict) })));
    const runs = (r.runs || []).map(runLine);
    if (runs.length) box.appendChild(h('ul.card-runs', null, runs));
    if (r.gate) {
      box.appendChild(h('p.small', { text: t(r.gate.passed ? 'card_gate_ok' : 'card_gate_fail', { n: r.gate.exit_code }) + (r.gate.at_local ? ' · ' + whenText(r.gate.at_local) : '') }));
      if (r.gate.output) box.appendChild(longText(t('card_gate_output'), r.gate.output, false));
    }
    if (r.judge) box.appendChild(longText(t('card_judge', { v: r.judge.verdict || '' }), r.judge.reason || '', false));
    (r.events || []).forEach(function (e) {
      box.appendChild(h('p.small.muted.card-event', { text: [e.at_local ? whenText(e.at_local) : '', tOr('card_event_' + e.kind, e.kind), e.reason || ''].filter(Boolean).join(' · ') }));
    });
    return box;
  }

  function renderBoardCard(id) {
    if (boardTimer) { window.clearInterval(boardTimer); boardTimer = null; }
    const main = page(t('card_loading'));
    main.setAttribute('data-page', 'card');
    const crumb = h('p.crumb', null, h('a', { href: '#/board', text: t('card_back') }));
    const body = h('div.card-view', null, h('p.muted', { text: t('loading') }));
    V.append(main, [crumb, body]);
    api('GET', '/api/board/card/' + encodeURIComponent(id)).then(function (card) {
      if (route()[0] !== 'board' || route()[1] !== id) return;
      main.querySelector('.h1').textContent = card.title || card.id;
      V.clear(body);
      const status = [cardStateText(card.state), card.step ? t('board_step', { s: card.step }) : '', card.round ? t('board_round', { r: card.round }) : '', card.id].filter(Boolean).join(' · ');
      const when = [card.created_local ? t('card_created', { t: whenText(card.created_local) }) : '', card.finished_local ? t('board_finished', { t: whenText(card.finished_local) }) : '', card.age_s !== undefined ? t(card.finished_local ? 'board_took' : 'board_for', { d: duration(card.age_s) }) : ''].filter(Boolean).join(', ');
      const waits = cardWaitText(card);
      const head = block(t('card_status'), '.card-status');
      V.append(head, [
        h('p', { text: status }),
        when ? h('p.small.muted', { text: when }) : null,
        waits ? h('p', null, h('strong', { text: t('card_waits') + ' ' }), waits) : null,
        card.block_reason ? h('p.notice.notice-warn', { text: card.block_reason }) : null,
        card.result ? h('p', null, h('strong', { text: t('card_result') + ' ' }), card.result) : null,
      ]);
      const links = card.links || {};
      const linkRows = [];
      if (links.parent) linkRows.push(h('p.small', null, t('card_parent') + ' ', cardLink(links.parent)));
      [['children', 'card_children'], ['blocked_by', 'card_blocked_by'], ['blocks', 'card_blocks'], ['followups', 'card_followups']].forEach(function (pair) {
        const list = links[pair[0]];
        if (Array.isArray(list) && list.length) {
          const row = h('p.small', null, t(pair[1]) + ' ');
          list.forEach(function (x, i) { if (i) row.appendChild(document.createTextNode(', ')); row.appendChild(cardLink(x)); if (x.state) row.appendChild(document.createTextNode(' — ' + cardStateText(x.state))); });
          linkRows.push(row);
        }
      });
      V.append(head, linkRows);

      const task = block(t('card_task'), '.card-task');
      task.appendChild(h('p.card-goal', { text: card.goal || '' }));
      if (card.judge_criteria) task.appendChild(longText(t('card_criteria'), card.judge_criteria, false));
      else if (card.acceptance) task.appendChild(h('p.small.muted', { text: t('card_acceptance', { c: card.acceptance }) }));

      const now = block(t('card_now'), '.card-now');
      const heads = card.heads || [];
      if (!heads.length) now.appendChild(h('p.empty.small', { text: t('card_no_heads') }));
      heads.forEach(function (hd) {
        now.appendChild(h('p', { text: [hd.role ? tOr('card_role_' + hd.role, hd.role) : '', [hd.model, hd.effort].filter(Boolean).join('/'), hd.running_s !== undefined ? t('board_for', { d: duration(hd.running_s) }) : ''].filter(Boolean).join(' · ') }));
        const w = hd.waiting_on;
        if (w && (w.command || (w.pull_requests || []).length)) {
          const prs = (w.pull_requests || []).map(function (n) { return '#' + n; }).join(', ');
          now.appendChild(h('p.small', { text: t('card_head_waits', { c: prs ? t('card_prs', { p: prs }) : w.command, d: duration(w.for_s) }) }));
        }
        const acts = (hd.actions || []).slice().reverse();
        if (acts.length) {
          const ul = h('ul.card-actions.small');
          V.append(now, [V.fold(ul, acts.map(function (a) { return h('li', null, a.at_local ? h('span.li-time', { text: actionWhen(a.at_local, card.created_local) }) : null, h('span.li-text', { text: a.text || a.kind || '' })); }), 4)]);
        }
      });

      const steers = (card.steers || []);
      const rounds = card.rounds || [];
      const hist = block(t('card_rounds'), '.card-rounds');
      if (!rounds.length) hist.appendChild(h('p.empty.small', { text: t('card_no_rounds') }));
      else hist.appendChild(h('ol.card-round-list', null, rounds.slice().reverse().map(roundBlock)));
      // The judge's last remark is the last round's reason; shown apart only when no round has it.
      if (card.feedback && !rounds.some(function (r) { return r.judge && r.judge.reason; })) hist.appendChild(longText(t('card_feedback'), card.feedback, false));
      if (steers.length) {
        hist.appendChild(h('p.card-sub', null, h('strong', { text: t('card_steers') })));
        hist.appendChild(h('ul.card-steers', null, steers.map(function (st) {
          return h('li', null, h('p.small.muted', { text: [st.by || '', st.after_round !== undefined ? t('card_after_round', { r: st.after_round }) : '', st.delivery || ''].filter(Boolean).join(' · ') }), h('p', { text: st.text || '' }));
        })));
      }

      const report = block(t('card_report'), '.card-report');
      if (card.report && card.report.text) {
        report.appendChild(h('pre.card-pre.card-report-text', { text: card.report.text }));
        if (card.report.truncated) report.appendChild(h('p.small.muted', { text: t('card_report_cut') }));
        if (card.report.from === 'run') report.appendChild(h('p.small.muted', { text: t('card_report_run') }));
      } else report.appendChild(h('p.empty.small', { text: t('card_no_report') }));

      V.append(body, [h('div.card-grid', null, h('div.card-side', null, head, task, now, hist), report)]);
    }, function (err) {
      if (err.status === 401) return;
      main.querySelector('.h1').textContent = t('board_title');
      V.clear(body);
      body.appendChild(h('p.notice', { text: err.code === 'unknown_card' ? t('card_unknown', { id: id }) : err.code === 'not_configured' ? t('board_not_configured') : t('board_unavailable') }));
    });
  }

  // Whether the page is Agents: `#/agents`, or the board's old `#/board`.
  function onAgents() {
    const parts = route();
    return (parts[0] === 'agents' || parts[0] === 'board') && !parts[1];
  }

  // "Done today" and "next" of the agents (`/api/home`'s `done` and `next`), moved off Today with the board. While the
  // server reads a newer board snapshot (`board_refreshing`), they are asked again once, two seconds later.
  function agentsLists(main) {
    const done = block(t('home_done'), '.blk-done');
    const next = block(t('home_next'), '.blk-next');
    const doneBox = h('div.home-box', null, h('p.muted', { text: t('loading') }));
    const nextBox = h('div.home-box');
    done.appendChild(doneBox);
    next.appendChild(nextBox);
    main.appendChild(h('div.agents-lists', null, done, next));
    const draw = function (home) {
      [[done, doneBox, home.done, home.done_reason, 'home_done_none'], [next, nextBox, home.next, home.next_reason, 'home_next_none']].forEach(function (five) {
        const blockEl = five[0];
        const box = five[1];
        const entries = five[2];
        V.clear(box);
        blockEl.hidden = false;
        if (Array.isArray(entries)) {
          box.appendChild(entries.length ? V.fold(h('ul.plain-list.home-list'), entries.map(homeItem), 5) : h('p.empty', { text: t(five[4]) }));
        } else if (five[3] === 'unavailable') {
          box.appendChild(h('p.muted', { text: t('home_unavailable') }));
        } else {
          // Nothing gives this list on this install: the block is left out.
          blockEl.hidden = true;
        }
      });
    };
    api('GET', '/api/home').then(function (home) {
      draw(home);
      if (home.board_refreshing) {
        window.setTimeout(function () {
          if (!onAgents() || !doneBox.isConnected) return;
          api('GET', '/api/home').then(draw, function () {});
        }, 2000);
      }
    }, function (err) {
      if (err.status === 401) return;
      V.clear(doneBox);
      doneBox.appendChild(h('p.muted', { text: t('home_unavailable') }));
      next.hidden = true;
    });
  }

  // Agents (ADR-0187): what the agents did today and do next, and the hive's board, moved off Today.
  function renderBoard() {
    const main = page(t('board_title'));
    main.setAttribute('data-page', 'agents');
    agentsLists(main);
    if (!state.session.board) {
      main.appendChild(h('p.notice', { text: t('board_not_configured') }));
      return;
    }
    const status = h('p.small.muted.board-status', { role: 'status' });
    const grid = h('div.board', null, h('p.muted', { text: t('loading') }));
    V.append(main, [status, grid]);
    let again = null;
    const draw = function () {
      if (!onAgents()) return;
      api('GET', '/api/board').then(function (board) {
        V.clear(grid);
        // How old the snapshot on screen is, in words: a clock time looks current however old it is.
        status.textContent = t(board.refreshing ? 'board_updating' : 'board_updated', { d: duration(board.age_s) });
        // The server answered with its last snapshot and is reading a newer one: ask again soon.
        if (board.refreshing && !again) again = window.setTimeout(function () { again = null; draw(); }, 2000);
        (board.columns || []).forEach(function (col) {
          const cards = (col.cards || []).map(function (card) { return boardCard(card, col.key); });
          const list = h('ul.bcol-list');
          const body = cards.length ? V.fold(list, cards, col.key === 'done' ? 8 : 30) : h('p.empty.small', { text: t('board_empty') });
          grid.appendChild(h('section.bcol.bcol-' + col.key, { 'aria-label': t('board_col_' + col.key) },
            h('h2.bcol-head', null, h('span', { text: t('board_col_' + col.key) }), h('span.bcol-count', { text: String(col.count) })),
            body));
        });
      }, function (err) {
        if (err.status === 401) return;
        V.clear(grid);
        grid.appendChild(h('p.notice', { text: err.code === 'not_configured' ? t('board_not_configured') : t('board_unavailable') }));
      });
    };
    draw();
    if (boardTimer) window.clearInterval(boardTimer);
    boardTimer = window.setInterval(function () {
      if (!onAgents()) { window.clearInterval(boardTimer); boardTimer = null; return; }
      if (!document.hidden) draw();
    }, 30000);
    // A tab that comes back to the front asks for the board at once, not at the next 30 s tick.
    if (boardShown) { document.removeEventListener('visibilitychange', boardShown); window.removeEventListener('focus', boardShown); }
    boardShown = function () {
      if (!grid.isConnected) { document.removeEventListener('visibilitychange', boardShown); window.removeEventListener('focus', boardShown); boardShown = null; return; }
      if (!document.hidden) draw();
    };
    document.addEventListener('visibilitychange', boardShown);
    window.addEventListener('focus', boardShown);
  }

  let homeShown = null;
  // Today (ADR-0187): the date, the link to the calendar and a one-line summary, the tiles of today and the last seven
  // days from one answer of the plugins' days, "Waiting for you", today's meetings and the goals. The questions come
  // before the table in the document, so a phone shows them first; a wide screen puts the table on top (`base.css`).
  function renderHome() {
    const today = logicalToday();
    const main = page(capitalize(homeDate()));
    main.setAttribute('data-page', 'today');
    const sub = h('p.lead.today-sub');
    const head = main.querySelector('.page-head');
    head.classList.add('has-link');
    V.append(head, [h('a.btn.btn-small.today-calendar', { href: '#/calendar', text: t('nav_calendar') }), sub]);
    const tilesBox = h('div.today-tiles');
    const goals = block(null, '.blk-today-goals');
    goals.appendChild(h('h2.h2', null, t('today_goals'), h('span.h2-note', { text: ' ' + t('today_goals_note') })));
    const goalsBox = h('div.today-goals-box', null, h('p.muted', { text: t('loading') }));
    goals.appendChild(goalsBox);
    const week = block(t('today_week'), '.blk-week');
    const weekBox = h('div.today-week-box', null, h('p.muted', { text: t('loading') }));
    week.appendChild(weekBox);
    const waiting = block(t('home_waiting'), '.blk-waiting');
    const list = h('div.waiting-box', null, h('p.muted', { text: t('loading') }));
    waiting.appendChild(list);
    const meetings = block(t('today_meetings'), '.blk-meetings');
    meetings.appendChild(h('p.empty', { text: t('today_meetings_none') }));
    V.append(main, [tilesBox, h('div.today-cols', null, h('div.today-left', null, waiting, week), h('div.today-right', null, meetings, goals))]);
    // The summary line: the deadlines of today and tomorrow and the questions waiting, as each answer comes.
    const counts = { due: null, waiting: null };
    const drawSub = function () {
      const parts = [];
      if (counts.due) parts.push(t('today_due', { n: counts.due }));
      if (counts.waiting !== null) parts.push(counts.waiting ? t('today_waiting', { n: counts.waiting }) : t('today_waiting_none'));
      sub.textContent = parts.join(' · ');
    };
    const range = C.week('rolling', today);
    api('GET', daysPath(range.from, range.to)).then(function (answer) {
      const merged = C.layers(answer);
      const tiles = C.tiles(merged.rows, today);
      V.clear(tilesBox);
      if (tiles) tilesBox.appendChild(tiles);
      else if (!merged.failed.length) tilesBox.appendChild(h('p.small.muted', { text: t('today_tiles_none') }));
      V.append(tilesBox, pluginRefusals(merged.failed));
      V.clear(weekBox);
      weekBox.appendChild(C.weekMatrix(range, merged.rows, today));
    }, function (err) {
      if (err.status === 401) return;
      [tilesBox, weekBox].forEach(function (box) {
        V.clear(box);
        box.appendChild(h('p.notice.notice-warn', { text: t('cal_failed', { m: err.message }) }));
      });
    });
    // The goals of Today (ADR-0189): the core's goals whose next step is the owner's or that are due today or
    // tomorrow, each with its due mark, the draft mark, its next step and its last fact, linked when it has an address.
    const tomorrow = C.addDays(today, 1);
    const goalItem = function (g) {
      const due = g.due === today ? 'today' : g.due === tomorrow ? 'tomorrow' : null;
      const last = g.last;
      const link = last && httpsUrl(g.link);
      return h('li.today-goal', null,
        due ? [dueMark(due), ' '] : null,
        g.draft ? [draftMark(), ' '] : null,
        h('span.today-goal-title', { text: g.gist }),
        g.next_step ? h('p.small.muted', { text: stepText(g.next_step) }) : null,
        last ? h('p.small.muted', null, t('today_goal_last') + ' ',
          link ? h('a', { href: link, target: '_blank', rel: 'noopener noreferrer', title: last.source, text: last.text }) : h('span', { title: last.source, text: last.text })) : null);
    };
    const drawGoals = function (home) {
      V.clear(goalsBox);
      if (home.goals_refusal) {
        counts.due = null;
        goalsBox.appendChild(h('p.notice.notice-warn', { text: t('today_goals_failed', { m: home.goals_refusal.message }) }));
      } else {
        const goals = Array.isArray(home.goals) ? home.goals : [];
        counts.due = goals.filter(function (g) { return g.due === today || g.due === tomorrow; }).length;
        goalsBox.appendChild(goals.length
          ? h('ul.plain-list.today-goals', null, goals.map(goalItem))
          : h('p.empty', { text: t('today_goals_none') }));
      }
      // The goals' run that left items for the next run or failed says so under the list.
      const run = home.goals_run;
      if (run && run.status === 'partial') {
        const since = typeof run.behind_from === 'string' ? run.behind_from.slice(0, 16).replace('T', ' ') : '';
        goalsBox.appendChild(h('p.small.muted', { text: t('today_goals_run_partial', { n: run.left_out, d: since }) }));
      } else if (run && run.status === 'failed') {
        goalsBox.appendChild(h('p.notice.notice-warn', { text: t('today_goals_run_failed', { m: run.error || '' }) }));
      }
      drawSub();
    };
    // "Waiting for you" is drawn from the server's list, and drawn again after a question leaves it and
    // when the owner comes back to the page, so a question answered elsewhere does not stay
    // (msg:15263). It is not redrawn while an answer is on its way or turning green.
    const drawWaiting = function (home) {
      V.clear(list);
      const proposals = Array.isArray(home.prompt_proposals) ? home.prompt_proposals : [];
      if (home.waiting_refusal) {
        state.waitingCount = proposals.length;
        renderNav();
        list.appendChild(h('p.notice.notice-warn', { text: t('home_waiting_failed', { m: home.waiting_refusal.message }) }));
      } else {
        const entries = Array.isArray(home.waiting) ? home.waiting : [];
        state.waitingCount = entries.length + proposals.length;
        renderNav();
        if (!entries.length) {
          if (!proposals.length) list.appendChild(h('p.empty', { text: t('home_waiting_none') }));
        } else {
          const count = h('b', { text: t('home_waiting_count', { n: entries.length }) });
          const lead = h('p.lead.waiting-lead', null, count, '. ', t('home_waiting_where'));
          V.append(list, [lead, V.waitingList(entries, answerWaiting, function () {
            state.waitingCount = Math.max(0, (state.waitingCount || 1) - 1);
            renderNav();
            const left = list.querySelectorAll('li.q').length;
            if (left) count.textContent = t('home_waiting_count', { n: left });
            else if (lead.parentNode) lead.parentNode.removeChild(lead);
            counts.waiting = state.waitingCount;
            drawSub();
            refreshWaiting();
          })]);
        }
      }
      if (proposals.length) list.appendChild(proposalList(proposals));
      // Without the list of questions the summary line does not claim there are none.
      counts.waiting = home.waiting_refusal ? null : state.waitingCount;
      drawSub();
    };
    const settling = function () { return list.querySelector('li.q.is-busy, li.q.is-answered') !== null; };
    const refreshWaiting = function () {
      if (route().length || !list.isConnected || settling()) return;
      api('GET', '/api/home').then(function (home) {
        if (route().length || !list.isConnected || settling()) return;
        drawWaiting(home);
        drawGoals(home);
      }, function () {});
    };
    if (homeShown) document.removeEventListener('visibilitychange', homeShown);
    homeShown = function () {
      if (!list.isConnected) { document.removeEventListener('visibilitychange', homeShown); homeShown = null; return; }
      if (!document.hidden) refreshWaiting();
    };
    document.addEventListener('visibilitychange', homeShown);
    api('GET', '/api/home').then(function (home) {
      drawWaiting(home);
      drawGoals(home);
    }, function (err) {
      if (err.status === 401) return;
      V.clear(list);
      list.appendChild(h('p.notice.notice-warn', { text: t('error', { m: err.message }) }));
      V.clear(goalsBox);
      goalsBox.appendChild(h('p.notice.notice-warn', { text: t('error', { m: err.message }) }));
    });
  }

  // ---------- the goals (ADR-0189) ----------

  function dueMark(kind) { return h('span.due.due-' + kind, { text: t('today_due_' + kind) }); }

  function draftMark() { return h('span.due', { text: t('today_goal_draft') }); }

  const STEP_KEYS = { owner: 'today_goal_step', agent: 'today_goal_step_agent', third_party: 'today_goal_step_others' };

  function stepText(step) { return t(STEP_KEYS[step.owner] || 'today_goal_step', { s: step.text }); }

  // `url` when it may be a link's target, else null.
  function httpsUrl(url) { return typeof url === 'string' && url.indexOf('https://') === 0 ? url : null; }

  const LIVE_AIMS = ['open', 'draft', 'looks_done'];
  const CLOSED_AIMS = ['done', 'rejected'];
  const AIM_COLUMNS = ['owner', 'agent', 'third_party', 'none'];

  function aimsPath(st) { return '/api/goals?state=' + st; }

  function aimClosed(goal) { return CLOSED_AIMS.indexOf(goal.state) >= 0; }

  function aimGroup(goal) {
    if (aimClosed(goal)) return 'closed';
    if (goal.state === 'looks_done') return 'looks_done';
    return goal.next_step ? goal.next_step.owner : 'none';
  }

  // A group's order: the earliest due day first, then the newest; closed goals by age alone.
  function aimOrder(a, b) {
    const x = (!aimClosed(a) && a.due) || '~';
    const y = (!aimClosed(b) && b.due) || '~';
    if (x !== y) return x < y ? -1 : 1;
    return b.id - a.id;
  }

  // The goals of `states`, one request a state: a list of every state would let closed goals crowd out live ones.
  function readAims(states) {
    return Promise.all(states.map(function (st) { return api('GET', aimsPath(st)); })).then(function (answers) {
      if (!answers.every(function (a) { return a && Array.isArray(a.aims); })) throw new Error(t('aim_odd_answer'));
      return {
        aims: answers.reduce(function (all, a) { return all.concat(a.aims); }, []),
        cut: answers.some(function (a) { return a.cut; }),
      };
    });
  }

  // A goal's marks: overdue, today or tomorrow by the owner's logical day, the due day, and the draft or closed state.
  function aimMarks(goal, today) {
    const marks = [];
    if (goal.due) {
      const kind = aimClosed(goal) ? null : goal.due < today ? 'overdue' : goal.due === today ? 'today' : goal.due === C.addDays(today, 1) ? 'tomorrow' : null;
      const year = goal.due.slice(0, 4);
      if (kind) marks.push(dueMark(kind));
      marks.push(h('span.small.aim-due', { text: t('aim_due', { d: V.dayLabel(goal.due, true) + (year === today.slice(0, 4) ? '' : ' ' + year) }) }));
    }
    if (goal.state === 'draft') marks.push(draftMark());
    if (aimClosed(goal)) marks.push(h('span.due', { text: t('aim_state_' + goal.state) }));
    return marks.length ? h('p.aim-marks', null, marks) : null;
  }

  // A source of a goal: a link when it opens at an `https` address, else its name.
  function aimSource(x) {
    const url = httpsUrl(x.link);
    return url ? h('a', { href: url, target: '_blank', rel: 'noopener noreferrer', text: url }) : h('span', { text: x.source });
  }

  function aimDetails(goal) {
    const entries = goal.journal.slice().reverse().map(function (e) {
      return h('li.aim-entry', null, h('p', { text: e.text }), h('p.small.muted', null, aimSource(e)));
    });
    const sources = goal.links.map(function (x) { return h('li.small', null, aimSource(x)); });
    return h('div.aim-details', null,
      h('h4.aim-h', { text: t('aim_done_when') }), h('p.aim-done-when', { text: goal.done_when }),
      h('h4.aim-h', { text: t('aim_journal') }),
      entries.length ? V.fold(h('ul.aim-journal'), entries, 5) : h('p.empty.small', { text: t('aim_journal_none') }),
      sources.length ? [h('h4.aim-h', { text: t('aim_sources') }), V.fold(h('ul.aim-sources'), sources, 5)] : null);
  }

  // The value of an editable field as `POST /api/goals/<id>/edit` takes it, null for none.
  function aimValue(goal, field) {
    if (field === 'next_step') return goal.next_step ? { text: goal.next_step.text, owner: goal.next_step.owner } : null;
    return goal[field] || null;
  }

  // The form of one field holding `value`; `save` gets the value to send. Its first control is `first`.
  function aimForm(id, field, value, save, cancel) {
    const name = 'aim-' + id + '-' + field;
    const step = field === 'next_step';
    const first = field === 'due'
      ? h('input', { type: 'date', id: name, value: value || '' })
      : h('textarea', { id: name, rows: '3', value: (step ? value && value.text : value) || '' });
    const owner = step ? h('select', { id: name + '-owner' }, ['owner', 'agent', 'third_party'].map(function (who) {
      return h('option', { value: who, text: t('aim_step_' + who) });
    })) : null;
    if (owner) owner.value = value ? value.owner : 'owner';
    const el = h('form.aim-form', null,
      h('label.field-label', { for: name, text: t('aim_field_' + field) }), first,
      owner ? [h('label.field-label', { for: owner.id, text: t('aim_field_owner') }), owner] : null,
      h('div.form-actions', null,
        h('button.btn.btn-small.btn-primary', { type: 'submit', text: t('aim_save') }),
        h('button.btn.btn-small', { type: 'button', text: t('aim_cancel'), onclick: cancel })));
    el.addEventListener('submit', function (ev) {
      ev.preventDefault();
      const text = first.value.trim();
      if (step) save(text ? { text: text, owner: owner.value } : null);
      else save(field === 'due' ? text || null : text);
    });
    return { el: el, first: first };
  }

  // A failed read: why, and a button that reads again.
  function aimsFailed(err, again) {
    return h('div.notice.notice-warn.aims-failed', null, h('p', { text: t('today_goals_failed', { m: err.message }) }),
      h('button.btn.btn-small', { type: 'button', text: t('aim_retry'), onclick: again }));
  }

  function focusLost() { return !document.activeElement || document.activeElement === document.body; }

  // Goals (ADR-0189): the live goals by whose step it is, those that look done apart, the closed ones behind a switch.
  // Each goal keeps one element for the life of the page, and only a goal whose place changed is moved, so an answer
  // about one goal leaves the focus and the open form of another alone. Nothing is shown before the server says it:
  // after every change, accepted or not, the goal is read again.
  function renderGoals() {
    const today = logicalToday();
    const main = page(t('nav_goals'));
    main.setAttribute('data-page', 'goals');
    const groups = {};
    const items = {};
    const seen = { live: false, closed: false, cut: false };
    let notes = [];

    const group = function (key, extra) {
      const g = { count: h('span.bcol-count'), list: h('ul.aim-list'), empty: AIM_COLUMNS.indexOf(key) >= 0 || key === 'closed' ? h('p.empty.small', { text: t('aim_empty_' + key) }) : null };
      g.el = h('section.bcol.aims-' + key, { 'aria-label': t('aim_col_' + key) },
        h('h2.bcol-head', null, h('span', { text: t('aim_col_' + key) }), g.count), extra, g.list, g.empty);
      groups[key] = g;
      return g.el;
    };

    const all = function () { return Object.keys(items).map(function (id) { return items[id]; }); };

    const tally = function () {
      const counts = {};
      all().forEach(function (item) { counts[item.group] = (counts[item.group] || 0) + 1; });
      Object.keys(groups).forEach(function (key) {
        const n = counts[key] || 0;
        const read = key === 'closed' ? seen.closed : seen.live;
        groups[key].count.textContent = read ? String(n) : '';
        if (groups[key].empty) groups[key].empty.hidden = !read || n > 0;
      });
      const bare = all().every(function (item) { return item.group === 'closed'; });
      groups.looks_done.el.hidden = !groups.looks_done.list.firstChild;
      columns.hidden = !seen.live || (bare && !notes.length);
      none.hidden = !seen.live || !bare || seen.cut;
    };

    const drop = function (item) {
      item.turn += 1;
      item.el.remove();
      delete items[item.goal.id];
    };

    const place = function (item) {
      const key = aimGroup(item.goal);
      let after = null;
      all().forEach(function (other) {
        if (other === item || other.group !== key || aimOrder(other.goal, item.goal) < 0) return;
        if (!after || aimOrder(other.goal, after.goal) < 0) after = other;
      });
      const cards = Array.from(groups[key].list.children).filter(function (el) { return !el.classList.contains('aim-gone'); });
      const at = cards.indexOf(item.el);
      if (at < 0 || cards[at + 1] !== (after ? after.el : undefined)) groups[key].list.insertBefore(item.el, after ? after.el : null);
      item.group = key;
    };

    const draw = function (item) {
      const goal = item.goal;
      const closed = aimClosed(goal);
      item.keys = {};
      const button = function (name, cls, text, onclick) {
        item.keys[name] = h('button.btn.btn-small' + cls, { type: 'button', text: text, onclick: onclick });
        return item.keys[name];
      };
      item.toggle.disabled = false;
      item.toggle.textContent = goal.gist;
      item.toggle.setAttribute('aria-expanded', item.open ? 'true' : 'false');
      V.clear(item.face);
      V.append(item.face, [aimMarks(goal, today), goal.next_step ? h('p.small.aim-step', { text: stepText(goal.next_step) }) : null]);
      V.clear(item.more);
      if (item.unread) {
        item.more.appendChild(h('div.form-actions', null, button('retry', '', t('aim_retry'), function () {
          begin(item);
          item.note.textContent = t('loading');
          item.keys.retry.disabled = true;
          read(item, '', ['retry']);
        })));
        return;
      }
      if (!closed && (item.open || goal.state === 'looks_done')) {
        const sure = goal.state === 'looks_done';
        const close = function (st) {
          return function () {
            if (!(sure && st === 'done') && !window.confirm(t('aim_close_ask'))) return;
            act(item, 'state', { state: st }, [st]);
          };
        };
        item.more.appendChild(h('div.form-actions', null,
          button('done', sure ? '.btn-primary' : '', t(sure ? 'aim_confirm_done' : 'aim_done'), close('done')),
          button('rejected', '', t('aim_rejected'), close('rejected'))));
      }
      if (!item.open) return;
      if (item.loading) { item.more.appendChild(h('p.muted.small', { text: t('loading') })); return; }
      if (!closed) {
        item.more.appendChild(h('div.form-actions', null, ['gist', 'due', 'next_step'].map(function (field) {
          const b = button(field, '', t('aim_edit_' + field), function () { edit(item, item.edit && item.edit.field === field ? null : field, field); });
          b.setAttribute('aria-expanded', item.edit && item.edit.field === field ? 'true' : 'false');
          return b;
        })));
        if (item.edit) {
          const field = item.edit.field;
          const form = aimForm(goal.id, field, item.edit.value, function (value) {
            item.edit.value = value;
            const body = {};
            body[field] = value;
            act(item, 'edit', body, ['first', field]);
          }, function () { edit(item, null, field); });
          item.keys.first = form.first;
          item.more.appendChild(form.el);
        }
      }
      item.more.appendChild(aimDetails(goal));
    };

    // Opens the form of `field`, or closes the open one for null and gives the focus back to the button `from`.
    const edit = function (item, field, from) {
      item.edit = field ? { field: field, value: aimValue(item.goal, field) } : null;
      item.note.textContent = '';
      draw(item);
      item.keys[field ? 'first' : from].focus();
    };

    const begin = function (item) {
      notes.forEach(function (el) { el.remove(); });
      notes = [];
      item.note.textContent = '';
      tally();
    };

    // Shows the goal as last read under `words`; the focus stays, or goes to the first of `back` that is still there.
    const settle = function (item, words, back) {
      const at = document.activeElement;
      const inside = Boolean(at && item.el.contains(at));
      const held = inside ? Object.keys(item.keys).filter(function (k) { return item.keys[k] === at; }) : [];
      const refocus = inside || (back.length > 0 && focusLost());
      item.busy = false;
      item.loading = false;
      if (aimClosed(item.goal) && item.group !== 'closed') {
        const said = h('li.aim-gone', { tabindex: '-1', text: [words, t('aim_now_closed', { g: item.goal.gist, s: t('aim_state_' + item.goal.state) })].filter(Boolean).join(' ') });
        groups[item.group].list.insertBefore(said, item.el);
        notes.push(said);
        item.open = false;
        item.edit = null;
        if (closedSwitch.checked) { draw(item); place(item); } else drop(item);
        tally();
        if (refocus) said.focus();
        return;
      }
      item.note.textContent = words;
      draw(item);
      place(item);
      tally();
      if (!refocus) return;
      const key = held.concat(back).find(function (k) { return item.keys[k]; });
      const target = key ? item.keys[key] : item.toggle;
      if (document.activeElement !== target) target.focus();
    };

    // Reads the goal whole and settles it under `words`, with `known` after them once its state is known.
    const read = function (item, words, back, known) {
      item.turn += 1;
      const turn = item.turn;
      item.loading = true;
      item.unread = false;
      api('GET', '/api/goals/' + item.goal.id).then(function (goal) {
        if (!goal || !Array.isArray(goal.journal) || !Array.isArray(goal.links)) throw new Error(t('aim_odd_answer'));
        if (turn !== item.turn) return;
        item.goal = goal;
        // A change whose answer was lost may have been made: its form has nothing left to save.
        if (item.edit && JSON.stringify(item.edit.value) === JSON.stringify(aimValue(goal, item.edit.field))) item.edit = null;
        settle(item, [words, known].filter(Boolean).join(' '), back);
      }).then(null, function (err) {
        if (err.status === 401 || turn !== item.turn) return;
        item.unread = true;
        settle(item, [words, t('aim_unread', { m: err.message })].filter(Boolean).join(' '), back);
      });
    };

    // One change of a goal: its controls are locked until the goal is read again.
    const act = function (item, what, body, back) {
      begin(item);
      item.turn += 1;
      item.busy = true;
      item.note.textContent = t('aim_saving');
      ['button', 'input', 'textarea', 'select'].forEach(function (tag) {
        item.el.querySelectorAll(tag).forEach(function (el) { el.disabled = true; });
      });
      api('POST', '/api/goals/' + item.goal.id + '/' + what, body).then(function () {
        item.edit = null;
        read(item, t('aim_saved'), back);
      }, function (err) {
        if (err.status === 401) return;
        if (err.code === 'network') read(item, t('aim_lost'), back, t('aim_shown_true'));
        else read(item, t('aim_refused', { m: err.message }), back);
      });
    };

    const add = function (goal) {
      const item = { goal: goal, group: null, open: false, busy: false, loading: false, unread: false, edit: null, turn: 0, keys: {} };
      item.toggle = h('button.aim-open', { type: 'button', onclick: function () {
        begin(item);
        item.open = !item.open;
        item.edit = null;
        if (item.open) read(item, '', []);
        draw(item);
      } });
      item.face = h('div.aim-face');
      item.note = h('p.small.aim-note', { role: 'status' });
      item.more = h('div.aim-more');
      item.el = h('li.aim', { 'data-goal': goal.id }, h('h3.aim-title', null, item.toggle), item.face, item.note, item.more);
      draw(item);
      place(item);
      items[goal.id] = item;
    };

    // A goal closed since its list was read stands in both answers: the newer one is right.
    const fill = function (aims) {
      aims.forEach(function (goal) {
        const known = items[goal.id];
        if (known && known.busy) return;
        if (known) drop(known);
        add(goal);
      });
    };

    const top = h('div.aims-top');
    const none = h('p.empty', { text: t('aim_empty_page'), hidden: true });
    const columns = h('div.aims-columns', null, AIM_COLUMNS.map(function (key) { return group(key); }));
    const load = function (again) {
      V.clear(top);
      top.appendChild(h('p.muted', { text: t('loading') }));
      readAims(LIVE_AIMS).then(function (found) {
        V.clear(top);
        if (found.cut) top.appendChild(h('p.notice', { text: t('aim_cut') }));
        seen.live = true;
        seen.cut = found.cut;
        fill(found.aims);
        tally();
        if (again && focusLost()) main.focus({ preventScroll: true });
      }).then(null, function (err) {
        if (err.status === 401) return;
        V.clear(top);
        const failed = aimsFailed(err, function () { load(true); });
        top.appendChild(failed);
        if (again && focusLost()) failed.querySelector('button').focus();
      });
    };

    let closedTurn = 0;
    const closedTop = h('div.aims-top');
    const closedSwitch = h('input.switch', { type: 'checkbox', role: 'switch', id: 'aims-closed' });
    const loadClosed = function () {
      closedTurn += 1;
      const turn = closedTurn;
      seen.closed = false;
      all().forEach(function (item) { if (item.group === 'closed') drop(item); });
      V.clear(closedTop);
      tally();
      if (!closedSwitch.checked) return;
      closedTop.appendChild(h('p.muted', { text: t('loading') }));
      readAims(CLOSED_AIMS).then(function (found) {
        if (turn !== closedTurn) return;
        V.clear(closedTop);
        if (found.cut) closedTop.appendChild(h('p.notice', { text: t('aim_cut') }));
        seen.closed = true;
        fill(found.aims);
        tally();
      }).then(null, function (err) {
        if (err.status === 401 || turn !== closedTurn) return;
        V.clear(closedTop);
        closedTop.appendChild(aimsFailed(err, function () { loadClosed(); closedSwitch.focus(); }));
      });
    };
    closedSwitch.addEventListener('change', loadClosed);

    V.append(main, [top, none,
      group('looks_done', h('p.small.muted.aims-ask', { text: t('aim_ask_looks_done') })),
      columns,
      group('closed', [h('label.fn-switch', { for: closedSwitch.id }, closedSwitch, t('aim_show_closed')), closedTop])]);
    tally();
    load(false);
  }

  // ---------- the calendar (ADR-0187) ----------

  function daysPath(from, to) { return '/api/days?from=' + from + '&to=' + to; }

  // One line per plugin that refused its days (`failed` of `C.layers`).
  function pluginRefusals(failed) {
    return failed.map(function (entry) {
      return h('p.small.notice.notice-warn', { text: t('cal_plugin_failed', { p: entry.title || entry.plugin, m: entry.refusal ? entry.refusal.message : '' }) });
    });
  }

  // The week's start chosen in this browser: the last 7 days (default), from Monday or from Sunday.
  function weekSetting() { return C.weekMode(store.get('week')); }

  // The layers the owner turned off in the calendar's filter, kept in this browser.
  function hiddenLayers() {
    const out = {};
    String(store.get('layers_off') || '').split(',').filter(Boolean).forEach(function (id) { out[id] = true; });
    return out;
  }

  function setLayer(id, on) {
    const off = hiddenLayers();
    if (on) delete off[id]; else off[id] = true;
    store.set('layers_off', Object.keys(off).join(','));
  }

  // The range a calendar route shows: `#/calendar` and `#/calendar/week[/<day>]` the week of the day (today by
  // default) under the week setting, `#/calendar/month[/<YYYY-MM>]` the month's grid.
  function calendarRange(parts, today) {
    if (parts[1] === 'month') {
      const m = C.isMonth(parts[2]) ? parts[2] : today.slice(0, 7);
      return { kind: 'month', range: C.month(m, weekSetting()) };
    }
    const anchor = C.isDay(parts[2]) ? parts[2] : today;
    return { kind: 'week', range: C.week(weekSetting(), anchor) };
  }

  function renderCalendar(parts) {
    const today = logicalToday();
    const view = calendarRange(parts, today);
    const range = view.range;
    const week = view.kind === 'week';
    const main = page(week ? capitalize(C.weekTitle(range, today)) : C.monthTitle(range.month));
    main.setAttribute('data-page', 'calendar');
    const anchor = week ? (C.isDay(parts[2]) ? parts[2] : today) : range.month;
    const base = week ? '#/calendar/week/' : '#/calendar/month/';
    const prev = week ? C.addDays(anchor, -7) : C.addMonths(anchor, -1);
    const next = week ? C.addDays(anchor, 7) : C.addMonths(anchor, 1);
    const tools = h('div.cal-toolbar', null,
      h('div.cal-seg', { role: 'group' },
        h('a' + (week ? '.is-on' : ''), { href: '#/calendar/week', 'aria-current': week ? 'page' : null, text: t('cal_week') }),
        h('a' + (week ? '' : '.is-on'), { href: '#/calendar/month', 'aria-current': week ? null : 'page', text: t('cal_month') })),
      h('div.cal-nav', null,
        h('a.btn.btn-icon', { href: base + prev, 'aria-label': t(week ? 'cal_prev_week' : 'cal_prev_month'), text: '‹' }),
        h('a.btn.btn-ghost', { href: week ? '#/calendar/week' : '#/calendar/month', text: t('day_today') }),
        h('a.btn.btn-icon', { href: base + next, 'aria-label': t(week ? 'cal_next_week' : 'cal_next_month'), text: '›' })));
    main.querySelector('.page-head').appendChild(tools);
    const filterBox = h('div.cal-filter-box');
    const body = h('div.cal-body', null, h('p.muted', { text: t('loading') }));
    V.append(main, [filterBox, body]);
    api('GET', daysPath(range.from, range.to)).then(function (answer) {
      const merged = C.layers(answer);
      const draw = function () {
        const hidden = hiddenLayers();
        V.clear(filterBox);
        filterBox.appendChild(C.layerFilter(merged.rows, hidden, function (id, on) { setLayer(id, on); draw(); }));
        V.clear(body);
        body.appendChild(week ? C.weekMatrix(range, merged.rows, today, hidden) : C.monthGrid(range, merged.rows, today, hidden));
        V.append(body, pluginRefusals(merged.failed));
      };
      draw();
    }, function (err) {
      if (err.status === 401) return;
      V.clear(body);
      body.appendChild(h('p.notice.notice-warn', { text: t('cal_failed', { m: err.message }) }));
    });
  }

  // A past day (ADR-0187): the plugins' records of the day with links into their tabs; the day's summary written by
  // the secretary comes from its own store.
  function renderDay(day) {
    const today = logicalToday();
    if (!C.isDay(day) || day >= today) {
      const main = page(t('day_title_unknown'));
      main.appendChild(h('p', null, t('day_only_past'), ' ', h('a', { href: '#/', text: t('nav_home') })));
      return;
    }
    const main = page(capitalize(V.dayLabel(day)) + ' ' + day.slice(0, 4));
    main.setAttribute('data-page', 'day');
    const nav = h('div.day-nav', null,
      h('a.day-back', { href: '#/calendar/week/' + (weekSetting() === 'rolling' && C.addDays(day, 3) < today ? C.addDays(day, 3) : weekSetting() === 'rolling' ? today : day), text: t('day_back') }),
      h('span.day-arrows', null,
        h('a.btn.btn-icon', { href: '#/day/' + C.addDays(day, -1), 'aria-label': t('day_prev'), text: '‹' }),
        h('a.btn.btn-icon', { href: C.addDays(day, 1) < today ? '#/day/' + C.addDays(day, 1) : '#/', 'aria-label': t('day_next'), text: '›' })));
    const headEl = main.querySelector('.page-head');
    headEl.insertBefore(nav, headEl.firstChild);
    const summary = block(t('day_summary'), '.blk-day-summary');
    const summaryBox = h('div.day-summary-box', null, h('p.muted', { text: state.session.day_summaries ? t('loading') : t('day_summary_none') }));
    summary.appendChild(summaryBox);
    if (state.session.day_summaries) loadDaySummary(day, summaryBox, 0);
    const records = block(t('day_records'), '.blk-day-records');
    const recordsBox = h('div', null, h('p.muted', { text: t('loading') }));
    records.appendChild(recordsBox);
    V.append(main, [summary, records]);
    api('GET', daysPath(day, day)).then(function (answer) {
      const merged = C.layers(answer);
      V.clear(recordsBox);
      recordsBox.appendChild(C.dayRecords(day, merged.rows, today));
    }, function (err) {
      if (err.status === 401) return;
      V.clear(recordsBox);
      recordsBox.appendChild(h('p.notice.notice-warn', { text: t('cal_failed', { m: err.message }) }));
    });
  }

  // The day summary of a past day (ADR-0188): the engine's stored one, or written on this first opening, asked
  // again every 5 s while it is `pending` (at most 15 minutes: a generation may take two model requests and the
  // archive's walk), as long as this page is shown; a page drawn again starts its own chain and ends this one.
  let daySummaryBox = null;
  function loadDaySummary(day, box, tries) {
    if (!tries) daySummaryBox = box;
    const shown = function () { const parts = route(); return daySummaryBox === box && parts[0] === 'day' && parts[1] === day; };
    api('GET', '/api/days/' + day + '/summary').then(function (answer) {
      if (!shown()) return;
      V.clear(box);
      if (answer.state === 'ready' && answer.summary) {
        box.appendChild(daySummary(answer.summary));
      } else if (answer.state === 'pending') {
        box.appendChild(h('p.muted.day-summary-pending', { role: 'status', text: t('day_summary_pending') }));
        if (tries < 180) window.setTimeout(function () { if (shown()) loadDaySummary(day, box, tries + 1); }, 5000);
      } else if (answer.state === 'failed') {
        box.appendChild(h('p.notice.notice-warn', { text: answer.reason ? t('day_summary_failed', { m: answer.reason }) : t('day_summary_failed_generic') }));
      } else {
        box.appendChild(h('p.muted', { text: t('day_summary_none') }));
      }
    }, function (err) {
      if (err.status === 401 || !shown()) return;
      V.clear(box);
      box.appendChild(err.code === 'not_configured' ? h('p.muted', { text: t('day_summary_none') })
        : h('p.notice.notice-warn', { text: t('day_summary_unavailable', { m: err.message }) }));
    });
  }

  // A stored day summary: its prose, its events with their time and source, its people, and when it was written.
  function daySummary(summary) {
    const text = String(summary.text || '').trim();
    const events = Array.isArray(summary.events) ? summary.events : [];
    const people = Array.isArray(summary.people) ? summary.people : [];
    const paragraphs = text ? text.split(/\n\s*\n/).map(function (p) { return h('p.day-summary-text', { text: p.trim() }); }) : [];
    const sourceOf = function (src) {
      const kind = src && ['mail', 'chat', 'plugin', 'other'].indexOf(src.kind) >= 0 ? src.kind : 'other';
      return t('day_source_' + kind) + (src && src.label ? ': ' + src.label : '');
    };
    const out = h('div.day-summary');
    if (!paragraphs.length && !events.length && !people.length) out.appendChild(h('p.empty', { text: t('day_summary_empty') }));
    V.append(out, paragraphs);
    if (events.length) {
      out.appendChild(h('h3.h3', { text: t('day_summary_events') }));
      out.appendChild(h('ul.plain-list.day-events', null, events.map(function (e) {
        return h('li.day-event', null, e.time ? h('span.li-time', { text: e.time }) : null,
          h('span.li-text', { text: e.text || '' }), h('span.day-event-src.small.muted', { text: sourceOf(e.source) }));
      })));
    }
    if (people.length) {
      out.appendChild(h('h3.h3', { text: t('day_summary_people') }));
      out.appendChild(h('ul.plain-list.day-people', null, people.map(function (p) {
        return h('li.day-person', null, h('b', { text: p.name || '' }), p.note ? ' — ' + p.note : '');
      })));
    }
    if (summary.generated_local) {
      out.appendChild(h('p.small.muted.day-summary-at', { text: summary.model
        ? t('day_summary_written_by', { at: whenText(summary.generated_local), model: summary.model })
        : t('day_summary_written', { at: whenText(summary.generated_local) }) }));
    }
    return out;
  }

  // The agent's proposals of a core prompt waiting for the owner: each opens its prompt's page,
  // where the owner reads the text and confirms or rejects it.
  function proposalList(proposals) {
    return h('ul.plain-list.proposal-list', null, proposals.map(function (p) {
      return h('li.proposal', null,
        h('p.proposal-q', null, h('b', { text: t('home_proposal', { p: corePromptTitle(p.id) }) }), p.reason ? ': ' + p.reason : ''),
        h('p.small', null,
          p.at_local ? h('span.muted', { text: whenText(p.at_local) + ' · ' }) : null,
          h('a', { href: SECRETARY + '/_core/' + encodeURIComponent(p.id), text: t('home_proposal_open') })));
    }));
  }

  // A waiting question answered from Home: one call of the plugin's `<plugin>_waiting` tool
  // with `{answer: {id, option}}` (C12, the host's `waiting` op).
  // The count on the tab follows when the question leaves the list (`drawWaiting`).
  function answerWaiting(entry, option) {
    return callTool(entry.plugin, entry.plugin + '_waiting', { answer: { id: entry.id, option: option } });
  }

  // Turns plugin `p` on or off through the host and puts its fresh entry into the list; resolves with it.
  function setEnabled(p, want) {
    return api('POST', '/api/plugins/' + encodeURIComponent(p.name) + '/toggle', { enabled: want }).then(function (entry) {
      state.views = {};
      const fresh = entry && typeof entry === 'object' ? Object.assign({}, p, entry) : Object.assign({}, p, { enabled: want });
      const list = state.plugins || [];
      const at = list.findIndex(function (x) { return x.name === p.name; });
      if (at >= 0) list[at] = fresh;
      return fresh;
    });
  }

  function toggleSwitch(p, onDone) {
    const id = 'sw-' + p.name;
    const input = h('input.switch', { type: 'checkbox', role: 'switch', id: id, checked: p.enabled });
    input.addEventListener('change', function () {
      const want = input.checked;
      input.disabled = true;
      setEnabled(p, want).then(function (fresh) {
        input.disabled = false;
        onDone(fresh, null);
      }, function (err) {
        input.checked = !want;
        input.disabled = false;
        onDone(p, err);
      });
    });
    return input;
  }

  function pluginCard(p) {
    const note = h('p.fn-note', { role: 'status' });
    const stateText = h('span.fn-state' + (p.enabled ? '.is-on' : ''), { text: p.enabled ? t('fn_on') : t('fn_off') });
    const sw = toggleSwitch(p, function (fresh, err) {
      if (err) { note.textContent = t('fn_failed', { m: err.message }); return; }
      stateText.textContent = fresh.enabled ? t('fn_on') : t('fn_off');
      stateText.classList.toggle('is-on', fresh.enabled);
      card.classList.toggle('is-on', fresh.enabled);
      open.hidden = !hasTab(fresh);
      note.textContent = fresh.enabled ? t('fn_on_note', { t: fresh.title }) : t('fn_off_note');
    });
    const open = h('a.btn.btn-small.fn-open', { href: '#/tab/' + encodeURIComponent(p.name), 'aria-label': t('fn_open_of', { t: p.title }), text: t('fn_open') });
    open.hidden = !hasTab(p);
    const card = h('li.fn' + (p.enabled ? '.is-on' : '') + (p.class === 'developer' ? '.fn-dev' : ''), { 'data-plugin': p.name },
      h('div.fn-head', null,
        h('label.fn-name', { for: sw.id, text: p.title }),
        h('span.fn-switch', null, open, sw, stateText)),
      h('p.fn-summary', { text: p.summary }),
      h('p.fn-meta.small.muted', null,
        t('fn_data_kept'), ' ',
        t('fn_version', { v: p.version }),
        p.settings_count ? [', ', h('a', { href: '#/settings/plugins/' + encodeURIComponent(p.name), text: t('fn_settings_count', { n: p.settings_count }) })]
          : hasSettingsView(p) ? [', ', h('a', { href: '#/settings/plugins/' + encodeURIComponent(p.name), text: t('tab_settings') })] : null),
      note);
    return card;
  }

  function renderPlugins() {
    const main = page(t('fn_title'), t('fn_lead'));
    hostDown(main);
    if (!state.plugins) return;
    const product = state.plugins.filter(function (p) { return p.class !== 'developer' && !isConnector(p); });
    const dev = state.plugins.filter(function (p) { return p.class === 'developer'; });
    if (!product.length && !dev.length) { main.appendChild(h('p.empty', { text: t('fn_none') })); return; }
    if (product.length) main.appendChild(h('ul.fns', null, product.map(pluginCard)));
    if (dev.length) {
      const b = block(t('fn_dev_title'), '.blk-dev');
      V.append(b, [h('p.muted', { text: t('fn_dev_lead') }), h('ul.fns.fns-dev', null, dev.map(pluginCard))]);
      main.appendChild(b);
    }
  }

  function renderOff(p) {
    const main = page(t('tab_off_title', { t: p.title }), t('tab_off_text'));
    main.querySelector('.page-head').classList.add('is-off');
    const note = h('p.fn-note', { role: 'status' });
    const button = h('button.btn.btn-primary', {
      type: 'button',
      text: t('fn_turn_on'),
      onclick: function () {
        button.disabled = true;
        api('POST', '/api/plugins/' + encodeURIComponent(p.name) + '/toggle', { enabled: true }).then(function (entry) {
          state.views = {};
          Object.assign(p, entry || { enabled: true });
          render();
        }, function (err) { button.disabled = false; note.textContent = t('fn_failed', { m: err.message }); });
      },
    });
    V.append(main, [h('div.off-actions', null, button), note]);
  }

  function renderTab(name) {
    if (!state.plugins) { const main = page(name); hostDown(main); return; }
    const p = plugin(name);
    if (!p) { page(t('tab_unknown')); return; }
    if (!p.enabled) { renderOff(p); return; }
    const main = page(p.title);
    // The plugin's settings live only in Settings → Plugins → <plugin> (ADR-0130 section 10): the tab links there.
    if (hasSettings(p)) {
      const head = main.querySelector('.page-head');
      head.classList.add('has-link');
      head.appendChild(h('a.gear', { href: pluginSettingsHref(p), title: t('tab_settings_of', { t: p.title }) },
        h('span.gear-icon', { 'aria-hidden': 'true', text: '⚙' }), h('span.gear-text', { text: t('tab_settings') })));
    }
    const dayBar = h('div.daybar');
    const body = h('div.view');
    // The day comes first; a plugin's sources are on its settings page, behind the gear (the owner, msg:18550).
    V.append(main, [dayBar, body]);
    // A view spec changes only with the plugin's version: kept for this page's life, dropped
    // when a plugin is turned on or off.
    const viewKey = name + '/' + I.lang();
    const view = state.views[viewKey]
      ? Promise.resolve(state.views[viewKey])
      : api('GET', viewPath(name)).then(function (spec) { state.views[viewKey] = spec; return spec; });
    view.then(function (spec) {
      const today = logicalToday();
      // A link from the calendar's day page names its day: `#/tab/<plugin>?day=YYYY-MM-DD`.
      const asked = routeQuery().day;
      if (!state.day && C.isDay(asked) && asked <= today) state.day = asked;
      if (!state.day) state.day = today;
      const draw = function () {
        const batched = callBatcher();
        const ctx = {
          plugin: name,
          day: state.day,
          today: today,
          api: api,
          callTool: callTool,
          pluginTitle: pluginTitle,
          substitute: function (args) { return substitute(args, state.day, today); },
          call: function (comp, extra) {
            const args = Object.assign({}, substitute(comp.args || {}, state.day, today), extra || {});
            return batched(comp.plugin || name, comp.tool, args);
          },
          refresh: draw,
        };
        // A day picked in a table (a `matrix` row) becomes the day bar's day, as its arrows do.
        if (V.usesDay(spec)) {
          ctx.selectDay = function (d) { if (d <= today && d !== state.day) { state.day = d; draw(); } };
          drawDayBar(dayBar, today, draw);
        }
        V.renderView(body, spec, ctx);
      };
      draw();
    }, function (err) {
      if (err.status === 401) return;
      if (err.code === 'off') { p.enabled = false; renderOff(p); return; }
      body.appendChild(h('p.notice.notice-warn', { text: t('error', { m: err.message }) }));
    });
  }

  function viewPath(name) {
    return '/api/plugins/' + encodeURIComponent(name) + '/view/web';
  }

  // The data a page asks for first, when it does not depend on the settings: asked at once.
  function prefetchPage(parts) {
    const p = parts[0] || '';
    if (p === '') {
      prefetch('/api/home');
      if (logicalToday()) prefetch(daysPath(C.week('rolling', logicalToday()).from, logicalToday()));
    } else if (p === 'goals') LIVE_AIMS.forEach(function (st) { prefetch(aimsPath(st)); });
    else if (p === 'calendar' && logicalToday()) prefetch(daysPath(calendarRange(parts, logicalToday()).range.from, calendarRange(parts, logicalToday()).range.to));
    else if (p === 'board' && parts[1]) prefetch('/api/board/card/' + encodeURIComponent(parts[1]));
    else if (p === 'board' || p === 'agents') prefetch('/api/board');
    else if (p === 'tab' && parts[1] && !state.views[parts[1] + '/' + I.lang()]) prefetch(viewPath(parts[1]));
    else if (p === 'settings' && parts[1] === 'models') prefetch('/api/models');
    else if (p === 'settings' && parts[1] === 'connectors' && !parts[2]) prefetch('/api/connectors');
  }

  function drawDayBar(bar, today, redraw) {
    V.clear(bar);
    const picker = h('input.day-input', { type: 'date', id: 'day', value: state.day, max: today });
    picker.addEventListener('change', function () {
      if (/^\d{4}-\d{2}-\d{2}$/.test(picker.value)) { state.day = picker.value; redraw(); }
    });
    const move = function (n) { return function () { state.day = addDays(state.day, n); redraw(); }; };
    V.append(bar, [
      h('button.btn.btn-icon', { type: 'button', 'aria-label': t('day_prev'), text: '‹', onclick: move(-1) }),
      h('label.day-label', { for: 'day' }, h('span.day-name', { text: capitalize(V.dayLabel(state.day)) })),
      picker,
      h('button.btn.btn-icon', { type: 'button', 'aria-label': t('day_next'), text: '›', onclick: move(1), disabled: state.day >= today }),
      state.day !== today ? h('button.linkish', { type: 'button', text: t('day_today'), onclick: function () { state.day = today; redraw(); } }) : null,
    ]);
  }

  function renderSettings() {
    const main = page(t('set_title'));
    main.setAttribute('data-page', 'settings');
    settingsTabs(main, 'general');
    // This browser's preferences: the language and the calendar's week.
    const browser = block(t('set_browser'), '.blk-browser');
    const langSelect = h('select', { id: 'lang' }, I.LANGS.map(function (l) { return h('option', { value: l, text: l === 'ru' ? 'Русский' : 'English' }); }));
    langSelect.value = I.lang();
    langSelect.addEventListener('change', function () {
      store.set('lang', langSelect.value);
      applyLang(langSelect.value);
      renderChrome();
      loadPlugins().then(render, render);
    });
    // The calendar's week (ADR-0187): the last 7 days by default, or from Monday or from Sunday; this browser's choice.
    const weekSelect = h('select', { id: 'week' }, C.WEEK_MODES.map(function (m) { return h('option', { value: m, text: t('set_week_' + m) }); }));
    weekSelect.value = weekSetting();
    weekSelect.addEventListener('change', function () { store.set('week', C.weekMode(weekSelect.value)); });
    V.append(browser, [h('div.field', null, h('label.field-label', { for: 'lang', text: t('set_language') }), langSelect,
      h('p.small.muted', { text: t('set_language_note', { l: state.session ? state.session.language : '' }) })),
      h('div.field', null, h('label.field-label', { for: 'week', text: t('set_week') }), weekSelect,
        h('p.small.muted', { text: t('set_week_note') }))]);
    main.appendChild(browser);

    // Time: the zone and the day's start from paseka.toml, read-only; the quiet window and the times of
    // the one evening summary and the goals' morning summary, core settings kept by the plugin host
    // (ADR-0139, ADR-0143), editable here.
    const s = state.settings || {};
    const time = block(t('set_core'), '.blk-time');
    const quiet = h('dd.quiet-window', null, h('span.muted', { text: t('loading') }));
    const evening = h('dd.summary-time');
    const morning = h('dd.summary-time');
    const summary = h('div.core-settings');
    V.append(time, [
      h('dl.kvs', null,
        h('dt', { text: t('set_timezone') }), h('dd', { text: s.timezone || t('set_unset_tz') }),
        h('dt', { text: t('set_day_start') }), h('dd', null, s.day_start || t('set_unset_day'), h('span.small.muted', { text: ' ' + t('set_day_start_note') })),
        h('dt', { text: t('set_quiet') }), quiet,
        h('dt', { text: t('set_summary_time') }), evening,
        h('dt', { text: t('set_morning_time') }), morning),
      h('p.small.muted', { text: t('set_readonly') }),
      summary,
    ]);
    main.appendChild(time);
    // How the core talks about the owner's goals (ADR-0143 section 4): its own block, not a list in Time.
    const goals = block(t('set_goals'), '.blk-goals');
    goals.appendChild(h('p.muted', { text: t('loading') }));
    main.appendChild(goals);
    api('GET', '/api/core-settings').then(function (entries) {
      const list = Array.isArray(entries) ? entries : [];
      const byKey = {};
      list.forEach(function (e) { byKey[e.key] = e; });
      V.clear(quiet);
      quietWindow(quiet, byKey);
      summaryTime(evening, byKey.summary_time, 'set_summary_time', 'set_summary_note');
      summaryTime(morning, byKey.morning_summary_time, 'set_morning_time', 'set_morning_note');
      // A core setting no block draws yet still has its generic form.
      const rest = list.filter(function (e) { return OWN_KEYS.indexOf(e.key) < 0; });
      if (rest.length) summary.appendChild(V.settingsForm('core', rest, { api: api, today: logicalToday(), path: '/api/core-settings' }));
      goalNudges(goals, byKey);
    }, function (err) {
      V.clear(quiet);
      goals.lastChild.textContent = t('component_failed', { m: err.message });
    });
    // The notice goes into the head: the blocks keep their places in the grid.
    hostDown(main.querySelector('.page-head'));

    // The server: what this install really is; no plan, no price.
    const srv = s.server || {};
    const server = block(t('set_server'), '.blk-server');
    V.append(server, [
      h('dl.kvs', null,
        srv.name ? [h('dt', { text: t('set_server_name') }), h('dd', { text: srv.name })] : null,
        srv.address ? [h('dt', { text: t('set_server_address') }), h('dd', { text: srv.address })] : null,
        h('dt', { text: t('set_server_version') }),
        h('dd', null, s.version || (state.session && state.session.version) || '', ' · ',
          h('a', { href: 'https://github.com/pasekahq/paseka', rel: 'noopener noreferrer', text: t('set_source') }))),
    ]);
    main.appendChild(server);

    const session = block(t('set_session'), '.blk-session');
    V.append(session, [h('p.muted', { text: t('set_session_text') }), h('button.btn', { type: 'button', text: t('logout'), onclick: logout })]);
    main.appendChild(session);
  }

  // ---------- Settings → General: the quiet window and the goal nudges (ADR-0143 section 4) ----------

  // The core settings drawn by a block of their own rather than by the generic form.
  const GOAL_KEYS = ['goal_nudges', 'goal_nudges_intensity', 'goal_nudges_exclude',
    'goal_nudges_lone_message', 'goal_nudges_max_per_day', 'goal_nudges_min_gap_hours',
    'aim_reminders', 'aim_reminders_step_days', 'aim_reminders_step_every_days',
    'aim_reminders_due_days', 'aim_reminders_silence_days', 'aim_reminders_still_needed_days'];
  const OWN_KEYS = ['summary_time', 'morning_summary_time', 'quiet_start', 'quiet_end'].concat(GOAL_KEYS);

  // One core setting saved by the host, which checks and refuses it; the note says how it went.
  function coreSave(key, value, note) {
    note.textContent = t('loading');
    return api('POST', '/api/core-settings', { key: key, value: value }).then(function (saved) {
      note.textContent = t('settings_saved');
      return saved;
    }, function (err) {
      // A refusal of the host is English text with the raw key: the page says it in its own language instead.
      note.textContent = err.code === 'invalid' ? t('core_refused') : t('fn_failed', { m: err.message });
      throw err;
    });
  }

  // The quiet window: from and until in one row. The host refuses an empty window, so the two
  // values are sent in the order that never makes the window empty on the way.
  function quietWindow(dd, byKey) {
    const from = byKey.quiet_start;
    const until = byKey.quiet_end;
    if (!from || !until) { dd.appendChild(h('span.muted', { text: '—' })); return; }
    const a = h('input', { type: 'time', id: 'quiet-start', value: from.value, 'aria-label': I.text(from.label) });
    const b = h('input', { type: 'time', id: 'quiet-end', value: until.value, 'aria-label': I.text(until.label) });
    const note = h('span.form-status', { role: 'status' });
    const now = { quiet_start: from.value, quiet_end: until.value };
    const save = function () {
      const want = { quiet_start: a.value, quiet_end: b.value };
      const order = want.quiet_start === now.quiet_end ? ['quiet_end', 'quiet_start'] : ['quiet_start', 'quiet_end'];
      const step = function (i) {
        if (i === order.length) return Promise.resolve();
        const key = order[i];
        if (want[key] === now[key]) return step(i + 1);
        return coreSave(key, want[key], note).then(function (saved) {
          now[key] = saved && typeof saved.value === 'string' ? saved.value : want[key];
          return step(i + 1);
        });
      };
      step(0).then(function () { note.textContent = t('settings_saved'); }, function () { /* the note says why */ });
    };
    V.append(dd, [
      h('span.setting-row', null, a, h('span.range-dash', { text: '–' }), b,
        h('button.btn.btn-small', { type: 'button', text: t('settings_save'), onclick: save }), note),
      h('span.small.muted.quiet-note', { text: t('set_quiet_note') }),
    ]);
  }

  // The time of the one evening summary (ADR-0139) or of the goals' morning summary (ADR-0143):
  // empty sends none. `label` and `about` are the locale keys of its name and of what it holds.
  function summaryTime(dd, entry, label, about) {
    if (!entry) { dd.appendChild(h('span.muted', { text: '—' })); return; }
    const input = h('input', { type: 'time', id: entry.key.replace(/_/g, '-'), value: entry.value, 'aria-label': t(label) });
    const note = h('span.form-status', { role: 'status' });
    V.append(dd, [
      h('span.setting-row', null, input,
        h('button.btn.btn-small', { type: 'button', text: t('settings_save'), onclick: function () { coreSave(entry.key, input.value, note).catch(function () { /* the note says why */ }); } }),
        h('span.small.muted', { text: t('set_summary_off'), title: t(about) }), note),
    ]);
  }

  // A labelled row of the block: the name on the left, the group of choices on the right.
  function goalRow(id, label, items) {
    return [h('span.gn-label', { id: id + '-l', text: label }),
      h('div.gn-group.' + id, { role: 'group', 'aria-labelledby': id + '-l' }, items)];
  }

  // One radio per value of an enum setting; a change is saved at once.
  function goalRadios(entry, legend, save, cls) {
    const labels = Array.isArray(entry.option_labels) ? entry.option_labels : [];
    return goalRow(cls, legend, (entry.options || []).map(function (o, i) {
      const input = h('input', { type: 'radio', name: entry.key, id: entry.key + '-' + o, value: o, checked: entry.value === o });
      input.addEventListener('change', function () { if (input.checked) save(entry.key, o); });
      return h('label.choice-item', { for: input.id }, input, h('span.choice-text', null, h('b', { text: labels[i] || o })));
    }));
  }

  // "Do not remind about": one checkbox per plugin that is on and has goals (the host lists those
  // installed with [goals]). A plugin that is off is not shown and keeps its place in the value.
  function goalExclude(entry, save) {
    const on = state.plugins ? state.plugins.filter(function (p) { return p.enabled; }).map(function (p) { return p.name; }) : null;
    const labels = Array.isArray(entry.option_labels) ? entry.option_labels : [];
    const stored = String(entry.value || '').split(',').map(function (v) { return v.trim(); }).filter(Boolean);
    const shown = (entry.options || []).filter(function (o) { return !on || on.indexOf(o) >= 0; });
    const hidden = stored.filter(function (v) { return shown.indexOf(v) < 0; });
    const boxes = shown.map(function (o) {
      const input = h('input', { type: 'checkbox', id: 'gn-ex-' + o, value: o, checked: stored.indexOf(o) >= 0 });
      input.addEventListener('change', function () {
        const picked = boxes.filter(function (b) { return b.checked; }).map(function (b) { return b.value; });
        save(entry.key, hidden.concat(picked).join(','));
      });
      return input;
    });
    return goalRow('gn-exclude', t('goals_exclude'), shown.length ? shown.map(function (o, i) {
      return h('label.choice-item', { for: boxes[i].id }, boxes[i], h('span.choice-text', { text: labels[(entry.options || []).indexOf(o)] || o }));
    }) : h('span.small.muted', { text: t('goals_exclude_none') }));
  }

  // The block "Goal nudges": every value saved on change, N and M folded under "More".
  function goalNudges(box, byKey) {
    const title = box.firstChild;
    V.clear(box);
    box.appendChild(title);
    if (!byKey.goal_nudges) { box.appendChild(h('p.muted', { text: t('goals_unavailable') })); return; }
    const note = h('p.form-status.gn-note', { role: 'status' });
    const save = function (key, value) {
      return coreSave(key, value, note).then(function (saved) {
        if (byKey[key]) byKey[key].value = saved && typeof saved.value === 'string' ? saved.value : value;
      }, function () { /* the note says why */ });
    };
    const on = h('input.switch', { type: 'checkbox', id: 'goal_nudges', role: 'switch', checked: byKey.goal_nudges.value === 'true' });
    const body = h('div.gn-body');
    const dim = function () { box.classList.toggle('is-off', !on.checked); };
    on.addEventListener('change', function () { dim(); save('goal_nudges', on.checked ? 'true' : 'false'); });
    if (byKey.goal_nudges_intensity) V.append(body, goalRadios(byKey.goal_nudges_intensity, t('goals_often'), save, 'gn-often'));
    if (byKey.goal_nudges_exclude) V.append(body, goalExclude(byKey.goal_nudges_exclude, save));
    if (byKey.goal_nudges_lone_message) {
      const lone = h('input', { type: 'checkbox', id: 'goal_nudges_lone_message', checked: byKey.goal_nudges_lone_message.value === 'true' });
      lone.addEventListener('change', function () { save('goal_nudges_lone_message', lone.checked ? 'true' : 'false'); });
      body.appendChild(h('label.choice-item.gn-lone', { for: lone.id }, lone, h('span.choice-text', { text: t('goals_lone') })));
    }
    // The core goals' reminders share the channel and its limits; their cadence is under "More".
    if (byKey.aim_reminders) {
      const aims = h('input', { type: 'checkbox', id: 'aim_reminders', checked: byKey.aim_reminders.value === 'true' });
      aims.addEventListener('change', function () { save('aim_reminders', aims.checked ? 'true' : 'false'); });
      body.appendChild(h('label.choice-item.gn-lone', { for: aims.id }, aims, h('span.choice-text', { text: t('aims_on') })));
    }
    const number = function (key, pre, post) {
      const entry = byKey[key];
      if (!entry) return null;
      const input = h('input', { type: 'number', id: key, min: '1', step: '1', value: entry.value || '', title: t('goals_more_note') });
      // A refused value leaves the field at the stored one (save resolves either way, with byKey current).
      input.addEventListener('change', function () { save(key, input.value.trim()).then(function () { input.value = byKey[key].value; }); });
      return h('label.gn-num', { for: key }, t(pre) + ' ', input, ' ' + t(post));
    };
    // A cadence value: a number of days, or days separated by commas; empty restores the default.
    const days = function (key, type, pre, post) {
      const entry = byKey[key];
      if (!entry) return null;
      const attrs = { type: type, id: key, value: entry.value || '', placeholder: entry.default || '', title: t('aims_more_note') };
      if (type === 'number') { attrs.min = '1'; attrs.step = '1'; }
      const input = h('input', attrs);
      input.addEventListener('change', function () { save(key, input.value.trim()).then(function () { input.value = byKey[key].value; }); });
      return h('label.gn-num', { for: key }, t(pre) + ' ', input, ' ' + t(post));
    };
    body.appendChild(h('details.gn-more', null, h('summary', { text: t('goals_more') }),
      h('div.gn-nums', null,
        number('goal_nudges_max_per_day', 'goals_n_pre', 'goals_n_post'),
        number('goal_nudges_min_gap_hours', 'goals_m_pre', 'goals_m_post')),
      h('p.small.muted', { text: t('goals_more_note') }),
      byKey.aim_reminders ? [
        h('div.gn-nums.gn-aims', null,
          days('aim_reminders_step_days', 'text', 'aims_step_pre', 'aims_step_post'),
          days('aim_reminders_step_every_days', 'number', 'aims_every_pre', 'aims_every_post'),
          days('aim_reminders_due_days', 'text', 'aims_due_pre', 'aims_due_post'),
          days('aim_reminders_silence_days', 'number', 'aims_silence_pre', 'aims_silence_post'),
          days('aim_reminders_still_needed_days', 'text', 'aims_draft_pre', 'aims_draft_post')),
        h('p.small.muted', { text: t('aims_more_note') }),
      ] : null));
    V.append(box, [
      h('label.gn-switch', { for: on.id }, on, h('span', { text: t('goals_on') })),
      body,
      note,
    ]);
    dim();
  }

  // ---------- Settings → models and subscriptions (ADR-0130 section 9) ----------

  // The sub-tabs of Settings, the one place of every setting as in an editor's settings (ADR-0130 section 10):
  // General, Plugins (each plugin's switch and form), Connectors (each with its live check), with qb "Models and
  // subscriptions", and the assistant's settings (its prompts behind the owner's warning, owner 2026-12-01); and the
  // search over all of them.
  function settingsTabs(main, current) {
    const head = main.querySelector('.page-head');
    const tab = function (href, text, id) { return h('a', { href: href, text: text, 'aria-current': current === id ? 'page' : null }); };
    const results = h('section.blk.blk-search', { 'aria-live': 'polite' });
    results.hidden = true;
    head.appendChild(h('div.settings-bar', null,
      h('nav.subtabs', { 'aria-label': t('set_title') },
        tab('#/settings', t('set_general'), 'general'),
        tab('#/settings/plugins', t('set_plugins_tab'), 'plugins'),
        tab('#/settings/connectors', t('set_connectors_tab'), 'connectors'),
        state.session && state.session.models ? tab('#/settings/models', t('mod_title'), 'models') : null,
        tab(SECRETARY, t('adv_title'), 'secretary')),
      settingsSearch(main, results)));
    head.after(results);
  }

  // ---------- Settings → search over every setting (ADR-0130 section 10) ----------

  function norm(text) { return String(text || '').toLowerCase().replace(/ё/g, 'е'); }

  // Every general setting by its words: its section, its name, the words of its values and where it lives.
  function generalSettings() {
    const s = state.settings || {};
    const browser = t('set_browser');
    const goals = t('set_goals');
    const list = [
      { section: browser, title: t('set_language'), words: t('set_language_words') + ' Русский English ' + t('set_language_note', { l: '' }), href: '#/settings' },
      { section: t('set_core'), title: t('set_timezone'), words: s.timezone || t('set_unset_tz'), href: '#/settings' },
      { section: t('set_core'), title: t('set_day_start'), words: (s.day_start || '') + ' ' + t('set_day_start_note'), href: '#/settings' },
      { section: t('set_core'), title: t('set_summary_time'), words: t('set_summary_words') + ' ' + t('set_summary_note'), href: '#/settings' },
      { section: t('set_core'), title: t('set_morning_time'), words: t('set_morning_words') + ' ' + t('set_morning_note'), href: '#/settings' },
      { section: t('set_core'), title: t('set_quiet'), words: t('set_quiet_words') + ' ' + t('set_quiet_note'), href: '#/settings' },
      { section: goals, title: t('goals_on'), words: t('goals_words') + ' goal_nudges', href: '#/settings' },
      { section: goals, title: t('goals_often'), words: t('goals_words') + ' ' + t('goals_often_words'), href: '#/settings' },
      { section: goals, title: t('goals_exclude'), words: t('goals_words') + ' ' + t('goals_exclude_words') + ' ' + (state.plugins || []).map(function (p) { return p.title; }).join(' '), href: '#/settings' },
      { section: goals, title: t('goals_lone'), words: t('goals_words') + ' ' + t('goals_lone_words'), href: '#/settings' },
      { section: goals, title: t('goals_n'), words: t('goals_words') + ' ' + t('goals_n_pre') + ' ' + t('goals_n_post') + ' ' + t('goals_more') + ' goal_nudges_max_per_day', href: '#/settings' },
      { section: goals, title: t('goals_m'), words: t('goals_words') + ' ' + t('goals_m_pre') + ' ' + t('goals_m_post') + ' ' + t('goals_more') + ' goal_nudges_min_gap_hours', href: '#/settings' },
      { section: goals, title: t('aims_on'), words: t('goals_words') + ' ' + t('aims_words') + ' aim_reminders', href: '#/settings' },
      { section: goals, title: t('aims_cadence'), words: t('goals_words') + ' ' + t('aims_words') + ' ' + t('goals_more') + ' ' + t('aims_step_pre') + ' ' + t('aims_every_pre') + ' ' + t('aims_due_pre') + ' ' + t('aims_silence_pre') + ' ' + t('aims_draft_pre') + ' aim_reminders_step_days aim_reminders_step_every_days aim_reminders_due_days aim_reminders_silence_days aim_reminders_still_needed_days', href: '#/settings' },
      { section: t('set_server'), title: t('set_server_name'), words: (s.server && s.server.name) || '', href: '#/settings' },
      { section: t('set_server'), title: t('set_server_address'), words: (s.server && s.server.address) || '', href: '#/settings' },
      { section: t('set_server'), title: t('set_server_version'), words: s.version || '', href: '#/settings' },
      { section: t('set_session'), title: t('logout'), words: t('set_session_text'), href: '#/settings' },
      { section: t('adv_title'), title: t('adv_title'), words: t('adv_words') + ' ' + t('adv_lead') + ' ' + t('adv_core'), href: SECRETARY },
      { section: t('set_connectors_tab'), title: t('set_connectors_tab'), words: t('conn_words') + ' ' + t('conn_lead'), href: '#/settings/connectors' },
    ];
    if (state.session && state.session.models) {
      list.push({ section: t('mod_title'), title: t('mod_models'), words: t('mod_lead'), href: '#/settings/models' });
      list.push({ section: t('mod_title'), title: t('mod_logins'), words: t('mod_lead'), href: '#/settings/models' });
    }
    (state.plugins || []).forEach(function (p) {
      list.push({ section: t(SECTION_TITLES[settingsSection(p)]), title: p.title, words: p.name, href: pluginSettingsHref(p) });
    });
    return list;
  }

  function matches(words, text) {
    const hay = norm(text);
    return words.every(function (w) { return hay.indexOf(w) >= 0; });
  }

  // A plugin setting's words: its label, key, unit, the values it offers with their labels, and the plugin's name.
  function entryText(p, entry) {
    return [I.text(entry.label), entry.key, entry.unit || '', (entry.options || []).join(' '), (entry.option_labels || []).join(' '), p.title, p.name].join(' ');
  }

  function settingsSearch(main, results) {
    const input = h('input.set-search', { type: 'search', id: 'set-search', placeholder: t('set_search'), 'aria-label': t('set_search'), autocomplete: 'off' });
    let timer = null;
    let asked = 0;
    const show = function () {
      const query = input.value.trim();
      const words = norm(query).split(/\s+/).filter(Boolean);
      Array.prototype.forEach.call(main.children, function (node) {
        if (!node.classList.contains('page-head') && node !== results) node.hidden = words.length > 0;
      });
      results.hidden = !words.length;
      V.clear(results);
      if (!words.length) return;
      const n = ++asked;
      results.appendChild(h('h2.h2', { text: t('set_search_title', { q: query }) }));
      const general = generalSettings().filter(function (g) { return matches(words, g.section + ' ' + g.title + ' ' + g.words); });
      const box = h('div.search-results');
      results.appendChild(box);
      if (general.length) {
        box.appendChild(h('ul.search-general', null, general.map(function (g) {
          return h('li', null, h('span.small.muted', { text: g.section + ' › ' }), h('a', { href: g.href, text: g.title }));
        })));
      }
      const plugs = (state.plugins || []).filter(function (p) { return p.settings_count > 0; });
      const status = h('p.muted.small', { text: plugs.length ? t('loading') : '' });
      box.appendChild(status);
      // Fresh values on every search: a form found here saves the same way as on the plugin's own page.
      Promise.all(plugs.map(function (p) {
        return api('GET', '/api/plugins/' + encodeURIComponent(p.name) + '/settings').then(function (entries) {
          return { p: p, entries: Array.isArray(entries) ? entries : [] };
        }, function () { return { p: p, entries: [] }; });
      })).then(function (all) {
        if (n !== asked) return;
        status.remove();
        let found = general.length;
        all.forEach(function (one) {
          const hits = one.entries.filter(function (e) {
            return !(e.type === 'enum' && Array.isArray(e.options) && e.options.length < 2) && matches(words, entryText(one.p, e));
          });
          if (!hits.length) return;
          found += hits.length;
          box.appendChild(h('div.search-plugin', null,
            h('h3.h3', null, h('span.small.muted', { text: t(SECTION_TITLES[settingsSection(one.p)]) + ' › ' }),
              h('a', { href: pluginSettingsHref(one.p), text: one.p.title })),
            V.settingsForm(one.p.name, hits, { api: api, today: logicalToday() })));
        });
        if (!found) box.appendChild(h('p.empty', { text: t('set_search_none') }));
      });
    };
    input.addEventListener('input', function () {
      window.clearTimeout(timer);
      timer = window.setTimeout(show, 200);
    });
    input.addEventListener('keydown', function (ev) { if (ev.key === 'Escape') { input.value = ''; show(); } });
    return input;
  }

  // ---------- Settings → plugins (ADR-0130 section 10) ----------

  // One row of the plugins' list: the name, what it does, its switch and the way to its settings.
  function pluginRow(p) {
    const note = h('p.fn-note', { role: 'status' });
    const stateText = h('span.fn-state' + (p.enabled ? '.is-on' : ''), { text: p.enabled ? t('fn_on') : t('fn_off') });
    const row = h('li.prow' + (p.enabled ? '.is-on' : '') + (p.class === 'developer' ? '.fn-dev' : ''), { 'data-plugin': p.name });
    const sw = toggleSwitch(p, function (fresh, err) {
      if (err) { note.textContent = t('fn_failed', { m: err.message }); return; }
      stateText.textContent = fresh.enabled ? t('fn_on') : t('fn_off');
      stateText.classList.toggle('is-on', fresh.enabled);
      row.classList.toggle('is-on', fresh.enabled);
      note.textContent = fresh.enabled ? t('fn_on_note', { t: fresh.title }) : t('fn_off_note');
    });
    const href = '#/settings/plugins/' + encodeURIComponent(p.name);
    V.append(row, [
      h('span.fn-switch', null, sw, stateText),
      h('div.prow-what', null, h('a.prow-name', { href: href, text: p.title }), h('p.small.muted.prow-summary', { text: p.summary })),
      h('a.prow-settings.small', { href: href, text: p.settings_count ? '⚙ ' + t('fn_settings_count', { n: p.settings_count }) : hasSettingsView(p) ? '⚙ ' + t('tab_settings') : t('set_plugin_no_settings') }),
      note,
    ]);
    return row;
  }

  function renderSettingsPlugins() {
    const main = page(t('set_title'));
    main.setAttribute('data-page', 'settings-plugins');
    settingsTabs(main, 'plugins');
    hostDown(main);
    if (!state.plugins) return;
    const product = state.plugins.filter(function (p) { return p.class !== 'developer' && !isConnector(p); });
    const dev = state.plugins.filter(function (p) { return p.class === 'developer'; });
    const b = block(null, '.blk-plugin-list');
    b.appendChild(h('p.muted', { text: t('set_plugins_lead') }));
    if (!product.length && !dev.length) b.appendChild(h('p.empty', { text: t('fn_none') }));
    if (product.length) b.appendChild(h('ul.prows', null, product.map(pluginRow)));
    main.appendChild(b);
    if (dev.length) {
      const d = block(t('fn_dev_title'), '.blk-dev');
      V.append(d, [h('p.small.muted', { text: t('fn_dev_lead') }), h('ul.prows', null, dev.map(pluginRow))]);
      main.appendChild(d);
    }
  }

  // Settings → Plugins → <plugin>, or Settings → Connectors → <connector> for a plugin of class `connector`
  // (`section`): the only place where a plugin's form is drawn. A plugin that is off keeps its settings; they act
  // when it is on again.
  function renderPluginSettings(name, section) {
    // A plugin's page lives in its class's tab: a link to the other tab lands there.
    const found = plugin(name);
    if (found && settingsSection(found) !== section) {
      window.history.replaceState(null, '', pluginSettingsHref(found));
      renderPluginSettings(name, settingsSection(found));
      return;
    }
    const main = page(t('set_title'));
    main.setAttribute('data-page', 'plugin-settings');
    settingsTabs(main, section);
    hostDown(main);
    if (!state.plugins) return;
    const p = plugin(name);
    if (!p) { main.appendChild(h('p.empty', { text: t('tab_unknown') })); return; }
    const b = block(null, '.blk-plugin-settings');
    const note = h('p.fn-note', { role: 'status' });
    const stateText = h('span.fn-state' + (p.enabled ? '.is-on' : ''), { text: p.enabled ? t('fn_on') : t('fn_off') });
    const off = h('p.small.muted.ps-off', { text: t('set_plugin_off') });
    off.hidden = p.enabled;
    const tabLink = h('a.small', { href: '#/tab/' + encodeURIComponent(p.name), text: t('set_plugin_open_tab') });
    tabLink.hidden = !hasTab(p);
    const sources = sourcesBlock(p);
    const sw = toggleSwitch(p, function (fresh, err) {
      if (err) { note.textContent = t('fn_failed', { m: err.message }); return; }
      stateText.textContent = fresh.enabled ? t('fn_on') : t('fn_off');
      stateText.classList.toggle('is-on', fresh.enabled);
      off.hidden = fresh.enabled;
      if (sources) sources.hidden = !fresh.enabled;
      tabLink.hidden = !hasTab(fresh);
      note.textContent = fresh.enabled ? t('fn_on_note', { t: fresh.title }) : t('fn_off_note');
    });
    const body = h('div.plugin-settings-body', null, h('p.muted', { text: t('loading') }));
    V.append(b, [
      h('p.crumb.small', null, h('a', { href: '#/settings/' + section, text: t(SECTION_TITLES[section]) }), ' › ', p.title),
      h('div.ps-head', null, h('h2.h2', { text: p.title }), h('span.fn-switch', null, sw, stateText), tabLink),
      p.summary ? h('p.small.muted', { text: p.summary }) : null,
      sources, off, note, body,
    ]);
    main.appendChild(b);
    api('GET', '/api/plugins/' + encodeURIComponent(p.name) + '/settings').then(function (entries) {
      V.clear(body);
      const list = Array.isArray(entries) ? entries : [];
      if (list.length || !hasSettingsView(p)) body.appendChild(V.settingsForm(p.name, list, { api: api, today: logicalToday() }));
      if (hasSettingsView(p) && p.enabled) drawSettingsView(p, body);
    }, function (err) {
      if (err.status === 401) return;
      V.clear(body);
      body.appendChild(h('p.comp-error', { text: t('error', { m: err.message }) }));
    });
  }

  // The form of the plugin's own data (C12 0.1.4 view `settings`, such as the activity plugin's kinds and goals),
  // drawn under its typed settings; the only place it is drawn (ADR-0130 section 10, ADR-0147 section 9).
  function drawSettingsView(p, body) {
    const box = h('div.view.settings-view');
    body.appendChild(box);
    api('GET', '/api/plugins/' + encodeURIComponent(p.name) + '/view/settings').then(function (spec) {
      const today = logicalToday();
      const draw = function () {
        V.renderView(box, spec, {
          plugin: p.name,
          day: today,
          today: today,
          api: api,
          callTool: callTool,
          pluginTitle: pluginTitle,
          listOnOpen: true,
          substitute: function (args) { return substitute(args, today, today); },
          call: function (comp, extra) {
            const args = Object.assign({}, substitute(comp.args || {}, today, today), extra || {});
            return callTool(comp.plugin || p.name, comp.tool, args);
          },
          refresh: draw,
        });
      };
      draw();
    }, function (err) {
      if (err.status === 401) return;
      box.appendChild(h('p.comp-error', { text: t('error', { m: err.message }) }));
    });
  }

  // ---------- Settings → connectors (ADR-0159 section 6, ADR-0160 section 6) ----------

  // A connector's state in words: a C12 `ConnectorState`, or `off` for a connector package whose switch is off.
  function connectorStateText(st) { return tOr('conn_state_' + st, st); }

  // The steps of a connector's guide in order, each with the pages it opens; `{redirect_uri}` in a step is the
  // entry's redirect URI with a copy button, and the last step gets `last`, when given.
  function connectorGuide(c, last) {
    const steps = c.guide.map(function (step, i) {
      const at = step.text.indexOf(REDIRECT_TOKEN);
      const text = at >= 0 && c.redirect_uri
        ? [step.text.slice(0, at), redirectUri(c.redirect_uri), step.text.slice(at + REDIRECT_TOKEN.length)]
        : step.text;
      return h('li', null, text, (step.links || []).map(function (url) {
        return [' ', h('a.conn-link', { href: url, target: '_blank', rel: 'noopener noreferrer', text: url })];
      }), i === c.guide.length - 1 ? last : null);
    });
    return h('ol.conn-guide', null, steps);
  }

  const REDIRECT_TOKEN = '{redirect_uri}';

  // The redirect URI the owner registers with their OAuth client, and a button that copies it.
  function redirectUri(uri) {
    const note = h('span.small.conn-copied', { role: 'status' });
    const copy = h('button.btn.btn-small.conn-copy', {
      type: 'button',
      text: t('conn_copy'),
      onclick: function () {
        const clip = window.navigator && window.navigator.clipboard;
        const done = clip ? clip.writeText(uri) : Promise.reject(new Error(t('conn_copy_none')));
        done.then(function () { note.textContent = t('conn_copied'); }, function (err) { note.textContent = t('conn_copy_failed', { m: err.message }); });
      },
    });
    return h('span.conn-redirect', null, h('code.conn-uri', { text: uri }), ' ', copy, ' ', note);
  }

  // Google's warning before the consent screen of an unverified app, drawn as an illustration with its caption: one
  // element, so that a real screenshot can take its place.
  function unverifiedIllustration() {
    const btn = function (cls, text) { return h('span.gx-btn.' + cls, { text: text }); };
    return h('figure.conn-unverified', null,
      h('div.gx-screen', { 'aria-hidden': 'true' },
        h('div.gx-mark', { text: '!' }),
        h('p.gx-title', { text: 'Google hasn\u2019t verified this app' }),
        h('p.gx-text', { text: 'The app is requesting access to sensitive info in your Google Account. Until the developer (' + UNVERIFIED_DEVELOPER + ') verifies this app with Google, you shouldn\u2019t use it.' }),
        h('p.gx-text', { text: 'If you\u2019re the developer, submit a verification request to remove this screen.' }),
        h('div.gx-actions', null, btn('gx-advanced', 'Advanced'), btn('gx-back', 'Back to safety')),
        h('div.gx-more', null,
          h('p.gx-text', { text: 'Continue only if you understand the risks and trust the developer (' + UNVERIFIED_DEVELOPER + ').' }),
          h('span.gx-go', { text: 'Go to ' + UNVERIFIED_APP + ' (unsafe)' }))),
      h('figcaption.small.muted.conn-unverified-caption', { text: t('conn_g_illustration') }));
  }

  const UNVERIFIED_DEVELOPER = 'you@example.com';
  const UNVERIFIED_APP = 'My assistant';

  // The consent part of an OAuth connector's guide: one `POST .../authorize` as it opens, then "Continue to Google"
  // with the consent page (in this tab, so that the callback comes back here), or the host's todo, or the error;
  // and the unverified-app illustration with the note that the app is the owner's own.
  function consentPart(c) {
    const slot = h('div.conn-consent-go', null, h('p.small.muted.conn-consent-wait', { text: t('conn_g_preparing') }));
    api('POST', '/api/connectors/' + encodeURIComponent(c.name) + '/authorize', {}).then(function (answer) {
      V.clear(slot);
      if (answer && answer.url) {
        slot.appendChild(h('button.btn.btn-primary.conn-continue', {
          type: 'button',
          text: t('conn_g_continue'),
          onclick: function () { window.location.assign(answer.url); },
        }));
      } else if (answer && answer.todo) {
        slot.appendChild(h('p.conn-todo', { text: t('conn_todo', { t: answer.todo }) }));
      } else {
        throw new Error(t('conn_g_bad_answer'));
      }
    }).catch(function (err) {
      if (err.status === 401) return;
      V.clear(slot);
      slot.appendChild(h('p.notice.notice-warn.conn-consent-error', { text: t('error', { m: err.message }) }));
    });
    return h('div.conn-consent', null, slot, unverifiedIllustration(), h('p.small.conn-unverified-note', { text: t('conn_g_unverified_note') }));
  }

  // The services of an OAuth connector, one checkbox each, on exactly when granted. A press of any opens the guide
  // under them once and never changes a box: a box follows `granted` only, and revoking is not offered here.
  function connectorServices(c) {
    const guide = h('div.conn-guide-box');
    guide.hidden = true;
    const open = function (ev) {
      if (ev && ev.preventDefault) ev.preventDefault();
      if (!guide.hidden) return;
      guide.hidden = false;
      guide.appendChild(c.guide ? connectorGuide(c, consentPart(c)) : consentPart(c));
    };
    const boxes = c.services.map(function (svc) {
      const box = h('input.conn-service-box', { type: 'checkbox', name: c.name + '-' + svc.name });
      box.checked = svc.granted;
      box.addEventListener('click', function (ev) {
        open(ev);
        box.checked = svc.granted;
      });
      return h('li', null, h('label.conn-service', { 'data-service': svc.name }, box, ' ', svc.title));
    });
    return [h('ul.conn-services', { 'aria-label': t('conn_services') }, boxes), guide];
  }

  // One connector of the registry as the host's live check left it: its title, what it gives and its state in
  // words; `connected` with the check's line, `not_connected` with its guide and the /secret to send, `failing`
  // with its guide, the host's `todo` and the check's line. An entry with services has their checkboxes instead of
  // the guide and the /secret line, its guide opening on a press. A connector that is an installed plugin links to
  // its page.
  function connectorRow(c) {
    const p = plugin(c.name);
    const name = p && isConnector(p)
      ? h('a.conn-name', { href: pluginSettingsHref(p), text: c.title })
      : h('span.conn-name', { text: c.title });
    const row = h('li.conn-row', { 'data-connector': c.name, 'data-state': c.state },
      h('div.conn-head', null, name, h('span.conn-state', { text: connectorStateText(c.state) })),
      h('p.small.muted.conn-caps', { text: (c.capabilities || []).map(function (cap) { return tOr('conn_cap_' + cap, cap); }).join(', ') }));
    if (c.services) V.append(row, connectorServices(c));
    else if (c.guide && (c.state === 'not_connected' || c.state === 'failing')) row.appendChild(connectorGuide(c, null));
    if (c.state === 'not_connected') {
      if (!c.services) row.appendChild(h('p.conn-how', null, t('conn_how'), ' ', h('code.conn-secret', { text: '/secret ' + c.secret })));
    } else if (c.state === 'failing') {
      if (c.todo) row.appendChild(h('p.conn-todo', { text: t('conn_todo', { t: c.todo }) }));
      row.appendChild(h('p.small.muted.conn-observed', { text: t('conn_observed', { o: c.observed }) }));
    } else {
      row.appendChild(h('p.small.muted.conn-observed', { text: c.observed }));
    }
    return row;
  }

  // The line of an OAuth consent's outcome that the callback's redirect names in the hash's query, or null.
  const CONSENT_REASONS = ['denied', 'state', 'client', 'exchange', 'session', 'unavailable'];
  function consentOutcome(query) {
    if (!query.connector || !query.outcome) return null;
    if (query.outcome === 'granted') return h('p.notice.conn-outcome', { role: 'status', 'data-outcome': 'granted', text: t('conn_out_granted') });
    const reason = CONSENT_REASONS.indexOf(query.reason) >= 0 ? query.reason : 'other';
    return h('p.notice.notice-warn.conn-outcome', { role: 'status', 'data-outcome': 'refused', 'data-reason': reason, text: t('conn_out_' + reason) });
  }

  // Settings → Connectors: every connector of the registry in the host's order. Each answer of `GET /api/connectors`
  // runs the live checks again, so "Check again" asks it once more; the page keeps no state of its own.
  function renderConnectors() {
    const main = page(t('set_title'));
    main.setAttribute('data-page', 'connectors');
    settingsTabs(main, 'connectors');
    const b = block(null, '.blk-connectors');
    const status = h('p.muted.conn-status', { role: 'status' });
    const list = h('div.conn-list');
    const again = h('button.btn.btn-small.conn-again', { type: 'button', text: t('conn_check_again') });
    const load = function () {
      again.disabled = true;
      status.textContent = t('conn_checking');
      status.hidden = false;
      V.clear(list);
      api('GET', '/api/connectors').then(function (entries) {
        again.disabled = false;
        status.hidden = true;
        if (!Array.isArray(entries)) throw new Error(t('conn_bad_answer'));
        list.appendChild(entries.length ? h('ul.conn-rows', null, entries.map(connectorRow)) : h('p.empty', { text: t('conn_none') }));
      }).catch(function (err) {
        if (err.status === 401) return;
        again.disabled = false;
        status.hidden = true;
        V.clear(list);
        list.appendChild(h('p.notice.notice-warn.conn-error', { text: t('error', { m: err.message }) }));
      });
    };
    again.addEventListener('click', load);
    V.append(b, [h('div.conn-bar', null, h('p.muted.conn-lead', { text: t('conn_lead') }), again), consentOutcome(routeQuery()), status, list]);
    main.appendChild(b);
    load();
  }

  // ---------- "Sources" of a plugin that reads data types (ADR-0160 section 6, ADR-0167 section 5) ----------

  // The data types connector package `c` writes and plugin `p` reads.
  function sharedTypes(c, p) {
    return c.writes.filter(function (ty) { return p.reads.indexOf(ty) >= 0; });
  }

  // One source of plugin `p`: connector package `c` with its registry entry `entry` (null when the registry has
  // none). An off package reads "Off"; "Connect" opens its page unless it is on and connected, when "Disconnect"
  // turns it off after a confirmation and keeps its stash key.
  function sourceRow(c, entry, p) {
    const row = h('li.src-row', { 'data-connector': c.name });
    const draw = function (pkg) {
      V.clear(row);
      const st = !pkg.enabled ? 'off' : entry ? entry.state : null;
      row.setAttribute('data-state', st || 'unchecked');
      const note = h('p.fn-note.src-note', { role: 'status' });
      const action = st === 'connected'
        ? h('button.btn.btn-small.src-disconnect', {
          type: 'button',
          text: t('src_disconnect'),
          onclick: function () {
            if (!window.confirm(t('src_disconnect_confirm', { t: pkg.title, k: entry.secret }))) return;
            action.disabled = true;
            setEnabled(pkg, false).then(draw, function (err) { action.disabled = false; note.textContent = t('fn_failed', { m: err.message }); });
          },
        })
        : h('a.btn.btn-small.src-connect', { href: pluginSettingsHref(pkg), text: t('src_connect') });
      V.append(row, [
        h('div.src-head', null,
          h('span.src-name', { text: pkg.title }),
          h('span.src-state', { text: st ? connectorStateText(st) : t('src_unchecked') }),
          action),
        h('p.small.muted.src-types', { text: sharedTypes(pkg, p).map(function (ty) { return tOr('src_type_' + ty, ty); }).join(', ') }),
        st === 'failing' && entry.todo ? h('p.small.src-todo', { text: t('conn_todo', { t: entry.todo }) }) : null,
        note,
      ]);
    };
    draw(c);
    return row;
  }

  // The block "Sources" of an enabled plugin with a non-empty `reads`, null for any other: one line per installed
  // connector package that writes one of its types. A failure of `GET /api/connectors` shows inside the block.
  function sourcesBlock(p) {
    if (!p.enabled || !p.reads.length) return null;
    const b = block(t('src_title'), '.blk-sources');
    const sources = (state.plugins || []).filter(function (c) { return isConnector(c) && sharedTypes(c, p).length; });
    if (!sources.length) {
      b.appendChild(h('p.muted.src-none', null, t('src_none'), ' ', h('a', { href: '#/settings/connectors', text: t('src_none_link') })));
      return b;
    }
    const list = h('div.src-list', null, h('p.muted.src-status', { role: 'status', text: t('conn_checking') }));
    b.appendChild(list);
    api('GET', '/api/connectors').then(function (entries) {
      if (!Array.isArray(entries)) throw new Error(t('conn_bad_answer'));
      const byName = {};
      entries.forEach(function (e) { byName[e.name] = e; });
      V.clear(list);
      list.appendChild(h('ul.src-rows', null, sources.map(function (c) { return sourceRow(c, byName[c.name] || null, p); })));
    }).catch(function (err) {
      if (err.status === 401) return;
      V.clear(list);
      list.appendChild(h('p.notice.notice-warn.src-error', { text: t('error', { m: err.message }) }));
    });
    return b;
  }

  function routeStateText(state_, resets) {
    if ((state_ === 'exhausted' || state_ === 'degraded') && resets) return t('mod_state_' + state_ + '_until', { t: whenText(resets) });
    return t('mod_state_' + (state_ || 'unknown'));
  }

  function effortText(effort) { return effort ? t('mod_effort_' + effort) : t('mod_effort_none'); }

  function candidateText(c) { return c.model + (c.effort ? ' · ' + effortText(c.effort) : ''); }

  function ladderStep(page_, role, step) {
    const ladder = (page_.ladders || []).find(function (l) { return l.role === role; });
    return ladder ? (ladder.steps || []).find(function (s) { return s.step === step; }) || null : null;
  }

  // What a route is for, in the owner's words: the uses the install's keys name, else the name of
  // `[api.routes.<alias>]`, else a ladder step or the alias; and one line of what it does.
  // With `chat`, the conversation has its own row and is left out here.
  function routeWords(r, chat) {
    const uses = (r.uses || []).filter(function (u) { return !chat || u !== 'conversation'; });
    if (uses.length) {
      return {
        name: uses.map(function (u) { return t('mod_use_' + u); }).join(', '),
        hint: r.note || uses.map(function (u) { return t('mod_hint_' + u); }).join('; '),
      };
    }
    if (r.name) return { name: r.name, hint: r.note || '' };
    if (r.kind === 'ladder') return { name: t('mod_ladder_name', { a: r.alias }), hint: r.note || t('mod_hint_ladder') };
    return { name: r.alias, hint: r.note || t('mod_hint_other') };
  }

  // A route's model, effort and, for a ladder route, its step's reserve: what qb runs it on.
  function routeModel(r, page_) {
    if (r.kind === 'ladder') {
      const s = ladderStep(page_, r.role, r.step);
      const first = s && s.candidates && s.candidates[0];
      const reserve = s ? (s.candidates || []).slice(1) : [];
      const step = t('mod_step', { n: r.step });
      return {
        text: first ? candidateText(first) : step,
        extra: step + (reserve.length ? ' · ' + t('mod_reserve', { m: reserve.map(function (c) { return candidateText(c) + ' (' + c.vendor + ')'; }).join(', ') }) : ''),
      };
    }
    if (r.kind === 'chain') return { text: (r.chain || []).map(candidateText).join(' → '), extra: t('mod_chain') };
    return { text: candidateText({ model: r.model || '—', effort: r.effort }), extra: '' };
  }

  function routeRow(r, page_) {
    const words = routeWords(r, page_.chat);
    const model = routeModel(r, page_);
    return h('li.mod-row', null,
      h('div.mod-what', null, h('b', { text: words.name }),
        words.name !== r.alias ? h('span.mod-alias', { text: r.alias }) : null,
        words.hint ? h('span.small.muted.mod-hint', { text: words.hint }) : null),
      h('div.mod-control', null, h('span', { text: model.text })),
      h('span.small.mod-state.is-' + (r.state || 'unknown'), { text: routeStateText(r.state, r.resets_local) }),
      model.extra ? h('p.small.muted.mod-reserve', { text: model.extra }) : null);
  }

  // The model of the conversation as the engine keeps it (ADR-0130 section 11): the one in force,
  // the default, and the configured route when they differ; switched as the owner's
  // `/model <alias> --global` does.
  function chatRow(chat, page_, redraw) {
    const all = chat.choices || [];
    const label = function (alias) {
      const c = all.find(function (x) { return x.alias === alias; });
      return c && c.model ? candidateText(c) + ' (' + alias + ')' : alias;
    };
    // Two aliases are the same route for the owner when they run the same model with the same
    // effort (`chat` and `sonnet` both on claude-sonnet-5-5); an alias the gateway does not
    // resolve is only equal to itself.
    const resolved = function (alias) {
      const c = all.find(function (x) { return x.alias === alias; });
      return c && c.model ? candidateText(c) : null;
    };
    const sameRoute = function (a, b) { return a === b || (resolved(a) !== null && resolved(a) === resolved(b)); };
    // The aliases offered: the ladder's, which `/model` names, and the ones in force or configured;
    // every alias of the gateway when that leaves no choice.
    const ladder = function (alias) { return (page_.routes || []).some(function (r) { return r.alias === alias && r.kind === 'ladder'; }); };
    const offered = all.filter(function (c) { return ladder(c.alias) || [chat.current, chat.default, chat.configured].includes(c.alias); });
    const choices = offered.length > 1 ? offered : all;
    const route_ = (page_.routes || []).find(function (r) { return r.alias === chat.current; }) || {};
    const note = h('p.small.mod-note', { role: 'status' });
    let control;
    if (chat.editable && choices.length) {
      const select = h('select', { 'aria-label': t('mod_model_of', { r: t('mod_use_conversation') }) },
        choices.map(function (c) { return h('option', { value: c.alias, text: label(c.alias) }); }));
      if (!choices.some(function (c) { return c.alias === chat.current; })) select.insertBefore(h('option', { value: chat.current, text: chat.current }), select.firstChild);
      select.value = chat.current;
      const save = h('button.btn.btn-small', { type: 'button', text: t('mod_save'), hidden: true });
      select.addEventListener('change', function () { save.hidden = select.value === chat.current; note.textContent = ''; });
      save.addEventListener('click', function () {
        save.disabled = true;
        note.textContent = t('mod_saving');
        api('PUT', '/api/models/chat', { route: select.value }).then(function (now) {
          note.textContent = t('mod_saved_chat', { m: label(now.current) });
          window.setTimeout(redraw, 1200);
        }, function (err) {
          save.disabled = false;
          note.textContent = err.code === 'read_only' ? t('mod_read_only')
            : err.code === 'refused' ? t('mod_refused', { m: err.message })
              : t('error', { m: err.message });
        });
      });
      control = h('div.mod-control', null, select, save);
    } else {
      control = h('div.mod-control', null, h('span', { text: label(chat.current) }));
    }
    const lines = [];
    if (chat.current !== chat.default) lines.push(h('p.small.mod-reserve', { text: t('mod_chat_session', { m: label(chat.current), d: label(chat.default) }) }));
    if (chat.configured && !sameRoute(chat.default, chat.configured)) lines.push(h('p.small.mod-reserve.mod-differs', { text: t('mod_chat_differs', { m: label(chat.configured) }) }));
    return h('li.mod-row.mod-chat', null,
      h('div.mod-what', null, h('b', { text: t('mod_use_conversation') }), h('span.small.muted.mod-hint', { text: t('mod_hint_conversation') })),
      control,
      h('span.small.mod-state.is-' + (route_.state || 'unknown'), { text: routeStateText(route_.state, route_.resets_local) }),
      lines, note);
  }

  function windowRow(name, used, resets, known) {
    const pct = Math.round((Number(used) || 0) * 100);
    return h('div.win', null,
      h('span.win-name', { text: t('mod_window_' + name) === 'mod_window_' + name ? name : t('mod_window_' + name) }),
      known ? h('meter.win-bar', { min: 0, max: 1, low: 0.7, high: 0.9, optimum: 0, value: Math.min(1, Number(used) || 0) }) : h('span.small.muted.win-unknown', { text: t('mod_window_unknown') }),
      known ? h('span.small.win-text', { text: pct + ' %' + (resets ? ' · ' + t('mod_resets', { t: whenText(resets) }) : '') }) : null);
  }

  function loginItem(l) {
    const stateText = l.state ? (l.until_local && (l.state === 'exhausted' || l.state === 'rate_limited')
      ? t('mod_login_' + l.state + '_until', { t: whenText(l.until_local) }) : t('mod_login_' + l.state)) : t('mod_login_no_state');
    const windows = (l.windows || []).filter(function (w) { return !(w.name === 'spend' && l.cap); })
      .map(function (w) { return windowRow(w.name, w.used, w.resets_local, w.known); });
    if (l.cap) windows.push(windowRow('cap', l.cap.used, l.cap.resets_local, true));
    return h('li.login', null,
      h('div.login-head', null, h('b', { text: l.name }), h('span.badge', { text: t('mod_kind_' + l.kind) }),
        h('span.small.login-state.is-' + (l.state || 'unknown'), { text: stateText })),
      windows.length ? h('div.wins', null, windows) : null);
  }

  function renderModels() {
    const main = page(t('mod_title'), t('mod_lead'));
    main.setAttribute('data-page', 'models');
    settingsTabs(main, 'models');
    const models = block(t('mod_models'), '.blk-models');
    const logins = block(t('mod_logins'), '.blk-logins');
    models.appendChild(h('p.muted', { text: t('loading') }));
    V.append(main, [models, logins]);
    api('GET', '/api/models').then(function (page_) {
      if (route()[0] !== 'settings' || route()[1] !== 'models') return;
      V.clear(models);
      models.appendChild(h('h2.h2', { text: t('mod_models') }));
      const chat = page_.chat;
      // With the engine's answer the conversation is its own row; the route the config names for
      // it stays as a row only when the install uses it for something else too.
      const routes = (page_.routes || []).filter(function (r) {
        return !chat || !(r.uses || []).includes('conversation') || r.uses.length > 1;
      }).sort(function (a, b) {
        const rank = function (r) { return r.uses && r.uses.length ? 0 : r.name ? 1 : r.kind === 'ladder' ? 2 : 3; };
        return rank(a) - rank(b);
      });
      const used = routes.filter(function (r) { return r.uses && r.uses.length; }).length;
      const rows = routes.map(function (r) { return routeRow(r, page_); });
      const head = h('li.mod-row.mod-head', { 'aria-hidden': 'true' },
        h('span', { text: t('mod_col_what') }), h('span', { text: t('mod_col_model') }), h('span', { text: t('mod_col_state') }));
      const ul = h('ul.mod-list', null, head, chat ? chatRow(chat, page_, renderModels) : null);
      models.appendChild(rows.length || chat ? V.fold(ul, rows, Math.max(used + 2, 4)) : h('p.empty', { text: t('mod_no_routes') }));
      if (!chat && page_.chat_reason) models.appendChild(h('p.small.muted', { text: t('mod_chat_' + page_.chat_reason) }));
      else if (chat && !chat.editable) models.appendChild(h('p.small.muted', { text: t('mod_why_read_only') }));
      if (rows.length) models.appendChild(h('p.small.muted', { text: t('mod_in_qb') }));
      const list = page_.logins || [];
      if (list.length) logins.appendChild(V.fold(h('ul.mod-logins'), list.map(loginItem), 6));
      else logins.appendChild(h('p.empty', { text: t('mod_no_logins') }));
      if (page_.logins_reason) logins.appendChild(h('p.small.muted', { text: t('mod_logins_' + page_.logins_reason) }));
      logins.appendChild(h('p.small.muted', { text: t('mod_names_only') }));
    }, function (err) {
      if (err.status === 401) return;
      V.clear(models);
      models.appendChild(h('p.notice.notice-warn', { text: err.code === 'not_configured' ? t('mod_not_configured') : err.code === 'unavailable' ? t('mod_unavailable') : t('error', { m: err.message }) }));
      logins.remove();
    });
  }

  function warning() {
    return h('p.warn', { role: 'note', text: I.WARNING });
  }

  // The title of a core prompt by id, in the client's language; the id when it has none.
  function corePromptTitle(id) {
    const title = t('core_' + id);
    return title === 'core_' + id ? id : title;
  }

  // The words of who made a core prompt's version and its state.
  function authorText(author) { return t('adv_by_' + author); }

  function renderAdvanced() {
    const main = page(t('adv_title'));
    main.setAttribute('data-page', 'advanced');
    settingsTabs(main, 'secretary');
    V.append(main, [warning(), h('p.lead', { text: t('adv_lead') })]);
    if (state.session && state.session.core_prompts) {
      const core = block(t('adv_core'), '.blk-core-prompts');
      const coreBox = h('div.prompts', null, h('p.muted', { text: t('loading') }));
      V.append(core, [h('p.small.muted', { text: t('adv_core_lead') }), coreBox]);
      main.appendChild(core);
      api('GET', '/api/core-prompts').then(function (answer) {
        V.clear(coreBox);
        const list = answer && Array.isArray(answer.prompts) ? answer.prompts : [];
        coreBox.appendChild(h('ul.prompt-list', null, list.map(function (p) {
          const changed = p.author !== 'seed';
          const pending = Array.isArray(p.pending) ? p.pending.length : 0;
          return h('li.prompt-item' + (changed ? '.is-modified' : ''), null,
            h('a.prompt-link', { href: SECRETARY + '/_core/' + encodeURIComponent(p.id), text: corePromptTitle(p.id) }),
            h('span.small.muted', { text: ' ' + t('adv_kind_' + p.kind) + ', ' }),
            h('span.prompt-state' + (changed ? '.is-modified' : ''), { text: changed ? authorText(p.author) : t('adv_factory') }),
            p.enabled ? null : h('span.small.muted', { text: ', ' + t('adv_core_off') }),
            pending ? h('p.small.prompt-pending', { text: t('adv_core_pending', { n: pending }) }) : null,
            p.against_older_seed ? h('p.small.prompt-older', { text: t('adv_older') }) : null);
        })));
      }, function (err) {
        if (err.status === 401) return;
        V.clear(coreBox);
        coreBox.appendChild(h('p.notice.notice-warn', { text: t('error', { m: err.message }) }));
      });
    }
  }

  // A line diff (longest common subsequence) of two texts: [['=', line] | ['-', line] | ['+', line]].
  function lineDiff(a, b) {
    const x = a.split('\n');
    const y = b.split('\n');
    if (x.length * y.length > 4000000) return x.map(function (l) { return ['-', l]; }).concat(y.map(function (l) { return ['+', l]; }));
    const n = x.length;
    const m = y.length;
    const table = [];
    for (let i = 0; i <= n; i++) table.push(new Uint32Array(m + 1));
    for (let i = n - 1; i >= 0; i--) {
      for (let j = m - 1; j >= 0; j--) {
        table[i][j] = x[i] === y[j] ? table[i + 1][j + 1] + 1 : Math.max(table[i + 1][j], table[i][j + 1]);
      }
    }
    const out = [];
    let i = 0;
    let j = 0;
    while (i < n && j < m) {
      if (x[i] === y[j]) { out.push(['=', x[i]]); i++; j++; } else if (table[i + 1][j] >= table[i][j + 1]) { out.push(['-', x[i]]); i++; } else { out.push(['+', y[j]]); j++; }
    }
    while (i < n) out.push(['-', x[i++]]);
    while (j < m) out.push(['+', y[j++]]);
    return out;
  }

  function drawDiff(box, factory, text) {
    V.clear(box);
    const diff = lineDiff(factory, text);
    if (diff.every(function (d) { return d[0] === '='; })) {
      box.appendChild(h('p.empty', { text: t('adv_diff_none') }));
      return;
    }
    box.appendChild(h('div.diff', { role: 'region', 'aria-label': t('adv_diff') }, diff.filter(function (d, k) {
      // Keep changed lines and one line of context around them.
      if (d[0] !== '=') return true;
      return (diff[k - 1] && diff[k - 1][0] !== '=') || (diff[k + 1] && diff[k + 1][0] !== '=');
    }).map(function (d) {
      if (d[0] === '-') return h('del.d-line.d-del', { text: d[1] || ' ' });
      if (d[0] === '+') return h('ins.d-line.d-ins', { text: d[1] || ' ' });
      return h('span.d-line.d-same', { text: d[1] || ' ' });
    })));
  }

  // A core prompt (ADR-0138): the text in force with Save and back to the seed, a diff against
  // the seed, the agent's proposals with Confirm and Reject, and the folded history.
  function renderCorePrompt(id) {
    const main = page(corePromptTitle(id));
    const head = main.querySelector('.h1');
    V.append(main, [h('p.crumb', null, h('a', { href: SECRETARY, text: t('adv_back') })), warning()]);
    const status = h('p.form-status', { role: 'status' });
    const area = h('textarea.prompt-text', { id: 'prompt-text', rows: '10', spellcheck: 'false' });
    const diffBox = h('div.diff-box');
    const proposals = h('div.proposals');
    const history = h('div.history-box');
    const base = '/api/core-prompts/' + encodeURIComponent(id);
    const seen = { seed: '', text: '' };
    const act = function (method, path, body, done) {
      status.textContent = t('loading');
      return api(method, path, body).then(function (answer) { show(answer); status.textContent = t(done); },
        function (err) { status.textContent = t('adv_failed', { m: err.message }); });
    };
    function proposal(v) {
      const box = h('section.proposal-box', null,
        h('h3.h3', { text: t('adv_proposal', { v: v.version, when: v.at_local ? whenText(v.at_local) : '' }) }),
        v.reason ? h('p', null, h('b', { text: t('adv_reason') + ': ' }), v.reason) : null);
      const diff = h('div.diff-box');
      drawDiff(diff, seen.text, v.text || '');
      V.append(box, [diff, h('div.form-actions', null,
        h('button.btn.btn-primary', { type: 'button', text: t('adv_confirm'), onclick: function () {
          act('POST', base + '/decide', { version: v.version, confirm: true }, 'adv_confirmed');
        } }),
        h('button.btn', { type: 'button', text: t('adv_reject'), onclick: function () {
          act('POST', base + '/decide', { version: v.version, confirm: false }, 'adv_rejected');
        } }))]);
      return box;
    }
    function versionItem(v, current) {
      const words = ['v' + v.version, authorText(v.author), v.at_local || '', t('adv_status_' + v.status)];
      if (v.version === current) words.push(t('adv_in_force'));
      if (v.restored_from) words.push(t('adv_restored_from', { v: v.restored_from }));
      const restore = v.status === 'confirmed' && v.version !== current
        ? h('button.linkish', { type: 'button', text: t('adv_use_version'), onclick: function () {
          if (!window.confirm(t('adv_use_version_confirm', { v: v.version }))) return;
          act('POST', base + '/restore', { version: v.version }, 'adv_saved');
        } })
        : null;
      return h('li.version-item', null,
        h('p.small', null, words.filter(Boolean).join(' · '), restore ? ' ' : null, restore),
        h('details.version-text', null, h('summary.small', { text: t('adv_show_text') }), h('pre.prompt-pre', { text: v.text || '' })));
    }
    function show(answer) {
      const p = answer.prompt;
      seen.seed = p.seed_text || '';
      seen.text = p.text || '';
      area.value = seen.text;
      head.textContent = corePromptTitle(id) + (p.author !== 'seed' ? ' (' + authorText(p.author) + ')' : '');
      drawDiff(diffBox, seen.seed, area.value);
      V.clear(proposals);
      const pending = Array.isArray(p.pending) ? p.pending : [];
      if (pending.length) V.append(proposals, [h('h2.h2', { text: t('adv_proposals') })].concat(pending.map(proposal)));
      V.clear(history);
      const versions = Array.isArray(answer.versions) ? answer.versions : [];
      history.appendChild(V.fold(h('ul.plain-list.version-list'), versions.map(function (v) { return versionItem(v, p.version); }), 3));
      older.hidden = !p.against_older_seed;
      off.hidden = p.enabled !== false;
    }
    const older = h('p.small.prompt-older', { text: t('adv_older'), hidden: true });
    const off = h('p.small.muted', { text: t('adv_core_off_note'), hidden: true });
    area.addEventListener('input', function () { drawDiff(diffBox, seen.seed, area.value); });
    const save = h('button.btn.btn-primary', { type: 'button', text: t('adv_save'), onclick: function () {
      act('PUT', base, { text: area.value }, 'adv_saved');
    } });
    const restore = h('button.btn.btn-danger', { type: 'button', text: t('adv_restore'), onclick: function () {
      if (!window.confirm(t('adv_core_restore_confirm'))) return;
      act('POST', base + '/restore', {}, 'adv_restored');
    } });
    main.setAttribute('data-page', 'core-prompt');
    V.append(main, [
      h('div.cp-main', null, older, off,
        h('div.field', null, h('label.field-label', { for: area.id, text: t('adv_text') }), area),
        h('div.form-actions', null, save, restore),
        status),
      h('div.cp-side', null, proposals,
        h('section.blk', null, h('h2.h2', { text: t('adv_diff') }), diffBox),
        h('section.blk', null, h('h2.h2', { text: t('adv_history') }), history)),
    ]);
    api('GET', base).then(show, function (err) {
      if (err.status === 401) return;
      status.textContent = t('error', { m: err.message });
    });
  }

  // ---------- sign-in ----------

  function showLogin(reason) {
    state.session = null;
    renderChrome();
    const main = page(t('login_title'), reason ? t(reason) : t('login_needed'));
    V.append(main, [
      reason ? h('p', { text: t('login_again') }) : null,
      h('p', { text: t('login_how') }),
      h('pre.command', null, h('code', { text: t('login_command') })),
    ]);
  }

  function login(token) {
    page(t('login_title'), t('login_working'));
    api('POST', '/api/login', { token: token }).then(function () {
      window.history.replaceState(null, '', '#/');
      boot();
    }, function (err) {
      window.history.replaceState(null, '', '#/');
      showLogin(err.code === 'login_expired' ? 'login_expired' : 'login_refused');
    });
  }

  function logout() {
    api('POST', '/api/logout', {}).then(function () { showLogin(); }, function () { showLogin(); });
  }

  // ---------- routing ----------

  function capitalize(text) { return text ? text.charAt(0).toUpperCase() + text.slice(1) : text; }

  function renderChrome() {
    renderTop();
    renderNav();
    renderFoot();
    const skip = document.getElementById('skip');
    if (skip) skip.textContent = t('skip');
  }

  function render() {
    const parts = route();
    if (parts[0] === 'login' && parts[1]) { login(parts[1]); return; }
    if (!state.session) return;
    renderChrome();
    switch (parts[0] || '') {
      case '': renderHome(); break;
      case 'functions': renderPlugins(); break;
      case 'calendar': renderCalendar(parts); break;
      case 'day': renderDay(parts[1] || ''); break;
      case 'goals': renderGoals(); break;
      case 'agents': renderBoard(); break;
      case 'board':
        if (parts[1] && state.session.board) renderBoardCard(parts[1]);
        else renderBoard();
        break;
      case 'tab': renderTab(parts[1] || ''); break;
      case 'settings':
        if (parts[1] === 'models' && state.session.models) renderModels();
        else if (parts[1] === 'plugins' && parts[2]) renderPluginSettings(parts[2], 'plugins');
        else if (parts[1] === 'connectors' && parts[2]) renderPluginSettings(parts[2], 'connectors');
        else if (parts[1] === 'plugins') renderSettingsPlugins();
        else if (parts[1] === 'connectors') renderConnectors();
        else if (parts[1] === 'secretary' && parts[2] === '_core' && parts[3]) renderCorePrompt(parts[3]);
        else if (parts[1] === 'secretary') renderAdvanced();
        else renderSettings();
        break;
      case 'advanced':
        // The former top tab "Advanced" lives in Settings now: an old link or bookmark lands there.
        window.history.replaceState(null, '', SECRETARY + parts.slice(1).map(function (x) { return '/' + encodeURIComponent(x); }).join(''));
        render();
        return;
      default: renderHome();
    }
    const main = document.getElementById('main');
    if (main && document.activeElement && document.activeElement !== document.body) main.focus({ preventScroll: true });
  }

  function boot() {
    const parts = route();
    if (parts[0] === 'login' && parts[1]) { login(parts[1]); return; }
    renderTop();
    page(t('brand'), t('loading'));
    // One round trip gives the session, the settings and the plugins' list (ADR-0146); the
    // page's own data goes beside it, in this browser's language (the page's own without a
    // choice). Without a language chosen here the bootstrap asks in the install's; when that is
    // another one, the page asks again in it and the early answer is not used.
    const chosen = store.get('lang');
    prefetchPage(parts);
    send('GET', chosen ? apiUrl('/api/bootstrap') : '/api/bootstrap').then(function (boot) {
      state.session = boot.session;
      if (!chosen) applyLang(boot.session.language);
      state.settings = boot.settings;
      if (Array.isArray(boot.plugins)) {
        state.plugins = boot.plugins;
        state.pluginsError = null;
      } else {
        state.plugins = null;
        const r = boot.plugins_refusal || {};
        state.pluginsError = refusalError(r.status || 503, r);
      }
      render();
    }, function (err) {
      if (err.status === 401) return;
      page(t('brand'), t('error', { m: err.message }));
    });
  }

  document.getElementById('skip').addEventListener('click', function (ev) {
    ev.preventDefault();
    document.getElementById('main').focus();
  });

  // A browser leaves a half-visible link where it is when Tab reaches it.
  document.getElementById('main').addEventListener('focusin', function (ev) {
    if (ev.target.matches(':focus-visible') && ev.target.closest('.board, .cal-scroll, .table-wrap')) {
      ev.target.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    }
  });

  window.addEventListener('hashchange', function () {
    const parts = route();
    if (parts[0] === 'login') { render(); return; }
    if (parts[0] !== 'tab') state.day = null;
    prefetchPage(parts);
    // Today, the goals, the calendar and a day page read the logical today, which the shell's settings give.
    if (!parts.length || parts[0] === 'functions' || parts[0] === 'tab' || parts[0] === '' || parts[0] === 'goals' || parts[0] === 'calendar' || parts[0] === 'day' || (parts[0] === 'settings' && (parts[1] === 'plugins' || parts[1] === 'connectors'))) {
      refreshShell().then(render, render);
    } else {
      render();
    }
  });
  boot();
})();
