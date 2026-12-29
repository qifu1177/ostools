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

let toastTimer;
function toast(text) {
  const t = $('#toast'); t.textContent = text; t.hidden = false;
  clearTimeout(toastTimer); toastTimer = setTimeout(() => { t.hidden = true; }, 4500);
}

// Zeigt einen Dialog; liefert den Wert des gewählten Knopfs oder null bei Abbruch.
function ask({ title, body = [], buttons, input }) {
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
    if (field) { field.focus(); const dot = input.lastIndexOf('.'); field.setSelectionRange(0, dot > 0 ? dot : input.length); }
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

const saved = { view: 'ports', files: null, settings: null };
let saveTimer;
function save() { clearTimeout(saveTimer); saveTimer = setTimeout(() => window.api.saveState(saved).catch(() => {}), 300); }

let currentView = 'ports';
function showView(v) {
  currentView = v; saved.view = v; save();
  for (const n of ['ports', 'files', 'settings']) {
    $(`#view-${n}`).hidden = n !== v;
    $(`#nav-${n}`).toggleAttribute('aria-current', n === v);
    if (n === v) $(`#nav-${n}`).setAttribute('aria-current', 'page');
  }
  document.dispatchEvent(new CustomEvent('view', { detail: v }));
}
$('#nav-ports').onclick = () => showView('ports');
$('#nav-files').onclick = () => showView('files');
$('#nav-settings').onclick = () => showView('settings');
