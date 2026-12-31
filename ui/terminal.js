'use strict';
// Terminal-Tabs: je Tab ein xterm.js mit eigener Shell. Das Element bleibt erhalten, solange der Tab lebt.
(() => {
  const api = window.api;
  const mac = api.platform === 'darwin';
  const sessions = new Map();
  // Erst zuhören, dann starten, sonst geht die erste Ausgabe verloren.
  const ready = Promise.all([
    api.term.onData(({ id, bytes }) => sessions.get(id)?.xterm.write(new Uint8Array(bytes))),
    api.term.onExit((id) => sessions.get(id)?.onExit()),
  ]);

  function colors() {
    const css = getComputedStyle(document.documentElement); const v = (name) => css.getPropertyValue(name).trim();
    return { background: v('--deep'), foreground: v('--ink'), cursor: v('--ink'), cursorAccent: v('--deep'), selectionBackground: v('--select') };
  }
  new MutationObserver(() => sessions.forEach((s) => { s.xterm.options.theme = colors(); }))
    .observe(document.documentElement, { attributeFilter: ['data-theme'] });

  function create(dir, onExit) {
    const id = crypto.randomUUID();
    const el = h('div', { class: 'term-host' });
    // minimumContrastRatio hält die ANSI-Farben auch im hellen Schema lesbar.
    const xterm = new Terminal({ cursorBlink: true, fontFamily: 'ui-monospace, Menlo, Consolas, monospace', fontSize: 12.5, minimumContrastRatio: 4.5, scrollback: 5000, theme: colors() });
    const fit = new FitAddon.FitAddon(); xterm.loadAddon(fit);
    xterm.onData((data) => api.term.write(id, data));
    xterm.onResize(({ cols, rows }) => api.term.resize(id, cols, rows).catch(() => {}));
    xterm.attachCustomKeyEventHandler((e) => {
      if (e.type !== 'keydown') return true;
      const k = e.key.toLowerCase();
      const app = mac ? e.metaKey : e.ctrlKey && e.shiftKey;
      // Tab-Tasten gehören der App (files.js), alles andere der Shell.
      if ((app && (k === 't' || k === 'w')) || (e.ctrlKey && e.key === 'Tab')) return false;
      // Unter macOS kopiert und fügt das Menü ein.
      if (!mac && app && k === 'c') { e.preventDefault(); api.copyText(xterm.getSelection()); return false; }
      if (!mac && app && k === 'v') return false;
      return true;
    });
    // Unsichtbar hat das Element keine Größe; dann bleibt die alte.
    const resize = new ResizeObserver(() => { if (el.clientWidth && el.clientHeight) fit.fit(); });
    sessions.set(id, { xterm, onExit });

    async function start() {
      xterm.open(el); fit.fit(); resize.observe(el);
      try {
        await ready;
        if (!sessions.has(id)) return;
        await api.term.open(id, dir, xterm.cols, xterm.rows);
        // Die Größe kann sich während des Startens geändert haben.
        await api.term.resize(id, xterm.cols, xterm.rows);
      } catch (e) { if (sessions.has(id)) xterm.write(tr(e.message)); }
    }

    return {
      kind: 'term',
      attach(parent) {
        if (el.parentNode === parent) return;
        parent.replaceChildren(el);
        if (!xterm.element) start();
      },
      focus: () => xterm.focus(),
      dispose() {
        sessions.delete(id); resize.disconnect(); el.remove(); xterm.dispose();
        api.term.close(id).catch(() => {});
      },
    };
  }

  window.terminals = { create };
})();
