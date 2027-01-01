'use strict';
const $ = (s, r = document) => r.querySelector(s);
const $$ = (s, r = document) => [...r.querySelectorAll(s)];

// Baut Elemente; Text landet immer als Text im Dokument, nie als HTML.
function h(tag, props = {}, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (v == null || v === false) continue;
    if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else if (k === 'class') el.className = v;
    else if (k === 'style') Object.assign(el.style, v);
    else el.setAttribute(k, v === true ? '' : v);
  }
  el.append(...kids.flat().filter((x) => x != null && x !== false));
  return el;
}
function svg(d, box = '0 0 16 16') {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  s.setAttribute('viewBox', box); s.setAttribute('aria-hidden', 'true');
  const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  p.setAttribute('d', d); s.append(p); return s;
}

// Alle Symbole als Pfade im 16er-Raster.
const ICONS = {
  folder: 'M1.5 3.5h4.6l1.5 1.8h6.9v8h-13z', file: 'M3.5 1.5h6l3 3v10h-9zM9.5 1.5v3h3',
  back: 'M10 3L5 8l5 5', fwd: 'M6 3l5 5-5 5', up: 'M8 13V3.5M3.8 7.5L8 3.3l4.2 4.2', down: 'M8 3v9.5M3.8 8.5L8 12.7l4.2-4.2', reload: 'M13 8a5 5 0 1 1-1.6-3.7M13.2 1.8v3h-3',
  history: 'M8 1.5a6.5 6.5 0 1 1 0 13a6.5 6.5 0 1 1 0-13zM8 4.5V8l2.5 1.5',
  search: 'M7 2.5a4.5 4.5 0 1 1 0 9a4.5 4.5 0 1 1 0-9zM10.3 10.3L14 14',
  lines: 'M2.5 3.5h11M2.5 6.5h8M2.5 9.5h11M2.5 12.5h6',
  grid: 'M2.5 2.5h4.5v4.5H2.5zM9 2.5h4.5v4.5H9zM2.5 9h4.5v4.5H2.5zM9 9h4.5v4.5H9z',
  newFolder: 'M1.5 3.5h4.6l1.5 1.8h6.9v8h-13zM8 7.3v4M6 9.3h4', newFile: 'M3.5 1.5h6l3 3v10h-9zM9.5 1.5v3h3M8 7v5M5.5 9.5h5',
  rename: 'M2.5 13.5l.8-3 7.9-7.9 2.2 2.2-7.9 7.9zM9.7 4.1l2.2 2.2',
  trash: 'M2.5 4h11M6 4V2h4v2M4 4l.7 10h6.6L12 4M6.5 6.5v5M9.5 6.5v5',
  ports: 'M5 1.5V5M11 1.5V5M3.5 5h9v2.5a4.5 4.5 0 0 1-9 0zM8 12v2.5',
  links: 'M2 5h11M10 2l3 3-3 3M14 11H3M6 8l-3 3 3 3',
  scan: 'M8 1.5a6.5 6.5 0 1 0 6.5 6.5M8 4.5A3.5 3.5 0 1 0 11.5 8M8 8l5-5',
  play: 'M5 3l8 5-8 5z', stop: 'M4 4h8v8H4z', close: 'M3.5 3.5l9 9M12.5 3.5l-9 9',
  plus: 'M8 3v10M3 8h10',
  star: 'M8 1.8l1.9 3.9 4.3.6-3.1 3 .7 4.3L8 11.6l-3.8 2 .7-4.3-3.1-3 4.3-.6z',
  lock: 'M3.5 7h9v7h-9zM5.5 7V4.5a2.5 2.5 0 0 1 5 0V7',
  send: 'M14.5 1.5l-13 5.5 5 2.5 2.5 5zM6.5 9.5l8-8',
  power: 'M8 1.5V8M4.8 3.6a6 6 0 1 0 6.4 0',
  eye: 'M1 8s2.5-4.5 7-4.5S15 8 15 8s-2.5 4.5-7 4.5S1 8 1 8zM8 6a2 2 0 1 1 0 4a2 2 0 1 1 0-4z',
  expand: 'M2.5 6V2.5H6M10 2.5h3.5V6M13.5 10v3.5H10M6 13.5H2.5V10', collapse: 'M6 2.5V6H2.5M13.5 6H10V2.5M10 13.5V10h3.5M2.5 10H6v3.5',
  replace: 'M2.5 4h7M7 1.5L9.5 4 7 6.5M13.5 12h-7M9 9.5L6.5 12 9 14.5', replaceAll: 'M2.5 3h7M7 .8L9.5 3 7 5.2M2.5 8h7M7 5.8L9.5 8 7 10.2M13.5 13h-7M9 10.8L6.5 13 9 15.2',
  copy: 'M5.5 5.5h8v9h-8zM10.5 5.5v-4h-8v9h3',
  save: 'M2.5 2.5h9l2 2v9h-11zM5 2.5V6h5V2.5M5 13.5V9.5h6v4',
  discard: 'M6 3L2.5 6.5 6 10M2.5 6.5H10a3.5 3.5 0 0 1 0 7H7',
  pen: 'M2 14c1-4 2-5 4-4s1 3 3 2 1-4 5-10', arrow: 'M3 13L13 3M6 3h7v7', rect: 'M2.5 3.5h11v9h-11z', text: 'M3 4V2.5h10V4M8 2.5v11M5.5 13.5h5',
  crop: 'M4.5 1v10.5H15M1 4.5h10.5V15', resize: 'M2.5 8.5h5v5h-5zM9 7l4.5-4.5M9.5 2.5h4v4', undo: 'M6 3L2.5 6.5 6 10M2.5 6.5H9a4 4 0 0 1 4 4V13', redo: 'M10 3l3.5 3.5L10 10M13.5 6.5H7a4 4 0 0 0-4 4V13',
  rotateLeft: 'M3 8a5 5 0 1 0 1.6-3.7M2.8 1.8v3h3', rotateRight: 'M13 8a5 5 0 1 1-1.6-3.7M13.2 1.8v3h-3',
  flipH: 'M8 1.5v13M5.5 4.5v7H1.5zM10.5 4.5v7h4z', flipV: 'M1.5 8h13M4.5 5.5h7v-4zM4.5 10.5h7v4z',
  zip: 'M3 1.5h10v13H3zM8 1.5v2M8 5v2M8 8.5v2M6.8 10.5h2.4v2H6.8z', unzip: 'M2.5 6.5v8h11v-8M8 11V1.8M4.8 5L8 1.8 11.2 5',
  git: 'M4.5 1.5a1.75 1.75 0 1 1 0 3.5a1.75 1.75 0 1 1 0-3.5zM4.5 11a1.75 1.75 0 1 1 0 3.5a1.75 1.75 0 1 1 0-3.5zM11.5 3.5a1.75 1.75 0 1 1 0 3.5a1.75 1.75 0 1 1 0-3.5zM4.5 5v6M11.5 7c0 2.8-3.5 3-7 4.2',
  commit: 'M8 5a3 3 0 1 1 0 6a3 3 0 1 1 0-6zM1 8h4M11 8h4', pull: 'M8 2v9M4 7.5l4 4 4-4M3 14h10', push: 'M8 12V3M4 6.5l4-4 4 4M3 14h10',
  fetch: 'M8 2v6M5 5.5l3 3 3-3M3 11h10M3 14h10', stash: 'M2 9v4.5h12V9M2 9h3.5l1 2h3l1-2H14M8 2v5M5.5 4.5L8 7l2.5-2.5', side: 'M2 2.5h12v11H2zM6 2.5v11',
  database: 'M8 1.5c3 0 5.5.9 5.5 2s-2.5 2-5.5 2-5.5-.9-5.5-2 2.5-2 5.5-2zM2.5 3.5v9c0 1.1 2.5 2 5.5 2s5.5-.9 5.5-2v-9M2.5 8c0 1.1 2.5 2 5.5 2s5.5-.9 5.5-2',
  globe: 'M8 1.5a6.5 6.5 0 1 1 0 13a6.5 6.5 0 1 1 0-13zM1.5 8h13M8 1.5c-4 3.5-4 9.5 0 13c4-3.5 4-9.5 0-13',
  key: 'M5 7.5a3 3 0 1 1 0 6a3 3 0 1 1 0-6zM7.1 8.4L13.5 2M11.5 4l2 2M9.5 6l1.5 1.5',
  monitor: 'M1.5 2.5h13v8.5h-13zM5.5 14h5M8 11v3',
  sun: 'M8 5a3 3 0 1 1 0 6a3 3 0 1 1 0-6zM8 1v2M8 13v2M1 8h2M13 8h2M3 3l1.5 1.5M11.5 11.5L13 13M13 3l-1.5 1.5M4.5 11.5L3 13',
  moon: 'M13.5 9.5A6 6 0 0 1 6.5 2.5a6 6 0 1 0 7 7z',
};
// Knöpfe zeigen nur ein Symbol; der Hinweis ist zugleich ihr Name für Screenreader.
function setIcon(button, icon, key) {
  if (button.dataset.icon !== icon) { button.dataset.icon = icon; button.replaceChildren(svg(ICONS[icon])); }
  button.dataset.i18nTitle = button.dataset.i18nAria = key;
  button.title = tr(key); button.setAttribute('aria-label', tr(key));
}
function iconBtn(icon, key, run, cls = 'icon') {
  const b = h('button', { type: 'button', class: cls, onclick: run }); setIcon(b, icon, key); return b;
}
// Feste Knöpfe aus index.html
$$('button[data-icon]').forEach((b) => b.prepend(svg(ICONS[b.dataset.icon])));

let toastTimer;
function toast(text) {
  const t = $('#toast'); t.textContent = text; t.hidden = false;
  clearTimeout(toastTimer); toastTimer = setTimeout(() => { t.hidden = true; }, 4500);
}

// Zeigt einen Dialog; liefert den Wert des gewählten Knopfs oder null bei Abbruch.
function ask({ title, body = [], buttons, input, selectAll }) {
  const d = $('#dialog');
  return new Promise((resolve) => {
    let result = null;
    const field = input != null ? h('input', { 'aria-label': title, spellcheck: 'false' }) : null;
    if (field) field.value = input;
    const form = h('form', {
      onsubmit: (e) => { e.preventDefault(); result = field ? field.value : (e.submitter?.value ?? null); d.close(); },
    },
    h('h2', {}, title), ...[body].flat().map((b) => (typeof b === 'string' ? h('p', {}, b) : b)), field,
    h('div', { class: 'buttons' },
      h('button', { type: 'button', onclick: () => d.close() }, tr(buttons ? 'dialog.cancel' : 'dialog.close')),
      (buttons || []).map((b) => h('button', { value: b.value, class: b.kind || '' }, b.label))));
    d.replaceChildren(form);
    d.onclose = () => resolve(result);
    d.showModal();
    if (field) { field.focus(); const dot = input.lastIndexOf('.'); field.setSelectionRange(0, dot > 0 && !selectAll ? dot : input.length); }
    else { const b = $('.buttons', d).lastElementChild; b.focus(); }
  });
}
const showError = (title, e) => ask({ title, body: tr(e.message || String(e)) });

function openMenu(x, y, items) {
  const m = $('#menu');
  m.replaceChildren(...items.map((it) => (it === '-' ? h('hr') : h('button', {
    role: 'menuitem', disabled: it.disabled, onclick: () => { closeMenu(); it.run(); },
  }, it.label, it.key ? h('kbd', {}, it.key) : null))));
  m.hidden = false;
  m.style.left = `${Math.max(4, Math.min(x, innerWidth - m.offsetWidth - 6))}px`;
  m.style.top = `${Math.max(4, Math.min(y, innerHeight - m.offsetHeight - 6))}px`;
  $('button:not(:disabled)', m)?.focus();
}
function closeMenu() { $('#menu').hidden = true; }
document.addEventListener('mousedown', (e) => { if (!$('#menu').contains(e.target)) closeMenu(); });
window.addEventListener('blur', closeMenu);
document.addEventListener('keydown', (e) => {
  const m = $('#menu'); if (m.hidden) return;
  e.stopImmediatePropagation();
  const b = $$('button:not(:disabled)', m); const i = b.indexOf(document.activeElement);
  if (e.key === 'Escape' || e.key === 'Tab') { e.preventDefault(); closeMenu(); }
  if (e.key === 'ArrowDown') { e.preventDefault(); b[(i + 1) % b.length].focus(); }
  if (e.key === 'ArrowUp') { e.preventDefault(); b[(i - 1 + b.length) % b.length].focus(); }
}, true);

const saved = { view: 'ports', files: null, settings: null, api: null, postgres: null, passwords: null, browser: null };
let saveTimer;
// Vor dem Laden würde Speichern den bisherigen Zustand mit leeren Werten überschreiben.
let canSave = false;
let saveWarned = false;
function save() {
  clearTimeout(saveTimer);
  if (!canSave) return;
  saveTimer = setTimeout(() => window.api.saveState(saved).catch((e) => {
    if (!saveWarned) { saveWarned = true; toast(tr(e.message)); }
  }), 300);
}

let currentView = 'ports';
function showView(v) {
  currentView = v; saved.view = v; save();
  for (const n of ['ports', 'files', 'api', 'pgsql', 'browser', 'passwords', 'settings']) {
    $(`#view-${n}`).hidden = n !== v;
    $(`#nav-${n}`).toggleAttribute('aria-current', n === v);
    if (n === v) $(`#nav-${n}`).setAttribute('aria-current', 'page');
  }
  document.dispatchEvent(new CustomEvent('view', { detail: v }));
}
$('#nav-ports').onclick = () => showView('ports');
$('#nav-files').onclick = () => showView('files');
$('#nav-api').onclick = () => showView('api');
$('#nav-pgsql').onclick = () => showView('pgsql');
$('#nav-browser').onclick = () => showView('browser');
$('#nav-passwords').onclick = () => showView('passwords');
$('#nav-settings').onclick = () => showView('settings');
