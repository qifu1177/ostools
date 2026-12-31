'use strict';
// Web-Browser: Adresszeile hier, die Seite selbst in einem eigenen Webview über #browser-host.
(() => {
  const api = window.api;
  const host = $('#browser-host');
  const input = $('#browser-address');
  let url = '';          // zuletzt gezeigte Seite
  let opened = false;    // gibt es den Webview schon?
  let queue = Promise.resolve();

  // Der Webview liegt über allem; Dialoge und Menüs wären sonst verdeckt.
  const covered = () => currentView !== 'browser' || $('#dialog').open || !$('#menu').hidden;
  function area() {
    const r = host.getBoundingClientRect();
    const toast = $('#toast');
    const bottom = toast.hidden ? r.bottom : Math.min(r.bottom, toast.getBoundingClientRect().top - 6);
    return { x: r.left, y: r.top, width: r.width, height: Math.max(0, bottom - r.top) };
  }
  // Nacheinander, sonst könnte ein späteres Verstecken das frühere Zeigen überholen.
  function sync(address) {
    queue = queue.then(async () => {
      if (covered()) { if (opened) await api.browser.hide(); return; }
      const target = address ?? (opened ? null : url || null);
      if (!opened && !target) return;
      await api.browser.show(target, area());
      opened = true;
    }).catch((e) => showError(tr('nav.browser'), e));
  }
  function remember(next) {
    url = next; saved.browser = { url }; save();
  }

  $('#browser-bar').onsubmit = (e) => {
    e.preventDefault();
    if (!input.value.trim()) return;
    input.blur();
    sync(input.value);
  };
  input.onfocus = () => input.select();
  $$('#browser-bar button[data-step]').forEach((b) => {
    b.onclick = () => api.browser.step(b.dataset.step).catch((e) => showError(tr('nav.browser'), e));
  });

  // Links und Weiterleitungen ändern die Adresse, ohne dass die App davon erfährt.
  setInterval(async () => {
    if (!opened || currentView !== 'browser') return;
    const next = await api.browser.url().catch(() => null);
    if (!next || next === url) return;
    remember(next);
    if (document.activeElement !== input) input.value = next;
  }, 500);

  new ResizeObserver(() => sync()).observe(host);
  const overlays = new MutationObserver(() => sync());
  for (const id of ['#dialog', '#menu', '#toast']) overlays.observe($(id), { attributeFilter: ['open', 'hidden'] });
  document.addEventListener('view', (e) => {
    sync();
    if (e.detail === 'browser' && !url) input.focus();
  });

  window.initBrowser = (stored) => {
    url = typeof stored?.url === 'string' ? stored.url : '';
    saved.browser = { url };
    input.value = url;
  };
})();
