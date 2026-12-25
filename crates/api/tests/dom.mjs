// A small stand-in DOM for the dashboard's own code under Node: what `i18n.js`, `views.js` and `app.js` touch.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

export class Node {
  constructor() { this.parentNode = null; this.childNodes = []; }
  get firstChild() { return this.childNodes[0] || null; }
  appendChild(c) { if (c.parentNode) c.parentNode.removeChild(c); c.parentNode = this; this.childNodes.push(c); return c; }
  removeChild(c) { const i = this.childNodes.indexOf(c); if (i < 0) throw new Error('not a child'); this.childNodes.splice(i, 1); c.parentNode = null; return c; }
  replaceChild(n, o) { const i = this.childNodes.indexOf(o); if (i < 0) throw new Error('not a child'); if (n.parentNode) n.parentNode.removeChild(n); this.childNodes[i] = n; n.parentNode = this; o.parentNode = null; return o; }
  insertBefore(n, ref) { if (!ref) return this.appendChild(n); if (n.parentNode) n.parentNode.removeChild(n); this.childNodes.splice(this.childNodes.indexOf(ref), 0, n); n.parentNode = this; return n; }
  after(n) { const p = this.parentNode; const i = p.childNodes.indexOf(this); if (n.parentNode) n.parentNode.removeChild(n); p.childNodes.splice(i + 1, 0, n); n.parentNode = p; }
  remove() { if (this.parentNode) this.parentNode.removeChild(this); }
  get textContent() { return this.childNodes.map(function (c) { return c.textContent; }).join(''); }
  set textContent(v) { this.childNodes.forEach(function (c) { c.parentNode = null; }); this.childNodes = []; if (v !== '') this.appendChild(new Text(String(v))); }
}

export class Text extends Node {
  constructor(v) { super(); this.data = v; }
  get textContent() { return this.data; }
  set textContent(v) { this.data = String(v); }
}

export class Element extends Node {
  constructor(tag) {
    super();
    this.tagName = tag.toUpperCase();
    this.attrs = {};
    this.listeners = {};
    this.disabled = false;
    this.hidden = false;
    this.style = { setProperty: function (k, v) { this[k] = String(v); } };
    const own = new Set();
    this.classList = {
      add: function () { for (const c of arguments) own.add(c); },
      remove: function () { for (const c of arguments) own.delete(c); },
      contains: function (c) { return own.has(c); },
      toggle: function (c, on) { if (on === undefined ? !own.has(c) : on) own.add(c); else own.delete(c); },
    };
    this.own = own;
  }
  get className() { return Array.from(this.own).join(' '); }
  get id() { return this.getAttribute('id') || ''; }
  set id(v) { this.setAttribute('id', v); }
  setAttribute(k, v) { this.attrs[k] = String(v); }
  getAttribute(k) { return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null; }
  removeAttribute(k) { delete this.attrs[k]; }
  addEventListener(type, fn) { (this.listeners[type] = this.listeners[type] || []).push(fn); }
  removeEventListener() {}
  dispatch(type, event) { (this.listeners[type] || []).forEach(function (fn) { fn(event || {}); }); }
  click() { this.dispatch('click'); }
  focus() {}
  select() { this.selectionStart = 0; this.selectionEnd = String(this.value).length; }
  get children() { return this.childNodes.filter(function (c) { return c instanceof Element; }); }
  all() { return this.children.flatMap(function (c) { return [c].concat(c.all()); }); }
  // Only `tag`, `.class` and `tag.class` selectors: what the code under test asks.
  querySelectorAll(sel) {
    const [tag, ...classes] = sel.split('.');
    return this.all().filter(function (e) { return (!tag || e.tagName === tag.toUpperCase()) && classes.every(function (c) { return e.own.has(c); }); });
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
}

// A `document` over `body`; `getElementById` searches the document element's tree.
export function makeDocument() {
  const html = new Element('html');
  const body = new Element('body');
  html.appendChild(body);
  return {
    documentElement: html,
    body: body,
    activeElement: null,
    title: '',
    createElement: function (tag) { return new Element(tag); },
    createElementNS: function (ns, tag) { return new Element(tag); },
    createTextNode: function (v) { return new Text(v); },
    getElementById: function (id) { return html.all().find(function (e) { return e.id === id; }) || null; },
  };
}

// The client of `dir` opened at `hash` in English. `answer(method, target, body)` gives `{status, body}`, a promise of
// it, or a rejected promise for a lost connection; `target` is the path with its query less `lang`. `requests` holds
// each request as `[method, target, body]`.
export async function openClient(dir, hash, answer) {
  const document = makeDocument();
  document.documentElement.setAttribute('lang', 'en');
  for (const [tag, id] of [['a', 'skip'], ['header', 'top'], ['nav', 'nav'], ['main', 'main'], ['footer', 'foot']]) {
    const el = new Element(tag);
    el.setAttribute('id', id);
    document.body.appendChild(el);
  }
  const requests = [];
  const listeners = {};
  const fetch = async function (url, opts) {
    const target = url.replace(/[?&]lang=\w+$/, '');
    const sent = opts.body === undefined ? undefined : JSON.parse(opts.body);
    requests.push([opts.method, target, sent]);
    const { status = 200, body } = await answer(opts.method, target, sent);
    return { status, ok: status < 300, text: async function () { return JSON.stringify(body); } };
  };
  const window = {
    document, Node, Intl, console, fetch,
    location: { hash },
    history: { replaceState: function (state, title, url) { window.location.hash = url; } },
    addEventListener: function (type, fn) { (listeners[type] = listeners[type] || []).push(fn); },
    setTimeout: function () { return 0; },
    clearTimeout: function () {},
    confirm: function () { return true; },
    performance: { now: function () { return 0; } },
    localStorage: { getItem: function () { return null; }, setItem: function () {} },
  };
  window.window = window;
  vm.createContext(window);
  for (const name of ['i18n.js', 'views.js', 'calendar.js', 'app.js']) vm.runInContext(fs.readFileSync(path.join(dir, name), 'utf8'), window, { filename: name });
  const settle = async function () { for (let i = 0; i < 30; i++) await new Promise(function (r) { setImmediate(r); }); };
  await settle();
  return {
    window, requests, settle,
    main: document.getElementById('main'),
    nav: document.getElementById('nav'),
    go: async function (to) {
      window.location.hash = to;
      listeners.hashchange.forEach(function (fn) { fn({}); });
      await settle();
    },
  };
}
