'use strict';
// Tauri fängt Ablagen von außen nativ ab (nur so gibt es echte Pfade); dafür fällt das HTML-Ziehen
// im Fenster aus. Diese Datei erzeugt die Drag-Ereignisse selbst, files.js bleibt dadurch unverändert.
(() => {
  let press = null; // { el, x, y }
  let drag = null;  // { el, data, ghost, over }

  const transfer = (types = [], files = []) => {
    const data = {
      types, files, dropEffect: 'none', effectAllowed: 'all', image: null,
      setData(type) { if (!types.includes(type)) types.push(type); },
      setDragImage(node) { data.image = node.cloneNode(true); },
    };
    return data;
  };
  function fire(target, type, data, at) {
    const e = new MouseEvent(type, {
      bubbles: true, cancelable: true, clientX: at.clientX, clientY: at.clientY,
      ctrlKey: at.ctrlKey, metaKey: at.metaKey, shiftKey: at.shiftKey,
    });
    Object.defineProperty(e, 'dataTransfer', { value: data });
    target.dispatchEvent(e);
    return e;
  }
  const under = (at) => document.elementFromPoint(at.clientX, at.clientY) || document.body;
  function over(data, at) {
    data.dropEffect = 'none';
    return fire(under(at), 'dragover', data, at).defaultPrevented && data.dropEffect !== 'none';
  }
  function finish(at, drop) {
    const d = drag; drag = null; press = null;
    if (!d) return;
    d.ghost?.remove();
    if (drop && over(d.data, at)) fire(under(at), 'drop', d.data, at);
    fire(d.el.isConnected ? d.el : document, 'dragend', d.data, at);
  }

  // Das eingebaute Ziehen des Webviews unterdrücken
  document.addEventListener('dragstart', (e) => { if (e.isTrusted) { e.preventDefault(); e.stopImmediatePropagation(); } }, true);

  document.addEventListener('mousedown', (e) => {
    const el = e.button === 0 && e.target.closest?.('[draggable="true"]');
    press = el ? { el, x: e.clientX, y: e.clientY } : null;
  }, true);
  document.addEventListener('mousemove', (e) => {
    if (!drag) {
      if (!press || !(e.buttons & 1) || Math.hypot(e.clientX - press.x, e.clientY - press.y) < 5) return;
      const data = transfer();
      if (fire(press.el, 'dragstart', data, e).defaultPrevented) { press = null; return; }
      drag = { el: press.el, data, ghost: data.image };
      if (drag.ghost) { drag.ghost.className = 'drag-ghost'; document.body.append(drag.ghost); }
    }
    if (drag.ghost) Object.assign(drag.ghost.style, { left: `${e.clientX + 12}px`, top: `${e.clientY + 4}px` });
    over(drag.data, e);
  }, true);
  document.addEventListener('mouseup', (e) => {
    if (!drag) { press = null; return; }
    // Der folgende Klick gehört noch zum Ziehen
    const swallow = (c) => { c.stopImmediatePropagation(); c.preventDefault(); };
    window.addEventListener('click', swallow, true);
    setTimeout(() => window.removeEventListener('click', swallow, true));
    finish(e, true);
  }, true);
  document.addEventListener('keydown', (e) => {
    if (drag && e.key === 'Escape') { e.stopImmediatePropagation(); finish({ clientX: -1, clientY: -1 }, false); }
  }, true);
  window.addEventListener('blur', () => finish({ clientX: -1, clientY: -1 }, false));

  // Dateien von außen (Explorer, Finder)
  const { listen } = window.__TAURI__.event;
  // macOS meldet die Position schon in CSS-Pixeln, die anderen Systeme in Gerätepixeln.
  const point = ({ x, y }) => {
    const f = /Mac/.test(navigator.platform) ? 1 : window.devicePixelRatio;
    return { clientX: x / f, clientY: y / f };
  };
  listen('tauri://drag-over', (e) => over(transfer(['Files']), point(e.payload.position)));
  listen('tauri://drag-leave', () => fire(document, 'dragend', transfer(), { clientX: 0, clientY: 0 }));
  listen('tauri://drag-drop', (e) => {
    const at = point(e.payload.position);
    const data = transfer(['Files'], e.payload.paths);
    if (over(data, at)) fire(under(at), 'drop', data, at);
    fire(document, 'dragend', data, at);
  });
})();
