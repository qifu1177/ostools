'use strict';
// Web-Browser: Tabs, Adresszeile und Lesezeichen hier, jede Seite in einem eigenen Webview über #browser-host.
(() => {
  const api = window.api;
  const MAX_TABS = 20; // Jeder Tab ist ein eigener Webview, und Seiten können selbst welche öffnen.
  const host = $('#browser-host');
  const input = $('#browser-address');
  const star = $('#browser-star');
  let tabs = [];          // { id, url, title, pending: noch zu öffnende Eingabe }
  let active = 0;
  let bookmarks = [];     // { url, title, group: Name oder '' }
  let groups = [];        // Gruppennamen, sortiert; auch leere bleiben erhalten
  let shownGroup = null;  // Gruppe, deren Liste gerade statt der Seite zu sehen ist; '' = ohne Gruppe
  let nextId = 1;
  const opened = new Set(); // Tabs, die schon einen Webview haben
  let queue = Promise.resolve();

  const tab = () => tabs[active];
  const newTab = (url = '', title = '') => ({ id: nextId++, url, title, pending: url || null });
  const hostName = (url) => { try { return new URL(url).host; } catch { return url; } };
  const nameOf = (page) => page.title || (page.url ? hostName(page.url) : tr('files.newTab'));
  const failed = (e) => { showError(tr('nav.browser'), e); }; // Nicht darauf warten, sonst stünde die Warteschlange.

  // Der Webview liegt über allem; Dialoge und Menüs wären sonst verdeckt.
  const covered = () => currentView !== 'browser' || $('#dialog').open || !$('#menu').hidden || shownGroup !== null;
  function area() {
    const r = host.getBoundingClientRect();
    const toastBox = $('#toast');
    const bottom = toastBox.hidden ? r.bottom : Math.min(r.bottom, toastBox.getBoundingClientRect().top - 6);
    return { x: r.left, y: r.top, width: r.width, height: Math.max(0, bottom - r.top) };
  }
  // Nacheinander, sonst könnte ein späteres Verstecken das frühere Zeigen überholen.
  function run(step) { queue = queue.then(step).catch(failed); }
  function sync() {
    run(async () => {
      const t = tab();
      if (!t) return;
      if (covered() || (!opened.has(t.id) && !t.pending)) { if (opened.size) await api.browser.hide(); return; }
      const target = t.pending;
      t.pending = null;
      await api.browser.show(t.id, target, area());
      opened.add(t.id);
    });
  }

  function persist() {
    saved.browser = { tabs: tabs.map(({ url, title }) => ({ url, title })), active, bookmarks, groups };
    save();
  }

  // ---------- Tabs ----------
  function paintTabs() {
    $('#browser-tabs').replaceChildren(...tabs.map((t, i) => h('div', {
      class: 'tab', role: 'tab', 'aria-selected': String(i === active), title: t.url,
      onauxclick: (e) => { if (e.button === 1) closeTab(t); },
    },
    h('button', { type: 'button', class: 'label', onclick: () => select(i) }, nameOf(t)),
    tabs.length > 1 || t.url ? h('button', { type: 'button', class: 'close', 'aria-label': tr('files.closeTab', nameOf(t)), title: tr('files.closeTabKey'), onclick: () => closeTab(t) }, '×') : null)));
    $('#browser-tabs [aria-selected=true]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }
  // Nach jedem Wechsel des aktiven Tabs
  function activated() {
    showGroup(null);
    input.value = tab().url;
    paintTabs(); paintStar(); persist(); sync();
    if (!tab().url && currentView === 'browser') input.focus(); else input.blur();
  }
  function select(i) {
    if (i === active) { showGroup(null); return; }
    active = i; activated();
  }
  function openTab(url = '') {
    if (tabs.length >= MAX_TABS) { toast(tr('browser.tabLimit', MAX_TABS)); return; }
    tabs.splice(active + 1, 0, newTab(url));
    active += 1; activated();
  }
  function closeTab(t) {
    const i = tabs.indexOf(t);
    if (i < 0) return;
    const current = tab();
    tabs.splice(i, 1);
    if (!tabs.length) tabs.push(newTab());
    active = current === t ? Math.min(i, tabs.length - 1) : tabs.indexOf(current);
    run(async () => { if (opened.delete(t.id)) await api.browser.close(t.id); });
    activated();
  }
  function go(address) {
    tab().pending = address;
    input.blur();
    showGroup(null); // Zeigt die Seite wieder und lädt die Adresse.
  }

  // ---------- Lesezeichen ----------
  const bookmarked = (url) => bookmarks.some((b) => b.url === url);
  function paintStar() {
    const url = tab()?.url;
    const on = Boolean(url) && bookmarked(url);
    setIcon(star, 'star', on ? 'browser.unbookmark' : 'browser.bookmark');
    star.setAttribute('aria-pressed', String(on));
    star.disabled = !url;
    // Liste im leeren Tab oder für die gewählte Gruppe
    $('#browser-start').hidden = shownGroup === null && (Boolean(url) || !(bookmarks.length || groups.length));
    $('#browser-host > .empty').hidden = shownGroup !== null;
  }
  const groupNames = (list, names) => [...new Set([...names, ...list.map((b) => b.group)].filter(Boolean))].sort((a, b) => a.localeCompare(b));
  // Die Liste neu zeichnen und speichern
  function changed(list, names = groups) {
    bookmarks = list;
    groups = groupNames(list, names);
    paintBookmarks(); paintStar(); persist(); sync();
  }
  const update = (url, patch) => changed(bookmarks.map((b) => (b.url === url ? { ...b, ...patch } : b)));
  function regroup(from, to) {
    if (shownGroup === from) shownGroup = to; // Die offene Liste wandert mit.
    changed(bookmarks.map((b) => (b.group === from ? { ...b, group: to } : b)), [...groups.filter((g) => g !== from), to]);
  }
  // Fragt nach einem Namen; null bei Abbruch.
  async function askName(title, input, action) {
    const name = await ask({ title, input, selectAll: true, buttons: [{ label: tr(action), value: 'ok', kind: 'primary' }] });
    return name == null ? null : name.trim();
  }
  async function renameBookmark(b) {
    const title = await askName(tr('files.renameTitle', nameOf(b)), nameOf(b), 'files.rename');
    if (title != null) update(b.url, { title }); // Leer heißt: wieder der Rechnername.
  }
  async function newGroup(b) {
    const group = await askName(tr('browser.groupName'), '', 'files.create');
    if (group) update(b.url, { group });
  }
  async function renameGroup(old) {
    const group = await askName(tr('files.renameTitle', old), old, 'files.rename');
    if (group) regroup(old, group); // Ein vorhandener Name führt beide Gruppen zusammen.
  }
  const menuAt = (e, items) => { e.preventDefault(); openMenu(e.clientX, e.clientY, items); };
  const bookmarkMenu = (b) => [
    { label: tr('browser.openTab'), run: () => openTab(b.url) },
    { label: tr('browser.rename'), run: () => renameBookmark(b) },
    '-',
    ...groups.filter((g) => g !== b.group).map((group) => ({ label: tr('browser.moveTo', group), run: () => update(b.url, { group }) })),
    { label: tr('browser.newGroup'), run: () => newGroup(b) },
    ...(b.group ? [{ label: tr('browser.ungroup'), run: () => update(b.url, { group: '' }) }] : []),
    '-',
    { label: tr('browser.unbookmark'), run: () => toggleBookmark(b) },
  ];
  // Lesezeichen in eine Gruppe ziehen; die Drag-Ereignisse kommen aus dnd.js.
  let dragged = null;
  let marked = null;
  const mark = (el) => { marked?.classList.remove('drop'); marked = el; el?.classList.add('drop'); };
  function dropZone(el, group) {
    el.addEventListener('dragover', (e) => {
      if (!dragged) return;
      e.stopPropagation(); // Über der eigenen Gruppe darf die Fläche dahinter nicht greifen.
      if (dragged.group === group) { mark(null); return; }
      e.preventDefault(); mark(el);
      e.dataTransfer.dropEffect = 'move';
    });
    el.addEventListener('drop', (e) => {
      if (!dragged) return;
      e.preventDefault(); e.stopPropagation(); mark(null);
      update(dragged.url, { group });
      dragged = null;
    });
    return el;
  }
  const dragSource = (b) => ({
    draggable: 'true',
    ondragstart: (e) => {
      dragged = b;
      e.dataTransfer.setData('text/plain', b.url);
      e.dataTransfer.setDragImage(h('button', {}, nameOf(b)));
    },
  });
  const bookmarkButton = (b, ...content) => h('button', {
    type: 'button', title: b.url, ...dragSource(b),
    onclick: (e) => { if (e.metaKey || e.ctrlKey) openTab(b.url); else { input.value = b.url; go(b.url); } },
    onauxclick: (e) => { if (e.button === 1) openTab(b.url); },
    oncontextmenu: (e) => menuAt(e, bookmarkMenu(b)),
  }, ...content);
  const groupMenu = (name) => (e) => menuAt(e, [
    { label: tr('browser.rename'), run: () => renameGroup(name) },
    { label: tr('browser.dissolveGroup'), run: () => regroup(name, '') },
  ]);
  const groupButton = (name) => h('button', { type: 'button', class: 'group', onclick: groupMenu(name), oncontextmenu: groupMenu(name) }, name);
  function showGroup(name) {
    shownGroup = name;
    paintBookmarks(); paintStar(); sync();
  }
  // Zuerst die Lesezeichen ohne Gruppe, dann jede Gruppe.
  const sections = () => ['', ...groups]
    .map((name) => ({ name, list: bookmarks.filter((b) => b.group === name) }))
    .filter((s) => s.name || s.list.length);
  function paintBookmarks() {
    const bar = $('#browser-bookmarks');
    const shown = sections();
    if (!shown.some((s) => s.name === shownGroup)) shownGroup = null; // Die Gruppe gibt es nicht mehr.
    // In der Leiste stehen nur die Gruppen, die Lesezeichen erst in deren Liste.
    bar.replaceChildren(...shown.map(({ name }) => dropZone(h('button', {
      type: 'button', 'aria-expanded': String(name === shownGroup),
      onclick: () => showGroup(name === shownGroup ? null : name),
      oncontextmenu: name ? groupMenu(name) : null,
    }, name || tr('browser.noGroup')), name)));
    bar.hidden = !shown.length;
    const listed = shownGroup === null ? shown : shown.filter((s) => s.name === shownGroup);
    $('#browser-start').replaceChildren(...listed.map(({ name, list }) => dropZone(h('section', {},
      name ? groupButton(name) : null,
      list.length
        ? h('div', { class: 'tiles' }, list.map((b) => bookmarkButton(b, h('span', {}, nameOf(b)), h('small', {}, b.url))))
        : h('p', {}, tr('browser.empty'))), name)));
    paintManager();
  }
  function toggleBookmark({ url, title }) {
    if (!url) return;
    changed(bookmarked(url) ? bookmarks.filter((b) => b.url !== url) : [...bookmarks, { url, title, group: '' }]);
  }

  // ---------- Verwalten in den Einstellungen ----------
  // Ergänzt fehlendes https://; null, wenn es keine Web-Adresse ist.
  function webAddress(text) {
    const raw = text.trim();
    try {
      const local = /^(localhost|127\.0\.0\.1|\[::1\])(?=[:/?#]|$)/.test(raw); // wie im Backend ohne TLS
      const url = new URL(raw.includes('://') ? raw : `${local ? 'http' : 'https'}://${raw}`);
      return raw && /^https?:$/.test(url.protocol) ? url.href : null;
    } catch { return null; }
  }
  // Neues Lesezeichen (ohne old) oder ein vorhandenes bearbeiten
  async function editBookmark(old) {
    const title = h('input', { spellcheck: 'false' });
    const address = h('input', { spellcheck: 'false' });
    const group = h('select', {}, h('option', { value: '' }, tr('browser.noGroup')), groups.map((g) => h('option', { value: g }, g)));
    title.value = old?.title ?? '';
    address.value = old?.url ?? '';
    group.value = old?.group ?? '';
    const field = (key, el) => h('label', { class: 'pw-field' }, tr(key), el);
    let error = null;
    for (;;) {
      const answer = ask({
        title: tr(old ? 'browser.editBookmark' : 'browser.bookmark'),
        body: [error && h('p', { role: 'alert' }, error), field('favorites.name', title), field('pw.url', address), field('browser.group', group)].filter(Boolean),
        buttons: [{ label: tr('access.save'), value: 'ok', kind: 'primary' }],
      });
      (error ? address : title).focus();
      if (await answer !== 'ok') return;
      const url = webAddress(address.value);
      if (!url) { error = tr('err.browser_address', address.value); continue; }
      if (url !== old?.url && bookmarked(url)) { error = tr('browser.duplicate'); continue; }
      const next = { url, title: title.value.trim(), group: group.value };
      changed(old ? bookmarks.map((b) => (b.url === old.url ? next : b)) : [...bookmarks, next]);
      return;
    }
  }
  async function createGroup() {
    const name = await askName(tr('browser.groupName'), '', 'files.create');
    if (name) changed(bookmarks, [...groups, name]);
  }
  async function deleteGroup(name) {
    let choice = 'keep'; // Eine leere Gruppe braucht keine Rückfrage.
    if (bookmarks.some((b) => b.group === name)) {
      choice = await ask({
        title: tr('browser.deleteGroupAsk', name),
        buttons: [
          { label: tr('browser.keepBookmarks'), value: 'keep', kind: 'primary' },
          { label: tr('browser.deleteAll'), value: 'all', kind: 'danger' },
        ],
      });
    }
    if (choice === 'keep') regroup(name, '');
    if (choice === 'all') changed(bookmarks.filter((b) => b.group !== name), groups.filter((g) => g !== name));
  }
  function paintManager() {
    const row = (b) => h('li', dragSource(b),
      h('span', { class: 'fav-name', title: nameOf(b) }, nameOf(b)),
      h('small', { class: 'fav-path', title: b.url }, b.url),
      iconBtn('rename', 'browser.editBookmark', () => editBookmark(b)),
      iconBtn('trash', 'browser.unbookmark', () => toggleBookmark(b)));
    const head = (name) => h('li', { class: 'group' },
      h('span', { class: 'fav-name' }, name || tr('browser.noGroup')),
      name ? [
        iconBtn('rename', 'browser.renameGroup', () => renameGroup(name)),
        iconBtn('trash', 'browser.deleteGroup', () => deleteGroup(name)),
      ] : null);
    // Mit Gruppen gibt es immer auch „Ohne Gruppe“, als Ziel zum Herausziehen.
    const shown = groups.length ? ['', ...groups].map((name) => ({ name, list: bookmarks.filter((b) => b.group === name) })) : sections();
    $('#bookmark-list').replaceChildren(...shown.map(({ name, list }) => dropZone(
      h('li', {}, h('ul', {}, groups.length ? head(name) : null, list.map(row))), name)));
    $('#bookmark-empty').hidden = shown.length > 0;
  }

  // ---------- Bedienung ----------
  $('#bookmark-new').onclick = () => editBookmark();
  $('#group-new').onclick = () => createGroup();
  // Auf die freie Fläche gezogen: aus der Gruppe nehmen.
  dropZone($('#browser-bookmarks'), '');
  dropZone($('#browser-start'), '');
  document.addEventListener('dragover', () => mark(null));
  document.addEventListener('dragend', () => { dragged = null; mark(null); });
  $('#browser-bar').onsubmit = (e) => {
    e.preventDefault();
    if (input.value.trim()) go(input.value);
  };
  input.onfocus = () => input.select();
  $$('#browser-bar button[data-step]').forEach((b) => {
    b.onclick = () => { showGroup(null); api.browser.step(tab().id, b.dataset.step).catch(failed); };
  });
  star.onclick = () => toggleBookmark(tab());
  $('#browser-add').onclick = () => openTab();
  // Nur solange die App den Tastaturfokus hat, nicht die Seite im Webview.
  document.addEventListener('keydown', (e) => {
    if (currentView !== 'browser' || $('#dialog').open) return;
    if (e.key === 'Escape' && shownGroup !== null) showGroup(null);
    const mod = api.platform === 'darwin' ? e.metaKey : e.ctrlKey;
    const key = e.key.toLowerCase();
    if (mod && key === 't') { e.preventDefault(); openTab(); }
    if (mod && key === 'w') { e.preventDefault(); closeTab(tab()); }
    if (e.ctrlKey && key === 'tab') { e.preventDefault(); select((active + (e.shiftKey ? tabs.length - 1 : 1)) % tabs.length); }
  });

  // Links und Weiterleitungen ändern die Adresse, ohne dass die App davon erfährt.
  setInterval(async () => {
    const t = tab();
    if (currentView !== 'browser' || !t || !opened.has(t.id) || t.pending) return;
    const url = await api.browser.url(t.id).catch(() => null);
    if (!url || url === t.url || !tabs.includes(t)) return;
    t.url = url;
    persist(); paintTabs(); paintStar();
    if (t === tab() && document.activeElement !== input) input.value = url;
  }, 500);
  api.browser.onTitle(({ id, title }) => {
    const t = tabs.find((x) => x.id === id);
    if (!t || t.title === title) return;
    t.title = title;
    persist(); paintTabs();
  });
  api.browser.onOpen((url) => openTab(url));

  new ResizeObserver(() => sync()).observe(host);
  const overlays = new MutationObserver(() => sync());
  for (const id of ['#dialog', '#menu', '#toast']) overlays.observe($(id), { attributeFilter: ['open', 'hidden'] });
  document.addEventListener('view', (e) => {
    sync();
    if (e.detail === 'browser' && !tab()?.url) input.focus();
  });
  document.addEventListener('lang', () => { paintTabs(); paintBookmarks(); paintStar(); });

  window.initBrowser = (stored) => {
    const web = (x) => typeof x?.url === 'string' && /^https?:\/\//.test(x.url);
    const page = (x) => ({ url: web(x) ? x.url : '', title: web(x) && typeof x.title === 'string' ? x.title : '' });
    // Früher gab es nur eine Adresse: { url }.
    const list = Array.isArray(stored?.tabs) ? stored.tabs : [stored];
    tabs = list.slice(0, MAX_TABS).map(page).map((x) => newTab(x.url, x.title));
    if (!tabs.length) tabs = [newTab()];
    active = Number.isInteger(stored?.active) ? Math.max(0, Math.min(stored.active, tabs.length - 1)) : 0;
    bookmarks = (Array.isArray(stored?.bookmarks) ? stored.bookmarks : []).filter(web)
      .map((x) => ({ ...page(x), group: typeof x.group === 'string' ? x.group : '' }));
    groups = groupNames(bookmarks, (Array.isArray(stored?.groups) ? stored.groups : []).filter((g) => typeof g === 'string'));
    input.value = tab().url;
    paintTabs(); paintBookmarks(); paintStar(); persist();
  };
})();
