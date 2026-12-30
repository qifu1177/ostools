'use strict';
// Passwortverwaltung. Verschlüsselt wird im Backend (src/secrets.rs): ohne Master-Passwort nur das Passwort mit dem
// Schlüsselbund, mit Master-Passwort die vollständigen Einträge in einem eigenen Tresor.
(() => {
  const api = window.api;
  const el = $('#view-passwords');
  // Je Eintrag: key = ID, value = Passwort. So erwartet es die Verschlüsselung.
  let state = { items: [], current: null };
  let visible = false; // Passwort im Klartext zeigen

  const current = () => state.items.find((x) => x.key === state.current);
  let vault = false; // Master-Passwort gesetzt
  let loaded = false; // state.items enthält die echten Einträge
  // Aufrufe an den Tresor nacheinander, damit kein älterer Stand einen neueren überschreibt.
  let writing = Promise.resolve();
  const queue = (f) => { writing = writing.then(f).catch((e) => toast(tr(e.message))); };
  // Ohne die echten Einträge oder mit Tresor gehen keine in den allgemeinen Zustand.
  function remember() {
    const { items, ...rest } = state;
    saved.passwords = loaded && !vault ? state : rest;
  }
  function persist() {
    remember();
    save();
    if (vault && loaded) {
      const items = structuredClone(state.items);
      queue(() => api.access.save(items));
    }
  }
  const label = (x) => x.title || x.url || tr('api.untitled');

  const search = h('input', { type: 'search', oninput: () => renderList() });
  const list = h('div', { class: 'api-list' });
  const newButton = iconBtn('plus', 'pw.new', () => add(), 'ib');
  const lockButton = iconBtn('lock', 'access.lock', () => close().catch((e) => toast(tr(e.message))), 'ib');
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
  const side = h('aside', { class: 'api-side' }, h('div', { class: 'api-bar' }, search, newButton, lockButton), list);

  // Sperre: Mit Master-Passwort liefert erst dessen Eingabe die Einträge.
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
  // Einträge aus dem Speicher und der Ansicht entfernen
  function lock() {
    state.items = [];
    loaded = false;
    visible = false;
    search.value = '';
    remember();
    list.replaceChildren();
    main.replaceChildren();
    queue(() => api.access.lock());
  }
  async function guard() {
    await writing;
    vault = await api.access.status();
    if (currentView !== 'passwords') return;
    if (!vault) { loaded = true; setOpen(true); render(); return; }
    gate.hidden = false;
    code.focus();
  }
  // Tresor sperren und wieder nach dem Passwort fragen
  async function close() {
    lock();
    setOpen(false);
    await guard();
  }
  async function unlock() {
    try {
      const items = await api.access.unlock(code.value);
      state.items = items;
      if (!items.some((x) => x.key === state.current)) state.current = items[0]?.key ?? null;
      vault = true; loaded = true;
      lastInput = Date.now();
      remember();
      setOpen(true); render();
    } catch (e) {
      wrong.textContent = tr(e.message);
      code.select();
    }
  }
  el.append(side, grip, main, gate);
  translate(gate);
  setOpen(false);

  // Entsperrten Tresor nach Inaktivität sperren. Verglichen wird die Uhrzeit, damit auch die Zeit im Ruhezustand zählt.
  const idleMinutes = () => saved.settings?.idle ?? 5; // Wahl aus den Einstellungen
  let lastInput = Date.now();
  async function lockIfIdle() {
    if (!vault || !loaded || Date.now() - lastInput < idleMinutes() * 60 * 1000) return;
    // Ein offener Dialog kann den Titel eines Eintrags zeigen. Dialoge anderer Ansichten bleiben offen.
    if (currentView === 'passwords') {
      if ($('#dialog').open) $('#dialog').close();
      closeMenu();
    }
    await close();
    if (!open) wrong.textContent = tr('access.idle', idleMinutes());
  }
  const checkIdle = () => lockIfIdle().catch((e) => toast(tr(e.message)));
  // Erst prüfen, dann zählen: Die erste Eingabe nach dem Ruhezustand darf die Frist nicht verlängern.
  for (const type of ['pointerdown', 'pointermove', 'keydown', 'wheel']) {
    window.addEventListener(type, () => { checkIdle(); lastInput = Date.now(); }, { capture: true, passive: true });
  }
  setInterval(checkIdle, 1000);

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
    setIcon(lockButton, 'lock', 'access.lock');
    lockButton.hidden = !vault;
    renderList(); renderEditor();
  }

  window.initPasswords = (stored) => {
    loaded = Array.isArray(stored?.items);
    state = { items: loaded ? stored.items : [], current: stored?.current ?? null, side: stored?.side };
    remember();
    applySide();
    render();
  };
  document.addEventListener('lang', render);
  // Master-Passwort in den Einstellungen gesetzt oder geändert (ohne detail) bzw. entfernt (detail: die Einträge)
  document.addEventListener('access', (e) => {
    vault = !e.detail;
    if (vault) { lock(); setOpen(false); return; }
    state.items = e.detail;
    loaded = true;
    persist(); render();
  });
  // Beim Verlassen der Ansicht das Passwort wieder verbergen; der Tresor bleibt offen.
  document.addEventListener('view', (e) => {
    if (visible) { visible = false; renderEditor(); }
    if (e.detail !== 'passwords') { if (!open) code.value = ''; }
    else if (!open) guard().catch((err) => toast(tr(err.message)));
  });
})();
