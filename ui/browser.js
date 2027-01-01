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
  let bookmarks = [];     // { url, title }
  let nextId = 1;
  const opened = new Set(); // Tabs, die schon einen Webview haben
  let queue = Promise.resolve();

  const tab = () => tabs[active];
  const newTab = (url = '', title = '') => ({ id: nextId++, url, title, pending: url || null });
  const hostName = (url) => { try { return new URL(url).host; } catch { return url; } };
  const nameOf = (page) => page.title || (page.url ? hostName(page.url) : tr('files.newTab'));
  const failed = (e) => { showError(tr('nav.browser'), e); }; // Nicht darauf warten, sonst stünde die Warteschlange.

  // Der Webview liegt über allem; Dialoge und Menüs wären sonst verdeckt.
  const covered = () => currentView !== 'browser' || $('#dialog').open || !$('#menu').hidden;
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
    saved.browser = { tabs: tabs.map(({ url, title }) => ({ url, title })), active, bookmarks };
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
    input.value = tab().url;
    paintTabs(); paintStar(); persist(); sync();
    if (!tab().url && currentView === 'browser') input.focus(); else input.blur();
  }
  function select(i) {
    if (i === active) return;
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
    sync();
  }

  // ---------- Lesezeichen ----------
  const bookmarked = (url) => bookmarks.some((b) => b.url === url);
  function paintStar() {
    const url = tab()?.url;
    const on = Boolean(url) && bookmarked(url);
    setIcon(star, 'star', on ? 'browser.unbookmark' : 'browser.bookmark');
    star.setAttribute('aria-pressed', String(on));
    star.disabled = !url;
    $('#browser-start').hidden = Boolean(url) || !bookmarks.length; // Liste nur im leeren Tab
  }
  const bookmarkButton = (b, ...content) => h('button', {
    type: 'button', title: b.url,
    onclick: (e) => { if (e.metaKey || e.ctrlKey) openTab(b.url); else { input.value = b.url; go(b.url); } },
    onauxclick: (e) => { if (e.button === 1) openTab(b.url); },
    oncontextmenu: (e) => {
      e.preventDefault();
      openMenu(e.clientX, e.clientY, [
        { label: tr('browser.openTab'), run: () => openTab(b.url) },
        { label: tr('browser.unbookmark'), run: () => toggleBookmark(b) },
      ]);
    },
  }, ...content);
  function paintBookmarks() {
    const bar = $('#browser-bookmarks');
    bar.replaceChildren(...bookmarks.map((b) => bookmarkButton(b, nameOf(b))));
    bar.hidden = !bookmarks.length;
    $('#browser-start').replaceChildren(...bookmarks.map((b) => bookmarkButton(b, h('span', {}, nameOf(b)), h('small', {}, b.url))));
  }
  function toggleBookmark({ url, title }) {
    if (!url) return;
    bookmarks = bookmarked(url) ? bookmarks.filter((b) => b.url !== url) : [...bookmarks, { url, title }];
    paintBookmarks(); paintStar(); persist();
  }

  // ---------- Bedienung ----------
  $('#browser-bar').onsubmit = (e) => {
    e.preventDefault();
    if (input.value.trim()) go(input.value);
  };
  input.onfocus = () => input.select();
  $$('#browser-bar button[data-step]').forEach((b) => {
    b.onclick = () => api.browser.step(tab().id, b.dataset.step).catch(failed);
  });
  star.onclick = () => toggleBookmark(tab());
  $('#browser-add').onclick = () => openTab();
  // Nur solange die App den Tastaturfokus hat, nicht die Seite im Webview.
  document.addEventListener('keydown', (e) => {
    if (currentView !== 'browser' || $('#dialog').open) return;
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
    bookmarks = (Array.isArray(stored?.bookmarks) ? stored.bookmarks : []).filter(web).map(page);
    input.value = tab().url;
    paintTabs(); paintBookmarks(); paintStar(); persist();
  };
})();
