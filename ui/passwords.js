'use strict';
// Passwortverwaltung. Die Passwörter verschlüsselt das Backend beim Speichern (src/secrets.rs).
(() => {
  const api = window.api;
  const el = $('#view-passwords');
  // Je Eintrag: key = ID, value = Passwort. So erwartet es die Verschlüsselung.
  let state = { items: [], current: null };
  let visible = false; // Passwort im Klartext zeigen

  const current = () => state.items.find((x) => x.key === state.current);
  const persist = () => { saved.passwords = state; save(); };
  const label = (x) => x.title || x.url || tr('api.untitled');

  const search = h('input', { type: 'search', oninput: () => renderList() });
  const list = h('div', { class: 'api-list' });
  const newButton = iconBtn('plus', 'pw.new', () => add(), 'ib');
  const main = h('section', { class: 'api-main' });
  // Breite der Liste; wird mit dem Zustand gespeichert, Doppelklick stellt den Standard wieder her.
  const grip = h('div', { class: 'api-grip' });
  const applySide = () => { if (state.side) el.style.setProperty('--api-side', `${state.side}px`); else el.style.removeProperty('--api-side'); };
  grip.addEventListener('pointerdown', (e) => { if (e.button === 0) grip.setPointerCapture(e.pointerId); });
  grip.addEventListener('pointermove', (e) => {
    if (!grip.hasPointerCapture(e.pointerId)) return;
    const all = el.getBoundingClientRect();
    state.side = Math.round(Math.max(180, Math.min(all.width * 0.6, e.clientX - all.left)));
    applySide();
  });
  grip.addEventListener('lostpointercapture', () => persist());
  grip.addEventListener('dblclick', () => { delete state.side; applySide(); persist(); });
  const side = h('aside', { class: 'api-side' }, h('div', { class: 'api-bar' }, search, newButton), list);

  // Sperre: Ist ein Zugangspasswort gesetzt (Einstellungen), erscheinen die Einträge erst nach dessen Eingabe.
  const code = h('input', { type: 'password', autocomplete: 'current-password' });
  const wrong = h('p', { role: 'alert' });
  const gate = h('form', { class: 'pw-gate', onsubmit: (e) => { e.preventDefault(); unlock(); } },
    h('label', { class: 'pw-field' }, h('span', { 'data-i18n': 'access.enter' }), code),
    h('button', { class: 'primary', 'data-i18n': 'access.unlock' }), wrong);
  let open = false;
  function setOpen(yes) {
    open = yes;
    for (const part of [side, grip, main]) part.hidden = !yes;
    gate.hidden = true;
    code.value = ''; wrong.textContent = '';
  }
  async function guard() {
    const locked = await api.access.status();
    if (currentView !== 'passwords') return;
    if (!locked) { setOpen(true); return; }
    gate.hidden = false;
    code.focus();
  }
  async function unlock() {
    try {
      const ok = await api.access.check(code.value);
      if (currentView !== 'passwords') return;
      if (ok) { setOpen(true); return; }
      wrong.textContent = tr('err.access_wrong');
      code.select();
    } catch (e) {
      wrong.textContent = tr(e.message);
    }
  }
  el.append(side, grip, main, gate);
  translate(gate);
  setOpen(false);

  function select(key) {
    state.current = key;
    visible = false;
    persist(); renderList(); renderEditor();
  }
  function add() {
    const item = { key: crypto.randomUUID(), title: '', user: '', value: '', url: '', note: '' };
    state.items.push(item);
    search.value = '';
    select(item.key);
    $('input', main).focus();
  }
  async function remove(item) {
    if (await ask({ title: tr('pw.deleteAsk', label(item)), buttons: [{ label: tr('files.delete'), value: 'ok', kind: 'danger' }] }) !== 'ok') return;
    state.items = state.items.filter((x) => x !== item);
    select(state.items[0]?.key ?? null);
  }
  const copy = (text) => api.copyText(text).then(() => toast(tr('pw.copied'))).catch((e) => toast(e.message));

  function renderList() {
    const q = search.value.trim().toLowerCase();
    const shown = state.items.filter((x) => !q || [x.title, x.user, x.url].some((s) => s.toLowerCase().includes(q)))
      .sort((a, b) => label(a).localeCompare(label(b), locale()));
    list.replaceChildren(...shown.map((x) => h('button', {
      type: 'button', class: 'api-item', 'aria-current': x.key === state.current && 'true', title: label(x), onclick: () => select(x.key),
    }, h('span', {}, label(x)))));
    if (!shown.length) list.append(h('p', { class: 'empty' }, tr(state.items.length ? 'pw.noMatch' : 'pw.empty')));
  }

  function input(item, name, props = {}) {
    const box = h(props.tag || 'input', { spellcheck: 'false', autocomplete: 'off', autocapitalize: 'off', ...props, tag: null, oninput: (e) => {
      item[name] = e.target.value;
      if (name === 'value') delete item.sealed;
      persist();
      if (name === 'title' || name === 'url') renderList();
    } });
    box.value = item[name];
    return box;
  }
  const field = (text, ...kids) => h('label', { class: 'pw-field' }, tr(text), h('span', { class: 'pw-row' }, kids));

  function renderEditor() {
    const item = current();
    if (!item) { main.replaceChildren(h('p', { class: 'empty' }, tr('pw.intro'))); return; }
    const password = input(item, 'value', { type: visible ? 'text' : 'password', placeholder: item.sealed && !item.value ? tr('api.locked') : null });
    const eye = iconBtn('eye', 'pw.show', () => {
      visible = !visible;
      password.type = visible ? 'text' : 'password';
      eye.setAttribute('aria-pressed', String(visible));
    }, 'ib');
    eye.setAttribute('aria-pressed', String(visible));
    main.replaceChildren(h('div', { class: 'pw-form' },
      field('pw.title', input(item, 'title')),
      field('pw.user', input(item, 'user'), iconBtn('file', 'pw.copyUser', () => copy(item.user), 'ib')),
      field('pw.password', password, eye, iconBtn('key', 'pw.copyPassword', () => (item.sealed && !item.value ? toast(tr('api.locked')) : copy(item.value)), 'ib')),
      field('pw.url', input(item, 'url'), iconBtn('links', 'pw.copyUrl', () => copy(item.url), 'ib')),
      h('label', { class: 'pw-field' }, tr('pw.note'), input(item, 'note', { tag: 'textarea' })),
      h('div', {}, iconBtn('trash', 'pw.delete', () => remove(item), 'ib'))));
  }

  function render() {
    search.placeholder = tr('pw.search'); search.setAttribute('aria-label', tr('pw.search'));
    setIcon(newButton, 'plus', 'pw.new');
    renderList(); renderEditor();
  }

  window.initPasswords = (stored) => {
    if (Array.isArray(stored?.items)) state = { items: stored.items, current: stored.current, side: stored.side };
    saved.passwords = state;
    applySide();
    render();
  };
  document.addEventListener('lang', render);
  // Beim Verlassen der Ansicht das Passwort wieder verbergen und sperren
  document.addEventListener('view', (e) => {
    if (visible) { visible = false; renderEditor(); }
    if (e.detail !== 'passwords') setOpen(false);
    else if (!open) guard().catch((err) => toast(tr(err.message)));
  });
})();
